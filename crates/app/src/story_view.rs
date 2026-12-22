//! Relationship map: which articles belong together, a story per row, the oldest on the left.

use std::collections::HashSet;
use std::ops::Range;
use std::time::{Duration, Instant};

use iced::widget::{Space, column, container, operation, pick_list, row, rule, scrollable, sensor, text, text_input};
use iced::{Center, Element, Fill, Size, Task as Cmd};
use juttusihti_core::review::{ReviewTarget, ReviewUndo};
use juttusihti_core::store::Store;
use juttusihti_core::stories::{Card, Story, StoryFilter, StoryLink};
use juttusihti_core::{ArticleId, RelationshipKind, Status};

use crate::db::Db;
use crate::review::KindChoice;
use crate::story_row::{self, RowShape, Slot, fit, fold, height, view_row, visible};
use crate::style::{self, SIZE_SMALL, SPACE};
use crate::timeline_view::Choice;

const LIST_ID: &str = "stories";
const NOT_LINKED: &str = "This article has no links to show.";
/// After a decision, another link may have moved under the pointer.
const DOUBLE_CLICK: Duration = Duration::from_millis(500);
/// A folded row shows this many related stories.
const RELATED_SHOWN: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Days {
    Week,
    Month,
    Quarter,
    Year,
    All,
}

impl Days {
    const ALL: [Days; 5] = [Days::Week, Days::Month, Days::Quarter, Days::Year, Days::All];

    fn count(self) -> Option<i64> {
        match self {
            Days::Week => Some(7),
            Days::Month => Some(30),
            Days::Quarter => Some(90),
            Days::Year => Some(365),
            Days::All => None,
        }
    }
}

impl std::fmt::Display for Days {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.count() {
            Some(n) => write!(f, "Last {n} days"),
            None => f.write_str("All time"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LinkChoice(pub Option<KindChoice>);

impl std::fmt::Display for LinkChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            None => f.write_str("All link types"),
            Some(k) => write!(f, "{k}"),
        }
    }
}

/// A story, with what its row needs worked out once.
#[derive(Debug, Clone)]
pub struct Row {
    pub story: Story,
    pub cards: Vec<Card>,
    /// Links between articles that do not follow each other: indexes into the story's links.
    pub others: Vec<usize>,
}

impl Row {
    fn new(story: Story) -> Self {
        let cards = story.cards();
        let place = |id| story.articles.iter().position(|a| a.id == id).unwrap_or(0);
        let far = |i: &usize| place(story.links[*i].a).abs_diff(place(story.links[*i].b)) > 1;
        let others = (0..story.links.len()).filter(far).collect();
        Self { cards, others, story }
    }

    /// What tells the story apart from others: its first article.
    pub fn key(&self) -> ArticleId {
        self.story.articles[0].id
    }

    /// Whether opening it shows more than the folded row.
    pub fn can_open(&self, fit: usize) -> bool {
        self.cards.len() > fit.max(2)
            || self.cards.len() < self.story.articles.len()
            || !self.others.is_empty()
            || self.story.related.len() > RELATED_SHOWN
    }

    /// How many related stories a row shows, and how many it leaves to "+ N more".
    pub fn related_shown(&self, open: bool) -> (usize, usize) {
        let all = self.story.related.len();
        let shown = if open { all } else { all.min(RELATED_SHOWN) };
        (shown, all - shown)
    }
}

/// The links whose reasons are open, under the story that starts with an article.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Why {
    pub story: ArticleId,
    pub links: Vec<i64>,
}

/// What a load found.
#[derive(Debug, Clone, Default)]
pub struct Loaded {
    rows: Vec<Row>,
    any_links: bool,
    /// Those not hidden, by name.
    categories: Vec<(i64, String)>,
}

#[derive(Debug, Clone)]
pub enum Msg {
    // The number tells the answer to the newest request from a late one.
    Loaded(u64, Result<Box<Loaded>, String>),
    Period(Days),
    Category(Choice),
    Kind(LinkChoice),
    Query(String),
    Submit,
    ClearFilters,
    ShowAllTime,
    Sized(Size),
    Scrolled(f32),
    /// Opens or folds the story that starts with this article.
    Toggle(ArticleId),
    /// To the story of an article.
    GoTo(ArticleId),
    /// Shows why articles are linked; the same again closes it.
    Why(Why),
    Decide(i64, Status),
    Decided(Status, Result<ReviewUndo, String>),
    Undo,
    Undone(Result<usize, String>),
    /// Handled by the app.
    OpenArticle(ArticleId),
    /// Handled by the app.
    OpenAnalysis,
}

