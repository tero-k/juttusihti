//! Simplify: the AI proposes fewer, broader categories per group, the user edits the proposal
//! as a draft in `ai_suggestions`, and Apply merges each ticked target into one category, as one
//! history entry. Merge into one is the same Apply with every category of a group as one target.

use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, OptionalExtension, Transaction};
use serde::{Deserialize, Serialize};

use crate::categories::{BY_ARTICLES, CategoryId, GroupId, clean_category_name, membership};
use crate::category_compare::{
    COMPARE_KIND, confirm_draft, discard_draft, draft_is_pending, pending_draft, save_draft, update_draft,
};
use crate::category_history::{HistoryKind, MergeRecord, merge_set, save_history};
use crate::category_limits::fill_of;
use crate::normalize::normalize_text;
use crate::pricing::Provider;
use crate::store::Store;
use crate::{Error, Result};

pub const SIMPLIFY_KIND: &str = "category_simplify";
pub const SIMPLIFY_PROMPT_VERSION: &str = "simplify-1";
/// The most publisher terms sent per category.
pub const TERMS_PER_CATEGORY: usize = 5;

// ---- what is sent ------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SimplifyInput {
    pub groups: Vec<SimplifyGroup>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimplifyGroup {
    pub group: Option<GroupId>,
    /// "Ungrouped" for `None`.
    pub name: String,
    pub limit: usize,
    pub categories: Vec<SimplifyCategory>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimplifyCategory {
    pub id: CategoryId,
    pub name: String,
    pub articles: u64,
    /// Up to [`TERMS_PER_CATEGORY`] publisher terms, the most frequent first.
    pub terms: Vec<String>,
    pub hidden: bool,
}

/// One group of the AI's answer, as parsed: targets are `(name, member ids)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawGroup {
    pub group: Option<GroupId>,
    pub reason: String,
    pub targets: Vec<(String, Vec<i64>)>,
}

// ---- the draft ---------------------------------------------------------------------------------

/// Every field has a default, so a draft saved before a field was added still reads.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SimplifyDraft {
    pub groups: Vec<DraftGroup>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DraftGroup {
    pub group: Option<GroupId>,
    /// The AI's one-sentence reason for the group.
    pub reason: String,
    pub targets: Vec<DraftTarget>,
}

/// The categories to merge into one. A blank name stands for the kept member's own name.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DraftTarget {
    pub name: String,
    pub members: Vec<CategoryId>,
    /// Applied when ticked; an unticked target leaves its members as they are.
    pub ticked: bool,
}

impl SimplifyDraft {
    /// Takes `member` out of a target: it becomes its own single-member target, unticked, right
    /// after it (an only member just unticks its target).
    pub fn take_out(&mut self, group: usize, target: usize, member: CategoryId) {
        let Some(g) = self.groups.get_mut(group) else { return };
        let Some(t) = g.targets.get_mut(target) else { return };
        let Some(pos) = t.members.iter().position(|m| *m == member) else { return };
        if t.members.len() == 1 {
            t.ticked = false;
            return;
        }
        t.members.remove(pos);
        g.targets.insert(target + 1, DraftTarget { name: String::new(), members: vec![member], ticked: false });
    }
}

/// The member with the most articles, the lowest id on a tie.
fn biggest<'a>(members: impl Iterator<Item = &'a SimplifyCategory>) -> Option<&'a SimplifyCategory> {
    members.max_by(|a, b| a.articles.cmp(&b.articles).then(b.id.cmp(&a.id)))
}

