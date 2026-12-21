//! Timeline: how much news each category got, and when. The headlines of a
//! clicked square show beside the grid.

use std::collections::HashSet;

use iced::widget::canvas::Cache;
use iced::widget::{
    Space, canvas as canvas_widget, column, container, operation, pick_list, row, rule, scrollable, text, text_input,
    tooltip,
};
use iced::{Center, Element, Fill, Task as Cmd};
use jiff::civil::Date;
use jiff::tz::TimeZone;
use juttusihti_core::ArticleId;
use juttusihti_core::store::Store;
use juttusihti_core::timeline::{GridRow, SquareArticle, SquareList, TimelineFilter, TimelineGrid, TimelineRow};
use juttusihti_core::timeline_period::{Period, PeriodKind, shift};

use crate::db::Db;
use crate::feeds_menu::shorten;
use crate::format;
use crate::icons::Icon;
use crate::style::{self, SIZE_BODY, SIZE_SMALL, SPACE};
use crate::timeline_grid::{Grid, Header, Hover, Mark, height, lines};

const HEADER_HEIGHT: f32 = 24.0;
const GRID_ID: &str = "timeline-grid";
pub(crate) const PANEL_ID: &str = "timeline-panel";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice(pub Option<i64>, pub String);

impl std::fmt::Display for Choice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.1)
    }
}

/// A loaded grid with what it was loaded for.
#[derive(Debug, Clone)]
pub struct Shown {
    filter: TimelineFilter,
    pub period: Period,
    pub grid: TimelineGrid,
    has_categories: bool,
}

#[derive(Debug, Clone)]
pub enum Msg {
    Kind(PeriodKind),
    Shift(i32),
    Today,
    Query(String),
    Submit,
    Label(Choice),
    Source(Choice),
    OnlyLinked(bool),
    ClearFilters,
    ToggleGroup(TimelineRow),
    Hover(Option<Hover>),
    /// How far down the grid is scrolled.
    GridScrolled(f32),
    PanelScrolled(f32),
    Select(Mark, usize),
    Deselect,
    OpenStory(ArticleId),
    CloseStory,
    // The number tells the answer to the newest request from a late one.
    Loaded(u64, Result<Box<Shown>, String>),
    SquareLoaded(u64, Result<SquareList, String>),
    StoryLoaded(u64, Result<Vec<SquareArticle>, String>),
    ShowInReader,
    ListFound(u64, String, Result<Vec<ArticleId>, String>),
    /// Handled by the app.
    OpenArticle(ArticleId),
    /// Handled by the app: what the reading list's chip says, and its articles.
    ShowList(String, Vec<ArticleId>),
    /// Handled by the app.
    OpenOrganise,
}

/// The selected square. Its dates find it again after a reload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Selected {
    pub mark: Mark,
    pub slot: usize,
    dates: (i64, i64),
}

pub struct State {
    db: Db,
    kind: PeriodKind,
    /// The last day shown; None is today, also after midnight.
    last: Option<Date>,
    /// The text being typed; applied on Enter or with the next change of period or filter.
    query: String,
    filter: TimelineFilter,
    open: HashSet<TimelineRow>,
    shown: Option<Shown>,
    pub(crate) selected: Option<Selected>,
    pub(crate) list: Option<SquareList>,
    pub(crate) story: Option<Vec<SquareArticle>>,
    pub(crate) list_error: Option<String>,
    /// Why a story or the reading list did not open.
    pub(crate) open_error: Option<String>,
    hover: Option<Hover>,
    error: Option<String>,
    /// Where the grid and the panel are scrolled to, to return there after reading an article.
    grid_at: f32,
    panel_at: f32,
    /// Where the panel was before a story took its place.
    before_story: f32,
    cache: Cache,
    header_cache: Cache,
    grid_run: u64,
    list_run: u64,
    story_run: u64,
    /// The article whose story is asked for or open.
    story_of: Option<ArticleId>,
    find_run: u64,
}

fn today() -> Date {
    jiff::ZonedDateTime::now().date()
}

fn scroll_to(id: &'static str, y: f32) -> Cmd<Msg> {
    operation::scroll_to(id, operation::AbsoluteOffset { x: 0.0, y })
}

fn load_grid(
    s: &Store,
    filter: TimelineFilter,
    kind: PeriodKind,
    last: Option<Date>,
) -> juttusihti_core::Result<Shown> {
    let period = Period::ending(kind, last.unwrap_or_else(today), &TimeZone::system())?;
    let grid = s.timeline_grid(&filter, &period)?;
    Ok(Shown { has_categories: !s.categories()?.is_empty(), filter, period, grid })
}

/// "Talous · 12" for each choice, after the one that picks all.
fn choices(all: &str, found: &[(i64, String, u64)]) -> Vec<Choice> {
    let mut out = vec![Choice(None, all.to_string())];
    out.extend(found.iter().map(|(id, name, n)| Choice(Some(*id), format!("{} · {n}", shorten(name, 40)))));
    out
}

