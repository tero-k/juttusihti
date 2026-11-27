//! "Compare with AI": the AI's own categories for the user's terms, stored as a draft in
//! `ai_suggestions` next to the user's edits, so the two can be compared row by row.

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::categories::{BY_ARTICLES, CategoryId, Group, GroupId, TermId, TermRow};
use crate::normalize::normalize_text;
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

/// An AI category pairs with one of yours when they share at least this many terms.
pub const MIN_SHARED: usize = 2;

/// One line of the comparison.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    Pair { ai: u32, mine: CategoryId, shared: usize, choice: Choice },
    New { ai: u32, choice: Choice },
    Kept { mine: CategoryId },
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Rows {
    pub rows: Vec<Row>,
    /// Nothing differs: no new categories and every pair has the same name.
    pub matches_yours: bool,
    /// AI temp -> existing category whose name the AI category would duplicate (Both/Add rows).
    pub name_taken: BTreeMap<u32, CategoryId>,
}

fn shared_terms(a: &AiCategory, m: &Mine) -> usize {
    let mine: BTreeSet<TermId> = m.terms.iter().copied().collect();
    a.terms.iter().copied().collect::<BTreeSet<_>>().iter().filter(|t| mine.contains(t)).count()
}

/// Pairing among the categories not excluded (by terms, then by name).
fn pair_core(
    ai: &[AiCategory],
    mine: &[Mine],
    skip_ai: &BTreeSet<u32>,
    skip_mine: &BTreeSet<CategoryId>,
) -> BTreeMap<u32, CategoryId> {
    let mut cands: Vec<(usize, u32, CategoryId)> = Vec::new();
    for a in ai.iter().filter(|a| !skip_ai.contains(&a.temp)) {
        let size = a.terms.iter().collect::<BTreeSet<_>>().len();
        for m in mine.iter().filter(|m| !skip_mine.contains(&m.id)) {
            let shared = shared_terms(a, m);
            if shared >= 1 && (shared >= MIN_SHARED || shared * 3 >= size) {
                cands.push((shared, a.temp, m.id));
            }
        }
    }
    cands.sort_by(|x, y| y.0.cmp(&x.0).then(x.1.cmp(&y.1)).then(x.2.cmp(&y.2)));
    let mut pairs = BTreeMap::new();
    let mut used = BTreeSet::new();
    for (_, temp, id) in cands {
        if !pairs.contains_key(&temp) && used.insert(id) {
            pairs.insert(temp, id);
        }
    }
    for a in ai.iter().filter(|a| !skip_ai.contains(&a.temp)) {
        if pairs.contains_key(&a.temp) {
            continue;
        }
        let name = normalize_text(&a.name);
        let found = mine
            .iter()
            .find(|m| !skip_mine.contains(&m.id) && !used.contains(&m.id) && normalize_text(&m.name) == name);
        if let Some(m) = found {
            used.insert(m.id);
            pairs.insert(a.temp, m.id);
        }
    }
    pairs
}

/// Pairs each AI category with at most one of yours, by shared terms (greedy, highest overlap
/// first; ties go to the lower temp, then the lower id), then by equal name among the rest.
pub fn auto_pairs(ai: &[AiCategory], mine: &[Mine]) -> BTreeMap<u32, CategoryId> {
    pair_core(ai, mine, &BTreeSet::new(), &BTreeSet::new())
}

/// The edited name of an AI category, or the AI's own.
pub fn ai_name(draft: &CompareDraft, temp: u32) -> &str {
    draft
        .edits
        .get(&temp)
        .and_then(|e| e.name.as_deref())
        .or_else(|| draft.proposal.categories.iter().find(|c| c.temp == temp).map(|c| c.name.as_str()))
        .unwrap_or("")
}

