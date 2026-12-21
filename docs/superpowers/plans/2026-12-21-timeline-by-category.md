# Timeline by category Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Replace the timeline's dots per feed with a grid of news counts per category and date, with the headlines of a clicked square beside it.

**Architecture:** `core` gets calendar periods and three read-only queries: the grid with its filter choices, one square's articles, and one story. The app draws the grid on a canvas inside a vertical scrollable, with a fixed date header and a side panel built from widgets. The Map's fixed article list in the reader is made general, so a square can use it too.

**Tech Stack:** Rust 2024, rusqlite (SQLite), jiff, iced 0.14 (canvas). No new dependencies.

**Spec:** `docs/superpowers/specs/2026-12-21-timeline-by-category-design.md`

## Global Constraints

- Windows and Linux, dark and light themes, and the CPU renderer. Colours come from `style::data_colors` and the theme; text sizes from the `SIZE_*` constants; spacing from `SPACE`.
- Everything is local. No network, no migration, no new dependency.
- No article limit on counts. A square's list shows the newest 200 and says so.
- Suggested and confirmed labels, links and events count; rejected ones never do.
- Articles in a hidden category are left out of every row, count and list.
- Month is the default period.
- Speed on the 1M benchmark: Month within 200 ms, Year within 1 s. Report a miss; never cap the data.
- Run the app only on a copy of the database, with input to its own window only. Published screenshots use the demo data only.
- Before each commit: `cargo fmt --all --check` and `cargo clippy --workspace --all-targets -- -D warnings`.

## Review Focus

1. A square's articles are gone by the time **Show in reading list** is pressed: stay on the timeline and reload. An empty id list means "no filter" to `SearchQuery` and would open all news. (Task 5)
2. The picked label or feed was deleted on another screen: the filter resets to All instead of leaving an empty grid with no visible cause. (Task 4)
3. The selected square's category was deleted or merged: the selection clears without an error. (Task 4)
4. An event ends before it starts (AI data): it marks its start square only. (Task 2)
5. A feed gives a publication time in the future: the article is not counted today, and › reaches it. (Task 2)

## Files

| File | Responsibility |
|---|---|
| `crates/core/src/timeline_period.rs` (new) | Calendar periods and their squares |
| `crates/core/src/timeline.rs` (rewritten) | Grid, square and story queries |
| `crates/core/tests/timeline.rs` (new) | Tests for both; the old timeline test in `visual.rs` goes |
| `crates/app/src/timeline_view.rs` (rewritten) | State, messages, controls, layout |
| `crates/app/src/timeline_grid.rs` (new) | Row list, shading, hit testing, canvas drawing |
| `crates/app/src/timeline_panel.rs` (new) | The side panel |
| `crates/app/src/app.rs` | General fixed list, Esc, routing |

---

### Task 1: Calendar periods

**Files:** Create `crates/core/src/timeline_period.rs`; modify `crates/core/src/lib.rs`; test in the new module.