pub fn article_count(n: u64) -> String {
    if n == 1 { "1 article".into() } else { format!("{n} articles") }
}

impl Shown {
    fn row(&self, row: TimelineRow) -> Option<&GridRow> {
        self.grid.rows.iter().flat_map(|r| std::iter::once(r).chain(&r.children)).find(|r| r.row == row)
    }

    /// How many articles (or events) a square has.
    fn count(&self, mark: Mark, slot: usize) -> u64 {
        match mark {
            Mark::Row(row) => self.row(row).and_then(|r| r.counts.get(slot)).copied().unwrap_or(0),
            Mark::Events => self.grid.events.iter().filter(|e| e.slots.contains(&slot)).count() as u64,
        }
    }

    /// "Politics · 19.12."
    fn square_name(&self, mark: Mark, slot: usize) -> String {
        let name = match mark {
            Mark::Row(row) => self.row(row).map_or("", |r| r.name.as_str()),
            Mark::Events => "Events",
        };
        format!("{name} · {}", format::square_date(&self.period, slot))
    }

    /// "Politics · 19.12. · 18 articles"
    pub fn square_title(&self, mark: Mark, slot: usize) -> String {
        let n = self.count(mark, slot);
        let count = match mark {
            Mark::Row(_) => article_count(n),
            Mark::Events if n == 1 => "1 event".into(),
            Mark::Events => format!("{n} events"),
        };
        format!("{} · {count}", self.square_name(mark, slot))
    }
}

impl State {
    pub fn new(db: Db) -> Self {
        Self {
            db,
            kind: PeriodKind::Month,
            last: None,
            query: String::new(),
            filter: TimelineFilter::default(),
            open: HashSet::new(),
            shown: None,
            selected: None,
            list: None,
            story: None,
            list_error: None,
            open_error: None,
            hover: None,
            error: None,
            grid_at: 0.0,
            panel_at: 0.0,
            before_story: 0.0,
            cache: Cache::new(),
            header_cache: Cache::new(),
            grid_run: 0,
            list_run: 0,
            story_run: 0,
            story_of: None,
            find_run: 0,
        }
    }

    #[cfg(test)]
    pub fn select_something(&mut self) {
        self.selected = Some(Selected { mark: Mark::Row(TimelineRow::All), slot: 0, dates: (0, 0) });
    }

    #[cfg(test)]
    pub fn loads(&self) -> u64 {
        self.grid_run
    }

    pub fn has_selection(&self) -> bool {
        self.selected.is_some()
    }

    /// Loads the timeline as its screen opens, back where it was scrolled to.
    pub fn show(&mut self) -> Cmd<Msg> {
        // The theme may have changed on another screen.
        self.cache.clear();
        self.header_cache.clear();
        // Read now: the new widgets report that they are at the top before they are scrolled.
        let (grid, panel) = (scroll_to(GRID_ID, self.grid_at), scroll_to(PANEL_ID, self.panel_at));
        Cmd::batch([self.load(), grid, panel])
    }

    /// Loads with the text in the box, submitted or not: a filter on anything else would not show.
    fn load_with_text(&mut self) -> Cmd<Msg> {
        self.filter.text = self.query.trim().to_string();
        self.load()
    }

    fn scroll_panel(&mut self, y: f32) -> Cmd<Msg> {
        self.panel_at = y;
        scroll_to(PANEL_ID, y)
    }

    /// Whether the selected square's headlines are still on their way.
    pub(crate) fn waiting(&self) -> bool {
        self.list.is_none() && self.list_error.is_none()
    }

    pub fn load(&mut self) -> Cmd<Msg> {
        self.grid_run += 1;
        let (db, run) = (self.db.clone(), self.grid_run);
        let (filter, kind, last) = (self.filter.clone(), self.kind, self.last);
        Cmd::perform(async move { db.call(move |s| load_grid(s, filter, kind, last).map(Box::new)).await }, move |r| {
            Msg::Loaded(run, r)
        })
    }

    /// What the selected square's list is asked with: the filter and period of the grid on screen,
    /// not those of a load that is still running or failed.
    fn square_query(&self) -> Option<(TimelineFilter, Period, TimelineRow, usize)> {
        let (shown, selected) = (self.shown.as_ref()?, self.selected?);
        let Mark::Row(row) = selected.mark else { return None };
        Some((shown.filter.clone(), shown.period.clone(), row, selected.slot))
    }

    fn load_square(&mut self) -> Cmd<Msg> {
        self.list_run += 1;
        self.list_error = None;
        let Some((filter, period, row, slot)) = self.square_query() else { return Cmd::none() };
        let (db, run) = (self.db.clone(), self.list_run);
        Cmd::perform(async move { db.call(move |s| s.timeline_square(&filter, &period, row, slot)).await }, move |r| {
            Msg::SquareLoaded(run, r)
        })
    }