/// The comparison lines: pairs and new categories in the AI's order, then yours that nothing pairs with.
pub fn rows(draft: &CompareDraft, mine: &[Mine]) -> Rows {
    let ai = &draft.proposal.categories;
    let pairing = |temp: u32| draft.edits.get(&temp).map(|e| e.pairing).unwrap_or_default();
    let mut pairs: BTreeMap<u32, CategoryId> = BTreeMap::new();
    let mut skip_ai = BTreeSet::new();
    let mut skip_mine = BTreeSet::new();
    for a in ai {
        match pairing(a.temp) {
            Pairing::None => {
                skip_ai.insert(a.temp);
            }
            Pairing::With(id) if mine.iter().any(|m| m.id == id) && skip_mine.insert(id) => {
                skip_ai.insert(a.temp);
                pairs.insert(a.temp, id);
            }
            _ => {}
        }
    }
    pairs.extend(pair_core(ai, mine, &skip_ai, &skip_mine));

    let mut out = Vec::new();
    let mut matches_yours = true;
    for a in ai {
        let wanted = draft.edits.get(&a.temp).and_then(|e| e.choice);
        if let Some(&id) = pairs.get(&a.temp) {
            let choice =
                wanted.filter(|c| matches!(c, Choice::Yours | Choice::Ai | Choice::Both)).unwrap_or(Choice::Yours);
            let m = mine.iter().find(|m| m.id == id).expect("paired with a known category");
            if normalize_text(ai_name(draft, a.temp)) != normalize_text(&m.name) {
                matches_yours = false;
            }
            out.push(Row::Pair { ai: a.temp, mine: id, shared: shared_terms(a, m), choice });
        } else {
            let choice = wanted.filter(|c| matches!(c, Choice::Add | Choice::Skip)).unwrap_or(Choice::Add);
            matches_yours = false;
            out.push(Row::New { ai: a.temp, choice });
        }
    }
    let paired: BTreeSet<CategoryId> = pairs.values().copied().collect();
    let mut kept: Vec<&Mine> = mine.iter().filter(|m| !paired.contains(&m.id)).collect();
    kept.sort_by_cached_key(|m| (normalize_text(&m.name), m.id));
    out.extend(kept.into_iter().map(|m| Row::Kept { mine: m.id }));

    let mut name_taken = BTreeMap::new();
    for row in &out {
        let (temp, choice) = match row {
            Row::Pair { ai, choice, .. } | Row::New { ai, choice } => (*ai, *choice),
            Row::Kept { .. } => continue,
        };
        if matches!(choice, Choice::Both | Choice::Add) {
            let name = normalize_text(ai_name(draft, temp));
            if let Some(m) = mine.iter().find(|m| normalize_text(&m.name) == name) {
                name_taken.insert(temp, m.id);
            }
        }
    }
    Rows { rows: out, matches_yours, name_taken }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ai(temp: u32, name: &str, terms: &[i64]) -> AiCategory {
        AiCategory { temp, name: name.into(), group: None, terms: terms.to_vec() }
    }

    fn mine(id: i64, name: &str, terms: &[i64]) -> Mine {
        Mine { id, name: name.into(), group_id: None, hidden: false, terms: terms.to_vec() }
    }

    fn draft(cats: Vec<AiCategory>, edits: &[(u32, RowEdit)]) -> CompareDraft {
        CompareDraft {
            proposal: AiProposal { groups: vec![], categories: cats, vague: vec![] },
            edits: edits.iter().cloned().collect(),
        }
    }

    fn edit(pairing: Pairing, choice: Option<Choice>) -> RowEdit {
        RowEdit { pairing, choice, ..RowEdit::default() }
    }

    #[test]
    fn pairs_by_shared_terms() {
        let a = [ai(1, "Climate", &[1, 2, 3])];
        let m = [mine(10, "Environment", &[1, 2, 9]), mine(11, "Economy", &[3])];
        assert_eq!(auto_pairs(&a, &m), BTreeMap::from([(1, 10)]));
    }

    #[test]
    fn one_to_one_highest_overlap_wins() {
        let a = [ai(1, "A", &[1, 2, 3]), ai(2, "B", &[4, 5, 6])];
        let m = [mine(10, "Tech", &[1, 2, 3, 4, 5])];
        // A shares 3, B shares 2: only A pairs.
        assert_eq!(auto_pairs(&a, &m), BTreeMap::from([(1, 10)]));
    }

    #[test]
    fn small_category_pairs_on_a_third() {
        let m = [mine(10, "X", &[1])];
        assert_eq!(auto_pairs(&[ai(1, "A", &[1, 2, 3])], &m).len(), 1);
        assert!(auto_pairs(&[ai(1, "A", &[1, 2, 3, 4])], &m).is_empty());
    }

    #[test]
    fn name_fallback_pairs_when_no_terms_are_shared() {
        let a = [ai(1, "Sport", &[1, 2])];
        let m = [mine(10, "sport", &[])];
        assert_eq!(auto_pairs(&a, &m), BTreeMap::from([(1, 10)]));
    }

    #[test]
    fn manual_pairing_overrides_and_none_unpairs() {
        let a = [ai(1, "Climate", &[1, 2, 3])];
        let m = [mine(10, "Environment", &[1, 2, 3]), mine(11, "Other", &[])];
        let d = draft(a.to_vec(), &[(1, edit(Pairing::With(11), None))]);
        let r = rows(&d, &m);
        assert_eq!(r.rows[0], Row::Pair { ai: 1, mine: 11, shared: 0, choice: Choice::Yours });
        assert_eq!(r.rows[1], Row::Kept { mine: 10 });
        let d = draft(a.to_vec(), &[(1, edit(Pairing::None, None))]);
        let r = rows(&d, &m);
        assert_eq!(r.rows[0], Row::New { ai: 1, choice: Choice::Add });
        assert!(r.rows.contains(&Row::Kept { mine: 10 }));
        // A With to a category that is gone falls back to auto.
        let d = draft(a.to_vec(), &[(1, edit(Pairing::With(99), None))]);
        assert!(matches!(rows(&d, &m).rows[0], Row::Pair { mine: 10, shared: 3, .. }));
    }

    #[test]
    fn with_reserves_the_category_from_auto_pairing() {
        let a = [ai(1, "A", &[1, 2, 3]), ai(2, "B", &[7])];
        let m = [mine(10, "X", &[1, 2, 3, 7])];
        let d = draft(a.to_vec(), &[(2, edit(Pairing::With(10), None))]);
        let r = rows(&d, &m);
        assert!(matches!(r.rows[0], Row::New { ai: 1, .. }));
        assert!(matches!(r.rows[1], Row::Pair { ai: 2, mine: 10, .. }));
    }

    #[test]
    fn defaults_are_yours_and_add() {
        let a = [ai(1, "A", &[1, 2]), ai(2, "Zzz", &[50])];
        let m = [mine(10, "X", &[1, 2])];
        let r = rows(&draft(a.to_vec(), &[]), &m);
        assert_eq!(r.rows[0], Row::Pair { ai: 1, mine: 10, shared: 2, choice: Choice::Yours });
        assert_eq!(r.rows[1], Row::New { ai: 2, choice: Choice::Add });
    }

    #[test]
    fn invalid_choice_for_row_kind_falls_back() {
        let a = [ai(1, "A", &[1, 2]), ai(2, "Zzz", &[50])];
        let m = [mine(10, "X", &[1, 2])];
        let d = draft(
            a.to_vec(),
            &[(1, edit(Pairing::Auto, Some(Choice::Add))), (2, edit(Pairing::Auto, Some(Choice::Ai)))],
        );
        let r = rows(&d, &m);
        assert!(matches!(r.rows[0], Row::Pair { choice: Choice::Yours, .. }));
        assert!(matches!(r.rows[1], Row::New { choice: Choice::Add, .. }));
        let d = draft(
            a.to_vec(),
            &[(1, edit(Pairing::Auto, Some(Choice::Both))), (2, edit(Pairing::Auto, Some(Choice::Skip)))],
        );
        let r = rows(&d, &m);
        assert!(matches!(r.rows[0], Row::Pair { choice: Choice::Both, .. }));
        assert!(matches!(r.rows[1], Row::New { choice: Choice::Skip, .. }));
    }

    #[test]
    fn matches_yours_when_all_pairs_share_names() {
        let m = [mine(10, "Sport", &[1, 2]), mine(11, "Extra", &[])];
        let same = draft(vec![ai(1, "sport", &[1, 2])], &[]);
        assert!(rows(&same, &m).matches_yours);
        let diff = draft(vec![ai(1, "Games", &[1, 2])], &[]);
        assert!(!rows(&diff, &m).matches_yours);
        let with_new = draft(vec![ai(1, "sport", &[1, 2]), ai(2, "Zzz", &[50])], &[]);
        assert!(!rows(&with_new, &m).matches_yours);
    }

    #[test]
    fn ai_name_prefers_the_edit() {
        let mut d = draft(vec![ai(1, "A", &[1])], &[]);
        assert_eq!(ai_name(&d, 1), "A");
        d.edits.insert(1, RowEdit { name: Some("B".into()), ..RowEdit::default() });
        assert_eq!(ai_name(&d, 1), "B");
    }

    #[test]
    fn both_or_add_with_a_taken_name_is_flagged() {
        let m = [mine(10, "tech", &[])];
        let d = draft(vec![ai(1, "Tech", &[50])], &[(1, edit(Pairing::None, None))]);
        let r = rows(&d, &m);
        assert_eq!(r.name_taken, BTreeMap::from([(1, 10)]));
        let d = draft(vec![ai(1, "Tech", &[50])], &[(1, edit(Pairing::None, Some(Choice::Skip)))]);
        assert!(rows(&d, &m).name_taken.is_empty());
    }
}
