//! "Compare with AI": the AI's own categories for the user's terms, stored as a draft in
//! `ai_suggestions` next to the user's edits, so the two can be compared row by row.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::categories::{BY_ARTICLES, CategoryId, Group, GroupId, TermId, TermRow, insert_category};
use crate::category_compare_merge::{merge_name, merged_rows};
use crate::category_history::{HistoryKind, merge_set, save_history};
use crate::category_limits::{Detail, Fill, fill_of};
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
    /// One of yours the AI says this category is: its row pairs with it.
    #[serde(default)]
    pub into: Option<CategoryId>,
}

/// Your categories the AI would merge into one, to make room in their group.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
pub struct AiMerge {
    pub temp: u32,
    pub name: String,
    /// The member that stays (it takes the others' terms and the name).
    pub kept: CategoryId,
    /// Every member, `kept` included.
    pub members: Vec<CategoryId>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
pub struct AiProposal {
    pub groups: Vec<AiGroup>,
    pub categories: Vec<AiCategory>,
    /// Terms the AI found too vague to file anywhere.
    pub vague: Vec<TermId>,
    #[serde(default)]
    pub merges: Vec<AiMerge>,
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
#[serde(default)]
pub struct RowEdit {
    pub choice: Option<Choice>,
    pub name: Option<String>,
    pub group: GroupEdit,
    pub pairing: Pairing,
}

/// What the user decided for one of the AI's merges.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct MergeEdit {
    pub skip: bool,
    pub name: Option<String>,
    /// The members as the user edited them; `None` keeps the AI's.
    pub members: Option<Vec<CategoryId>>,
}

/// Every field has a default, so a draft saved before a field was added still reads.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct CompareDraft {
    pub proposal: AiProposal,
    /// The user's edits, keyed by `AiCategory::temp`.
    pub edits: BTreeMap<u32, RowEdit>,
    /// The user's merge edits, keyed by `AiMerge::temp`.
    pub merges: BTreeMap<u32, MergeEdit>,
}