    /// Asks for the story of `story_of`.
    fn load_story(&mut self) -> Cmd<Msg> {
        self.story_run += 1;
        let Some(id) = self.story_of else { return Cmd::none() };
        let (db, run) = (self.db.clone(), self.story_run);
        Cmd::perform(async move { db.call(move |s| s.timeline_story(id)).await }, move |r| Msg::StoryLoaded(run, r))
    }

    fn close_story(&mut self) {
        self.story = None;
        self.story_of = None;
        self.open_error = None;
        self.story_run += 1;
    }

    fn deselect(&mut self) {
        self.selected = None;
        self.list = None;
        self.list_error = None;
        self.list_run += 1;
        self.find_run += 1;
        self.close_story();
        self.cache.clear();
    }

    fn grid_loaded(&mut self, shown: Shown) -> Cmd<Msg> {
        self.error = None;
        self.hover = None;
        self.cache.clear();
        self.header_cache.clear();
        // A label or feed deleted elsewhere would leave an empty grid with no filter in sight.
        let gone = |id: Option<i64>, found: &[(i64, String, u64)]| id.is_some_and(|id| found.iter().all(|c| c.0 != id));
        let (label_gone, feed_gone) =
            (gone(self.filter.label, &shown.grid.labels), gone(self.filter.feed, &shown.grid.feeds));
        if label_gone || feed_gone {
            self.filter.label = self.filter.label.filter(|_| !label_gone);
            self.filter.feed = self.filter.feed.filter(|_| !feed_gone);
            return self.load();
        }
        let kept = self.selected.and_then(|s| {
            let slot = shown.period.edges.windows(2).position(|w| (w[0], w[1]) == s.dates)?;
            (shown.count(s.mark, slot) > 0).then_some(Selected { slot, ..s })
        });
        self.shown = Some(shown);
        match (self.selected, kept) {
            (None, _) => Cmd::none(),
            (Some(_), None) => {
                self.deselect();
                Cmd::none()
            }
            (Some(_), Some(_)) => {
                self.selected = kept;
                let story = if self.story.is_some() { self.load_story() } else { Cmd::none() };
                Cmd::batch([self.load_square(), story])
            }
        }
    }

    pub fn update(&mut self, msg: Msg) -> Cmd<Msg> {
        match msg {
            Msg::Kind(kind) => {
                self.kind = kind;
                return self.load_with_text();
            }
            Msg::Shift(by) => {
                let Ok(last) = shift(self.kind, self.last.unwrap_or_else(today), by) else { return Cmd::none() };
                // Midnight and months of different lengths leave a step back to today a little short.
                let short = today().since(last).map_or(0, |s| s.get_days());
                let is_today = last == today() || (by > 0 && (1..=3).contains(&short));
                self.last = (!is_today).then_some(last);
                return self.load_with_text();
            }
            Msg::Today => {
                self.last = None;
                return self.load_with_text();
            }
            Msg::Query(q) => self.query = q,
            Msg::Submit => return self.load_with_text(),
            Msg::Label(Choice(id, _)) => {
                self.filter.label = id;
                return self.load_with_text();
            }
            Msg::Source(Choice(id, _)) => {
                self.filter.feed = id;
                return self.load_with_text();
            }
            Msg::OnlyLinked(on) => {
                self.filter.linked = on;
                return self.load_with_text();
            }
            Msg::ClearFilters => {
                self.query.clear();
                self.filter = TimelineFilter::default();
                return self.load();
            }
            Msg::ToggleGroup(row) => {
                if !self.open.remove(&row) {
                    self.open.insert(row);
                }
                self.cache.clear();
            }
            Msg::Hover(h) => self.hover = h,
            Msg::GridScrolled(y) => self.grid_at = y,
            Msg::PanelScrolled(y) => self.panel_at = y,
            Msg::Select(mark, slot) => {
                let same = self.selected.is_some_and(|s| (s.mark, s.slot) == (mark, slot));
                self.deselect();
                let Some(shown) = self.shown.as_ref().filter(|s| !same && slot < s.period.slots()) else {
                    return Cmd::none();
                };
                let dates = (shown.period.edges[slot], shown.period.edges[slot + 1]);
                self.selected = Some(Selected { mark, slot, dates });
                return Cmd::batch([self.load_square(), self.scroll_panel(0.0)]);
            }
            Msg::Deselect => self.deselect(),
            Msg::OpenStory(id) => {
                self.story_of = Some(id);
                self.open_error = None;
                return self.load_story();
            }
            Msg::CloseStory => {
                self.close_story();
                return self.scroll_panel(self.before_story);
            }
            Msg::Loaded(run, r) if run == self.grid_run => match r {
                Ok(shown) => return self.grid_loaded(*shown),
                Err(e) => self.error = Some(e),
            },
            Msg::SquareLoaded(run, r) if run == self.list_run => match r {
                Ok(list) => {
                    self.list = Some(list);
                    self.list_error = None;
                }
                Err(e) => self.list_error = Some(e),
            },
            Msg::StoryLoaded(run, r) if run == self.story_run => match r {
                // Loaded again: its links may have been marked wrong elsewhere.
                Ok(story) if self.story.is_some() => {
                    if story.len() < 2 {
                        return self.update(Msg::CloseStory);
                    }
                    self.story = Some(story);
                }
                Ok(story) => {
                    self.before_story = self.panel_at;
                    self.story = Some(story);
                    return self.scroll_panel(0.0);
                }
                Err(e) => self.open_error = Some(e),
            },
            Msg::ShowInReader => {
                let (Some(shown), Some(selected)) = (&self.shown, self.selected) else { return Cmd::none() };
                let Some((filter, period, row, slot)) = self.square_query() else { return Cmd::none() };
                let name = shown.square_name(selected.mark, slot);
                self.find_run += 1;
                self.open_error = None;
                let (db, run) = (self.db.clone(), self.find_run);
                return Cmd::perform(
                    async move { db.call(move |s| s.timeline_square_ids(&filter, &period, row, slot)).await },
                    move |r| Msg::ListFound(run, name.clone(), r),
                );
            }
            Msg::ListFound(run, name, r) if run == self.find_run => match r {
                // To the reading list, no articles would mean no filter: show what is there now.
                Ok(ids) if ids.is_empty() => return self.load(),
                Ok(ids) => return Cmd::done(Msg::ShowList(name, ids)),
                Err(e) => self.open_error = Some(e),
            },
            Msg::Loaded(..) | Msg::SquareLoaded(..) | Msg::StoryLoaded(..) | Msg::ListFound(..) => {}
            Msg::OpenArticle(_) | Msg::ShowList(..) | Msg::OpenOrganise => {}
        }
        Cmd::none()
    }

