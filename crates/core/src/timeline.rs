//! Timeline data: news counts per category and square, the articles of one
//! square, and stories made of linked articles. Publication times and dates
//! described by content (events) are kept apart; nothing is guessed.

use std::collections::{HashMap, HashSet};

use rusqlite::params_from_iter;
use rusqlite::types::Value;

use crate::categories::{CategoryId, CategoryNode, GroupId};
use crate::search::{SearchQuery, build_where, category_membership};
use crate::store::Store;
use crate::timeline_period::Period;
use crate::{ArticleId, FeedId, LabelId, Result};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TimelineFilter {
    pub text: String,
    /// Confirmed and suggested labels count alike.
    pub label: Option<LabelId>,
    pub feed: Option<FeedId>,
    /// Only articles linked to another article.
    pub linked: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TimelineRow {
    All,
    Group(GroupId),
    Ungrouped,
    Category(CategoryId),
    Uncategorized,
}

/// News per square of one row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GridRow {
    pub row: TimelineRow,
    pub name: String,
    pub counts: Vec<u64>,
    pub total: u64,
    /// A group's categories.
    pub children: Vec<GridRow>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GridEvent {
    pub id: i64,
    pub title: String,
    pub starts_at: Option<i64>,
    pub ends_at: Option<i64>,
    /// Squares it falls in; empty when it has no date or lies outside the period.
    pub slots: Vec<usize>,
    /// Matching articles linked to it, newest first: id and title.
    pub articles: Vec<(ArticleId, String)>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TimelineGrid {
    /// All news, groups, Ungrouped and Uncategorized; only rows with news.
    pub rows: Vec<GridRow>,
    /// Labels with news under the other filters, and the picked one.
    pub labels: Vec<(LabelId, String, u64)>,
    /// Feeds with news under the other filters, and the picked one.
    pub feeds: Vec<(FeedId, String, u64)>,
    pub events: Vec<GridEvent>,
}

/// A square's list shows this many articles, the newest.
pub const SQUARE_LIMIT: u32 = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SquareArticle {
    pub id: ArticleId,
    pub feed_title: String,
    pub title: String,
    pub at: i64,
    /// False when the feed gave no date and `at` is the fetch time.
    pub dated: bool,
    /// Articles in its story, itself included; None when it is not linked.
    pub story: Option<u32>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SquareList {
    /// Newest first, up to [`SQUARE_LIMIT`].
    pub items: Vec<SquareArticle>,
    pub total: u64,
}

/// `FROM … WHERE …` for the articles of `from..to` under the text and link filters. The label and
/// feed are left out, so each list of choices can ignore its own filter, and so are hidden
/// categories, which the grid and a square check in their own ways.
fn scope(f: &TimelineFilter, (from, to): (i64, i64)) -> Result<(String, Vec<Value>)> {
    let q = SearchQuery { text: f.text.trim().to_string(), from: Some(from), to: Some(to), ..Default::default() };
    let (mut sql, params, _) = build_where(&q)?;
    if f.linked {
        sql.push_str(
            " AND (EXISTS (SELECT 1 FROM article_relationships r WHERE r.source_id = a.id AND r.status <> 'rejected')
                OR EXISTS (SELECT 1 FROM article_relationships r WHERE r.target_id = a.id AND r.status <> 'rejected'))",
        );
    }
    Ok((sql, params))
}

/// Whether article `a` is from the picked feed. Ids are integers, written into the statement.
fn feed_condition(f: &TimelineFilter) -> String {
    f.feed.map_or("1".into(), |id| format!("a.feed_id = {id}"))
}

/// Whether article `a` has the picked label.
fn label_condition(f: &TimelineFilter) -> String {
    f.label.map_or("1".into(), |id| {
        format!(
            "EXISTS (SELECT 1 FROM article_labels x WHERE x.article_id = a.id AND x.label_id = {id}
                     AND x.status <> 'rejected')"
        )
    })
}

/// Whether article `a` (joined with its feed `f`) is in a row.
fn row_condition(row: TimelineRow) -> String {
    match row {
        TimelineRow::All => "1".into(),
        TimelineRow::Group(g) => format!(
            "{} OR f.category_group_id = {g}",
            category_membership(&format!("IN (SELECT id FROM categories WHERE group_id = {g})"))
        ),
        TimelineRow::Ungrouped => category_membership("IN (SELECT id FROM categories WHERE group_id IS NULL)"),
        TimelineRow::Category(c) => category_membership(&format!("= {c}")),
        TimelineRow::Uncategorized => format!("NOT ({})", category_membership("IS NOT NULL")),
    }
}

/// `FROM … WHERE …` for the articles of one square, without those in a hidden category.
fn square_scope(f: &TimelineFilter, p: &Period, row: TimelineRow, slot: usize) -> Result<(String, Vec<Value>)> {
    let (mut sql, params) = scope(f, (p.edges[slot], p.edges[slot + 1]))?;
    let hidden = category_membership("IN (SELECT id FROM categories WHERE hidden = 1)");
    for condition in [feed_condition(f), label_condition(f), row_condition(row), format!("NOT ({hidden})")] {
        sql.push_str(&format!(" AND ({condition})"));
    }
    Ok((sql, params))
}

const SQUARE_COLUMNS: &str = "a.id, f.title, a.title, a.effective_at, a.published_at IS NOT NULL";

fn square_article(r: &rusqlite::Row) -> rusqlite::Result<SquareArticle> {
    Ok(SquareArticle {
        id: r.get(0)?,
        feed_title: r.get(1)?,
        title: r.get(2)?,
        at: r.get(3)?,
        dated: r.get(4)?,
        story: None,
    })
}

/// The squares an event covers: all that overlap its dates. One that ends before it starts, or
/// has no end, is a single moment.
fn event_slots(p: &Period, starts_at: Option<i64>, ends_at: Option<i64>) -> Vec<usize> {
    let Some(start) = starts_at else { return Vec::new() };
    let end = ends_at.filter(|e| *e >= start).unwrap_or(start);
    (0..p.slots()).filter(|i| start < p.edges[i + 1] && end >= p.edges[*i]).collect()
}

/// An article of the period, with what decides its categories.
struct Match {
    id: ArticleId,
    slot: usize,
    /// It passes the feed and label filters, so the rows count it.
    counts: bool,
    feed: FeedId,
    manual: Option<CategoryId>,
    ai: Option<CategoryId>,
}

impl Store {
    /// News per category and square, with the labels, feeds and events that go with it.
    pub fn timeline_grid(&self, f: &TimelineFilter, p: &Period) -> Result<TimelineGrid> {
        let conn = self.conn();
        let (from_where, params) = scope(f, p.bounds())?;
        let mut slot = String::from("CASE");
        for (i, end) in p.edges[1..p.slots()].iter().enumerate() {
            slot.push_str(&format!(" WHEN a.effective_at < {end} THEN {i}"));
        }
        slot.push_str(&format!(" ELSE {} END", p.slots() - 1));
        conn.execute_batch(
            "DROP TABLE IF EXISTS temp.timeline_match;
             CREATE TEMP TABLE timeline_match(id INTEGER PRIMARY KEY, feed_id INTEGER NOT NULL, slot INTEGER NOT NULL,
                                              feed_ok INTEGER NOT NULL, label_ok INTEGER NOT NULL);",
        )?;
        conn.execute(
            &format!(
                "INSERT INTO temp.timeline_match SELECT a.id, a.feed_id, {slot}, {}, {}{from_where}",
                feed_condition(f),
                label_condition(f)
            ),
            params_from_iter(params.iter()),
        )?;
        // First: this also takes the articles in hidden categories out of the table.
        let rows = self.grid_rows(p.slots())?;
        let grid = TimelineGrid {
            rows,
            labels: self.grid_choices(&format!(
                "SELECT l.id, l.name, COALESCE(n.n, 0) FROM labels l LEFT JOIN (
                   SELECT x.label_id AS id, COUNT(*) AS n FROM temp.timeline_match m
                   JOIN article_labels x ON x.article_id = m.id
                   WHERE m.feed_ok AND x.status <> 'rejected' GROUP BY x.label_id
                 ) n ON n.id = l.id
                 WHERE n.n > 0 OR l.id = {} ORDER BY l.name COLLATE NOCASE, l.id",
                f.label.unwrap_or(-1)
            ))?,
            feeds: self.grid_choices(&format!(
                "SELECT f.id, f.title, COALESCE(n.n, 0) FROM feeds f LEFT JOIN (
                   SELECT feed_id AS id, COUNT(*) AS n FROM temp.timeline_match WHERE label_ok GROUP BY feed_id
                 ) n ON n.id = f.id
                 WHERE n.n > 0 OR f.id = {} ORDER BY f.title COLLATE NOCASE, f.id",
                f.feed.unwrap_or(-1)
            ))?,
            events: self.grid_events(p)?,
        };
        conn.execute_batch("DROP TABLE temp.timeline_match")?;
        Ok(grid)
    }

    fn grid_choices(&self, sql: &str) -> Result<Vec<(i64, String, u64)>> {
        let mut stmt = self.conn().prepare(sql)?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)? as u64)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The rows with news, in the sidebar's order. Reads the period's articles and their mapped
    /// terms side by side, both by article id: grouping them in SQL took several times longer.
    /// The rule for an article's categories is the one of [`category_membership`].
    fn grid_rows(&self, slots: usize) -> Result<Vec<GridRow>> {
        let conn = self.conn();
        let tree = self.category_tree()?;
        let mut group_of: HashMap<CategoryId, Option<GroupId>> = HashMap::new();
        let mut hidden: HashSet<CategoryId> = HashSet::new();
        for n in tree.groups.iter().flat_map(|g| &g.categories).chain(&tree.ungrouped) {
            group_of.insert(n.category.id, n.group_id);
            if n.hidden {
                hidden.insert(n.category.id);
            }
        }
        // Per feed: its default category and the group it is in.
        let feeds: HashMap<FeedId, (Option<CategoryId>, Option<GroupId>)> = conn
            .prepare("SELECT id, default_category_id, category_group_id FROM feeds")?
            .query_map([], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?
            .collect::<rusqlite::Result<_>>()?;
        let mut articles = conn.prepare(
            "SELECT m.id, m.slot, m.feed_ok AND m.label_ok, m.feed_id, ac.user_category_id, ac.ai_category_id
             FROM temp.timeline_match m LEFT JOIN article_categories ac ON ac.article_id = m.id ORDER BY m.id",
        )?;
        let articles = articles.query_map([], |r| {
            Ok(Match {
                id: r.get(0)?,
                slot: r.get::<_, i64>(1)? as usize,
                counts: r.get(2)?,
                feed: r.get(3)?,
                manual: r.get(4)?,
                ai: r.get(5)?,
            })
        })?;
        let mut terms = conn.prepare(
            "SELECT m.id, ft.category_id FROM temp.timeline_match m
             CROSS JOIN article_terms t ON t.article_id = m.id CROSS JOIN feed_terms ft ON ft.id = t.term_id
             WHERE ft.category_id IS NOT NULL ORDER BY m.id",
        )?;
        let mut terms =
            terms.query_map([], |r| Ok((r.get::<_, ArticleId>(0)?, r.get::<_, CategoryId>(1)?)))?.peekable();

        let mut counts: HashMap<TimelineRow, Vec<u64>> = HashMap::new();
        let mut left_out: Vec<ArticleId> = Vec::new();
        let (mut categories, mut rows) = (Vec::new(), Vec::new());
        for a in articles {
            let a = a?;
            categories.clear();
            // An error counts as this article's, so that it is reported and not skipped.
            while let Some(term) = terms.next_if(|t| t.as_ref().map_or(true, |t| t.0 <= a.id)) {
                categories.push(term?.1);
            }
            let (default, feed_group) = feeds.get(&a.feed).copied().unwrap_or_default();
            if a.manual.is_some() {
                categories.clear();
                categories.extend(a.manual);
            } else if categories.is_empty() {
                categories.extend(default.or(a.ai));
            }
            if categories.iter().any(|c| hidden.contains(c)) {
                left_out.push(a.id);
                continue;
            }
            if !a.counts {
                continue;
            }
            rows.clear();
            rows.push(TimelineRow::All);
            rows.extend(feed_group.map(TimelineRow::Group));
            if categories.is_empty() {
                rows.push(TimelineRow::Uncategorized);
            }
            for c in &categories {
                rows.push(TimelineRow::Category(*c));
                rows.push(group_of.get(c).copied().flatten().map_or(TimelineRow::Ungrouped, TimelineRow::Group));
            }
            for (i, row) in rows.iter().enumerate() {
                if !rows[..i].contains(row) {
                    counts.entry(*row).or_insert_with(|| vec![0; slots])[a.slot] += 1;
                }
            }
        }
        let mut leave_out = conn.prepare("DELETE FROM temp.timeline_match WHERE id = ?1")?;
        for id in left_out {
            leave_out.execute([id])?;
        }

        let mut take = |row: TimelineRow, name: &str, children: Vec<GridRow>| {
            let counts = counts.remove(&row)?;
            Some(GridRow { row, name: name.to_string(), total: counts.iter().sum(), counts, children })
        };
        let mut rows = Vec::new();
        rows.extend(take(TimelineRow::All, "All news", vec![]));
        let groups = tree.groups.iter().map(|g| (TimelineRow::Group(g.group.id), g.group.name.as_str(), &g.categories));
        for (row, name, categories) in groups.chain([(TimelineRow::Ungrouped, "Ungrouped", &tree.ungrouped)]) {
            let child = |n: &CategoryNode| take(TimelineRow::Category(n.category.id), &n.category.name, vec![]);
            let children = categories.iter().filter_map(child).collect();
            rows.extend(take(row, name, children));
        }
        rows.extend(take(TimelineRow::Uncategorized, "Uncategorized", vec![]));
        Ok(rows)
    }

    /// Events linked to the matching articles, by date; those without one last.
    fn grid_events(&self, p: &Period) -> Result<Vec<GridEvent>> {
        let mut stmt = self.conn().prepare(
            "SELECT e.id, e.title, e.starts_at, e.ends_at, a.id, a.title FROM temp.timeline_match m
             JOIN article_events ae ON ae.article_id = m.id JOIN events e ON e.id = ae.event_id
             JOIN articles a ON a.id = m.id
             WHERE m.feed_ok AND m.label_ok AND e.status <> 'rejected' AND ae.status <> 'rejected'
             ORDER BY e.starts_at IS NULL, e.starts_at, e.id, a.effective_at DESC, a.id DESC",
        )?;
        let mut events: Vec<GridEvent> = Vec::new();
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let id = r.get(0)?;
            let article = (r.get(4)?, r.get(5)?);
            match events.last_mut().filter(|e| e.id == id) {
                Some(e) => e.articles.push(article),
                None => {
                    let (starts_at, ends_at) = (r.get(2)?, r.get(3)?);
                    let slots = event_slots(p, starts_at, ends_at);
                    events.push(GridEvent { id, title: r.get(1)?, starts_at, ends_at, slots, articles: vec![article] });
                }
            }
        }
        Ok(events)
    }

    /// The newest articles of a square, and how many it has.
    pub fn timeline_square(&self, f: &TimelineFilter, p: &Period, row: TimelineRow, slot: usize) -> Result<SquareList> {
        let (from_where, params) = square_scope(f, p, row, slot)?;
        let params = || params_from_iter(params.iter());
        let total: i64 = self.conn().query_row(&format!("SELECT COUNT(*){from_where}"), params(), |r| r.get(0))?;
        let mut stmt = self.conn().prepare(&format!(
            "SELECT {SQUARE_COLUMNS}{from_where} ORDER BY a.effective_at DESC, a.id DESC LIMIT {SQUARE_LIMIT}"
        ))?;
        let mut items: Vec<SquareArticle> =
            stmt.query_map(params(), square_article)?.collect::<rusqlite::Result<_>>()?;
        let mut sizes: HashMap<ArticleId, u32> = HashMap::new();
        for a in &mut items {
            if !sizes.contains_key(&a.id) {
                let story = self.story_ids(a.id)?;
                let size = story.len() as u32;
                sizes.extend(story.into_iter().map(|id| (id, size)));
            }
            a.story = sizes.get(&a.id).copied().filter(|n| *n > 1);
        }
        Ok(SquareList { items, total: total as u64 })
    }

    /// Every article of a square, newest first.
    pub fn timeline_square_ids(
        &self,
        f: &TimelineFilter,
        p: &Period,
        row: TimelineRow,
        slot: usize,
    ) -> Result<Vec<ArticleId>> {
        let (from_where, params) = square_scope(f, p, row, slot)?;
        let mut stmt =
            self.conn().prepare(&format!("SELECT a.id{from_where} ORDER BY a.effective_at DESC, a.id DESC"))?;
        let ids = stmt.query_map(params_from_iter(params.iter()), |r| r.get(0))?;
        Ok(ids.collect::<rusqlite::Result<_>>()?)
    }

    /// The whole story `article` belongs to, oldest first, whatever the period or filters.
    pub fn timeline_story(&self, article: ArticleId) -> Result<Vec<SquareArticle>> {
        let ids = self.story_ids(article)?;
        let list: Vec<String> = ids.iter().map(i64::to_string).collect();
        let mut stmt = self.conn().prepare(&format!(
            "SELECT {SQUARE_COLUMNS} FROM articles a JOIN feeds f ON f.id = a.feed_id
             WHERE a.id IN ({}) ORDER BY a.effective_at, a.id",
            list.join(",")
        ))?;
        let mut items: Vec<SquareArticle> = stmt.query_map([], square_article)?.collect::<rusqlite::Result<_>>()?;
        let story = (items.len() > 1).then_some(items.len() as u32);
        items.iter_mut().for_each(|a| a.story = story);
        Ok(items)
    }

    /// `article` and every article it is linked to, directly or through others.
    fn story_ids(&self, article: ArticleId) -> Result<Vec<ArticleId>> {
        let mut links = self.conn().prepare_cached(
            "SELECT target_id FROM article_relationships WHERE source_id = ?1 AND status <> 'rejected'
             UNION SELECT source_id FROM article_relationships WHERE target_id = ?1 AND status <> 'rejected'",
        )?;
        let mut seen = HashSet::from([article]);
        let mut story = vec![article];
        let mut next = 0;
        while let Some(id) = story.get(next).copied() {
            next += 1;
            for linked in links.query_map([id], |r| r.get::<_, i64>(0))? {
                let linked = linked?;
                if seen.insert(linked) {
                    story.push(linked);
                }
            }
        }
        Ok(story)
    }
}