pub struct State {
    db: Db,
    days: Days,
    category: Option<i64>,
    kind: Option<RelationshipKind>,
    /// The text being typed; applied on Enter or with the next change of a filter.
    typed: String,
    text: String,
    rows: Vec<Row>,
    any_links: bool,
    categories: Vec<(i64, String)>,
    /// Something was loaded, so an empty list means that there is nothing.
    loaded: bool,
    /// Open stories, by their first article.
    open: HashSet<ArticleId>,
    /// The article the page was opened for.
    marked: Option<ArticleId>,
    /// The article to go to once the rows and the page's size are known.
    going_to: Option<ArticleId>,
    notice: Option<String>,
    why: Option<Why>,
    /// What the last decision did, and how to take it back.
    done: Option<(String, ReviewUndo)>,
    decided: Option<Instant>,
    size: Option<Size>,
    /// Where the page is scrolled to, to return there after reading an article.
    at: f32,
    run: u64,
    /// The newest load has not answered yet, so the rows are old.
    waiting: bool,
    error: Option<String>,
}

/// What a load asks for.
#[derive(Debug, Clone)]
struct Query {
    days: Days,
    filter: StoryFilter,
}

fn load_rows(s: &Store, q: &Query) -> juttusihti_core::Result<Loaded> {
    let from = q.days.count().map(|n| jiff::Timestamp::now().as_second() - n * 86_400);
    let map = s.story_map(&StoryFilter { from, ..q.filter.clone() })?;
    let tree = s.category_tree()?;
    let nodes = tree.groups.iter().flat_map(|g| &g.categories).chain(&tree.ungrouped);
    let mut categories: Vec<(i64, String)> =
        nodes.filter(|n| !n.hidden).map(|n| (n.category.id, n.category.name.clone())).collect();
    categories.sort_by_cached_key(|c| c.1.to_lowercase());
    Ok(Loaded { rows: map.stories.into_iter().map(Row::new).collect(), any_links: map.any_links, categories })
}

/// How far down a list can be scrolled.
fn last_scroll(heights: &[f32], view: f32) -> f32 {
    (heights.iter().sum::<f32>() - view).max(0.0)
}

fn scroll_to(y: f32) -> Cmd<Msg> {
    operation::scroll_to(LIST_ID, operation::AbsoluteOffset { x: 0.0, y })
}

impl State {
    pub fn new(db: Db) -> Self {
        Self {
            db,
            days: Days::Month,
            category: None,
            kind: None,
            typed: String::new(),
            text: String::new(),
            rows: Vec::new(),
            any_links: false,
            categories: Vec::new(),
            loaded: false,
            open: HashSet::new(),
            marked: None,
            going_to: None,
            notice: None,
            why: None,
            done: None,
            decided: None,
            size: None,
            at: 0.0,
            run: 0,
            waiting: false,
            error: None,
        }
    }

    fn query(&self) -> Query {
        let filter = StoryFilter { text: self.text.clone(), from: None, category: self.category, kind: self.kind };
        Query { days: self.days, filter }
    }

    fn reload(&mut self) -> Cmd<Msg> {
        self.run += 1;
        self.waiting = true;
        let (db, run, q) = (self.db.clone(), self.run, self.query());
        Cmd::perform(async move { db.call(move |s| load_rows(s, &q).map(Box::new)).await }, move |r| {
            Msg::Loaded(run, r)
        })
    }

    /// Loads the stories as the page opens, back where it was.
    pub fn load(&mut self) -> Cmd<Msg> {
        self.notice = None;
        self.done = None;
        // Read now: the new widgets report that they are at the top before they are scrolled.
        let back = scroll_to(self.at);
        Cmd::batch([self.reload(), back])
    }

    /// Loads other rows, which start from the top. The text in the box counts, submitted or not:
    /// a filter on anything else would not show.
    fn load_filtered(&mut self) -> Cmd<Msg> {
        self.text = self.typed.trim().to_string();
        self.notice = None;
        self.marked = None;
        self.going_to = None;
        self.at = 0.0;
        Cmd::batch([self.reload(), scroll_to(0.0)])
    }

    fn clear_filters(&mut self) {
        self.typed.clear();
        self.category = None;
        self.kind = None;
    }

    fn is_filtered(&self) -> bool {
        self.category.is_some() || self.kind.is_some() || !self.text.is_empty()
    }

    /// Shows an article among the articles it is linked to (from the reader).
    pub fn focus_article(&mut self, id: ArticleId) -> Cmd<Msg> {
        self.clear_filters();
        self.days = Days::All;
        let load = self.load_filtered();
        self.marked = Some(id);
        self.going_to = Some(id);
        load
    }

    /// The row with an article: in its story, or else as a related one.
    fn row_of(&self, id: ArticleId) -> Option<usize> {
        let related = |r: &Row| r.story.related.iter().any(|l| l.story.is_none() && l.other.id == id);
        self.rows
            .iter()
            .position(|r| r.story.articles.iter().any(|a| a.id == id))
            .or_else(|| self.rows.iter().position(related))
    }

