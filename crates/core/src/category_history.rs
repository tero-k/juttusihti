//! The history of merges (single Merge, Merge into one, Simplify) and their undo. Each entry
//! keeps a snapshot of what a merge took away, so undo can bring it back without touching what
//! the user changed since.

use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};

use crate::categories::{CategoryId, GroupId, TermId, clean_category_name, is_unique_violation};
use crate::normalize::normalize_text;
use crate::store::Store;
use crate::{ArticleId, Error, FeedId, Result, now};

/// How many entries the history keeps.
const KEEP: i64 = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryKind {
    Simplify,
    MergeGroup,
    Merge,
}

impl HistoryKind {
    fn as_str(self) -> &'static str {
        match self {
            HistoryKind::Simplify => "simplify",
            HistoryKind::MergeGroup => "merge_group",
            HistoryKind::Merge => "merge",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        match s {
            "simplify" => Some(HistoryKind::Simplify),
            "merge_group" => Some(HistoryKind::MergeGroup),
            "merge" => Some(HistoryKind::Merge),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    pub id: i64,
    pub kind: HistoryKind,
    pub summary: String,
    pub created_at: i64,
    pub undone_at: Option<i64>,
}

/// One merge: the category that was kept and the ones merged into it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeRecord {
    pub kept: KeptRef,
    pub removed: Vec<RemovedCategory>,
}

/// The kept category, told apart from a later one with a reused id by `created_at`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeptRef {
    pub id: CategoryId,
    pub created_at: i64,
    pub name_before: String,
    pub name_after: String,
    /// Whether it was hidden before the merge (a visible member makes it visible).
    #[serde(default)]
    pub was_hidden: bool,
}

/// A merged-away category as it was, and what pointed at it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemovedCategory {
    pub id: CategoryId,
    pub name: String,
    pub group_id: Option<GroupId>,
    pub position: i64,
    pub hidden: bool,
    pub created_at: i64,
    pub favourite_position: Option<i64>,
    pub terms: Vec<TermId>,
    pub manual_articles: Vec<ArticleId>,
    pub ai_articles: Vec<ArticleId>,
    pub feed_defaults: Vec<FeedId>,
    /// Written when the entry is undone: the id the category came back under. `None` while not
    /// undone, or when it was not restored because its name was taken.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restored_id: Option<CategoryId>,
}

/// What an undo did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UndoReport {
    /// Categories brought back.
    pub restored: usize,
    /// Terms left where the user put them after the merge.
    pub stayed: usize,
    /// Names of categories not brought back because another category has the name now.
    pub not_restored: Vec<String>,
}

/// The line shown after an undo.
pub fn undo_text(r: &UndoReport) -> String {
    let mut out = match r.restored {
        1 => "Restored 1 category.".to_string(),
        n => format!("Restored {n} categories."),
    };
    match r.stayed {
        0 => {}
        1 => out.push_str(" 1 term stays where you moved it."),
        n => out.push_str(&format!(" {n} terms stay where you moved them.")),
    }
    for name in &r.not_restored {
        out.push_str(&format!(" “{name}” was not restored: its name is taken."));
    }
    out
}

