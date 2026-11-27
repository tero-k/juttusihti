//! "Compare with AI": the AI's own categories for the user's terms, stored as a draft in
//! `ai_suggestions` next to the user's edits, so the two can be compared row by row.

use std::collections::BTreeMap;

use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::categories::{BY_ARTICLES, CategoryId, Group, GroupId, TermId, TermRow};
use crate::pricing::Provider;
use crate::research::NewSuggestion;
use crate::store::Store;
use crate::{Error, Result, now};

pub const COMPARE_KIND: &str = "category_compare";
pub const COMPARE_PROMPT_VERSION: &str = "compare-1";
/// The most headlines sent for feeds that have no terms.
pub const MAX_HEADLINES: usize = 150;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum GroupRef {
    Existing(GroupId),
    New(u32),
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
pub struct AiGroup {
    pub temp: u32,
    pub name: String,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
pub struct AiCategory {
    pub temp: u32,
    pub name: String,
    /// `None`: the category has no group.
    pub group: Option<GroupRef>,
    pub terms: Vec<TermId>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
pub struct AiProposal {
    pub groups: Vec<AiGroup>,
    pub categories: Vec<AiCategory>,
    /// Terms the AI found too vague to file anywhere.
    pub vague: Vec<TermId>,
}

impl AiProposal {
    /// True when the AI proposed no categories.
    pub fn is_empty(&self) -> bool {
        self.categories.is_empty()
    }
}

/// What the user decided for one of the AI's categories.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum Choice {
    Yours,
    Ai,
    Both,
    Add,
    Skip,
}

/// Which of the user's categories an AI category is compared with.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Pairing {
    #[default]
    Auto,
    With(CategoryId),
    None,
}

/// Keep: use the AI category's group. Set(None): Ungrouped. Set(Some(g)): that group.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum GroupEdit {
    #[default]
    Keep,
    Set(Option<GroupRef>),
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
pub struct RowEdit {
    pub choice: Option<Choice>,
    pub name: Option<String>,
    pub group: GroupEdit,
    pub pairing: Pairing,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
pub struct CompareDraft {
    pub proposal: AiProposal,
    /// The user's edits, keyed by `AiCategory::temp`.
    #[serde(default)]
    pub edits: BTreeMap<u32, RowEdit>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CompareInput {
    pub groups: Vec<Group>,
    pub terms: Vec<TermRow>,
    /// Titles of recent articles from feeds that carry no terms.
    pub headlines: Vec<String>,
    pub more_terms: usize,
}

/// One of the user's categories with the terms filed under it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mine {
    pub id: CategoryId,
    pub name: String,
    pub group_id: Option<GroupId>,
    pub hidden: bool,
    pub terms: Vec<TermId>,
}

impl Store {
    /// What the AI is sent: the user's groups, the most frequent terms that are not ignored
    /// (whether filed or not) and headlines from feeds without terms.
    pub fn compare_input(&self, max_terms: usize, max_headlines: usize) -> Result<CompareInput> {
        let conn = self.conn();
        let mut stmt =
            conn.prepare("SELECT id, name FROM category_groups ORDER BY position, name COLLATE NOCASE, id")?;
        let groups: Vec<Group> =
            stmt.query_map([], |r| Ok(Group { id: r.get(0)?, name: r.get(1)? }))?.collect::<rusqlite::Result<_>>()?;
        let mut stmt = conn.prepare(&format!(
            "SELECT t.id, t.name, f.title FROM feed_terms t JOIN feeds f ON f.id = t.feed_id
             WHERE t.ignored = 0 ORDER BY {BY_ARTICLES} LIMIT ?1"
        ))?;
        let terms: Vec<TermRow> = stmt
            .query_map([max_terms as i64], |r| Ok(TermRow { id: r.get(0)?, name: r.get(1)?, feed_title: r.get(2)? }))?
            .collect::<rusqlite::Result<_>>()?;
        let total: i64 = conn.query_row("SELECT COUNT(*) FROM feed_terms WHERE ignored = 0", [], |r| r.get(0))?;
        let more_terms = (total as usize).saturating_sub(terms.len());
        let mut stmt = conn.prepare(
            "SELECT a.title FROM articles a
             WHERE NOT EXISTS (SELECT 1 FROM feed_terms t WHERE t.feed_id = a.feed_id)
             ORDER BY a.effective_at DESC, a.id DESC LIMIT ?1",
        )?;
        let headlines: Vec<String> =
            stmt.query_map([max_headlines as i64], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        Ok(CompareInput { groups, terms, headlines, more_terms })
    }

    /// Every category of the user with the terms filed under it.
    pub fn compare_mine(&self) -> Result<Vec<Mine>> {
        let conn = self.conn();
        let mut stmt = conn
            .prepare("SELECT id, name, group_id, hidden FROM categories ORDER BY position, name COLLATE NOCASE, id")?;
        let mut mine: Vec<Mine> = stmt
            .query_map([], |r| {
                Ok(Mine { id: r.get(0)?, name: r.get(1)?, group_id: r.get(2)?, hidden: r.get(3)?, terms: Vec::new() })
            })?
            .collect::<rusqlite::Result<_>>()?;
        let mut stmt =
            conn.prepare("SELECT id, category_id FROM feed_terms WHERE category_id IS NOT NULL ORDER BY id")?;
        let pairs: Vec<(TermId, CategoryId)> =
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
        for (term, category) in pairs {
            if let Some(m) = mine.iter_mut().find(|m| m.id == category) {
                m.terms.push(term);
            }
        }
        Ok(mine)
    }

    pub fn save_compare_draft(&self, draft: &CompareDraft, provider: Provider, model: &str) -> Result<i64> {
        let provider = serde_json::to_value(provider)?;
        self.record_suggestion(&NewSuggestion {
            session_id: None,
            kind: COMPARE_KIND.into(),
            payload: serde_json::to_value(draft)?,
            provider: provider.as_str().unwrap_or_default().into(),
            model: model.into(),
            prompt_version: COMPARE_PROMPT_VERSION.into(),
            confidence: None,
            evidence: None,
        })
    }

    pub fn pending_compare_draft(&self) -> Result<Option<(i64, CompareDraft)>> {
        let row: Option<(i64, String)> = self
            .conn()
            .query_row(
                "SELECT id, payload_json FROM ai_suggestions WHERE kind = ?1 AND status = 'suggested'
                 ORDER BY id DESC LIMIT 1",
                [COMPARE_KIND],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((id, json)) = row else { return Ok(None) };
        match serde_json::from_str(&json) {
            Ok(draft) => Ok(Some((id, draft))),
            // Unreadable (e.g. from another version): set it aside rather than break the screen.
            Err(e) => {
                tracing::warn!(id, error = %e, "unreadable compare draft, setting it aside");
                self.discard_compare_draft(id)?;
                Ok(None)
            }
        }
    }

    pub fn update_compare_draft(&self, id: i64, draft: &CompareDraft) -> Result<()> {
        let n = self.conn().execute(
            "UPDATE ai_suggestions SET payload_json = ?1 WHERE id = ?2 AND kind = ?3 AND status = 'suggested'",
            params![serde_json::to_string(draft)?, id, COMPARE_KIND],
        )?;
        if n == 0 { Err(Error::NotFound) } else { Ok(()) }
    }

    pub fn discard_compare_draft(&self, id: i64) -> Result<()> {
        let n = self.conn().execute(
            "UPDATE ai_suggestions SET status = 'rejected', decided_at = ?1
             WHERE id = ?2 AND kind = ?3 AND status = 'suggested'",
            params![now(), id, COMPARE_KIND],
        )?;
        if n == 0 { Err(Error::NotFound) } else { Ok(()) }
    }
}