    fn view_controls(&self) -> Element<'_, Msg> {
        let grid = self.shown.as_ref().map(|s| &s.grid);
        let labels = choices("All labels", grid.map_or(&[], |g| g.labels.as_slice()));
        let sources = choices("All sources", grid.map_or(&[], |g| g.feeds.as_slice()));
        let sel_label = labels.iter().find(|c| c.0 == self.filter.label).cloned();
        let sel_source = sources.iter().find(|c| c.0 == self.filter.feed).cloned();
        let kinds = [
            (PeriodKind::Week, "Week"),
            (PeriodKind::Month, "Month"),
            (PeriodKind::Quarter, "Quarter"),
            (PeriodKind::Year, "Year"),
        ];
        let dates = self.shown.as_ref().map(|s| format::period_dates(&s.period)).unwrap_or_default();
        column![
            row![style::title("Timeline"), style::note(dates)].spacing(SPACE[2]).align_y(Center),
            row![
                style::icon_button(Icon::ChevronLeft, "Earlier", SIZE_BODY, Some(Msg::Shift(-1))),
                style::segmented(kinds, self.kind, Msg::Kind),
                style::icon_button(Icon::ChevronRight, "Later", SIZE_BODY, Some(Msg::Shift(1))),
                style::quiet_button(None, "Today", style::quiet, Some(Msg::Today)),
                pick_list(labels, sel_label, Msg::Label)
                    .style(style::pick_list)
                    .menu_style(style::menu)
                    .text_size(SIZE_SMALL),
                pick_list(sources, sel_source, Msg::Source)
                    .style(style::pick_list)
                    .menu_style(style::menu)
                    .text_size(SIZE_SMALL),
                text_input("Filter by search query", &self.query)
                    .style(style::text_input)
                    .on_input(Msg::Query)
                    .on_submit(Msg::Submit)
                    .size(SIZE_SMALL)
                    .padding(SPACE[1])
                    .width(200),
                style::check(self.filter.linked, "Only linked stories").on_toggle(Msg::OnlyLinked),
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

    fn view_grid<'a>(&'a self, shown: &'a Shown) -> Element<'a, Msg> {
        if shown.grid.rows.is_empty() {
            let clear = (self.filter != TimelineFilter::default())
                .then(|| style::quiet_button(None, "Clear filters", style::quiet, Some(Msg::ClearFilters)));
            let empty = column![style::note("No news in this period")].push(clear).spacing(SPACE[1]).align_x(Center);
            return container(empty).center(Fill).into();
        }
        let line_count = lines(&shown.grid, &self.open).len();
        let grid = Grid {
            grid: &shown.grid,
            slots: shown.period.slots(),
            open: &self.open,
            selected: self.selected.map(|s| (s.mark, s.slot)),
            hover: self.hover,
            cache: &self.cache,
        };
        let grid = scrollable(canvas_widget(grid).width(Fill).height(height(line_count)))
            .id(GRID_ID)
            .on_scroll(|v| Msg::GridScrolled(v.absolute_offset().y))
            .width(Fill)
            .height(Fill);
        // The tooltip stays in place, empty, when nothing is hovered: taking it out would reset
        // the scroll position.
        let tip: Element<'_, Msg> = match self.hover {
            Some(Hover::Name(row)) => match shown.row(row) {
                Some(r) => style::tip(format!("{} · {}", r.name, article_count(r.total))),
                None => Space::new().into(),
            },
            Some(Hover::Square(mark, slot)) => style::tip(shown.square_title(mark, slot)),
            None => Space::new().into(),
        };
        column![
            canvas_widget(Header { period: &shown.period, cache: &self.header_cache })
                .width(Fill)
                .height(HEADER_HEIGHT),
            tooltip(grid, tip, tooltip::Position::FollowCursor).gap(SPACE[1]),
        ]
        .width(Fill)
        .into()
    }

    pub fn view(&self) -> Element<'_, Msg> {
        // Lines that come and go keep an empty place: the grid would lose its scroll position if it
        // moved among its siblings.
        let error: Element<'_, Msg> = match &self.error {
            Some(e) => container(text(e).size(SIZE_SMALL).style(style::danger)).padding([SPACE[0], SPACE[3]]).into(),
            None => Space::new().into(),
        };
        let col = column![self.view_controls(), error].height(Fill);
        let Some(shown) = &self.shown else {
            return col.push(container(style::note("Loading…")).center(Fill)).into();
        };
        let hint: Element<'_, Msg> = if shown.has_categories {
            Space::new().into()
        } else {
            let hint = row![
                style::note("Your news has no categories yet."),
                style::quiet_button(None, "Organise…", style::quiet, Some(Msg::OpenOrganise)),
            ]
            .spacing(SPACE[1])
            .align_y(Center);
            container(hint).padding([SPACE[0], SPACE[3]]).into()
        };
        let grid = container(self.view_grid(shown)).padding([0.0, SPACE[2]]);
        col.push(hint)
            .push(rule::horizontal(1))
            .push(row![grid, rule::vertical(1), self.view_panel(shown)].height(Fill))
            .into()
    }
}