    /// The width that cards have.
    fn width(&self) -> f32 {
        self.size.map_or(0.0, |s| s.width - 2.0 * SPACE[3])
    }

    /// Scrolls to the article asked for, once its row and the page's size are known.
    fn go(&mut self) -> Cmd<Msg> {
        let (Some(id), Some(size), false) = (self.going_to, self.size, self.waiting) else { return Cmd::none() };
        self.going_to = None;
        let Some(i) = self.row_of(id) else {
            self.notice = Some(NOT_LINKED.into());
            return Cmd::none();
        };
        let r = &self.rows[i];
        let slots = fold(r.cards.len(), fit(self.width()));
        let place = r.story.articles.iter().position(|a| a.id == id);
        let seen = match place {
            Some(place) => slots.iter().any(|s| matches!(s, Slot::Card(c) if r.cards[*c].contains(&place))),
            None => r.story.related.iter().take(RELATED_SHOWN).any(|l| l.other.id == id),
        };
        if !seen {
            self.open.insert(r.key());
        }
        let heights = self.heights();
        self.at = heights[..i].iter().sum::<f32>().min(last_scroll(&heights, size.height));
        scroll_to(self.at)
    }

    /// The rows to build. A list that fits, or got shorter, does not say that it moved, so the
    /// remembered place may lie past its end.
    fn in_sight(&self, heights: &[f32]) -> Range<usize> {
        let view = self.size.map_or(0.0, |s| s.height);
        visible(heights, self.at.min(last_scroll(heights, view)), view)
    }