**Interfaces — Produces:**

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeriodKind { Week, Month, Quarter, Year }

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Period {
    pub kind: PeriodKind,
    /// First local day of each square, plus the day after the last one.
    pub days: Vec<jiff::civil::Date>,
    /// The same edges as UTC unix seconds.
    pub edges: Vec<i64>,
}
impl Period {
    pub fn ending(kind: PeriodKind, last: jiff::civil::Date, tz: &jiff::tz::TimeZone) -> Result<Period>;
    pub fn slots(&self) -> usize;                 // edges.len() - 1
    pub fn bounds(&self) -> (i64, i64);           // first and last edge
    pub fn slot_of(&self, at: i64) -> Option<usize>;
}
/// `last` moved by `by` whole periods: 7 days, 30 days, 91 days or 12 months.
pub fn shift(kind: PeriodKind, last: jiff::civil::Date, by: i32) -> Result<jiff::civil::Date>;
```

Edges are local midnights: `date.to_zoned(tz)`, not multiples of 86,400.

- [ ] **Step 1: Write the failing tests** (time zone `Europe/Helsinki`; 2026-12-21 is a Monday)

```rust
// week_ends_on_the_last_day: Week, 2026-12-21 → 7 slots, days[0] == 2026-12-15, days[7] == 2026-12-22.
// month_is_thirty_days: Month, 2026-12-21 → 30 slots, days[0] == 2026-11-22.
// quarter_is_thirteen_monday_weeks: Quarter, 2026-12-23 → 13 slots, days[0] == 2026-09-28,
//     days[12] == 2026-12-21, days[13] == 2026-12-28.
// year_is_twelve_calendar_months: Year, 2026-12-21 → 12 slots, days[0] == 2026-01-01, days[12] == 2027-01-01.
// clock_changes: Week, 2026-10-27 → the slot of 2026-10-25 is 25 h long.
//     Week, 2026-03-31 → the slot of 2026-03-29 is 23 h long.
// slot_of_edges: slot_of(edges[0]) == Some(0); slot_of(edges[1]) == Some(1);
//     slot_of(edges[0] - 1) == None; slot_of(last edge) == None.
// shift_moves_whole_periods: from 2026-12-21, by -1: Week 2026-12-14, Month 2026-11-21,
//     Quarter 2026-09-21, Year 2025-12-21.
```

- [ ] **Step 2: Run** `cargo test -p juttusihti-core timeline_period` — expected: compile errors.
- [ ] **Step 3: Implement** the interface above.
- [ ] **Step 4: Run** the same command — expected: pass.
- [ ] **Step 5: Commit** `Timeline: calendar periods for the category grid`

### Task 2: Counts per category, filter choices and events

**Files:** Modify `crates/core/src/timeline.rs` (keep the old `Store::timeline` and its types until Task 4; name the new event type `GridEvent`); create `crates/core/tests/timeline.rs`.

**Interfaces — Consumes:** `Period`. **Produces:**

```rust
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TimelineFilter { pub text: String, pub label: Option<LabelId>, pub feed: Option<FeedId>, pub linked: bool }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TimelineRow { All, Group(GroupId), Ungrouped, Category(CategoryId), Uncategorized }

pub struct GridRow { pub row: TimelineRow, pub name: String, pub counts: Vec<u64>, pub total: u64, pub children: Vec<GridRow> }

pub struct GridEvent {
    pub id: i64, pub title: String, pub starts_at: Option<i64>, pub ends_at: Option<i64>,
    /// Squares it falls in; empty when it has no date or lies outside the period.
    pub slots: Vec<usize>,
    /// Matching articles linked to it, newest first: id and title.
    pub articles: Vec<(ArticleId, String)>,
}