fn ids(conn: &Connection, sql: &str, id: i64) -> Result<Vec<i64>> {
    let mut stmt = conn.prepare(sql)?;
    Ok(stmt.query_map([id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
}

/// Merges every member into `kept`: terms, manual and AI article choices and feed defaults move
/// over and the members are deleted (with their favourites); only then is `kept` renamed to
/// `name`, so a member's name can be taken. `kept` keeps its group, and is visible if any member
/// was. Returns the snapshot that undoes it.
pub(crate) fn merge_set(tx: &Transaction, kept: CategoryId, members: &[CategoryId], name: &str) -> Result<MergeRecord> {
    let (name, normalized) = clean_category_name(name)?;
    let (name_before, created_at, was_hidden): (String, i64, bool) = tx
        .query_row("SELECT name, created_at, hidden FROM categories WHERE id = ?1", [kept], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .optional()?
        .ok_or(Error::NotFound)?;
    let mut removed = Vec::new();
    let mut members: Vec<CategoryId> = members.iter().copied().filter(|m| *m != kept).collect();
    members.sort_unstable();
    members.dedup();
    for &m in &members {
        let row = tx
            .query_row(
                "SELECT c.name, c.group_id, c.position, c.hidden, c.created_at,
                        (SELECT position FROM favourites WHERE category_id = c.id)
                 FROM categories c WHERE c.id = ?1",
                [m],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
            )
            .optional()?
            .ok_or(Error::NotFound)?;
        let (name, group_id, position, hidden, created_at, favourite_position) = row;
        removed.push(RemovedCategory {
            id: m,
            name,
            group_id,
            position,
            hidden,
            created_at,
            favourite_position,
            terms: ids(tx, "SELECT id FROM feed_terms WHERE category_id = ?1 ORDER BY id", m)?,
            manual_articles: ids(
                tx,
                "SELECT article_id FROM article_categories WHERE user_category_id = ?1 ORDER BY article_id",
                m,
            )?,
            ai_articles: ids(
                tx,
                "SELECT article_id FROM article_categories WHERE ai_category_id = ?1 ORDER BY article_id",
                m,
            )?,
            feed_defaults: ids(tx, "SELECT id FROM feeds WHERE default_category_id = ?1 ORDER BY id", m)?,
            restored_id: None,
        });
    }
    for &m in &members {
        tx.execute("UPDATE feed_terms SET category_id = ?2 WHERE category_id = ?1", params![m, kept])?;
        tx.execute(
            "UPDATE article_categories SET user_category_id = ?2 WHERE user_category_id = ?1",
            params![m, kept],
        )?;
        tx.execute("UPDATE article_categories SET ai_category_id = ?2 WHERE ai_category_id = ?1", params![m, kept])?;
        tx.execute("UPDATE feeds SET default_category_id = ?2 WHERE default_category_id = ?1", params![m, kept])?;
        tx.execute("DELETE FROM categories WHERE id = ?1", [m])?;
    }
    if removed.iter().any(|r| !r.hidden) {
        tx.execute("UPDATE categories SET hidden = 0 WHERE id = ?1", [kept])?;
    }
    match tx.execute("UPDATE categories SET name = ?1, normalized = ?2 WHERE id = ?3", params![name, normalized, kept])
    {
        Ok(_) => {}
        Err(e) if is_unique_violation(&e) => {
            return Err(Error::Invalid("a category with that name already exists".into()));
        }
        Err(e) => return Err(e.into()),
    }
    Ok(MergeRecord { kept: KeptRef { id: kept, created_at, name_before, name_after: name, was_hidden }, removed })
}

/// Records merges as one history entry and keeps only the newest [`KEEP`] entries.
pub(crate) fn save_history(tx: &Transaction, kind: HistoryKind, summary: &str, records: &[MergeRecord]) -> Result<i64> {
    let snapshot = serde_json::to_string(records)?;
    tx.execute(
        "INSERT INTO category_history(kind, summary, snapshot, created_at) VALUES (?1, ?2, ?3, ?4)",
        params![kind.as_str(), summary, snapshot, now()],
    )?;
    let id = tx.last_insert_rowid();
    tx.execute(
        "DELETE FROM category_history WHERE id NOT IN
           (SELECT id FROM category_history ORDER BY created_at DESC, id DESC LIMIT ?1)",
        [KEEP],
    )?;
    Ok(id)
}

/// The category that holds what `kept` held now: `kept` itself while it exists, else, following
/// the first later entry that merged it away: the one it was merged into, or, when that entry was
/// undone, the id it came back under (or the one it was merged into, when it was not restored);
/// followed to the one that exists.
fn current_of(tx: &Connection, kept: &KeptRef, after: i64) -> Result<Option<CategoryId>> {
    let same: bool = tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM categories WHERE id = ?1 AND created_at = ?2)",
        params![kept.id, kept.created_at],
        |r| r.get(0),
    )?;
    if same {
        return Ok(Some(kept.id));
    }
    let mut stmt =
        tx.prepare("SELECT id, snapshot, undone_at IS NOT NULL FROM category_history WHERE id > ?1 ORDER BY id")?;
    let later = stmt.query_map([after], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, bool>(2)?)))?;
    for row in later {
        let (id, snapshot, undone) = row?;
        let records: Vec<MergeRecord> = serde_json::from_str(&snapshot)?;
        for r in &records {
            let Some(c) = r.removed.iter().find(|c| c.id == kept.id && c.created_at == kept.created_at) else {
                continue;
            };
            return match (undone, c.restored_id) {
                (true, Some(new)) => current_of(tx, &KeptRef { id: new, ..kept.clone() }, id),
                _ => current_of(tx, &r.kept, id),
            };
        }
    }
    Ok(None)
}