    /// The links of a row whose reasons are open.
    fn reasons<'a>(&self, r: &'a Row) -> Vec<&'a StoryLink> {
        let Some(why) = self.why.as_ref().filter(|w| r.story.articles.iter().any(|a| a.id == w.story)) else {
            return Vec::new();
        };
        let links = r.story.links.iter().chain(r.story.related.iter().flat_map(|l| &l.links));
        links.filter(|l| why.links.contains(&l.id)).collect()
    }

    fn shape(&self, r: &Row) -> RowShape {
        let open = self.open.contains(&r.key());
        let (shown, more) = r.related_shown(open);
        let others = if open { r.others.len() } else { 0 };
        RowShape {
            cards: if open { r.story.articles.len() } else { r.cards.len() },
            open,
            text_lines: shown + usize::from(more > 0) + others,
            reason: !self.reasons(r).is_empty(),
        }
    }

    fn heights(&self) -> Vec<f32> {
        let width = self.width();
        self.rows.iter().map(|r| height(&self.shape(r), width)).collect()
    }

    pub fn update(&mut self, msg: Msg) -> Cmd<Msg> {
        match msg {
            Msg::Loaded(run, _) if run != self.run => {}
            Msg::Loaded(_, Err(e)) => {
                self.waiting = false;
                self.going_to = None;
                self.error = Some(e);
            }
            Msg::Loaded(_, Ok(found)) => {
                let Loaded { rows, any_links, categories } = *found;
                self.waiting = false;
                self.error = None;
                self.loaded = true;
                self.categories = categories;
                // A category deleted or hidden elsewhere would leave an empty page with no filter in sight.
                if self.category.is_some_and(|c| self.categories.iter().all(|x| x.0 != c)) {
                    self.category = None;
                    return self.reload();
                }
                self.rows = rows;
                self.any_links = any_links;
                return self.go();
            }
            Msg::Period(days) => {
                self.days = days;
                return self.load_filtered();
            }
            Msg::Category(c) => {
                self.category = c.0;
                return self.load_filtered();
            }
            Msg::Kind(k) => {
                self.kind = k.0.map(|k| k.0);
                return self.load_filtered();
            }
            Msg::Query(q) => self.typed = q,
            Msg::Submit => return self.load_filtered(),
            Msg::ClearFilters => {
                self.clear_filters();
                return self.load_filtered();
            }
            Msg::ShowAllTime => {
                self.days = Days::All;
                return self.load_filtered();
            }
            Msg::Sized(size) => {
                self.size = Some(size);
                return self.go();
            }
            Msg::Scrolled(y) => self.at = y,
            Msg::Toggle(key) => {
                if !self.open.remove(&key) {
                    self.open.insert(key);
                }
            }
            Msg::GoTo(id) if self.row_of(id).is_some() => {
                self.marked = Some(id);
                self.going_to = Some(id);
                return self.go();
            }
            Msg::GoTo(id) => return self.focus_article(id),
            Msg::Why(why) => self.why = (self.why.as_ref() != Some(&why)).then_some(why),
            Msg::Decide(..) if self.decided.is_some_and(|at| at.elapsed() < DOUBLE_CLICK) => {}
            Msg::Decide(id, status) => {
                let db = self.db.clone();
                return Cmd::perform(
                    async move { db.call(move |s| s.decide_review(ReviewTarget::Relationship(id), status)).await },
                    move |r| Msg::Decided(status, r),
                );
            }
            Msg::Decided(_, Err(e)) | Msg::Undone(Err(e)) => self.error = Some(e),
            Msg::Decided(status, Ok(undo)) => {
                self.decided = Some(Instant::now());
                // A second click on the same button changes nothing; the first one can still be undone.
                if !undo.is_empty() {
                    let word = if status == Status::Rejected { "wrong" } else { "correct" };
                    self.done = Some((format!("Link marked {word}."), undo));
                }
                return self.reload();
            }
            Msg::Undo => {
                let Some((_, undo)) = self.done.take() else { return Cmd::none() };
                let db = self.db.clone();
                return Cmd::perform(async move { db.call(move |s| s.undo_review(&undo)).await }, Msg::Undone);
            }
            Msg::Undone(Ok(restored)) => {
                let text = if restored == 0 { "Nothing to undo: it was changed again since." } else { "Undone." };
                self.done = Some((text.into(), ReviewUndo::default()));
                return self.reload();
            }
            Msg::OpenArticle(_) | Msg::OpenAnalysis => {}
        }
        Cmd::none()
    }

    fn view_controls(&self) -> Element<'_, Msg> {
        let mut categories = vec![Choice(None, "All categories".into())];
        categories.extend(self.categories.iter().map(|(id, name)| Choice(Some(*id), name.clone())));
        let category = categories.iter().find(|c| c.0 == self.category).cloned();
        let mut kinds = vec![LinkChoice(None)];
        kinds.extend(KindChoice::ALL.map(|k| LinkChoice(Some(k))));
        column![
            row![
                style::title("Relationship map"),
                style::help(
                    "Articles that belong together, one story per row, the oldest first. Solid lines are confirmed \
                     links, dashed ones AI suggestions. A thin line only shows the time between two articles. AI \
                     analysis finds the links, so articles that were not analysed are not here."
                ),
            ]
            .spacing(SPACE[1])
            .align_y(Center),
            row![
                pick_list(Days::ALL, Some(self.days), Msg::Period)
                    .style(style::pick_list)
                    .menu_style(style::menu)
                    .text_size(SIZE_SMALL),
                pick_list(categories, category, Msg::Category)
                    .style(style::pick_list)
                    .menu_style(style::menu)
                    .text_size(SIZE_SMALL),
                pick_list(kinds, Some(LinkChoice(self.kind.map(KindChoice))), Msg::Kind)
                    .style(style::pick_list)
                    .menu_style(style::menu)
                    .text_size(SIZE_SMALL),
                text_input("Find a story, name or source", &self.typed)
                    .style(style::text_input)
                    .on_input(Msg::Query)
                    .on_submit(Msg::Submit)
                    .size(SIZE_SMALL)
                    .padding(SPACE[1])
                    .width(240),
            ]
            .spacing(SPACE[1])
            .align_y(Center)
            .wrap()
            .vertical_spacing(SPACE[1]),
        ]
        .spacing(SPACE[2])
        .padding(SPACE[3])
        .into()
    }

    /// Says why there is nothing, and what to do about it.
    fn view_empty(&self) -> Element<'_, Msg> {
        let button = |label, msg| style::quiet_button(None, label, style::quiet, Some(msg));
        let (why, mut buttons) = if !self.loaded {
            (if self.error.is_none() { "Loading…" } else { "" }.to_string(), row![])
        } else if !self.any_links {
            let why = "No linked articles yet. AI analysis finds them when Linked stories is on.";
            (why.into(), row![button("Open AI analysis", Msg::OpenAnalysis)])
        } else if self.is_filtered() {
            ("Nothing matches these filters.".into(), row![button("Clear filters", Msg::ClearFilters)])
        } else if let Some(n) = self.days.count() {
            (format!("Nothing in the last {n} days."), row![])
        } else {
            ("Nothing to show: the linked articles are in hidden categories.".into(), row![])
        };
        if self.loaded && self.any_links && self.days != Days::All {
            buttons = buttons.push(button("Show all time", Msg::ShowAllTime));
        }
        let empty = column![style::note(why), buttons.spacing(SPACE[1])].spacing(SPACE[1]).align_x(Center);
        container(empty).center(Fill).into()
    }

    fn view_rows(&self) -> Element<'_, Msg> {
        let heights = self.heights();
        let seen = self.in_sight(&heights);
        let above: f32 = heights[..seen.start].iter().sum();
        let below: f32 = heights[seen.end..].iter().sum();
        let mut col = column![Space::new().height(above)].width(Fill);
        for i in seen {
            let r = &self.rows[i];
            let content = view_row(r, self.width(), self.open.contains(&r.key()), self.marked, &self.reasons(r));
            let content = container(content).padding([SPACE[2], SPACE[3]]).height(heights[i] - story_row::RULE);
            col = col.push(content.width(Fill).clip(true)).push(rule::horizontal(story_row::RULE));
        }
        scrollable(col.push(Space::new().height(below)))
            .id(LIST_ID)
            .on_scroll(|v| Msg::Scrolled(v.absolute_offset().y))
            .width(Fill)
            .height(Fill)
            .into()
    }

    pub fn view(&self) -> Element<'_, Msg> {
        // Lines that come and go keep an empty place: the list would lose its scroll position if it
        // moved among its siblings.
        let line = |t: Option<Element<'static, Msg>>| -> Element<'_, Msg> {
            t.map_or_else(|| Space::new().into(), |t| container(t).padding([SPACE[0], SPACE[3]]).into())
        };
        let error = self.error.clone().map(|e| text(e).size(SIZE_SMALL).style(style::danger).into());
        let notice = self.notice.clone().map(|n| text(n).size(SIZE_SMALL).style(style::body).into());
        let done = self.done.as_ref().map(|(what, undo)| {
            let button = (!undo.is_empty()).then(|| style::quiet_button(None, "Undo", style::quiet, Some(Msg::Undo)));
            let what = text(what.clone()).size(SIZE_SMALL).style(style::body);
            row![what].push(button).spacing(SPACE[1]).align_y(Center).into()
        });
        let list = if self.rows.is_empty() { self.view_empty() } else { self.view_rows() };
        let list = sensor(container(list).width(Fill).height(Fill)).on_show(Msg::Sized).on_resize(Msg::Sized);
        column![self.view_controls(), line(error), line(notice), line(done), rule::horizontal(1), list]
            .height(Fill)
            .into()
    }
}