/// Turns the AI's answer into a draft the user can trust: every category of every group sent
/// is in exactly one target of its own group.
pub fn validated(input: &SimplifyInput, raw: Vec<RawGroup>) -> SimplifyDraft {
    let mut groups = Vec::with_capacity(input.groups.len());
    for g in &input.groups {
        let by_id: HashMap<CategoryId, &SimplifyCategory> = g.categories.iter().map(|c| (c.id, c)).collect();
        // 5. A group the AI omitted: every category is its own target.
        let Some(answer) = raw.iter().find(|r| r.group == g.group) else {
            let targets = g
                .categories
                .iter()
                .map(|c| DraftTarget { name: c.name.clone(), members: vec![c.id], ticked: false })
                .collect();
            groups.push(DraftGroup { group: g.group, reason: String::new(), targets });
            continue;
        };
        // 1. Only this group's ids, each in its first target.
        let mut used: HashSet<CategoryId> = HashSet::new();
        let mut targets: Vec<(String, Vec<CategoryId>)> = Vec::new();
        for (name, ids) in &answer.targets {
            let members: Vec<CategoryId> =
                ids.iter().copied().filter(|id| by_id.contains_key(id) && used.insert(*id)).collect();
            if !members.is_empty() {
                targets.push((name.trim().to_string(), members));
            }
        }
        // 2. A category listed nowhere is its own target.
        for c in &g.categories {
            if !used.contains(&c.id) {
                targets.push((c.name.clone(), vec![c.id]));
            }
        }
        // 3. A blank name is the biggest member's.
        for (name, members) in &mut targets {
            if normalize_text(name).is_empty()
                && let Some(b) = biggest(members.iter().map(|m| by_id[m]))
            {
                *name = b.name.clone();
            }
        }
        // 4. Targets named the same are one.
        let mut joined: Vec<(String, Vec<CategoryId>)> = Vec::new();
        for (name, members) in targets {
            let key = normalize_text(&name);
            match joined.iter_mut().find(|(n, _)| normalize_text(n) == key) {
                Some((_, m)) => m.extend(members),
                None => joined.push((name, members)),
            }
        }
        // 6. Ticked: two or more members, or a new name.
        let targets = joined
            .into_iter()
            .map(|(name, members)| {
                let ticked = members.len() >= 2 || by_id[&members[0]].name != name;
                DraftTarget { name, members, ticked }
            })
            .collect();
        groups.push(DraftGroup { group: g.group, reason: answer.reason.trim().to_string(), targets });
    }
    SimplifyDraft { groups }
}

// ---- reading the database ----------------------------------------------------------------------