impl CompareDraft {
    /// A new draft: each category the AI says is one of yours pairs with it and keeps yours.
    pub fn from_proposal(proposal: AiProposal) -> CompareDraft {
        let edits = proposal
            .categories
            .iter()
            .filter_map(|c| {
                let id = c.into?;
                Some((
                    c.temp,
                    RowEdit { pairing: Pairing::With(id), choice: Some(Choice::Yours), ..RowEdit::default() },
                ))
            })
            .collect();
        CompareDraft { proposal, edits, merges: BTreeMap::new() }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CompareInput {
    pub groups: Vec<Group>,
    pub terms: Vec<TermRow>,
    /// Titles of recent articles from feeds that carry no terms.
    pub headlines: Vec<String>,
    pub more_terms: usize,
    /// Your categories with the terms filed under them.
    pub mine: Vec<Mine>,
    /// How full each group is, and the detail level for groups without a limit of their own.
    pub fill: Fill,
    pub detail: Detail,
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

fn mine_of(conn: &Connection) -> Result<Vec<Mine>> {
    let mut stmt =
        conn.prepare("SELECT id, name, group_id, hidden FROM categories ORDER BY position, name COLLATE NOCASE, id")?;
    let mut mine: Vec<Mine> = stmt
        .query_map([], |r| {
            Ok(Mine { id: r.get(0)?, name: r.get(1)?, group_id: r.get(2)?, hidden: r.get(3)?, terms: Vec::new() })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let mut stmt = conn.prepare("SELECT id, category_id FROM feed_terms WHERE category_id IS NOT NULL ORDER BY id")?;
    let pairs: Vec<(TermId, CategoryId)> =
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
    for (term, category) in pairs {
        if let Some(m) = mine.iter_mut().find(|m| m.id == category) {
            m.terms.push(term);
        }
    }
    Ok(mine)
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
        let (mine, fill, detail) = (mine_of(conn)?, fill_of(conn)?, crate::category_limits::detail_of(conn)?);
        Ok(CompareInput { groups, terms, headlines, more_terms, mine, fill, detail })
    }

    /// Every category of the user with the terms filed under it.
    pub fn compare_mine(&self) -> Result<Vec<Mine>> {
        mine_of(self.conn())
    }

    /// The name and feed of each of these terms (ignored ones too), each once; ids that are gone
    /// are left out.
    pub fn term_rows(&self, ids: &[TermId]) -> Result<Vec<TermRow>> {
        let ids: BTreeSet<TermId> = ids.iter().copied().collect();
        let mut out = Vec::with_capacity(ids.len());
        let mut stmt = self.conn().prepare(
            "SELECT t.id, t.name, f.title FROM feed_terms t JOIN feeds f ON f.id = t.feed_id WHERE t.id = ?1",
        )?;
        for id in ids {
            let row = stmt
                .query_row([id], |r| Ok(TermRow { id: r.get(0)?, name: r.get(1)?, feed_title: r.get(2)? }))
                .optional()?;
            out.extend(row);
        }
        Ok(out)
    }

    pub fn save_compare_draft(&self, draft: &CompareDraft, provider: Provider, model: &str) -> Result<i64> {
        save_draft(self, COMPARE_KIND, COMPARE_PROMPT_VERSION, draft, provider, model)
    }

    pub fn pending_compare_draft(&self) -> Result<Option<(i64, CompareDraft)>> {
        pending_draft(self, COMPARE_KIND)
    }

    pub fn update_compare_draft(&self, id: i64, draft: &CompareDraft) -> Result<()> {
        update_draft(self.conn(), COMPARE_KIND, id, draft)
    }

    pub fn discard_compare_draft(&self, id: i64) -> Result<()> {
        discard_draft(self.conn(), COMPARE_KIND, id)
    }
}

// ---- drafts in `ai_suggestions`, shared with Simplify ----------------------------------------

/// Stores a draft of `kind` as a pending suggestion.
pub(crate) fn save_draft<T: Serialize>(
    store: &Store,
    kind: &str,
    prompt_version: &str,
    draft: &T,
    provider: Provider,
    model: &str,
) -> Result<i64> {
    let provider = serde_json::to_value(provider)?;
    store.record_suggestion(&NewSuggestion {
        session_id: None,
        kind: kind.into(),
        payload: serde_json::to_value(draft)?,
        provider: provider.as_str().unwrap_or_default().into(),
        model: model.into(),
        prompt_version: prompt_version.into(),
        confidence: None,
        evidence: None,
    })
}

/// The newest pending draft of `kind`.
pub(crate) fn pending_draft<T: DeserializeOwned>(store: &Store, kind: &str) -> Result<Option<(i64, T)>> {
    let row: Option<(i64, String)> = store
        .conn()
        .query_row(
            "SELECT id, payload_json FROM ai_suggestions WHERE kind = ?1 AND status = 'suggested'
             ORDER BY id DESC LIMIT 1",
            [kind],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((id, json)) = row else { return Ok(None) };
    match serde_json::from_str(&json) {
        Ok(draft) => Ok(Some((id, draft))),
        // Unreadable (e.g. from another version): set it aside rather than break the screen.
        Err(e) => {
            tracing::warn!(id, kind, error = %e, "unreadable draft, setting it aside");
            discard_draft(store.conn(), kind, id)?;
            Ok(None)
        }
    }
}

pub(crate) fn update_draft<T: Serialize>(conn: &Connection, kind: &str, id: i64, draft: &T) -> Result<()> {
    let n = conn.execute(
        "UPDATE ai_suggestions SET payload_json = ?1 WHERE id = ?2 AND kind = ?3 AND status = 'suggested'",
        params![serde_json::to_string(draft)?, id, kind],
    )?;
    if n == 0 { Err(Error::NotFound) } else { Ok(()) }
}

pub(crate) fn discard_draft(conn: &Connection, kind: &str, id: i64) -> Result<()> {
    let n = conn.execute(
        "UPDATE ai_suggestions SET status = 'rejected', decided_at = ?1
         WHERE id = ?2 AND kind = ?3 AND status = 'suggested'",
        params![now(), id, kind],
    )?;
    if n == 0 { Err(Error::NotFound) } else { Ok(()) }
}

/// Whether the draft `id` of `kind` is still pending.
pub(crate) fn draft_is_pending(conn: &Connection, kind: &str, id: i64) -> Result<bool> {
    Ok(conn
        .query_row(
            "SELECT 1 FROM ai_suggestions WHERE id = ?1 AND kind = ?2 AND status = 'suggested'",
            params![id, kind],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

/// Marks the draft `id` of `kind` as applied.
pub(crate) fn confirm_draft(conn: &Connection, kind: &str, id: i64) -> Result<()> {
    conn.execute(
        "UPDATE ai_suggestions SET status = 'confirmed', decided_at = ?1 WHERE id = ?2 AND kind = ?3",
        params![now(), id, kind],
    )?;
    Ok(())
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
    /// Both/Add rows (AI temps) whose name an earlier Both/Add row already has.
    pub name_clash: BTreeSet<u32>,
    /// AI temp -> name of the full group the row would add to.
    pub full: BTreeMap<u32, String>,
    /// Merges (temps) whose name another of your categories, or an earlier merge, already has.
    pub merge_name_taken: BTreeSet<u32>,
}

/// A row that would add a category to a group with no room.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Overfull {
    pub group: Option<GroupId>,
    pub name: String,
    pub count: usize,
    pub limit: usize,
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
pub fn rows(draft: &CompareDraft, mine: &[Mine], fill: &Fill, detail: Detail) -> Rows {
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
    let mut name_clash = BTreeSet::new();
    let mut new_names = BTreeSet::new();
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
            if !new_names.insert(name) {
                name_clash.insert(temp);
            }
        }
    }
    let full = overfull(draft, mine, fill, detail, &out).into_iter().map(|(t, f)| (t, f.name)).collect();
    // The merges in `draft` already ran on `mine` (see `merged_view`): each kept one has its new name.
    let mut merge_name_taken = BTreeSet::new();
    let mut merge_names = BTreeSet::new();
    let accepted: Vec<&AiMerge> =
        draft.proposal.merges.iter().filter(|m| !draft.merges.get(&m.temp).is_some_and(|e| e.skip)).collect();
    let kept: BTreeSet<CategoryId> = accepted.iter().map(|m| m.kept).collect();
    for merge in accepted {
        let name = normalize_text(&merge_name(draft, merge, mine));
        // Another merge's kept category carries that merge's name: the name check below covers it.
        let taken = mine.iter().any(|m| !kept.contains(&m.id) && normalize_text(&m.name) == name);
        if taken || !merge_names.insert(name) {
            merge_name_taken.insert(merge.temp);
        }
    }
    Rows { rows: out, matches_yours, name_taken, name_clash, full, merge_name_taken }
}

/// Which rows would add to a group that is already full, counting the additions of the rows
/// before them in the order Apply makes them: yours placed in a group first, then new categories.
/// The group of each is worked out as Apply does ([`row_group`], then the group's own existence).
pub(crate) fn overfull(
    draft: &CompareDraft,
    mine: &[Mine],
    fill: &Fill,
    detail: Detail,
    rows: &[Row],
) -> BTreeMap<u32, Overfull> {
    #[derive(PartialEq, Eq, PartialOrd, Ord, Clone, Copy)]
    enum Key {
        Group(GroupId),
        New(u32),
        Ungrouped,
    }
    let key_of = |r: Option<GroupRef>| match r {
        Some(GroupRef::Existing(g)) if fill.groups.contains_key(&g) => Key::Group(g),
        Some(GroupRef::New(t)) => Key::New(t),
        _ => Key::Ungrouped,
    };
    let mut counts: BTreeMap<Key, usize> = BTreeMap::new();
    let mut out = BTreeMap::new();
    let mut add = |key: Key, temp: u32, out: &mut BTreeMap<u32, Overfull>| {
        let (count, limit, group) = match key {
            Key::Group(g) => (fill.of(Some(g)).count, fill.of(Some(g)).limit, Some(g)),
            Key::New(_) => (0, detail.limit(), None),
            Key::Ungrouped => (fill.ungrouped.count, detail.limit(), None),
        };
        let now = counts.entry(key).or_insert(count);
        if *now >= limit {
            let name = match key {
                Key::New(t) => {
                    draft.proposal.groups.iter().find(|g| g.temp == t).map(|g| g.name.clone()).unwrap_or_default()
                }
                _ => fill.name_of(group).to_string(),
            };
            out.entry(temp).or_insert(Overfull { group, name, count: *now, limit });
        }
        *now += 1;
    };
    // Where each of yours stands once the first pass has placed it.
    let mut placed: HashMap<CategoryId, Key> = HashMap::new();
    for row in rows {
        let Row::Pair { ai, mine: cat, .. } = *row else { continue };
        let Some(m) = mine.iter().find(|m| m.id == cat) else { continue };
        let key = match m.group_id {
            Some(g) => Key::Group(g),
            None => match key_of(row_group(draft, ai)) {
                Key::Ungrouped => Key::Ungrouped,
                key => {
                    add(key, ai, &mut out);
                    key
                }
            },
        };
        placed.insert(cat, key);
    }
    for row in rows {
        match *row {
            Row::Pair { ai, mine: cat, choice: Choice::Both, .. } => {
                add(placed.get(&cat).copied().unwrap_or(Key::Ungrouped), ai, &mut out)
            }
            Row::New { ai, choice: Choice::Add } => add(key_of(row_group(draft, ai)), ai, &mut out),
            _ => {}
        }
    }
    out
}

/// Where a moved term goes: one of yours, or the category made from an AI category.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Mine(CategoryId),
    NewFrom(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Move {
    pub term: TermId,
    /// Where it is filed now; `None`: unsorted.
    pub from: Option<CategoryId>,
    pub to: Target,
}

/// One of an accepted AI category's terms that stays where it is, because its category keeps
/// its terms (a Yours row, or one of yours that nothing pairs with).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stay {
    pub term: TermId,
    pub ai: u32,
    pub kept_in: CategoryId,
}

/// The terms that move, and the accepted AI categories' terms that stay.
///
/// An accepted AI category (Pair+Ai into yours, Pair+Both or New+Add into a new one) takes
/// each of its terms that is unsorted or filed in a category on a Pair row set to Ai or Both;
/// its other terms stay. A Pair+Yours row only takes the AI category's unsorted terms. Rows
/// whose name is taken contribute nothing, and a term moves at most once (the first row wins).
pub fn moves(draft: &CompareDraft, mine: &[Mine], rows: &Rows) -> (Vec<Move>, Vec<Stay>) {
    let filed: HashMap<TermId, CategoryId> =
        mine.iter().flat_map(|m| m.terms.iter().map(move |t| (*t, m.id))).collect();
    let released: BTreeSet<CategoryId> = rows
        .rows
        .iter()
        .filter_map(|r| match *r {
            Row::Pair { ai, mine, choice: Choice::Ai | Choice::Both, .. } if !rows.name_taken.contains_key(&ai) => {
                Some(mine)
            }
            _ => None,
        })
        .collect();
    let mut out = Vec::new();
    let mut stays = Vec::new();
    let mut moved = BTreeSet::new();
    for row in &rows.rows {
        let (temp, to, only_unsorted) = match *row {
            Row::Pair { ai, mine, choice: Choice::Yours, .. } => (ai, Target::Mine(mine), true),
            Row::Pair { ai, mine, choice: Choice::Ai, .. } => (ai, Target::Mine(mine), false),
            Row::Pair { ai, choice: Choice::Both, .. } | Row::New { ai, choice: Choice::Add } => {
                (ai, Target::NewFrom(ai), false)
            }
            _ => continue,
        };
        if rows.name_taken.contains_key(&temp) {
            continue;
        }
        let Some(cat) = draft.proposal.categories.iter().find(|c| c.temp == temp) else { continue };
        let mut seen = BTreeSet::new();
        for &term in &cat.terms {
            if !seen.insert(term) {
                continue;
            }
            let from = filed.get(&term).copied();
            if from.is_some_and(|c| to == Target::Mine(c)) {
                continue;
            }
            match from {
                // Yours keeps mapped terms where they are.
                Some(_) if only_unsorted => {}
                Some(c) if !released.contains(&c) => stays.push(Stay { term, ai: temp, kept_in: c }),
                _ => {
                    if moved.insert(term) {
                        out.push(Move { term, from, to });
                    }
                }
            }
        }
    }
    (out, stays)
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CompareReport {
    pub renamed: usize,
    /// Merges run, and how many of your categories went into them.
    pub merged: usize,
    pub merged_from: usize,
    pub added: usize,
    /// Ungrouped categories of yours put into a group.
    pub grouped: usize,
    pub moved: usize,
    pub skipped: usize,
    /// Your names kept because the AI's name was taken by another category.
    pub names_kept: Vec<String>,
}

/// The summary line after Apply, e.g. "Renamed 2, added 5 categories, moved 41 terms."
pub fn report_text(r: &CompareReport) -> String {
    let plural = |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    let mut parts = Vec::new();
    if r.renamed > 0 {
        parts.push(format!("renamed {}", r.renamed));
    }
    if r.merged > 0 {
        parts.push(format!("merged {} categories into {}", r.merged_from, r.merged));
    }
    if r.added > 0 {
        parts.push(format!("added {}", plural(r.added, "category", "categories")));
    }
    if r.grouped > 0 {
        parts.push(format!("placed {} in groups", r.grouped));
    }
    if r.moved > 0 {
        parts.push(format!("moved {}", plural(r.moved, "term", "terms")));
    }
    let mut text = if parts.is_empty() {
        "Nothing changed.".to_string()
    } else {
        let joined = parts.join(", ");
        let mut chars = joined.chars();
        let first = chars.next().map(|c| c.to_uppercase().collect::<String>()).unwrap_or_default();
        format!("{first}{}.", chars.as_str())
    };
    for name in &r.names_kept {
        text.push_str(&format!(" Kept your name for {name} (name taken)."));
    }
    match r.skipped {
        0 => {}
        1 => text.push_str(" 1 change was skipped because things changed meanwhile."),
        n => text.push_str(&format!(" {n} changes were skipped because things changed meanwhile.")),
    }
    text
}

/// Finds the group with this normalised name, or makes it last; `None` for a missing name or
/// one without letters or digits.
fn make_group(tx: &Transaction, name: Option<&str>) -> Result<Option<GroupId>> {
    let Some(name) = name else { return Ok(None) };
    let name = name.trim();
    let normalized = normalize_text(name);
    if normalized.is_empty() {
        return Ok(None);
    }
    let found: Option<GroupId> =
        tx.query_row("SELECT id FROM category_groups WHERE normalized = ?1", [&normalized], |r| r.get(0)).optional()?;
    if found.is_some() {
        return Ok(found);
    }
    tx.execute(
        "INSERT INTO category_groups(name, normalized, position, created_at)
         VALUES (?1, ?2, (SELECT COALESCE(MAX(position) + 1, 0) FROM category_groups), ?3)",
        params![name, normalized, now()],
    )?;
    Ok(Some(tx.last_insert_rowid()))
}

/// Puts a category last in a group.
fn place(tx: &Transaction, category: CategoryId, group: GroupId) -> Result<()> {
    let pos: i64 =
        tx.query_row("SELECT COALESCE(MAX(position) + 1, 0) FROM categories WHERE group_id = ?1", [group], |r| {
            r.get(0)
        })?;
    tx.execute("UPDATE categories SET group_id = ?1, position = ?2 WHERE id = ?3", params![group, pos, category])?;
    Ok(())
}

/// The category with this normalised name, other than `except`.
fn name_holder(tx: &Transaction, normalized: &str, except: Option<CategoryId>) -> Result<Option<CategoryId>> {
    Ok(tx
        .query_row(
            "SELECT id FROM categories WHERE normalized = ?1 AND id IS NOT ?2",
            params![normalized, except],
            |r| r.get(0),
        )
        .optional()?)
}

/// The group a row asks for: the edited one, else the AI category's own.
fn row_group(draft: &CompareDraft, temp: u32) -> Option<GroupRef> {
    match draft.edits.get(&temp).map(|e| e.group).unwrap_or_default() {
        GroupEdit::Set(g) => g,
        GroupEdit::Keep => draft.proposal.categories.iter().find(|c| c.temp == temp).and_then(|c| c.group),
    }
}

/// Resolves group references at Apply, making the AI's new groups on first use.
struct Groups<'a> {
    draft: &'a CompareDraft,
    made: HashMap<u32, Option<GroupId>>,
}

impl Groups<'_> {
    /// The group a category lands in; `None`: Ungrouped (asked for, or because the group asked
    /// for is gone or unusable, which counts as skipped).
    fn resolve(&mut self, tx: &Transaction, r: Option<GroupRef>, skipped: &mut usize) -> Result<Option<GroupId>> {
        let got = match r {
            None => return Ok(None),
            Some(GroupRef::Existing(g)) => {
                tx.query_row("SELECT id FROM category_groups WHERE id = ?1", [g], |r| r.get(0)).optional()?
            }
            Some(GroupRef::New(t)) => match self.made.get(&t) {
                Some(known) => *known,
                None => {
                    let name = self.draft.proposal.groups.iter().find(|g| g.temp == t).map(|g| g.name.as_str());
                    let made = make_group(tx, name)?;
                    self.made.insert(t, made);
                    made
                }
            },
        };
        if got.is_none() {
            *skipped += 1;
        }
        Ok(got)
    }
}

impl Store {
    /// Applies the user's choices row by row, in one transaction.
    pub fn apply_compare_draft(&mut self, id: i64, draft: &CompareDraft) -> Result<CompareReport> {
        let tx = self.conn_mut().transaction()?;
        // Only a pending draft applies: a second Apply, or one after Cancel, changes nothing.
        if !draft_is_pending(&tx, COMPARE_KIND, id)? {
            return Err(Error::NotFound);
        }
        let detail = crate::category_limits::detail_of(&tx)?;
        let mut report = CompareReport::default();

        // The merges first, so the rest sees the room they make. A merge whose categories
        // changed meanwhile is skipped.
        let (view, planned) = merged_rows(draft, &mine_of(&tx)?, &fill_of(&tx)?, detail);
        if let Some(temp) = planned.merge_name_taken.first() {
            let merge = view.draft.proposal.merges.iter().find(|m| m.temp == *temp).expect("a merge of the view");
            return Err(Error::Invalid(format!(
                "name taken: \"{}\" is already one of your categories",
                merge_name(&view.draft, merge, &view.mine)
            )));
        }
        let wanted =
            draft.proposal.merges.iter().filter(|m| !draft.merges.get(&m.temp).is_some_and(|e| e.skip)).count();
        report.skipped += wanted - view.draft.proposal.merges.len();
        let before = mine_of(&tx)?;
        let mut records = Vec::new();
        for merge in &view.draft.proposal.merges {
            let name = merge_name(draft, merge, &before);
            records.push(merge_set(&tx, merge.kept, &merge.members, &name)?);
            report.merged += 1;
            report.merged_from += merge.members.iter().collect::<BTreeSet<_>>().len();
        }
        if !records.is_empty() {
            let summary = format!("AI suggestions: merged {} categories into {}.", report.merged_from, report.merged);
            save_history(&tx, HistoryKind::Simplify, &summary, &records)?;
        }
        let draft = &view.draft;

        let mine = mine_of(&tx)?;
        let fill = fill_of(&tx)?;
        let rows = rows(draft, &mine, &fill, detail);
        if let Some((&temp, _)) = rows.name_taken.iter().next() {
            return Err(Error::Invalid(format!(
                "name taken: \"{}\" is already one of your categories",
                ai_name(draft, temp).trim()
            )));
        }
        if let Some(&temp) = rows.name_clash.iter().next() {
            return Err(Error::Invalid(format!(
                "name taken: two new categories are called \"{}\"",
                ai_name(draft, temp).trim()
            )));
        }
        let full = overfull(draft, &mine, &fill, detail, &rows.rows);
        for row in &rows.rows {
            let (Row::Pair { ai: temp, .. } | Row::New { ai: temp, .. }) = *row else { continue };
            if let Some(f) = full.get(&temp) {
                return Err(Error::GroupFull { group: f.group, name: f.name.clone(), count: f.count, limit: f.limit });
            }
        }
        let mut groups = Groups { draft, made: HashMap::new() };
        // The group of each of yours, as it stands after placing.
        let mut group_of: HashMap<CategoryId, Option<GroupId>> = mine.iter().map(|m| (m.id, m.group_id)).collect();

        // An ungrouped category of yours on a pair takes the row's group.
        for row in &rows.rows {
            let Row::Pair { ai, mine: cat, .. } = *row else { continue };
            if group_of.get(&cat).copied().flatten().is_some() {
                continue;
            }
            if let Some(g) = groups.resolve(&tx, row_group(draft, ai), &mut report.skipped)? {
                place(&tx, cat, g)?;
                group_of.insert(cat, Some(g));
                report.grouped += 1;
            }
        }

        // New categories: Both next to yours (same group), Add in the row's group.
        let mut made: HashMap<u32, CategoryId> = HashMap::new();
        for row in &rows.rows {
            let (temp, beside) = match *row {
                Row::Pair { ai, mine: cat, choice: Choice::Both, .. } => (ai, Some(cat)),
                Row::New { ai, choice: Choice::Add } => (ai, None),
                _ => continue,
            };
            let name = ai_name(draft, temp).trim();
            let normalized = normalize_text(name);
            if normalized.is_empty() {
                report.skipped += 1;
                continue;
            }
            // Never merge into an existing category: a name already taken refuses Apply.
            if name_holder(&tx, &normalized, None)?.is_some() {
                return Err(Error::Invalid(format!("name taken: \"{name}\" is already taken")));
            }
            let group = match beside {
                Some(cat) => group_of.get(&cat).copied().flatten(),
                None => groups.resolve(&tx, row_group(draft, temp), &mut report.skipped)?,
            };
            let (cat, created) = insert_category(&tx, name, group)?;
            debug_assert!(created);
            made.insert(temp, cat);
            report.added += 1;
        }

        // Ai on a pair: yours takes the AI's name unless another category has it. Repeated so a
        // name freed by another rename can still be taken.
        // A category a merge just named keeps the merge's name.
        let merged_into: BTreeSet<CategoryId> = draft.proposal.merges.iter().map(|m| m.kept).collect();
        let mut renames: Vec<(CategoryId, &str, String)> = Vec::new();
        for row in &rows.rows {
            let Row::Pair { ai, mine: cat, choice: Choice::Ai, .. } = *row else { continue };
            if merged_into.contains(&cat) {
                continue;
            }
            let name = ai_name(draft, ai).trim();
            let current = &mine.iter().find(|m| m.id == cat).expect("paired with a known category").name;
            if name == current {
                continue;
            }
            if normalize_text(name).is_empty() {
                report.skipped += 1;
                continue;
            }
            renames.push((cat, name, current.clone()));
        }
        loop {
            let before = renames.len();
            let mut left = Vec::new();
            for (cat, name, current) in renames {
                let normalized = normalize_text(name);
                if name_holder(&tx, &normalized, Some(cat))?.is_some() {
                    left.push((cat, name, current));
                    continue;
                }
                tx.execute(
                    "UPDATE categories SET name = ?1, normalized = ?2 WHERE id = ?3",
                    params![name, normalized, cat],
                )?;
                report.renamed += 1;
            }
            renames = left;
            if renames.len() == before {
                break;
            }
        }
        report.names_kept.extend(renames.into_iter().map(|(_, _, current)| current));

        // Terms, each only from where it was when the rows were worked out.
        let (to_move, _) = moves(draft, &mine, &rows);
        for m in to_move {
            let to = match m.to {
                Target::Mine(c) => Some(c),
                Target::NewFrom(t) => made.get(&t).copied(),
            };
            let n = match to {
                Some(to) => tx.execute(
                    "UPDATE feed_terms SET category_id = ?1, settled = 1
                     WHERE id = ?2 AND ignored = 0 AND category_id IS ?3",
                    params![to, m.term, m.from],
                )?,
                None => 0,
            };
            if n == 0 {
                report.skipped += 1;
            } else {
                report.moved += 1;
            }
        }

        confirm_draft(&tx, COMPARE_KIND, id)?;
        tx.commit()?;
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roomy() -> Fill {
        Fill::empty(Detail::Detailed)
    }

    fn ai(temp: u32, name: &str, terms: &[i64]) -> AiCategory {
        AiCategory { temp, name: name.into(), group: None, terms: terms.to_vec(), into: None }
    }

    fn mine(id: i64, name: &str, terms: &[i64]) -> Mine {
        Mine { id, name: name.into(), group_id: None, hidden: false, terms: terms.to_vec() }
    }

    fn draft(cats: Vec<AiCategory>, edits: &[(u32, RowEdit)]) -> CompareDraft {
        CompareDraft {
            proposal: AiProposal { categories: cats, ..Default::default() },
            edits: edits.iter().cloned().collect(),
            ..Default::default()
        }
    }

    fn edit(pairing: Pairing, choice: Option<Choice>) -> RowEdit {
        RowEdit { pairing, choice, ..RowEdit::default() }
    }

    #[test]
    fn a_draft_without_merges_or_into_still_reads() {
        let old = r#"{"proposal":{"groups":[],"categories":[{"temp":1,"name":"A","group":null,"terms":[]}],"vague":[]},"edits":{}}"#;
        let d: CompareDraft = serde_json::from_str(old).unwrap();
        assert!(d.proposal.merges.is_empty() && d.merges.is_empty());
        assert_eq!(d.proposal.categories[0].into, None);
    }

    #[test]
    fn into_becomes_a_yours_pairing() {
        let mut c = ai(1, "Koulutus", &[1]);
        c.into = Some(7);
        let d =
            CompareDraft::from_proposal(AiProposal { categories: vec![c, ai(2, "Muu", &[2])], ..Default::default() });
        assert_eq!(d.edits[&1].pairing, Pairing::With(7));
        assert_eq!(d.edits[&1].choice, Some(Choice::Yours));
        assert!(!d.edits.contains_key(&2), "no into, no edit");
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
        let r = rows(&d, &m, &roomy(), Detail::Detailed);
        assert_eq!(r.rows[0], Row::Pair { ai: 1, mine: 11, shared: 0, choice: Choice::Yours });
        assert_eq!(r.rows[1], Row::Kept { mine: 10 });
        let d = draft(a.to_vec(), &[(1, edit(Pairing::None, None))]);
        let r = rows(&d, &m, &roomy(), Detail::Detailed);
        assert_eq!(r.rows[0], Row::New { ai: 1, choice: Choice::Add });
        assert!(r.rows.contains(&Row::Kept { mine: 10 }));
        // A With to a category that is gone falls back to auto.
        let d = draft(a.to_vec(), &[(1, edit(Pairing::With(99), None))]);
        assert!(matches!(rows(&d, &m, &roomy(), Detail::Detailed).rows[0], Row::Pair { mine: 10, shared: 3, .. }));
    }

    #[test]
    fn with_reserves_the_category_from_auto_pairing() {
        let a = [ai(1, "A", &[1, 2, 3]), ai(2, "B", &[7])];
        let m = [mine(10, "X", &[1, 2, 3, 7])];
        let d = draft(a.to_vec(), &[(2, edit(Pairing::With(10), None))]);
        let r = rows(&d, &m, &roomy(), Detail::Detailed);
        assert!(matches!(r.rows[0], Row::New { ai: 1, .. }));
        assert!(matches!(r.rows[1], Row::Pair { ai: 2, mine: 10, .. }));
    }

    #[test]
    fn defaults_are_yours_and_add() {
        let a = [ai(1, "A", &[1, 2]), ai(2, "Zzz", &[50])];
        let m = [mine(10, "X", &[1, 2])];
        let r = rows(&draft(a.to_vec(), &[]), &m, &roomy(), Detail::Detailed);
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
        let r = rows(&d, &m, &roomy(), Detail::Detailed);
        assert!(matches!(r.rows[0], Row::Pair { choice: Choice::Yours, .. }));
        assert!(matches!(r.rows[1], Row::New { choice: Choice::Add, .. }));
        let d = draft(
            a.to_vec(),
            &[(1, edit(Pairing::Auto, Some(Choice::Both))), (2, edit(Pairing::Auto, Some(Choice::Skip)))],
        );
        let r = rows(&d, &m, &roomy(), Detail::Detailed);
        assert!(matches!(r.rows[0], Row::Pair { choice: Choice::Both, .. }));
        assert!(matches!(r.rows[1], Row::New { choice: Choice::Skip, .. }));
    }

    #[test]
    fn matches_yours_when_all_pairs_share_names() {
        let m = [mine(10, "Sport", &[1, 2]), mine(11, "Extra", &[])];
        let same = draft(vec![ai(1, "sport", &[1, 2])], &[]);
        assert!(rows(&same, &m, &roomy(), Detail::Detailed).matches_yours);
        let diff = draft(vec![ai(1, "Games", &[1, 2])], &[]);
        assert!(!rows(&diff, &m, &roomy(), Detail::Detailed).matches_yours);
        let with_new = draft(vec![ai(1, "sport", &[1, 2]), ai(2, "Zzz", &[50])], &[]);
        assert!(!rows(&with_new, &m, &roomy(), Detail::Detailed).matches_yours);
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
        let r = rows(&d, &m, &roomy(), Detail::Detailed);
        assert_eq!(r.name_taken, BTreeMap::from([(1, 10)]));
        let d = draft(vec![ai(1, "Tech", &[50])], &[(1, edit(Pairing::None, Some(Choice::Skip)))]);
        assert!(rows(&d, &m, &roomy(), Detail::Detailed).name_taken.is_empty());
    }

    #[test]
    fn two_new_categories_with_one_name_flag_the_later() {
        let m = [mine(10, "Sport", &[1, 2])];
        let cats =
            vec![ai(1, "Science", &[50]), ai(2, "Games", &[1, 2]), ai(3, "science ", &[51]), ai(4, "Science", &[52])];
        // 2 pairs with Sport and is set to Both under a name that clashes with 1 once edited.
        let both = RowEdit { choice: Some(Choice::Both), name: Some("SCIENCE".into()), ..RowEdit::default() };
        let r = rows(&draft(cats.clone(), &[(2, both.clone())]), &m, &roomy(), Detail::Detailed);
        assert_eq!(r.name_clash, BTreeSet::from([2, 3, 4]), "every later row of the name, in row order");
        assert!(r.name_taken.is_empty());
        // A skipped row and a Yours row do not count.
        let skip = edit(Pairing::Auto, Some(Choice::Skip));
        let r = rows(
            &draft(cats.clone(), &[(1, skip.clone()), (2, both.clone()), (3, skip)]),
            &m,
            &roomy(),
            Detail::Detailed,
        );
        assert_eq!(r.name_clash, BTreeSet::from([4]));
        let yours = RowEdit { choice: Some(Choice::Yours), ..both };
        let r = rows(
            &draft(vec![ai(1, "Science", &[50]), ai(2, "Games", &[1, 2])], &[(2, yours)]),
            &m,
            &roomy(),
            Detail::Detailed,
        );
        assert!(r.name_clash.is_empty());
    }

    #[test]
    fn a_draft_missing_fields_still_reads() {
        let d: CompareDraft = serde_json::from_str(
            r#"{"proposal":{"groups":[],"categories":[{"temp":1,"name":"A","group":null,"terms":[1]}],"vague":[]}}"#,
        )
        .unwrap();
        assert!(d.edits.is_empty());
        let d: CompareDraft = serde_json::from_str(
            r#"{"proposal":{"groups":[],"categories":[],"vague":[]},"edits":{"1":{"choice":"Ai","name":null}}}"#,
        )
        .unwrap();
        assert_eq!(d.edits[&1], RowEdit { choice: Some(Choice::Ai), ..RowEdit::default() });
        let d: CompareDraft = serde_json::from_str("{}").unwrap();
        assert_eq!(d, CompareDraft::default());
    }

    #[test]
    fn apply_refuses_a_name_clash() {
        let mut s = Store::open_in_memory().unwrap();
        let d = draft(vec![ai(1, "Science", &[]), ai(2, "science", &[])], &[]);
        let id = s.save_compare_draft(&d, Provider::Openai, "m").unwrap();
        assert!(matches!(s.apply_compare_draft(id, &d), Err(Error::Invalid(_))));
        assert_eq!(s.compare_mine().unwrap(), vec![], "nothing was made");
    }

    fn group_fill(count: usize, limit: usize) -> Fill {
        let mut f = Fill::empty(Detail::Detailed);
        f.groups.insert(1, crate::category_limits::GroupFill { count, limit, own_limit: None });
        f
    }

    fn into(g: GroupRef) -> RowEdit {
        RowEdit { group: GroupEdit::Set(Some(g)), ..RowEdit::default() }
    }

    #[test]
    fn adding_past_the_limit_flags_later_rows() {
        let cats: Vec<_> = (1..=4).map(|t| ai(t, &format!("N{t}"), &[])).collect();
        let into1 = |extra: Option<(u32, Choice)>| {
            let mut edits: Vec<(u32, RowEdit)> = (1..=4).map(|t| (t, into(GroupRef::Existing(1)))).collect();
            if let Some((t, c)) = extra {
                edits[t as usize - 1].1.choice = Some(c);
            }
            edits
        };
        let fill = group_fill(6, 8);
        let r = rows(&draft(cats.clone(), &into1(None)), &[], &fill, Detail::Detailed);
        assert_eq!(r.full.keys().copied().collect::<Vec<_>>(), vec![3, 4]);
        let r = rows(&draft(cats, &into1(Some((3, Choice::Skip)))), &[], &fill, Detail::Detailed);
        assert_eq!(r.full.keys().copied().collect::<Vec<_>>(), vec![4]);
    }

    #[test]
    fn an_ungrouped_pair_counts_when_it_takes_a_full_group() {
        let a = [ai(1, "Climate", &[1, 2])];
        let m = [mine(10, "Environment", &[1, 2])];
        let fill = group_fill(8, 8);
        let d = draft(a.to_vec(), &[(1, into(GroupRef::Existing(1)))]);
        assert!(rows(&d, &m, &fill, Detail::Detailed).full.contains_key(&1));
        let d = draft(a.to_vec(), &[(1, RowEdit { group: GroupEdit::Set(None), ..RowEdit::default() })]);
        assert!(rows(&d, &m, &fill, Detail::Detailed).full.is_empty());
    }

    #[test]
    fn a_new_group_starts_empty() {
        let cats: Vec<_> = (1..=5).map(|t| ai(t, &format!("N{t}"), &[])).collect();
        let edits: Vec<_> = (1..=5).map(|t| (t, into(GroupRef::New(1)))).collect();
        let mut d = draft(cats, &edits);
        d.proposal.groups.push(AiGroup { temp: 1, name: "Sport".into() });
        let r = rows(&d, &[], &Fill::empty(Detail::Simple), Detail::Simple);
        assert_eq!(r.full, BTreeMap::from([(5, "Sport".to_string())]));
    }
}