#[cfg(test)]
mod tests {
    use juttusihti_core::{NewArticle, NewFeed, NewTerm, Origin};

    use super::*;

    const DAY: i64 = 86_400;

    struct Test {
        st: State,
        feed: i64,
    }

    /// An empty page 700 pixels wide, where two cards fit, and lower than one row.
    fn test() -> Test {
        let s = Store::open_in_memory().unwrap();
        let feed = s
            .add_feed(&NewFeed { url: "https://f.example/rss".into(), title: "Yle".into(), ..Default::default() })
            .unwrap();
        let mut st = State::new(Db::new(s));
        let _ = st.update(Msg::Sized(Size::new(700.0 + 2.0 * SPACE[3], 100.0)));
        Test { st, feed }
    }

    impl Test {
        fn store<T>(&self, f: impl FnOnce(&mut Store) -> T) -> T {
            f(&mut self.st.db.shared().lock().unwrap())
        }

        fn add(&self, guid: &str, days_ago: i64, terms: &[&str]) -> ArticleId {
            let article = NewArticle {
                guid: guid.into(),
                url: Some(format!("https://f.example/{guid}")),
                title: format!("Story {guid}"),
                summary: None,
                content: None,
                author: None,
                published_at: Some(jiff::Timestamp::now().as_second() - days_ago * DAY - 60),
                terms: terms.iter().map(|t| NewTerm { name: t.to_string(), scheme: String::new() }).collect(),
            };
            self.store(|s| {
                s.ingest(self.feed, &[article]).unwrap();
                s.conn().query_row("SELECT id FROM articles WHERE guid = ?1", [guid], |r| r.get(0)).unwrap()
            })
        }

        fn link(&self, a: ArticleId, b: ArticleId, kind: RelationshipKind) -> i64 {
            self.store(|s| s.relate(a, b, kind, Origin::Ai, Some("quote"), Some(0.9), None).unwrap())
        }

        /// A story of `n` articles, one a day, the last one `ago` days old.
        fn story(&self, name: &str, n: i64, ago: i64) -> Vec<ArticleId> {
            let ids: Vec<_> = (0..n).map(|i| self.add(&format!("{name}{i}"), ago + n - 1 - i, &[])).collect();
            ids.windows(2).for_each(|w| _ = self.link(w[0], w[1], RelationshipKind::SameEvent));
            ids
        }

        /// Answers the newest load, as its task does.
        fn settle(&mut self) {
            for _ in 0..2 {
                let q = self.st.query();
                let answer = self.store(|s| load_rows(s, &q)).map(Box::new).map_err(|e| e.to_string());
                let _ = self.st.update(Msg::Loaded(self.st.run, answer));
            }
        }

        fn act(&mut self, msg: Msg) {
            let _ = self.st.update(msg);
            self.settle();
        }

        fn load(&mut self) {
            let _ = self.st.load();
            self.settle();
        }

        fn focus(&mut self, id: ArticleId) {
            let _ = self.st.focus_article(id);
            self.settle();
        }