pub struct TimelineGrid {
    /// All news, groups, Ungrouped, Uncategorized; only rows with news.
    pub rows: Vec<GridRow>,
    pub labels: Vec<(LabelId, String, u64)>,
    pub feeds: Vec<(FeedId, String, u64)>,
    pub events: Vec<GridEvent>,
}
impl Store { pub fn timeline_grid(&self, f: &TimelineFilter, p: &Period) -> Result<TimelineGrid>; }
```

All types derive `Debug, Clone, PartialEq, Eq`.

- [ ] **Step 1: Write the failing tests.** The fixture has two feeds, groups News (Politics, Crime) and Sport (Hockey), and an ungrouped category Misc, with articles on known days of one week.

```rust
// an_article_counts_once_per_row: an article in Politics and Crime adds 1 to each, 1 to News, 1 to All.
// rows_follow_the_sidebar: names == ["All news", "News", "Sport", "Ungrouped", "Uncategorized"],
//     children in category_tree order; rows and children without news are absent.
// a_feed_in_a_group_counts_in_it: an uncategorized article of a feed in Sport counts in Sport and in
//     Uncategorized; when that is Sport's only news, its children are empty.
// hidden_categories_are_left_out: an article in Politics and in hidden Crime is in no row, All included.
// undated_articles_use_fetch_time: published_at None counts in the fetch day's slot.
// future_articles_wait: published tomorrow → not in the week ending today, but in the next one.
// nothing_is_capped: 2,500 articles on one day → All news shows 2,500.
// labels_with_news_only: suggested and confirmed count, rejected don't; a label with no news in the
//     period is absent; for every listed label, filtering by it gives All news total == its count.
// choices_ignore_their_own_filter: with a label picked, the other labels keep their counts, and feeds
//     count that label's articles only. The same the other way round with a feed picked.
// a_picked_choice_stays_at_zero: a picked label without news is listed with 0; a deleted one is absent.
// linked_filter: only articles with a non-rejected relationship count, also when the other article is
//     outside the period.
// text_and_filters_combine: text + label + feed + linked together give the one matching article.
// a_bad_query_is_an_error: text "\"abc" → Err.
// events_fill_their_slots: a one-day event → one slot; starting before the period and ending on its
//     second day → slots [0, 1]; ends_at < starts_at → the start slot only; undated and outside → [].
//     Rejected events and rejected links to articles are absent.
```

- [ ] **Step 2: Run** `cargo test -p juttusihti-core --test timeline` — expected: compile errors.
- [ ] **Step 3: Implement** `timeline_grid`:
  - Private `fn scope(f: &TimelineFilter, p: &Period) -> Result<(String, Vec<Value>)>` wraps `build_where` with the period, text and `hide_hidden_categories: true`, and appends the linked condition (two `EXISTS` on `article_relationships`, by source and by target, `status <> 'rejected'`). Label and feed are **not** in it. Task 3 reuses it.
  - Fill `temp.timeline_match(id INTEGER PRIMARY KEY, feed_id, slot, feed_ok, label_ok)` once per call, dropping any earlier one first. Count rows with both flags set, labels with `feed_ok`, feeds with `label_ok`.
  - Take memberships from `categories::membership("", "")` joined to that table. Count groups with `UNION`, so each article counts once, and add the articles of feeds with `category_group_id`.
  - Names and order come from `category_tree()`. An event covers every slot that overlaps `[starts_at, ends_at]`.
- [ ] **Step 4: Run** the same command — expected: pass.
- [ ] **Step 5: Commit** `Timeline: count news per category, label and source`

### Task 3: A square's articles and a story

**Files:** Modify `crates/core/src/timeline.rs`; test `crates/core/tests/timeline.rs`.

**Interfaces — Consumes:** `scope`, `TimelineFilter`, `TimelineRow`, `Period`. **Produces:**

```rust
pub const SQUARE_LIMIT: u32 = 200;
pub struct SquareArticle {
    pub id: ArticleId, pub feed_title: String, pub title: String,
    pub at: i64,
    /// False when the feed gave no date and `at` is the fetch time.
    pub dated: bool,
    /// Articles in its story, itself included; None when it is not linked.
    pub story: Option<u32>,
}
pub struct SquareList { pub items: Vec<SquareArticle>, pub total: u64 }
impl Store {
    pub fn timeline_square(&self, f: &TimelineFilter, p: &Period, row: TimelineRow, slot: usize) -> Result<SquareList>;
    pub fn timeline_square_ids(&self, f: &TimelineFilter, p: &Period, row: TimelineRow, slot: usize) -> Result<Vec<ArticleId>>;
    /// The whole story `article` belongs to, oldest first, whatever the period or filters.
    pub fn timeline_story(&self, article: ArticleId) -> Result<Vec<SquareArticle>>;
}
```

- [ ] **Step 1: Write the failing tests**

```rust
// lists_match_the_grid: for every row (children too) and slot of the Task 2 fixture, with no filter,
//     with a label, a feed, linked, and text: timeline_square(..).total == counts[slot],
//     and timeline_square_ids(..).len() == counts[slot].
// newest_first_and_limited: 250 articles in one square → 200 items, total 250, at descending;
//     timeline_square_ids gives all 250.
// story_reaches_outside_the_period: A–B–C linked in a chain, C a month earlier, B–D rejected →
//     story == Some(3) for A, and timeline_story(A) == [C, B, A]. An unlinked article has None.
// undated_is_flagged: published_at None → dated == false.
```

- [ ] **Step 2: Run** `cargo test -p juttusihti-core --test timeline` — expected: compile errors.
- [ ] **Step 3: Implement.** Row conditions use `search::category_membership` with ids written into the SQL; Group also takes `f.category_group_id`. The label condition is the same one that sets `label_ok`, shared as one function. Stories follow non-rejected relationships breadth-first; within one list, work out each story once.
- [ ] **Step 4: Run** the same command — expected: pass.
- [ ] **Step 5: Commit** `Timeline: list a square's articles and whole stories`