/// Recreates a merged-away category, with its own id when that is free. Returns its id, or
/// `None` when another category has its name now.
fn recreate(tx: &Connection, c: &RemovedCategory) -> Result<Option<CategoryId>> {
    let normalized = normalize_text(&c.name);
    let taken: bool =
        tx.query_row("SELECT EXISTS (SELECT 1 FROM categories WHERE normalized = ?1)", [&normalized], |r| r.get(0))?;
    if taken {
        return Ok(None);
    }
    let group_gone = match c.group_id {
        Some(g) => {
            !tx.query_row("SELECT EXISTS (SELECT 1 FROM category_groups WHERE id = ?1)", [g], |r| r.get::<_, bool>(0))?
        }
        None => false,
    };
    let (group, position) = if group_gone {
        let last: i64 =
            tx.query_row("SELECT COALESCE(MAX(position) + 1, 0) FROM categories WHERE group_id IS NULL", [], |r| {
                r.get(0)
            })?;
        (None, last)
    } else {
        tx.execute(
            "UPDATE categories SET position = position + 1 WHERE group_id IS ?1 AND position >= ?2",
            params![c.group_id, c.position],
        )?;
        (c.group_id, c.position)
    };
    let id_free: bool =
        !tx.query_row("SELECT EXISTS (SELECT 1 FROM categories WHERE id = ?1)", [c.id], |r| r.get::<_, bool>(0))?;
    tx.execute(
        "INSERT INTO categories(id, name, normalized, group_id, position, hidden, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![id_free.then_some(c.id), c.name, normalized, group, position, c.hidden, c.created_at],
    )?;
    let id = tx.last_insert_rowid();
    if let Some(p) = c.favourite_position {
        tx.execute("UPDATE favourites SET position = position + 1 WHERE position >= ?1", [p])?;
        tx.execute("INSERT INTO favourites(category_id, position) VALUES (?1, ?2)", params![id, p])?;
    }
    Ok(Some(id))
}

/// Undoes one merge record. `entry` is the history entry it belongs to.
/// Writes into the record the id each restored category came back under.
fn undo_record(tx: &Connection, record: &mut MergeRecord, entry: i64, report: &mut UndoReport) -> Result<()> {
    let current = current_of(tx, &record.kept, entry)?;
    // The merge made a hidden kept category visible: it is hidden again, unless it is no longer
    // the same category (merged on since) or the user has hidden it already.
    if record.kept.was_hidden
        && record.removed.iter().any(|c| !c.hidden)
        && let Some(k) = current
    {
        tx.execute(
            "UPDATE categories SET hidden = 1 WHERE id = ?1 AND created_at = ?2 AND hidden = 0",
            params![k, record.kept.created_at],
        )?;
    }
    // The kept name goes back first, so a member that had the name can have it again.
    if let Some(k) = current {
        let name: String = tx.query_row("SELECT name FROM categories WHERE id = ?1", [k], |r| r.get(0))?;
        if name == record.kept.name_after && name != record.kept.name_before {
            let normalized = normalize_text(&record.kept.name_before);
            match tx.execute(
                "UPDATE categories SET name = ?1, normalized = ?2 WHERE id = ?3",
                params![record.kept.name_before, normalized, k],
            ) {
                Ok(_) => {}
                // Another category has the old name now; the kept one keeps the new name.
                Err(e) if is_unique_violation(&e) => {}
                Err(e) => return Err(e.into()),
            }
        }
    }
    for c in &mut record.removed {
        let Some(id) = recreate(tx, c)? else {
            report.not_restored.push(c.name.clone());
            continue;
        };
        c.restored_id = Some(id);
        report.restored += 1;
        let Some(k) = current else {
            report.stayed += c.terms.len();
            continue;
        };
        for t in &c.terms {
            let moved = tx.execute(
                "UPDATE feed_terms SET category_id = ?1 WHERE id = ?2 AND category_id = ?3",
                params![id, t, k],
            )?;
            if moved == 0 {
                let exists: bool =
                    tx.query_row("SELECT EXISTS (SELECT 1 FROM feed_terms WHERE id = ?1)", [t], |r| r.get(0))?;
                if exists {
                    report.stayed += 1;
                }
            }
        }
        for a in &c.manual_articles {
            tx.execute(
                "UPDATE article_categories SET user_category_id = ?1 WHERE article_id = ?2 AND user_category_id = ?3",
                params![id, a, k],
            )?;
        }
        for a in &c.ai_articles {
            tx.execute(
                "UPDATE article_categories SET ai_category_id = ?1 WHERE article_id = ?2 AND ai_category_id = ?3",
                params![id, a, k],
            )?;
        }
        for f in &c.feed_defaults {
            tx.execute(
                "UPDATE feeds SET default_category_id = ?1 WHERE id = ?2 AND default_category_id = ?3",
                params![id, f, k],
            )?;
        }
    }
    Ok(())
}