        /// The first article of each row.
        fn rows(&self) -> Vec<ArticleId> {
            self.st.rows.iter().map(Row::key).collect()
        }
    }

    #[test]
    fn a_late_answer_is_dropped() {
        let mut t = test();
        let a = t.story("a", 2, 1);
        t.load();
        let old = t.st.run;
        let _ = t.st.load();
        let _ = t.st.update(Msg::Loaded(old, Ok(Box::default())));
        let _ = t.st.update(Msg::Loaded(old, Err("late".into())));
        assert_eq!((t.rows(), &t.st.error), (vec![a[0]], &None));
    }

    #[test]
    fn a_failed_load_keeps_the_rows() {
        let mut t = test();
        let a = t.story("a", 2, 1);
        t.load();
        let _ = t.st.load();
        let _ = t.st.update(Msg::Loaded(t.st.run, Err("no disk".into())));
        assert_eq!((t.rows(), t.st.error.as_deref()), (vec![a[0]], Some("no disk")));
        t.settle();
        assert_eq!(t.st.error, None);
    }

    #[test]
    fn reopening_keeps_filters_open_stories_and_place() {
        let mut t = test();
        let a = t.story("a", 4, 1);
        t.story("b", 2, 50);
        t.act(Msg::Period(Days::Quarter));
        t.act(Msg::Kind(LinkChoice(Some(KindChoice(RelationshipKind::SameEvent)))));
        t.act(Msg::Toggle(a[0]));
        t.act(Msg::Scrolled(40.0));
        t.load();
        assert_eq!(t.rows().len(), 2);
        assert_eq!((t.st.at, t.st.days, t.st.open.contains(&a[0])), (40.0, Days::Quarter, true));
        assert_eq!(t.st.kind, Some(RelationshipKind::SameEvent));
        t.act(Msg::Period(Days::Month));
        assert_eq!((t.rows(), t.st.at), (vec![a[0]], 0.0), "other rows start from the top");
    }

    #[test]
    fn text_waits_for_enter_or_another_filter() {
        let mut t = test();
        let (a, b) = (t.story("a", 2, 1), t.story("b", 2, 2));
        t.act(Msg::Query("Story b".into()));
        assert_eq!(t.rows(), [a[0], b[0]]);
        t.act(Msg::Submit);
        assert_eq!(t.rows(), [b[0]]);
        t.act(Msg::Query("Story a".into()));
        t.act(Msg::Period(Days::All));
        assert_eq!(t.rows(), [a[0]]);
        t.act(Msg::ClearFilters);
        assert_eq!((t.rows().len(), t.st.typed.as_str(), t.st.days), (2, "", Days::All));
    }

    #[test]
    fn focus_shows_all_time_and_opens_a_folded_card() {
        let mut t = test();
        let (new, old) = (t.story("new", 4, 1), t.story("old", 5, 60));
        t.act(Msg::Query("new".into()));
        t.act(Msg::Kind(LinkChoice(Some(KindChoice(RelationshipKind::SameEvent)))));
        assert_eq!(t.rows(), [new[0]]);
        t.focus(old[2]);
        assert_eq!((t.st.days, t.st.kind, t.st.typed.as_str()), (Days::All, None, ""));
        assert_eq!(t.rows(), [new[0], old[0]]);
        assert_eq!(t.st.marked, Some(old[2]));
        assert!(t.st.open.contains(&old[0]) && !t.st.open.contains(&new[0]));
        assert_eq!(t.st.at, t.st.heights()[0]);
        assert_eq!(t.st.notice, None);
        // The first card shows without opening the story.
        t.st.open.clear();
        t.focus(old[0]);
        assert!(t.st.open.is_empty());
    }

    #[test]
    fn focus_waits_for_the_size_of_the_page() {
        let mut t = test();
        t.story("new", 2, 1);
        let old = t.story("old", 2, 60);
        t.st.size = None;
        t.focus(old[0]);
        assert_eq!(t.st.at, 0.0);
        let _ = t.st.update(Msg::Sized(Size::new(1000.0, 100.0)));
        assert_eq!(t.st.at, t.st.heights()[0]);
        let _ = t.st.update(Msg::Scrolled(0.0));
        let _ = t.st.update(Msg::Sized(Size::new(1100.0, 100.0)));
        assert_eq!(t.st.at, 0.0, "only once");
    }