### Task 4: The timeline screen

**Files:** Rewrite `crates/app/src/timeline_view.rs`; create `crates/app/src/timeline_grid.rs` and `crates/app/src/timeline_panel.rs`; modify `main.rs`, `format.rs`, `app.rs` (Esc), the file list in `style.rs` `no_literal_text_sizes_in_views` (add both new files), and `crates/bench/src/main.rs:351`. Remove the old `Store::timeline`, its types, and the old test in `crates/core/tests/visual.rs`.

**Interfaces — Consumes:** Tasks 1–3. **Produces:**

```rust
// timeline_view.rs
pub enum Msg {
    Kind(PeriodKind), Shift(i32), Today, Query(String), Submit, Label(Choice), Source(Choice), OnlyLinked(bool),
    ClearFilters, ToggleGroup(TimelineRow), Hover(Option<(TimelineRow, usize)>), SelectSquare(TimelineRow, usize),
    SelectEvents(usize), Deselect, OpenStory(ArticleId), CloseStory,
    Loaded(u64, Result<Box<(Period, TimelineGrid)>, String>),
    SquareLoaded(u64, Result<SquareList, String>), StoryLoaded(u64, Result<Vec<SquareArticle>, String>),
    ShowInReader,
    /// Handled by the app.
    OpenArticle(ArticleId),
    /// Handled by the app: the chip's text and the articles.
    ShowList(String, Vec<ArticleId>),
    /// Handled by the app.
    OpenOrganise,
}
impl State { pub fn new(db: Db) -> Self; pub fn load(&mut self) -> Cmd<Msg>; pub fn update(&mut self, m: Msg) -> Cmd<Msg>;
             pub fn view(&self) -> Element<'_, Msg>; pub fn has_selection(&self) -> bool; }

// timeline_grid.rs
pub struct Line<'a> { pub row: &'a GridRow, pub child: bool, pub open: Option<bool> } // None: nothing to open
pub fn lines<'a>(rows: &'a [GridRow], open: &HashSet<TimelineRow>) -> Vec<Line<'a>>;
pub fn shade(count: u64, max: u64) -> usize;       // 0 for 0, else ceil(sqrt(count / max) * 5) in 1..=5
pub fn category_max(rows: &[GridRow]) -> u64;      // every group and category, opened or not; not All news
pub enum Hit { Name(usize), Square(usize, usize) } // line; line and slot
pub fn hit(p: Point, width: f32, line_count: usize, slots: usize) -> Option<Hit>;

// format.rs
pub fn square_date(p: &Period, slot: usize) -> String;  // "19.12.", "14.12.–20.12.", "12/2026"
pub fn square_time(p: &Period, at: i64) -> String;      // "21:10" for days, "19.12. 21:10" otherwise
```

`Period::ending` gets `last.unwrap_or(today)`; `last: Option<Date>` is None on today, so the period follows midnight. Changing the kind keeps `last`.

- [ ] **Step 1: Write the failing tests**

