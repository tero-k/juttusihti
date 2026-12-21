//! Timeline data: articles and events in a time range, with story clusters
//! derived from non-rejected relationships. Publication times and dates
//! described by content (events) are kept apart; nothing is guessed.

use std::collections::{HashMap, HashSet};

use rusqlite::params_from_iter;
use rusqlite::types::Value;

use crate::categories::{CategoryId, CategoryNode, GroupId, membership};
use crate::search::{SearchQuery, build_where, category_membership};
use crate::store::Store;
use crate::timeline_period::Period;
use crate::{ArticleId, FeedId, LabelId, Result, Status};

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
/// feed are left out, so each list of choices can ignore its own filter.
fn scope(f: &TimelineFilter, (from, to): (i64, i64)) -> Result<(String, Vec<Value>)> {
    let q = SearchQuery {
        text: f.text.trim().to_string(),
        from: Some(from),
        to: Some(to),
        hide_hidden_categories: true,
        ..Default::default()
    };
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

/// `FROM … WHERE …` for the articles of one square.
fn square_scope(f: &TimelineFilter, p: &Period, row: TimelineRow, slot: usize) -> Result<(String, Vec<Value>)> {
    let (mut sql, params) = scope(f, (p.edges[slot], p.edges[slot + 1]))?;
    for condition in [feed_condition(f), label_condition(f), row_condition(row)] {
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimelineArticle {
    pub id: ArticleId,
    pub feed_id: i64,
    pub feed_title: String,
    pub title: String,
    /// Publication time, or fetch time when `dated` is false.
    pub at: i64,
    pub dated: bool,
    /// Story cluster (smallest article id of its linked component), if linked.
    pub cluster: Option<ArticleId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimelineEvent {
    pub id: i64,
    pub title: String,
    pub starts_at: Option<i64>,
    pub ends_at: Option<i64>,
    pub status: Status,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Timeline {
    pub articles: Vec<TimelineArticle>,
    /// Events whose described date falls in the range.
    pub events: Vec<TimelineEvent>,
    /// Events linked to these articles that have no known date.
    pub undated_events: Vec<TimelineEvent>,
    pub truncated: bool,
}

fn find(parent: &mut HashMap<i64, i64>, x: i64) -> i64 {
    let p = *parent.get(&x).unwrap_or(&x);
    if p == x {
        return x;
    }
    let root = find(parent, p);
    parent.insert(x, root);
    root
}

impl Store {
    /// Articles matching `q` (newest first, up to `limit`), plus related
    /// events and story clusters.
    pub fn timeline(&self, q: &SearchQuery, limit: u32) -> Result<Timeline> {
        let (from_where, mut params, _) = build_where(q)?;
        params.push(Value::Integer(i64::from(limit) + 1));
        let mut stmt = self.conn().prepare(&format!(
            "SELECT a.id, a.feed_id, f.title, a.title, a.effective_at, a.published_at IS NOT NULL
             {from_where} ORDER BY a.effective_at DESC, a.id DESC LIMIT ?"
        ))?;
        let mut articles: Vec<TimelineArticle> = stmt
            .query_map(params_from_iter(params.iter()), |r| {
                Ok(TimelineArticle {
                    id: r.get(0)?,
                    feed_id: r.get(1)?,
                    feed_title: r.get(2)?,
                    title: r.get(3)?,
                    at: r.get(4)?,
                    dated: r.get(5)?,
                    cluster: None,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        let truncated = articles.len() > limit as usize;
        articles.truncate(limit as usize);
        articles.reverse(); // oldest first for drawing

        let ids: std::collections::HashSet<i64> = articles.iter().map(|a| a.id).collect();
        let mut parent: HashMap<i64, i64> = HashMap::new();
        let mut rel = self.conn().prepare_cached(
            "SELECT source_id, target_id FROM article_relationships
             WHERE (source_id = ?1 OR target_id = ?1) AND status <> 'rejected'",
        )?;
        for a in &articles {
            let pairs = rel.query_map([a.id], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?;
            for p in pairs {
                let (s, t) = p?;
                if ids.contains(&s) && ids.contains(&t) {
                    // Register both ends so every member, including the root, is found later.
                    parent.entry(s).or_insert(s);
                    parent.entry(t).or_insert(t);
                    let (rs, rt) = (find(&mut parent, s), find(&mut parent, t));
                    if rs != rt {
                        parent.insert(rs.max(rt), rs.min(rt));
                    }
                }
            }
        }
        for a in &mut articles {
            if parent.contains_key(&a.id) {
                a.cluster = Some(find(&mut parent, a.id));
            }
        }

        let mut ev = self.conn().prepare_cached(
            "SELECT DISTINCT e.id, e.title, e.starts_at, e.ends_at, e.status FROM events e
             JOIN article_events ae ON ae.event_id = e.id
             WHERE ae.article_id = ?1 AND e.status <> 'rejected' AND ae.status <> 'rejected'",
        )?;
        let mut seen = std::collections::HashSet::new();
        let (mut events, mut undated_events) = (Vec::new(), Vec::new());
        for a in &articles {
            let rows = ev.query_map([a.id], |r| {
                Ok(TimelineEvent {
                    id: r.get(0)?,
                    title: r.get(1)?,
                    starts_at: r.get(2)?,
                    ends_at: r.get(3)?,
                    status: r.get(4)?,
                })
            })?;
            for e in rows {
                let e = e?;
                if !seen.insert(e.id) {
                    continue;
                }
                match e.starts_at {
                    None => undated_events.push(e),
                    Some(t) if q.from.is_none_or(|f| t >= f) && q.to.is_none_or(|u| t < u) => events.push(e),
                    // Dated outside the requested range: listed with undated so it is not lost.
                    Some(_) => undated_events.push(e),
                }
            }
        }
        events.sort_by_key(|e| e.starts_at);
        Ok(Timeline { articles, events, undated_events, truncated })
    }
}

/// Row kinds of the counting statement.
const CATEGORY: i64 = 0;
const GROUP: i64 = 1;
const UNGROUPED: i64 = 2;
const UNCATEGORIZED: i64 = 3;
const ALL: i64 = 4;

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
        let grid = TimelineGrid {
            rows: self.grid_rows(p.slots())?,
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

    /// The rows with news, in the sidebar's order.
    fn grid_rows(&self, slots: usize) -> Result<Vec<GridRow>> {
        let sql = format!(
            "WITH {members},
             hit(id, feed_id, slot) AS MATERIALIZED (
               SELECT id, feed_id, slot FROM temp.timeline_match WHERE feed_ok AND label_ok
             ),
             scoped(id, slot, category_id, group_id) AS MATERIALIZED (
               SELECT h.id, h.slot, x.category_id, c.group_id FROM member x
               JOIN hit h ON h.id = x.article_id JOIN categories c ON c.id = x.category_id
             ),
             in_group(id, slot, group_id) AS (
               SELECT id, slot, group_id FROM scoped WHERE group_id IS NOT NULL
               UNION
               SELECT h.id, h.slot, f.category_group_id FROM hit h JOIN feeds f ON f.id = h.feed_id
               WHERE f.category_group_id IS NOT NULL
             )
             SELECT {CATEGORY}, category_id, slot, COUNT(*) FROM scoped GROUP BY category_id, slot
             UNION ALL
             SELECT {GROUP}, group_id, slot, COUNT(*) FROM in_group GROUP BY group_id, slot
             UNION ALL
             SELECT {UNGROUPED}, 0, slot, COUNT(DISTINCT id) FROM scoped WHERE group_id IS NULL GROUP BY slot
             UNION ALL
             SELECT {UNCATEGORIZED}, 0, slot, COUNT(*) FROM hit WHERE id NOT IN (SELECT id FROM scoped) GROUP BY slot
             UNION ALL
             SELECT {ALL}, 0, slot, COUNT(*) FROM hit GROUP BY slot",
            members = membership("", ""),
        );
        let mut counts: HashMap<TimelineRow, Vec<u64>> = HashMap::new();
        let mut stmt = self.conn().prepare(&sql)?;
        let found = stmt.query_map([], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)? as usize, r.get::<_, i64>(3)? as u64))
        })?;
        for r in found {
            let (kind, id, slot, n) = r?;
            let row = match kind {
                CATEGORY => TimelineRow::Category(id),
                GROUP => TimelineRow::Group(id),
                UNGROUPED => TimelineRow::Ungrouped,
                UNCATEGORIZED => TimelineRow::Uncategorized,
                _ => TimelineRow::All,
            };
            counts.entry(row).or_insert_with(|| vec![0; slots])[slot] = n;
        }
        let mut take = |row: TimelineRow, name: &str, children: Vec<GridRow>| {
            let counts = counts.remove(&row)?;
            Some(GridRow { row, name: name.to_string(), total: counts.iter().sum(), counts, children })
        };
        let tree = self.category_tree()?;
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