    /// The page reports its size each time it is shown, often before the rows asked for are there.
    #[test]
    fn focus_waits_for_its_own_rows() {
        let mut t = test();
        t.story("new", 2, 1);
        let old = t.story("old", 2, 60);
        t.load();
        let _ = t.st.focus_article(old[0]);
        let _ = t.st.update(Msg::Sized(Size::new(1000.0, 100.0)));
        assert_eq!(t.st.notice, None);
        t.settle();
        assert_eq!((t.st.at, &t.st.notice), (t.st.heights()[0], &None));
        // A load that fails must not make a later one jump.
        let _ = t.st.focus_article(old[0]);
        let _ = t.st.update(Msg::Loaded(t.st.run, Err("no disk".into())));
        t.load();
        assert_eq!(t.st.at, 0.0);
    }

    /// A list that fits never says that it was scrolled, so an old position must not hide rows.
    #[test]
    fn a_list_that_fits_shows_all_its_rows() {
        let mut t = test();
        t.story("a", 2, 1);
        let b = t.story("b", 2, 2);
        t.load();
        assert_eq!(t.st.in_sight(&t.st.heights()), 0..2);
        t.st.at = 5_000.0;
        assert_eq!(t.st.in_sight(&t.st.heights()), 0..2, "past the end");
        let _ = t.st.update(Msg::Sized(Size::new(1000.0, 900.0)));
        t.focus(b[0]);
        assert_eq!((t.st.at, t.st.in_sight(&t.st.heights())), (0.0, 0..2));
        for i in 0..8 {
            t.story(&format!("c{i}"), 2, 3 + i);
        }
        t.load();
        t.st.at = 5_000.0;
        let seen = t.st.in_sight(&t.st.heights());
        assert!(seen.start < 5 && seen.end == 10, "a full page of them: {seen:?}");
    }

    #[test]
    fn focus_on_a_loosely_linked_article() {
        let mut t = test();
        t.story("new", 2, 1);
        let old = t.story("old", 2, 60);
        let lone = t.add("lone", 61, &[]);
        t.link(old[0], lone, RelationshipKind::Related);
        t.focus(lone);
        assert_eq!((t.st.at, &t.st.notice), (t.st.heights()[0], &None));
    }

    #[test]
    fn focus_on_an_unlinked_article() {
        let mut t = test();
        let a = t.story("a", 2, 1);
        let lone = t.add("lone", 1, &[]);
        t.focus(lone);
        assert_eq!((t.rows(), t.st.notice.as_deref()), (vec![a[0]], Some(NOT_LINKED)));
        t.load();
        assert_eq!(t.st.notice, None, "it goes when the page is opened again");
    }

    #[test]
    fn a_related_line_goes_to_its_story() {
        let mut t = test();
        let (new, old) = (t.story("new", 2, 1), t.story("old", 2, 60));
        t.link(new[0], old[1], RelationshipKind::Related);
        t.load();
        assert_eq!(t.rows(), [new[0]]);
        t.act(Msg::GoTo(old[1]));
        assert_eq!((t.rows(), t.st.days, t.st.marked), (vec![new[0], old[0]], Days::All, Some(old[1])));
        // A story that is on the page already is no reason to drop the filters.
        t.act(Msg::Period(Days::Year));
        t.act(Msg::GoTo(old[1]));
        assert_eq!((t.st.days, t.st.at), (Days::Year, t.st.heights()[0]));
    }

    #[test]
    fn a_deleted_category_resets_to_all() {
        let mut t = test();
        let politics = t.store(|s| s.create_category("Politics").unwrap());
        let a = t.story("a", 2, 1);
        t.act(Msg::Category(Choice(Some(politics), "Politics".into())));
        assert!(t.rows().is_empty());
        t.store(|s| s.delete_category(politics).unwrap());
        t.load();
        assert_eq!((t.st.category, t.rows()), (None, vec![a[0]]));
    }

    #[test]
    fn an_opened_story_lists_its_other_links() {
        let mut t = test();
        let a = t.story("a", 3, 1);
        let far = t.link(a[0], a[2], RelationshipKind::Related);
        t.load();
        assert_eq!(t.st.rows[0].others.iter().map(|i| t.st.rows[0].story.links[*i].id).collect::<Vec<_>>(), [far]);
        assert_eq!((t.st.shape(&t.st.rows[0]).cards, t.st.shape(&t.st.rows[0]).text_lines), (3, 0));
        t.act(Msg::Toggle(a[0]));
        assert_eq!(t.st.shape(&t.st.rows[0]).text_lines, 1);
    }

    impl Test {
        /// Presses Correct or Wrong, and answers as the task does.
        fn decide(&mut self, id: i64, status: Status) {
            let _ = self.st.update(Msg::Decide(id, status));
            let answer = self.store(|s| s.decide_review(ReviewTarget::Relationship(id), status));
            self.act(Msg::Decided(status, answer.map_err(|e| e.to_string())));
        }

        fn undo(&mut self) {
            let undo = self.st.done.as_ref().unwrap().1.clone();
            let _ = self.st.update(Msg::Undo);
            let answer = self.store(|s| s.undo_review(&undo)).map_err(|e| e.to_string());
            self.act(Msg::Undone(answer));
        }