impl Store {
    /// The newest history entries first, at most [`KEEP`].
    pub fn history(&self) -> Result<Vec<HistoryEntry>> {
        let mut stmt = self.conn().prepare(
            "SELECT id, kind, summary, created_at, undone_at FROM category_history
             ORDER BY created_at DESC, id DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map([KEEP], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, kind, summary, created_at, undone_at) = row?;
            let kind =
                HistoryKind::parse(&kind).ok_or_else(|| Error::Invalid(format!("unknown history kind {kind}")))?;
            out.push(HistoryEntry { id, kind, summary, created_at, undone_at });
        }
        Ok(out)
    }

    /// Undoes a history entry in one transaction. Merged-away categories come back with what
    /// still points at the category they were merged into; what the user moved since stays.
    /// An entry already undone, or not in the history, is `NotFound`.
    pub fn undo(&mut self, id: i64) -> Result<UndoReport> {
        let tx = self.conn_mut().transaction()?;
        let snapshot: String = tx
            .query_row("SELECT snapshot FROM category_history WHERE id = ?1 AND undone_at IS NULL", [id], |r| r.get(0))
            .optional()?
            .ok_or(Error::NotFound)?;
        let mut records: Vec<MergeRecord> = serde_json::from_str(&snapshot)?;
        let mut report = UndoReport::default();
        for record in &mut records {
            undo_record(&tx, record, id, &mut report)?;
        }
        // The snapshot keeps the ids the categories came back under, so undoing an older entry
        // later finds them.
        tx.execute(
            "UPDATE category_history SET undone_at = ?1, snapshot = ?2 WHERE id = ?3",
            params![now(), serde_json::to_string(&records)?, id],
        )?;
        tx.commit()?;
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kept_renamed(rename_later: Option<&str>) -> String {
        let mut s = Store::open_in_memory().unwrap();
        let a = s.create_category("A").unwrap();
        let b = s.create_category("B").unwrap();
        let tx = s.conn_mut().transaction().unwrap();
        let record = merge_set(&tx, a, &[b], "Sport").unwrap();
        assert_eq!(record.kept.name_before, "A");
        assert_eq!(record.kept.name_after, "Sport");
        save_history(&tx, HistoryKind::Simplify, "Simplified.", &[record]).unwrap();
        tx.commit().unwrap();
        if let Some(name) = rename_later {
            s.rename_category(a, name).unwrap();
        }
        let entry = s.history().unwrap()[0].clone();
        assert_eq!(entry.kind, HistoryKind::Simplify);
        s.undo(entry.id).unwrap();
        s.categories().unwrap().into_iter().find(|c| c.id == a).unwrap().name
    }

    #[test]
    fn kept_name_only_reverted_if_unchanged() {
        assert_eq!(kept_renamed(Some("Sports")), "Sports");
        assert_eq!(kept_renamed(None), "A");
    }

    #[test]
    fn a_member_can_give_the_kept_its_name() {
        let mut s = Store::open_in_memory().unwrap();
        let a = s.create_category("A").unwrap();
        let b = s.create_category("B").unwrap();
        let tx = s.conn_mut().transaction().unwrap();
        let record = merge_set(&tx, a, &[b], "B").unwrap();
        save_history(&tx, HistoryKind::MergeGroup, "Merged.", &[record]).unwrap();
        tx.commit().unwrap();
        let names: Vec<_> = s.categories().unwrap().into_iter().map(|c| (c.id, c.name)).collect();
        assert_eq!(names, [(a, "B".to_string())]);
        let report = s.undo(s.history().unwrap()[0].id).unwrap();
        assert_eq!(report.restored, 1);
        let names: Vec<_> = s.categories().unwrap().into_iter().map(|c| (c.id, c.name)).collect();
        assert_eq!(names, [(a, "A".to_string()), (b, "B".to_string())]);
    }
}