```rust
// timeline_grid.rs
// closed_groups_hide_their_categories: rows of [All, News(2 children)] → 2 lines, 4 when News is open;
//     a group without children has open == None.
// shade_steps: (0,18)→0, (1,18)→2, (5,18)→3, (18,18)→5, (1,1)→5, (1,10_000)→1.
// opening_a_group_keeps_the_colours: category_max covers children of closed groups and ignores All news.
// hit_testing: the name column → Name(line); first and last square → Square; the gap below the last
//     line and right of the last square → None.
// format.rs: the examples in the interface, for slots of the Task 1 periods.
// timeline_view.rs (an in-memory store; run each load through Db and feed the result to update)
// late_results_are_ignored: Loaded, SquareLoaded and StoryLoaded with an old number change nothing.
// a_square_survives_a_reload: same row and same slot start with news → still selected, list refetched.
// a_square_without_news_clears: after a filter leaves it at 0; after its category is deleted; after a
//     period change where no slot has the same start and end.
// clicking_the_square_again_clears_it.
// closing_a_group_keeps_the_open_list: ToggleGroup leaves the selection alone.
// an_error_keeps_the_grid: Loaded(Err) shows the message; the grid and its own dates stay.
// a_deleted_label_resets: picked label missing from the loaded labels → label None and a new load.
//     The same for a feed.
// choices_show_counts: "Talous · 12"; first choices "All labels" and "All sources".
// story_and_back: OpenStory shows the story; CloseStory shows the same square's list.
// view_builds: loading, empty, no categories, filtered to nothing, square, events, story.
```

- [ ] **Step 2: Run** `cargo test -p juttusihti timeline` — expected: compile errors.
- [ ] **Step 3: Implement the grid.** One canvas as tall as its lines inside a vertical `scrollable`, with a separate fixed header for the dates. Row height 26 with a 3 px gap; names 170 px wide, categories indented, long names shortened with "…". Amber at alpha .18, .32, .5, .75 and 1 for steps 1–5; the count uses the theme's background colour on steps 4–5 and its text colour otherwise, and is drawn only when it fits. The header skips dates that would overlap. The selected square has a text-coloured outline. All news is shaded against its own largest count.
- [ ] **Step 4: Implement the tooltip** "Politics · 19.12. · 18 articles" (1 → "1 article") with iced's `tooltip`, `Position::FollowCursor`. Keep the tooltip widget in the tree when nothing is hovered (empty content), or the scroll position resets.
- [ ] **Step 5: Implement the Events line** under All news, only when some event has slots: ◆ in each covered square, "◆ 3" when there are several. Clicking calls `SelectEvents(slot)`.
- [ ] **Step 6: Implement the panel**, 310 px wide, scrolling on its own, in the style of the Map's `view_place` and `view_story`:
  - Nothing selected: "Click a square to see its headlines.", then "Events without a date in this period" with undated and out-of-period events, when there are any.
  - Square: "Politics · 19.12. · 18 articles", **Show in reading list**, "Showing the newest 200 of 412" when cut, then the articles: "Yle · 21:10", "no date in feed, time fetched" when undated, "part of a story, 3 articles" as a link, and the title opening the article.
  - Story: "‹ Back", then its articles oldest first with full dates and "first mention" on the first.
  - Events: each event's title and date, with its articles.
- [ ] **Step 7: Implement controls and states.** Week, Month, Quarter, Year; ‹ › Today; labels; sources; search; "Only linked stories". "No news in this period", with **Clear filters** when a filter is set. With no categories, "Your news has no categories yet." and **Organise…**. Drop the legend line.
- [ ] **Step 8: Wire the app**: Esc sends `Deselect` when the timeline has a selection, as on the Map; `OpenOrganise` shows `Screen::Organise`; `OpenArticle` as today. `ShowInReader` and `ShowList` do nothing until Task 5, and the button is hidden until then.
- [ ] **Step 9: Run** `cargo test --workspace` — expected: pass.
- [ ] **Step 10: Look at it** on a copy of the database: all four periods, both themes, every group open, scrolled, and a 900 px wide window. Nothing may overlap or be cut off.
- [ ] **Step 11: Commit** `Timeline: news by category, with headlines beside the grid`

### Task 5: Show a square in the reading list

**Files:** Modify `crates/app/src/app.rs`, `crates/app/src/timeline_view.rs`, `crates/app/src/timeline_panel.rs`.

**Interfaces — Consumes:** `timeline_square_ids`, `Msg::{ShowInReader, ShowList}`. **Produces** in `app.rs`, replacing `place_filter`:

```rust
enum ListName { Place(String), Square(String) }
struct FixedList { name: ListName, ids: Vec<ArticleId> }
impl FixedList {
    fn chip(&self) -> String;   // "Place: Oulu" | "Politics · 19.12."
    fn scope(&self) -> String;  // "at “Oulu”" | "from “Politics · 19.12.”"
}
// App: fixed_list: Option<FixedList>; Message::ClearPlace becomes Message::ClearFixedList
```

- [ ] **Step 1: Write the failing tests**

```rust
// a_square_opens_in_the_reading_list: ShowList("Politics · 19.12.", [a, b]) → Reader, article_ids [a, b],
//     search, label, category, unread and scope cleared, as in show_in_reader_filters_to_the_place….
// chip and scope texts for both kinds; the Place texts are unchanged.
// an_empty_square_stays_on_the_timeline: ids come back empty → no ShowList; the grid is reloaded.
// The existing place tests pass with only the field and message renamed.
```

- [ ] **Step 2: Run** `cargo test -p juttusihti` — expected: compile errors.
- [ ] **Step 3: Implement.** The Map and the timeline share one `fn show_fixed_list(&mut self, list: FixedList) -> Task<Message>`. `ShowInReader` fetches the ids for the loaded grid's period and filters, not the ones being typed. Show the button.
- [ ] **Step 4: Run** the same command — expected: pass.
- [ ] **Step 5: Commit** `Timeline: open a square in the reading list`

### Task 6: Speed

**Files:** Modify `crates/bench/src/main.rs`, `BENCHMARKS.md`; `crates/core/src/timeline.rs` if a target is missed.

- [ ] **Step 1: Bench** `timeline_grid` for Month and Year ending 2026-10-24, and `timeline_square` for All news on one day, replacing the old Timeline row.
- [ ] **Step 2: Run** `cargo run --release -p juttusihti-bench -- <n> <dir>` for 10k, 100k and 1M, with `<dir>` in the scratchpad. Expected at 1M: Month ≤ 200 ms, Year ≤ 1 s.
- [ ] **Step 3: If a target is missed**, read `EXPLAIN QUERY PLAN` and limit the membership parts to the matched articles first. If it still misses, record the real figure and tell the author.
- [ ] **Step 4: Record** the new rows in BENCHMARKS.md with the date measured, then run `cargo test -p juttusihti-core --test timeline` — expected: pass.
- [ ] **Step 5: Commit** `Bench: timeline grid by category`

### Task 7: Help, guide, changelog and screenshot

**Files:** Modify `crates/app/src/help.rs:125`, `crates/app/src/review.rs:33`, `docs/guide.md:446,468`, `docs/development.md:250`, `CHANGELOG.md`, `crates/core/examples/demo_data.rs`, `docs/screenshots/timeline.png`.

- [ ] **Step 1: Rewrite the Timeline text** in help and guide: rows, squares and periods; clicking a square, Show in reading list, stories and events; label and source counts, AI suggestions included; articles in hidden categories left out, so a category can show fewer than the reading list. Remove "Drag to pan, scroll to zoom".
- [ ] **Step 2: Fix the "Linked stories" texts.** `ABOUT_LINKS` becomes: "Articles the AI thinks belong together. The timeline already shows them as one story, and the relationship map joins them. Wrong separates them; Correct turns the dashed line solid." In the guide's table, Wrong "Takes them out of the story on the timeline and separates them on the relationship map".
- [ ] **Step 3: Changelog**, Unreleased, under Changed: the timeline by category, and label and source lists that show only what has news. Under Fixed: picking a label with only AI suggestions no longer empties the timeline.
- [ ] **Step 4: Demo data**: spread the invented stories over at least 14 days, link three as one story, and add one dated event. Check that the other screenshots' scenes still hold.
- [ ] **Step 5: Take the screenshot** from the demo data: Week, one group open, a square selected.
- [ ] **Step 6: Find leftovers**: `grep -rniE "story threads?|source lanes|Drag to pan" crates docs/guide.md docs/development.md README.md`. Update those about the timeline.
- [ ] **Step 7: Run** `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace` — expected: pass.
- [ ] **Step 8: Commit** `Docs: timeline by category`