        fn said(&self) -> Option<&str> {
            self.st.done.as_ref().map(|d| d.0.as_str())
        }

        fn reasons(&self) -> Vec<i64> {
            self.st.rows.iter().flat_map(|r| self.st.reasons(r)).map(|l| l.id).collect()
        }
    }

    #[test]
    fn the_reason_lists_every_link_of_the_pair() {
        let mut t = test();
        let (a, b) = (t.add("a", 2, &[]), t.add("b", 1, &[]));
        let loose = t.link(a, b, RelationshipKind::Related);
        let strong = t.link(a, b, RelationshipKind::SameEvent);
        t.load();
        let why = Why { story: a, links: vec![strong, loose] };
        t.act(Msg::Why(why.clone()));
        assert_eq!(t.reasons(), [strong, loose]);
        assert!(t.st.shape(&t.st.rows[0]).reason);
        t.decide(strong, Status::Rejected);
        assert_eq!(t.reasons(), [loose], "the other link still joins them");
        t.act(Msg::Why(why));
        assert!(t.reasons().is_empty() && !t.st.shape(&t.st.rows[0]).reason, "a second click closes it");
    }

    #[test]
    fn a_related_line_has_its_reason_in_one_row() {
        let mut t = test();
        let (new, old) = (t.story("new", 2, 1), t.story("old", 2, 5));
        let id = t.link(new[0], old[0], RelationshipKind::Related);
        t.load();
        t.act(Msg::Why(Why { story: old[0], links: vec![id] }));
        assert_eq!(t.reasons(), [id]);
        assert!(!t.st.shape(&t.st.rows[0]).reason && t.st.shape(&t.st.rows[1]).reason);
    }

    #[test]
    fn wrong_splits_and_undo_brings_back() {
        let mut t = test();
        let a = t.story("a", 2, 1);
        let b = t.story("b", 2, 2);
        t.load();
        let id = t.st.rows[1].story.links[0].id;
        t.act(Msg::Scrolled(30.0));
        t.act(Msg::Why(Why { story: b[0], links: vec![id] }));
        t.decide(id, Status::Rejected);
        assert_eq!((t.rows(), t.said(), t.st.at), (vec![a[0]], Some("Link marked wrong."), 30.0));
        t.undo();
        assert_eq!((t.rows(), t.said()), (vec![a[0], b[0]], Some("Undone.")));
        assert_eq!(t.reasons(), [id], "the reason is open again");
    }

    #[test]
    fn undo_stays_when_no_story_is_left() {
        let mut t = test();
        let a = t.story("a", 2, 1);
        t.load();
        t.decide(t.st.rows[0].story.links[0].id, Status::Rejected);
        assert!(t.rows().is_empty());
        t.undo();
        assert_eq!(t.rows(), [a[0]]);
    }

    #[test]
    fn correct_makes_the_line_solid() {
        let mut t = test();
        let a = t.story("a", 2, 1);
        t.load();
        let id = t.st.rows[0].story.links[0].id;
        t.act(Msg::Why(Why { story: a[0], links: vec![id] }));
        t.decide(id, Status::Confirmed);
        assert_eq!(t.st.rows[0].story.links[0].status, Status::Confirmed);
        assert_eq!((t.reasons(), t.said()), (vec![id], Some("Link marked correct.")));
    }

    #[test]
    fn a_second_click_keeps_undo() {
        let mut t = test();
        t.story("a", 2, 1);
        t.load();
        let id = t.st.rows[0].story.links[0].id;
        t.decide(id, Status::Confirmed);
        t.decide(id, Status::Confirmed);
        t.undo();
        assert_eq!(t.st.rows[0].story.links[0].status, Status::Suggested);
    }

    /// The reload moves the next link under the pointer.
    #[test]
    fn a_double_click_does_not_decide_on_the_next_link() {
        let mut t = test();
        let (a, b) = (t.add("a", 2, &[]), t.add("b", 1, &[]));
        let (first, next) = (t.link(a, b, RelationshipKind::SameEvent), t.link(a, b, RelationshipKind::Related));
        t.load();
        t.decide(first, Status::Rejected);
        assert_eq!(t.st.update(Msg::Decide(next, Status::Rejected)).units(), 0);
        t.st.decided = None; // Some time later.
        assert_eq!(t.st.update(Msg::Decide(next, Status::Rejected)).units(), 1);
    }

    #[test]
    fn a_failed_decision_shows_its_error() {
        let mut t = test();
        let a = t.story("a", 2, 1);
        t.load();
        let _ = t.st.update(Msg::Decided(Status::Rejected, Err("locked".into())));
        assert_eq!((t.st.error.as_deref(), t.said(), t.rows()), (Some("locked"), None, vec![a[0]]));
    }
}