#[cfg(test)]
mod tests {
    use juttusihti_core::store::Store;
    use juttusihti_core::{NewArticle, NewFeed, NewTerm, Origin, RelationshipKind};

    use super::*;
    use crate::timeline_grid::Mark;

    const DAY: i64 = 86_400;

    struct Test {
        st: State,
        ids: Vec<ArticleId>,
        politics: i64,
        feed: i64,
    }

    /// Politics today, Politics and Crime yesterday, no category yesterday; the first two are linked.
    fn test() -> Test {
        let mut s = Store::open_in_memory().unwrap();
        let feed = s
            .add_feed(&NewFeed { url: "https://f.example/rss".into(), title: "Yle".into(), ..Default::default() })
            .unwrap();
        let news = s.create_group("News").unwrap();
        let politics = s.create_category("Politics").unwrap();
        let crime = s.create_category("Crime").unwrap();
        s.move_category(politics, Some(news), 0).unwrap();
        s.move_category(crime, Some(news), 1).unwrap();
        let today_start = Period::ending(PeriodKind::Week, today(), &TimeZone::system()).unwrap().edges[6] + 1;
        let entry = |guid: &str, at: i64, terms: &[&str]| NewArticle {
            guid: guid.into(),
            url: Some(format!("https://f.example/{guid}")),
            title: format!("Story {guid}"),
            summary: None,
            content: None,
            author: None,
            published_at: Some(at),
            terms: terms.iter().map(|t| NewTerm { name: t.to_string(), scheme: String::new() }).collect(),
        };
        let articles = [
            entry("a", today_start, &["Politics"]),
            entry("b", today_start - DAY / 2, &["Politics", "Crime"]),
            entry("c", today_start - DAY / 2, &[]),
        ];
        s.ingest(feed, &articles).unwrap();
        let ids: Vec<i64> = ["a", "b", "c"]
            .iter()
            .map(|g| s.conn().query_row("SELECT id FROM articles WHERE guid = ?1", [g], |r| r.get(0)).unwrap())
            .collect();
        s.relate(ids[0], ids[1], RelationshipKind::Related, Origin::Ai, None, None, None).unwrap();
        let mut t = Test { st: State::new(Db::new(s)), ids, politics, feed };
        t.settle();
        t
    }

    impl Test {
        fn store<T>(&self, f: impl FnOnce(&mut Store) -> T) -> T {
            f(&mut self.st.db.shared().lock().unwrap())
        }

        /// Runs the newest load of the grid, then of the selected square, as their tasks do.
        fn settle(&mut self) {
            for _ in 0..2 {
                let (filter, kind, last) = (self.st.filter.clone(), self.st.kind, self.st.last);
                let grid = self.store(|s| load_grid(s, filter, kind, last)).map(Box::new).map_err(|e| e.to_string());
                let _ = self.st.update(Msg::Loaded(self.st.grid_run, grid));
            }
            if let Some((filter, period, row, slot)) = self.st.square_query() {
                let list = self.store(|s| s.timeline_square(&filter, &period, row, slot)).map_err(|e| e.to_string());
                let _ = self.st.update(Msg::SquareLoaded(self.st.list_run, list));
            }
        }

        fn act(&mut self, msg: Msg) {
            let _ = self.st.update(msg);
            self.settle();
        }