/// How many distinct articles each set of categories holds, counted as the category list does.
fn distinct_articles(conn: &Connection, sets: &[Vec<CategoryId>]) -> Result<Vec<u64>> {
    let pairs: Vec<(CategoryId, usize)> =
        sets.iter().enumerate().flat_map(|(i, s)| s.iter().map(move |c| (*c, i))).collect();
    let mut out = vec![0; sets.len()];
    if pairs.is_empty() {
        return Ok(out);
    }
    let sql = format!(
        "WITH {},
         wanted(category_id, n) AS (
           SELECT json_extract(value, '$[0]'), json_extract(value, '$[1]') FROM json_each(?1)
         )
         SELECT w.n, COUNT(DISTINCT m.article_id) FROM wanted w JOIN member m ON m.category_id = w.category_id
         GROUP BY w.n",
        membership("", "")
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([serde_json::to_string(&pairs)?], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?;
    for row in rows {
        let (n, count) = row?;
        out[n as usize] = count as u64;
    }
    Ok(out)
}

/// Every category's name and group, as they are now.
fn current(conn: &Connection) -> Result<HashMap<CategoryId, (String, Option<GroupId>)>> {
    let mut stmt = conn.prepare("SELECT id, name, group_id FROM categories")?;
    let rows = stmt.query_map([], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// A target as it stands against the database now.
struct Resolved {
    /// The members that still exist in the target's group.
    live: Vec<CategoryId>,
    /// Members gone or moved to another group since.
    stale: usize,
    articles: u64,
    /// The member that keeps its id, and the name it takes. `None` when no member is left.
    kept: Option<(CategoryId, String)>,
    /// Category name and group name of what the name clashes with (ticked targets only).
    clash: Option<(String, String)>,
}

struct ResolvedGroup {
    group: Option<GroupId>,
    name: String,
    limit: usize,
    before: usize,
    targets: Vec<Resolved>,
}

impl ResolvedGroup {
    /// The count once the ticked targets are merged.
    fn after(&self, draft: &DraftGroup) -> usize {
        let merged: usize = draft
            .targets
            .iter()
            .zip(&self.targets)
            .filter(|(t, _)| t.ticked)
            .map(|(_, r)| r.live.len().saturating_sub(1))
            .sum();
        self.before - merged
    }
}

/// `keep_like`: the name the kept member is found by, instead of each target's own name.
fn resolve(conn: &Connection, draft: &SimplifyDraft, keep_like: Option<&str>) -> Result<Vec<ResolvedGroup>> {
    let now = current(conn)?;
    let fill = fill_of(conn)?;
    let lives: Vec<Vec<Vec<CategoryId>>> = draft
        .groups
        .iter()
        .map(|g| {
            // A member listed twice counts in its first target only.
            let mut seen = HashSet::new();
            g.targets
                .iter()
                .map(|t| {
                    t.members
                        .iter()
                        .copied()
                        .filter(|m| now.get(m).is_some_and(|(_, group)| *group == g.group) && seen.insert(*m))
                        .collect()
                })
                .collect()
        })
        .collect();
    // One count per target, then one per live member.
    let mut sets: Vec<Vec<CategoryId>> = lives.iter().flatten().cloned().collect();
    let singles: Vec<CategoryId> = lives.iter().flatten().flatten().copied().collect();
    sets.extend(singles.iter().map(|c| vec![*c]));
    let counts = distinct_articles(conn, &sets)?;
    let (per_target, per_member) = counts.split_at(sets.len() - singles.len());
    let member_articles: HashMap<CategoryId, u64> = singles.iter().copied().zip(per_member.iter().copied()).collect();
    let mut per_target = per_target.iter();

    let holder: HashMap<String, CategoryId> = now.iter().map(|(id, (name, _))| (normalize_text(name), *id)).collect();
    // Names earlier ticked targets take, with their group's name.
    let mut claimed: HashMap<String, (String, String)> = HashMap::new();
    let mut out = Vec::with_capacity(draft.groups.len());
    for (g, lives) in draft.groups.iter().zip(lives) {
        let group_name = fill.name_of(g.group).to_string();
        let mut targets = Vec::with_capacity(g.targets.len());
        for (t, live) in g.targets.iter().zip(lives) {
            let wanted = normalize_text(&t.name);
            let like = keep_like.map_or_else(|| wanted.clone(), normalize_text);
            let kept = live
                .iter()
                .copied()
                .find(|m| normalize_text(&now[m].0) == like)
                .or_else(|| {
                    live.iter().copied().max_by(|a, b| member_articles[a].cmp(&member_articles[b]).then(b.cmp(a)))
                })
                .map(|k| (k, if wanted.is_empty() { now[&k].0.clone() } else { t.name.trim().to_string() }));
            let mut clash = None;
            if t.ticked
                && let Some((_, name)) = &kept
            {
                let key = normalize_text(name);
                clash = match holder.get(&key) {
                    Some(other) if !live.contains(other) => {
                        let (name, group) = &now[other];
                        Some((name.clone(), fill.name_of(*group).to_string()))
                    }
                    _ => claimed.get(&key).cloned(),
                };
                claimed.entry(key).or_insert_with(|| (name.clone(), group_name.clone()));
            }
            targets.push(Resolved {
                stale: t.members.len() - live.len(),
                articles: per_target.next().copied().unwrap_or(0),
                live,
                kept,
                clash,
            });
        }
        out.push(ResolvedGroup {
            group: g.group,
            before: now.values().filter(|(_, group)| *group == g.group).count(),
            limit: fill.of(g.group).limit,
            name: group_name,
            targets,
        });
    }
    Ok(out)
}

// ---- preview -----------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupPreview {
    pub group: Option<GroupId>,
    pub name: String,
    pub limit: usize,
    /// Categories in the group now.
    pub before: usize,
    /// Categories in the group once the ticked targets are merged.
    pub after: usize,
    /// One per draft target, in the same order.
    pub targets: Vec<TargetPreview>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetPreview {
    /// Distinct articles across the members still in the group.
    pub articles: u64,
    /// The category (and its group's name) a ticked target's name is taken by; Apply waits
    /// until it is renamed or unticked.
    pub clash: Option<(String, String)>,
}

// ---- apply -------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SimplifyReport {
    /// Group name, categories before and after, for each group that changed.
    pub groups: Vec<(String, usize, usize)>,
    /// Categories merged away.
    pub merged: usize,
    /// Members gone or moved to another group since the draft was made.
    pub skipped: usize,
}

/// The line shown after Apply, and the history entry's summary.
pub fn simplify_text(r: &SimplifyReport) -> String {
    let mut out = String::new();
    if !r.groups.is_empty() {
        let groups: Vec<String> = r.groups.iter().map(|(name, b, a)| format!("{name} {b} → {a}")).collect();
        out.push_str(&groups.join(", "));
        out.push_str(". ");
    }
    match r.merged {
        1 => out.push_str("1 category merged"),
        n => out.push_str(&format!("{n} categories merged")),
    }
    out.push_str("; no articles removed. Undo is in History.");
    if r.skipped > 0 {
        out.push_str(&format!(" {} skipped (changed since).", r.skipped));
    }
    out
}

/// Merges every ticked target of `draft` and records it as one history entry of `kind`.
/// `keep_like` as for [`resolve`].
fn apply_draft(
    tx: &Transaction,
    draft: &SimplifyDraft,
    kind: HistoryKind,
    keep_like: Option<&str>,
) -> Result<SimplifyReport> {
    let resolved = resolve(tx, draft, keep_like)?;
    let ticked = || {
        draft
            .groups
            .iter()
            .zip(&resolved)
            .flat_map(|(g, r)| g.targets.iter().zip(&r.targets))
            .filter(|(t, _)| t.ticked)
            .map(|(_, r)| r)
    };
    if let Some(r) = ticked().find(|r| r.clash.is_some()) {
        let (name, group) = r.clash.as_ref().expect("found by its clash");
        return Err(Error::Invalid(format!("name taken: \"{name}\" is one of your categories in {group}")));
    }
    let mut report = SimplifyReport { skipped: ticked().map(|r| r.stale).sum(), ..Default::default() };
    let mut records: Vec<MergeRecord> = Vec::new();
    for (g, r) in draft.groups.iter().zip(&resolved) {
        let mut changed = false;
        for (t, target) in g.targets.iter().zip(&r.targets) {
            let Some((kept, name)) = target.kept.as_ref().filter(|_| t.ticked) else { continue };
            let old: String = tx.query_row("SELECT name FROM categories WHERE id = ?1", [kept], |row| row.get(0))?;
            if target.live.len() == 1 && *name == old {
                continue;
            }
            records.push(merge_set(tx, *kept, &target.live, name)?);
            report.merged += target.live.len() - 1;
            changed = true;
        }
        if changed {
            report.groups.push((r.name.clone(), r.before, r.after(g)));
        }
    }
    if !records.is_empty() {
        save_history(tx, kind, &simplify_text(&report), &records)?;
    }
    Ok(report)
}

impl Store {
    /// What Simplify sends for these groups, in tree order (Ungrouped last).
    pub fn simplify_input(&self, groups: &[Option<GroupId>]) -> Result<SimplifyInput> {
        let conn = self.conn();
        let fill = fill_of(conn)?;
        let mut stmt = conn.prepare("SELECT id FROM category_groups ORDER BY position, name COLLATE NOCASE, id")?;
        let mut order: Vec<Option<GroupId>> =
            stmt.query_map([], |r| r.get::<_, GroupId>(0))?.map(|g| g.map(Some)).collect::<rusqlite::Result<_>>()?;
        order.push(None);
        order.retain(|g| groups.contains(g));

        let mut cats = conn.prepare(
            "SELECT id, name, hidden FROM categories WHERE group_id IS ?1 ORDER BY position, name COLLATE NOCASE, id",
        )?;
        let mut terms = conn.prepare(&format!(
            "SELECT t.name FROM feed_terms t JOIN feeds f ON f.id = t.feed_id WHERE t.category_id = ?1
             ORDER BY {BY_ARTICLES}"
        ))?;
        let mut out = SimplifyInput::default();
        for group in order {
            let mut categories = Vec::new();
            for row in cats.query_map([group], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))? {
                let (id, name, hidden): (CategoryId, String, bool) = row?;
                let mut names: Vec<String> = Vec::new();
                for t in terms.query_map([id], |r| r.get::<_, String>(0))? {
                    let t = t?;
                    if !names.contains(&t) {
                        names.push(t);
                    }
                    if names.len() == TERMS_PER_CATEGORY {
                        break;
                    }
                }
                categories.push(SimplifyCategory { id, name, articles: 0, terms: names, hidden });
            }
            let sets: Vec<Vec<CategoryId>> = categories.iter().map(|c| vec![c.id]).collect();
            for (c, n) in categories.iter_mut().zip(distinct_articles(conn, &sets)?) {
                c.articles = n;
            }
            out.groups.push(SimplifyGroup {
                group,
                name: fill.name_of(group).to_string(),
                limit: fill.of(group).limit,
                categories,
            });
        }
        Ok(out)
    }

    /// The draft against the database now: members gone or moved since are left out.
    pub fn simplify_preview(&self, draft: &SimplifyDraft) -> Result<Vec<GroupPreview>> {
        let resolved = resolve(self.conn(), draft, None)?;
        Ok(draft
            .groups
            .iter()
            .zip(resolved)
            .map(|(g, r)| GroupPreview {
                group: r.group,
                after: r.after(g),
                name: r.name,
                limit: r.limit,
                before: r.before,
                targets: r
                    .targets
                    .into_iter()
                    .map(|t| TargetPreview { articles: t.articles, clash: t.clash })
                    .collect(),
            })
            .collect())
    }

    pub fn save_simplify_draft(&self, draft: &SimplifyDraft, provider: Provider, model: &str) -> Result<i64> {
        save_draft(self, SIMPLIFY_KIND, SIMPLIFY_PROMPT_VERSION, draft, provider, model)
    }

    pub fn pending_simplify_draft(&self) -> Result<Option<(i64, SimplifyDraft)>> {
        pending_draft(self, SIMPLIFY_KIND)
    }

    pub fn update_simplify_draft(&self, id: i64, draft: &SimplifyDraft) -> Result<()> {
        update_draft(self.conn(), SIMPLIFY_KIND, id, draft)
    }

    pub fn discard_simplify_draft(&self, id: i64) -> Result<()> {
        discard_draft(self.conn(), SIMPLIFY_KIND, id)
    }

    /// Which draft is open, if any: [`COMPARE_KIND`] or [`SIMPLIFY_KIND`].
    pub fn pending_draft_kind(&self) -> Result<Option<&'static str>> {
        let kind: Option<String> = self
            .conn()
            .query_row(
                "SELECT kind FROM ai_suggestions WHERE kind IN (?1, ?2) AND status = 'suggested'
                 ORDER BY id DESC LIMIT 1",
                [COMPARE_KIND, SIMPLIFY_KIND],
                |r| r.get(0),
            )
            .optional()?;
        Ok(kind.map(|k| if k == COMPARE_KIND { COMPARE_KIND } else { SIMPLIFY_KIND }))
    }

    /// Applies the user's draft in one transaction, recorded as one history entry. A target
    /// whose name another category has refuses the whole Apply before anything is written.
    /// A draft no longer pending (applied or discarded) is `NotFound`.
    pub fn apply_simplify_draft(&mut self, id: i64, draft: &SimplifyDraft) -> Result<SimplifyReport> {
        let tx = self.conn_mut().transaction()?;
        if !draft_is_pending(&tx, SIMPLIFY_KIND, id)? {
            return Err(Error::NotFound);
        }
        let report = apply_draft(&tx, draft, HistoryKind::Simplify, None)?;
        confirm_draft(&tx, SIMPLIFY_KIND, id)?;
        tx.commit()?;
        Ok(report)
    }

    /// Merges every category of a group into one called `name`, recorded in the history. The
    /// kept category is the one named like the group, otherwise the one with the most articles.
    pub fn merge_group_into_one(&mut self, group: GroupId, name: &str) -> Result<SimplifyReport> {
        clean_category_name(name)?;
        let tx = self.conn_mut().transaction()?;
        let group_name: String = tx
            .query_row("SELECT name FROM category_groups WHERE id = ?1", [group], |r| r.get(0))
            .optional()?
            .ok_or(Error::NotFound)?;
        let mut stmt = tx.prepare("SELECT id FROM categories WHERE group_id = ?1 ORDER BY id")?;
        let members: Vec<CategoryId> = stmt.query_map([group], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        drop(stmt);
        let draft = SimplifyDraft {
            groups: vec![DraftGroup {
                group: Some(group),
                reason: String::new(),
                targets: vec![DraftTarget { name: name.trim().to_string(), members, ticked: true }],
            }],
        };
        let report = apply_draft(&tx, &draft, HistoryKind::MergeGroup, Some(&group_name))?;
        tx.commit()?;
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn take_out_of_an_only_member_unticks() {
        let mut d = SimplifyDraft {
            groups: vec![DraftGroup {
                targets: vec![DraftTarget { name: "A".into(), members: vec![1], ticked: true }],
                ..Default::default()
            }],
        };
        d.take_out(0, 0, 1);
        assert_eq!(d.groups[0].targets, [DraftTarget { name: "A".into(), members: vec![1], ticked: false }]);
        d.take_out(5, 0, 1);
        d.take_out(0, 0, 9);
    }

    #[test]
    fn counts_of_no_sets() {
        let s = Store::open_in_memory().unwrap();
        assert_eq!(distinct_articles(s.conn(), &[vec![], vec![]]).unwrap(), [0, 0]);
    }
}