        /// Selects today's square of Politics.
        fn select_politics(&mut self) {
            let slot = self.st.shown.as_ref().unwrap().period.slots() - 1;
            self.act(Msg::Select(Mark::Row(TimelineRow::Category(self.politics)), slot));
            assert_eq!(self.listed(), [self.ids[0]]);
        }

        fn listed(&self) -> Vec<ArticleId> {
            self.st.list.iter().flat_map(|l| &l.items).map(|a| a.id).collect()
        }

        fn total(&self) -> u64 {
            self.st.shown.as_ref().unwrap().grid.rows.first().map_or(0, |r| r.total)
        }
    }

    #[test]
    fn late_results_are_ignored() {
        let mut t = test();
        let _ = t.st.load();
        t.select_politics();
        let (grid_run, list_run, story_run) = (t.st.grid_run, t.st.list_run, t.st.story_run);
        let _ = t.st.update(Msg::Loaded(grid_run - 1, Err("late".into())));
        let _ = t.st.update(Msg::SquareLoaded(list_run - 1, Ok(SquareList::default())));
        let _ = t.st.update(Msg::OpenStory(t.ids[0]));
        let _ = t.st.update(Msg::StoryLoaded(story_run, Ok(vec![])));
        assert_eq!(t.st.error, None);
        assert_eq!(t.listed(), [t.ids[0]]);
        assert!(t.st.story.is_none());
    }

    #[test]
    fn a_square_survives_a_reload() {
        let mut t = test();
        t.select_politics();
        let _ = t.st.load();
        t.settle();
        assert!(t.st.has_selection());
        assert_eq!(t.listed(), [t.ids[0]]);
        // Today's square is in Week too, at another position.
        t.act(Msg::Kind(PeriodKind::Week));
        assert!(t.st.has_selection());
        assert_eq!(t.listed(), [t.ids[0]]);
    }

    #[test]
    fn a_square_that_is_gone_clears() {
        let mut t = test();
        t.select_politics();
        t.act(Msg::Kind(PeriodKind::Year));
        assert!(!t.st.has_selection(), "a month is not the same square");
        t.act(Msg::Kind(PeriodKind::Month));
        t.select_politics();
        t.act(Msg::Query("title:c".into()));
        assert!(t.st.has_selection(), "typing changes nothing");
        t.act(Msg::Submit);
        assert!(!t.st.has_selection(), "no news under the filter");
        t.act(Msg::ClearFilters);
        t.select_politics();
        let politics = t.politics;
        t.store(|s| s.delete_category(politics)).unwrap();
        let _ = t.st.load();
        t.settle();
        assert!(!t.st.has_selection(), "the category is gone");
        assert_eq!((t.listed().len(), &t.st.error), (0, &None));
    }

    #[test]
    fn typed_text_applies_with_the_next_choice() {
        let mut t = test();
        t.act(Msg::Query(" title:c ".into()));
        assert_eq!(t.total(), 3, "not while typing");
        t.act(Msg::Source(Choice(None, String::new())));
        assert_eq!((t.st.filter.text.as_str(), t.total()), ("title:c", 1));
        let choices = [
            Msg::Kind(PeriodKind::Month),
            Msg::Shift(0),
            Msg::Today,
            Msg::Label(Choice(None, String::new())),
            Msg::Source(Choice(None, String::new())),
            Msg::OnlyLinked(false),
        ];
        for msg in choices {
            t.act(Msg::Query("title:c".into()));
            t.act(Msg::Submit);
            t.act(Msg::Query(String::new()));
            t.act(msg.clone());
            assert_eq!((t.st.filter.text.as_str(), t.total()), ("", 3), "{msg:?}");
        }
    }

    #[test]
    fn a_new_list_starts_at_its_top() {
        let mut t = test();
        t.select_politics();
        t.act(Msg::PanelScrolled(500.0));
        let slot = t.st.shown.as_ref().unwrap().period.slots() - 1;
        let to_top = t.st.update(Msg::Select(Mark::Row(TimelineRow::All), slot));
        assert_eq!((t.st.panel_at, to_top.units()), (0.0, 2), "loads the list and scrolls up");
    }

    #[test]
    fn back_from_a_story_returns_to_the_same_headline() {
        let mut t = test();
        t.select_politics();
        t.act(Msg::PanelScrolled(500.0));
        let _ = t.st.update(Msg::OpenStory(t.ids[0]));
        assert_eq!(t.st.panel_at, 500.0, "the headlines still show");
        let to_top = t.st.update(Msg::StoryLoaded(t.st.story_run, Ok(vec![])));
        assert_eq!((t.st.panel_at, to_top.units()), (0.0, 1));
        t.act(Msg::PanelScrolled(80.0));
        let back = t.st.update(Msg::CloseStory);
        assert_eq!((t.st.panel_at, back.units()), (500.0, 1));
    }

    #[test]
    fn coming_back_to_the_timeline_keeps_its_place() {
        let mut t = test();
        t.act(Msg::GridScrolled(300.0));
        t.act(Msg::PanelScrolled(500.0));
        assert_eq!((t.st.grid_at, t.st.panel_at), (300.0, 500.0));
        assert_eq!(t.st.show().units(), 3, "loads, and scrolls the grid and the panel");
    }

    #[test]
    fn clicking_the_square_again_clears_it() {
        let mut t = test();
        t.select_politics();
        let slot = t.st.shown.as_ref().unwrap().period.slots() - 1;
        t.act(Msg::Select(Mark::Row(TimelineRow::Category(t.politics)), slot));
        assert!(!t.st.has_selection());
        t.select_politics();
        t.act(Msg::Deselect);
        assert!(!t.st.has_selection() && t.st.list.is_none());
    }

    #[test]
    fn closing_a_group_keeps_the_open_list() {
        let mut t = test();
        let group = t.st.shown.as_ref().unwrap().grid.rows[1].row;
        t.act(Msg::ToggleGroup(group));
        assert!(t.st.open.contains(&group));
        t.select_politics();
        t.act(Msg::ToggleGroup(group));
        assert!(!t.st.open.contains(&group));
        assert_eq!(t.listed(), [t.ids[0]]);
    }

    #[test]
    fn an_error_keeps_the_grid_and_its_filter() {
        let mut t = test();
        t.act(Msg::Query("\"abc".into()));
        t.act(Msg::Submit);
        assert!(t.st.error.is_some());
        assert_eq!(t.total(), 3);
        let _ = t.st.view();
        t.select_politics();
    }

    #[test]
    fn a_deleted_label_or_feed_resets_its_filter() {
        let mut t = test();
        let id = t.ids[0];
        let label = t.store(|s| {
            let label = s.create_label("Talous").unwrap();
            s.tag_article(id, label, Origin::Ai, None).unwrap();
            label
        });
        t.act(Msg::Label(Choice(Some(label), "Talous".into())));
        assert_eq!(t.total(), 1);
        t.store(|s| s.delete_label(label)).unwrap();
        let _ = t.st.load();
        t.settle();
        assert_eq!((t.st.filter.label, t.total()), (None, 3));

        t.act(Msg::Source(Choice(Some(t.feed), "Yle".into())));
        assert_eq!(t.st.filter.feed, Some(t.feed));
        t.act(Msg::Source(Choice(Some(9_999), "Gone".into())));
        assert_eq!((t.st.filter.feed, t.total()), (None, 3));
    }

    #[test]
    fn choices_show_counts() {
        let c = choices("All labels", &[(7, "Talous".into(), 12)]);
        assert_eq!(c.iter().map(|c| c.to_string()).collect::<Vec<_>>(), ["All labels", "Talous · 12"]);
        assert_eq!((c[0].0, c[1].0), (None, Some(7)));
    }

    #[test]
    fn a_story_opens_and_goes_back_to_the_square() {
        let mut t = test();
        t.select_politics();
        let id = t.ids[0];
        let _ = t.st.update(Msg::OpenStory(id));
        let story = t.store(|s| s.timeline_story(id)).map_err(|e| e.to_string());
        let _ = t.st.update(Msg::StoryLoaded(t.st.story_run, story));
        assert_eq!(t.st.story.as_ref().unwrap().iter().map(|a| a.id).collect::<Vec<_>>(), [t.ids[1], t.ids[0]]);
        let _ = t.st.view();
        t.act(Msg::CloseStory);
        assert!(t.st.story.is_none());
        assert_eq!(t.listed(), [t.ids[0]]);
    }

    #[test]
    fn an_empty_square_stays_on_the_timeline() {
        let mut t = test();
        t.select_politics();
        let _ = t.st.update(Msg::ShowInReader);
        let (grid_run, find_run) = (t.st.grid_run, t.st.find_run);
        let _ = t.st.update(Msg::ListFound(find_run, "Politics".into(), Ok(vec![1])));
        assert_eq!(t.st.grid_run, grid_run);
        // An empty list would open every article.
        let _ = t.st.update(Msg::ListFound(find_run, "Politics".into(), Ok(vec![])));
        assert_eq!(t.st.grid_run, grid_run + 1, "the grid is loaded again");
        let _ = t.st.update(Msg::ListFound(find_run, "Politics".into(), Err("broken".into())));
        assert_eq!(t.st.open_error.as_deref(), Some("broken"));
    }

    #[test]
    fn a_reload_does_not_lose_the_click_on_show_in_reading_list() {
        let mut t = test();
        t.select_politics();
        let _ = t.st.update(Msg::ShowInReader);
        let run = t.st.find_run;
        let _ = t.st.load();
        t.settle();
        assert_eq!(t.st.update(Msg::ListFound(run, "Politics".into(), Ok(vec![1]))).units(), 1);
        t.act(Msg::Deselect);
        assert_eq!(t.st.update(Msg::ListFound(run, "Politics".into(), Ok(vec![1]))).units(), 0, "no longer wanted");
    }

    #[test]
    fn an_open_story_follows_changes_made_elsewhere() {
        let mut t = test();
        t.select_politics();
        t.act(Msg::PanelScrolled(500.0));
        let id = t.ids[0];
        let story = |t: &Test| t.store(|s| s.timeline_story(id)).map_err(|e| e.to_string());
        let _ = t.st.update(Msg::OpenStory(id));
        let found = story(&t);
        let _ = t.st.update(Msg::StoryLoaded(t.st.story_run, found));
        let _ = t.st.update(Msg::PanelScrolled(80.0));

        let run = t.st.story_run;
        let _ = t.st.load();
        t.settle();
        assert!(t.st.story_run > run, "the story is asked for again");
        let found = story(&t);
        let _ = t.st.update(Msg::StoryLoaded(t.st.story_run, found));
        assert_eq!((t.st.story.as_ref().unwrap().len(), t.st.panel_at), (2, 80.0), "same place in the same story");

        // Its link was marked wrong: no story is left, so back to the square.
        t.store(|s| s.conn().execute("UPDATE article_relationships SET status = 'rejected'", [])).unwrap();
        let found = story(&t);
        let _ = t.st.update(Msg::StoryLoaded(t.st.story_run, found));
        assert!(t.st.story.is_none());
        assert_eq!(t.st.panel_at, 500.0);
    }

    #[test]
    fn a_failed_list_stops_waiting_and_a_story_error_goes_away() {
        let mut t = test();
        let slot = t.st.shown.as_ref().unwrap().period.slots() - 1;
        let _ = t.st.update(Msg::Select(Mark::Row(TimelineRow::All), slot));
        assert!(t.st.waiting());
        let _ = t.st.update(Msg::SquareLoaded(t.st.list_run, Err("broken".into())));
        assert!(!t.st.waiting(), "the error says it, not Loading…");
        let _ = t.st.view();

        t.settle();
        let _ = t.st.update(Msg::OpenStory(t.ids[0]));
        let _ = t.st.update(Msg::StoryLoaded(t.st.story_run, Err("broken".into())));
        assert_eq!(t.st.open_error.as_deref(), Some("broken"));
        let _ = t.st.update(Msg::OpenStory(t.ids[0]));
        assert_eq!(t.st.open_error, None);
    }

    /// iced keeps a widget's scroll position by its place among its siblings.
    #[test]
    fn an_error_does_not_move_the_grid_among_its_siblings() {
        let mut t = test();
        let places = |t: &Test| t.st.view().as_widget().children().len();
        let without = places(&t);
        t.st.error = Some("broken".into());
        assert_eq!(places(&t), without);
        t.st.shown.as_mut().unwrap().has_categories = false;
        assert_eq!(places(&t), without, "nor does the hint about categories");
    }

    #[test]
    fn later_does_not_stop_just_short_of_today() {
        let mut t = test();
        // A week back, and then midnight passed.
        t.st.last = shift(PeriodKind::Week, today().yesterday().unwrap(), -1).ok();
        t.act(Msg::Kind(PeriodKind::Week));
        t.act(Msg::Shift(1));
        assert_eq!(t.st.last, None);
        t.act(Msg::Shift(-1));
        assert!(t.st.last.is_some());
    }

    #[test]
    fn earlier_and_today() {
        let mut t = test();
        t.act(Msg::Shift(-1));
        assert_eq!((t.st.last.is_some(), t.total()), (true, 0));
        t.act(Msg::Shift(1));
        assert_eq!((t.st.last, t.total()), (None, 3), "back on today, so the period follows midnight");
        t.act(Msg::Shift(1));
        assert!(t.st.last.is_some());
        t.act(Msg::Today);
        assert_eq!(t.st.last, None);
    }

    #[test]
    fn the_view_builds_in_every_state() {
        let _ = State::new(Db::new(Store::open_in_memory().unwrap())).view();
        let mut t = test();
        let _ = t.st.view();
        t.select_politics();
        let _ = t.st.view();
        t.act(Msg::Query("nothingmatches".into()));
        t.act(Msg::Submit);
        assert_eq!(t.total(), 0);
        let _ = t.st.view();
        t.act(Msg::ClearFilters);
        let (id, at) = (t.ids[0], t.st.shown.as_ref().unwrap().period.edges[29]);
        t.store(|s| {
            for (title, at) in [("Dated", Some(at)), ("Undated", None)] {
                let e = s.create_event(title, None, at, None, Origin::User).unwrap();
                s.link_event(id, e, Origin::User, None).unwrap();
            }
        });
        let _ = t.st.load();
        t.settle();
        let _ = t.st.view();
        t.act(Msg::Select(Mark::Events, 29));
        assert!(t.st.has_selection());
        let _ = t.st.view();
        let politics = t.politics;
        t.store(|s| {
            let crime = s.categories().unwrap().iter().find(|c| c.name == "Crime").unwrap().id;
            s.delete_category(politics).unwrap();
            s.delete_category(crime).unwrap();
        });
        let _ = t.st.load();
        t.settle();
        assert!(!t.st.shown.as_ref().unwrap().has_categories);
        let _ = t.st.view();
    }
}
