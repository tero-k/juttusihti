# Relationship Map: Stories in Rows Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Replace the relationship map's node graph with rows of linked articles, one row per story, oldest article on the left.

**Architecture:** A new `core::stories` module groups links into stories and answers one read-only query for the page; the Timeline uses the same grouping. In the app, `story_row.rs` holds the pure layout (folding and heights) and drawing of a row, and `story_view.rs` the state and page. Cards have a fixed size, so every row's height is known: only visible rows are built, and opening from an article can scroll to its story.

**Tech Stack:** Rust 2024, rusqlite (SQLite), iced 0.14 (widgets, `sensor`, small canvases for lines). No new dependencies.

**Spec:** `docs/superpowers/specs/2026-12-22-relationship-map-stories-design.md`

## Global Constraints

- Windows and Linux, dark and light themes, and the CPU renderer. Colours come from `style::data_colors` and the theme; text sizes from `SIZE_*`; spacing from `SPACE`.
- Everything is local. No AI call, no network, no migration, no new dependency or iced feature.
- Rejected links never count. Suggested and confirmed links count alike; solid is confirmed, dashed is suggested.
- Strong links are duplicate, same event and follow-up. Loose links are related, citation and conflicting claim.
- Never draw a link type or a solid or dashed line between two cards that have no link.
- Default period: 30 days. One card for at least 3 sources within 24 hours.
- The page never scrolls sideways.
- Loading runs through `Db::call`. A late answer to an older request is dropped.
- Work on a branch, not on `master`.
- Run the app only on a copy of the database, with input to its own window only, and only when the user says a test window is fine. Published screenshots use the demo data only.
- Before each commit: `cargo fmt --all --check` and `cargo clippy --workspace --all-targets -- -D warnings`.

## Review Focus

1. Helsingin Sanomat puts soft hyphens (U+00AD) in headlines, and `normalize_text` turns them into spaces: searching "keskussairaalan" must still find "keskus\u{ad}sairaalan", and a shared "Kauneus\u{ad}klinikka | " must match "Kauneusklinikka | ". (Tasks 1 and 2)
2. The same two articles can have several links of different types. **Wrong** on one leaves the other, so the reason panel lists all of them, or the button would seem to do nothing. (Task 5)
3. A double click on **Correct** or **Wrong** must keep Undo for the first click. (Task 5)
4. The window is so narrow that one card fits: the row wraps, and nothing is cut off or divided by zero. (Task 3)
5. **Wrong** removes the story on screen, or the category picked was deleted elsewhere: the page stays usable, with Undo still there and the category back at All. (Tasks 4 and 5)

## Files

| File | Responsibility |
|---|---|
| `crates/core/src/stories.rs` (new) | Grouping links into stories, names, source cards, the page's query |
| `crates/core/tests/stories.rs` (new) | Tests against a store |
| `crates/core/src/timeline.rs` | Uses the shared grouping |
| `crates/app/src/story_row.rs` (new) | Folding, row heights, drawing one row |
| `crates/app/src/story_view.rs` (new) | State, messages, filters, visible rows, link decisions |
| `crates/app/src/app.rs`, `rail.rs`, `main.rs`, `style.rs` | Routing; the source list of the text size test |
| `graph_view.rs`, `core/src/graph.rs` | Deleted |

---

### Task 1: One definition of a story

**Files:** Create `crates/core/src/stories.rs`; modify `lib.rs`, `timeline.rs`; tests in the new module and `crates/core/tests/timeline.rs`.

**Interfaces — Produces:**

```rust
#[derive(Debug, Clone, PartialEq)]
pub struct StoryLink {
    pub id: i64,
    pub a: ArticleId,
    pub b: ArticleId,
    pub kind: RelationshipKind,
    pub status: Status,
    pub evidence: Option<String>,
    pub confidence: Option<f64>,
}

pub fn is_strong(kind: RelationshipKind) -> bool;
/// Order of trust: strong, then confirmed, then higher confidence (none is last), then lower id.
pub fn by_trust(x: &StoryLink, y: &StoryLink) -> std::cmp::Ordering;
/// Stories of two or more articles. Ids inside a story ascend; stories are ordered by first id.
pub fn group(links: &[StoryLink]) -> Vec<Vec<ArticleId>>;
/// `titles` oldest first.
pub fn story_name(titles: &[&str]) -> String;

impl Store { pub(crate) fn story_links(&self) -> Result<Vec<StoryLink>>; } // not rejected, by id
```

- [ ] **Step 1: Write failing unit tests** with a helper `link(id, a, b, kind, confidence)` (suggested):
  - `strong_links_chain_into_one_story`: SameEvent 1–2, FollowUp 3–2, Duplicate 3–4 → `[[1,2,3,4]]`.
  - `loose_links_do_not_grow_a_story`: Related 1–2 (0.9), 2–3 (0.8), 3–4 (0.7) → `[[1,2],[3,4]]`.
  - `a_loose_link_never_joins_a_strong_story`: SameEvent 1–2, Related 2–3 → `[[1,2]]`; same for Citation and ConflictingClaim.
  - `trusted_loose_links_pair_first`: Related 1–2 (0.9 suggested), Related 2–3 (no confidence, confirmed) → `[[2,3]]`.
  - `the_order_of_links_does_not_matter`: reversing the input of each case above gives the same result.
  - `a_shared_prefix_names_the_story`: `["Karfien pakomatka | Isän…", "Karfien pako\u{ad}matka | Poliisi…"]` → `"Karfien pakomatka"`; `["Lahti | A", "Homodisco | B"]` → `"Lahti | A"`; `["Bussi ojassa", "Rovaniemi | Bussi"]` → `"Bussi ojassa"`. The name has no soft hyphens. When two prefixes are shared, the more common one wins, then the earlier.
- [ ] **Step 2:** `cargo test -p juttusihti-core stories` → fails to compile.
- [ ] **Step 3: Implement.** `group`: union-find over strong links, then walk the loose links in `by_trust` order and pair two articles that both have no story yet.
- [ ] **Step 4:** Same command → PASS.
- [ ] **Step 5: Timeline tests.** In `a_story_reaches_outside_the_period`, use `SameEvent` instead of `Related`. Add `the_timeline_follows_the_story_rules`: a–b SameEvent, b–old Related → `timeline_story(a)` is `[a, b]`, and the square gives `a` story `Some(2)`. `timeline_story(old)` is `[old]`, and `linked: true` still counts all three. Run → the new test fails.
- [ ] **Step 6: Implement.** Replace `story_ids`' own walk with `group(&self.story_links()?)`. `timeline_square` groups once per call, not per article.
- [ ] **Step 7:** `cargo test -p juttusihti-core` → PASS. Commit: `Stories: one definition, where loose links do not grow a story`.

### Task 2: The page's stories

**Files:** Modify `crates/core/src/stories.rs`; create `crates/core/tests/stories.rs`.

**Interfaces — Consumes:** Task 1. **Produces:**

```rust
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StoryFilter {
    pub text: String,
    /// The newest article is at or after this time.
    pub from: Option<i64>,
    pub category: Option<CategoryId>,
    pub kind: Option<RelationshipKind>,
}
#[derive(Debug, Clone, PartialEq)]
pub struct StoryArticle { pub id: ArticleId, pub feed: FeedId, pub feed_title: String, pub title: String, pub at: i64, pub dated: bool }
/// A loose link out of a story.
#[derive(Debug, Clone, PartialEq)]
pub struct RelatedLine {
    pub link: StoryLink,
    pub other: StoryArticle,
    /// The other article's story, by name and number of articles; None when it has none to show.
    pub story: Option<(String, usize)>,
}
#[derive(Debug, Clone, PartialEq)]
pub struct Story {
    pub name: String,
    /// Oldest first, then lower id.
    pub articles: Vec<StoryArticle>,
    /// Links between these articles, by trust.
    pub links: Vec<StoryLink>,
    pub related: Vec<RelatedLine>,
    /// Newest time of its articles and of related articles without a story.
    pub updated: i64,
}
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StoryMap {
    /// Newest `updated` first, then higher first article id.
    pub stories: Vec<Story>,
    /// Some link exists, whatever the filter.
    pub any_links: bool,
}
/// One card: indexes into `Story::articles`, more than one for a card of several sources.
pub type Card = Vec<usize>;

pub const SOURCES_MIN: usize = 3;
pub const SOURCES_WINDOW: i64 = 86_400;

impl Story {
    pub fn cards(&self) -> Vec<Card>;
    /// Links between any article of one card and any of the other, by trust.
    pub fn links_between(&self, left: &Card, right: &Card) -> Vec<&StoryLink>;
}
impl Store { pub fn story_map(&self, f: &StoryFilter) -> Result<StoryMap>; }
```

- [ ] **Step 1: Write failing tests**, with three feeds or more and articles at set times:
  - `stories_are_newest_first_and_whole`: a story with articles 40 and 2 days old shows with `from` 30 days ago, both articles, oldest first; one last updated 31 days ago does not; `from: None` gives both, the newer first.
  - `every_linked_article_is_on_the_page`: Related 1–2 (0.9), 2–3 (0.8), 3–4 (0.7), 4–5 (0.6): the ids in `articles` and `related.other` together are all five. Between two stories, each has a `RelatedLine` naming the other.
  - `a_related_article_counts_as_news`: a story 40 days old with a related single from yesterday is shown for 30 days, and `updated` is yesterday.
  - `a_follow_up_is_in_time_order`: a follow-up stored from newer to older still gives the older article first.
  - `rejecting_a_link_splits_the_story`: A–B–C by SameEvent, reject B–C → `[A, B]`, C gone.
  - `search_finds_headlines_sources_and_names`: "keskussairaalan" finds `"Lapin keskus\u{ad}sairaalan ovista"`; a feed title and an entity name match; a rejected mention does not; `"%"` and `"  "` count as no text.
  - `filters_match_any_article_or_link`: a story shows whole when one article is in the category or one link has the type, a Related line's included.
  - `hidden_categories_hold_the_story_together`: A–B–C with B hidden shows A and C and no link between them; with B and C hidden the story is left out. A related article in a hidden category gives no line.
  - `three_sources_become_one_card`: three feeds joined by SameEvent within 24 h → `[[0,1,2]]`; two feeds → `[[0],[1]]`; three articles from two feeds stay apart; the third at 24 h + 1 s after the first → three cards; a FollowUp does not join them; an outsider in time between them stays its own card, with cards ordered by first article.
- [ ] **Step 2:** `cargo test -p juttusihti-core --test stories` → fails to compile.
- [ ] **Step 3: Implement.** Group all links first, then drop articles for which `category_membership("IN (SELECT id FROM categories WHERE hidden = 1)")` holds, then filter. Read articles, categories and names in one query each over the linked ids, not per article. Text: strip U+00AD from both sides, `normalize_text`, substring. A link with a dropped article is dropped too.
- [ ] **Step 4:** Same command → PASS.
- [ ] **Step 5: Benchmark.** In `crates/bench/src/main.rs`, replace the three Graph timings with `"Relationship map, 30 days"` and `"Relationship map, all time"` around `story_map`. Run `cargo run --release -p juttusihti-bench -- 100000 <empty scratch dir>`. All time at 100k should stay under 200 ms; report a miss, never cap the data.
- [ ] **Step 6:** Commit: `Stories: the relationship map's rows, filters and source cards`.

### Task 3: How a row is laid out

**Files:** Create `crates/app/src/story_row.rs` (pure part); modify `format.rs`, `main.rs`; tests in both modules.

**Interfaces — Produces:**

```rust
pub const CARD: Size = Size::new(236.0, 92.0);
pub const LINE_WIDTH: f32 = 96.0;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot { Card(usize), More(usize) } // More: how many cards are folded away
/// Cards on one line: whole cards with a line between them, at least 1.
pub fn fit(width: f32) -> usize;
pub fn fold(cards: usize, fit: usize) -> Vec<Slot>;
/// What a row shows besides its cards.
pub struct RowShape { pub cards: usize, pub open: bool, pub text_lines: usize, pub reason: bool }
pub fn height(shape: &RowShape, width: f32) -> f32;
/// Rows whose pixels meet `top..top + view`, with one extra on each side.
pub fn visible(heights: &[f32], top: f32, view: f32) -> std::ops::Range<usize>;

// format.rs
pub fn later(secs: i64) -> String;
```

- [ ] **Step 1: Write failing tests:**
  - `fit`: 1000.0 → 3, 236.0 → 1, 0.0 → 1.
  - `fold(3, 3)` → all three cards; `fold(14, 4)` → `[Card(0), More(11), Card(12), Card(13)]`; `fold(5, 2)` and `fold(5, 1)` → `[Card(0), More(4)]`; `fold(1, 1)` → `[Card(0)]`.
  - `height` grows with text lines and the reason panel; an open row of 7 cards at 1000.0 is taller than the folded one by exactly two more card lines, with their gap.
  - `visible(&[100.0; 50], 1000.0, 300.0)` → `9..14`; no rows → `0..0`; `top` past the end gives an in-range result.
  - `later`: 0 → "same time", 59 → "same time", 60 → "1 min later", 7_200 → "2 h later", 47 h → "47 h later", 48 h → "2 days later", 87 h → "4 days later" (rounded).
- [ ] **Step 2:** `cargo test -p juttusihti story_row` → fails to compile.
- [ ] **Step 3: Implement.** Every part of a row has a fixed height kept in one constant each, so `height` and the drawing cannot drift.
- [ ] **Step 4:** Tests → PASS. Commit: `Relationship map: fold and measure story rows`.

### Task 4: The new page

**Files:** Create `crates/app/src/story_view.rs`; add the drawing to `story_row.rs`; delete `graph_view.rs`; modify `app.rs`, `rail.rs`, `main.rs`, `style.rs` (swap `graph_view.rs` for the two new files in the text size test).

**Interfaces — Consumes:** Tasks 2 and 3. **Produces:**

```rust
pub enum Msg {
    Loaded(u64, Result<Box<Loaded>, String>), // the StoryMap and the visible (not hidden) categories
    Period(Days), Category(CategoryChoice), Kind(LinkChoice),
    Query(String), Submit, ClearFilters, ShowAllTime,
    Sized(Size), Scrolled(f32),
    Toggle(ArticleId),       // open or fold the story, by its first article
    GoTo(ArticleId),         // a Related line
    OpenArticle(ArticleId),  // handled by the app
    OpenAnalysis,            // handled by the app: Screen::Research
}
impl State {
    pub fn new(db: Db) -> Self;
    pub fn load(&mut self) -> Cmd<Msg>;                       // keeps filters, open stories and place
    pub fn focus_article(&mut self, id: ArticleId) -> Cmd<Msg>;
    pub fn update(&mut self, msg: Msg) -> Cmd<Msg>;
    pub fn view(&self) -> Element<'_, Msg>;
}
```

`Screen::Graph`, `Message::Graph` and `App::graph` become `Screen::Stories`, `Message::Stories` and `App::stories`. The rail keeps "Relationship map" and the article button keeps "Connections".

- [ ] **Step 1: Write failing state tests**, in the style of `timeline_view.rs`' `Test`:
  - `a_late_answer_is_dropped`: two loads, the first answer arrives last and changes nothing.
  - `a_failed_load_keeps_the_rows` and sets the error.
  - `reopening_keeps_filters_open_stories_and_place`.
  - `focus_shows_all_time_and_opens_a_folded_card`: from filters set and 30 days, `focus_article` clears them, picks all time, marks the article, opens the story when `fold` hides its card, and scrolls to the sum of the heights before it. The scroll waits for `Sized` when the page has no size yet.
  - `focus_on_a_loosely_linked_article` goes to the story whose Related line has it; `focus_on_an_unlinked_article` sets the notice "This article is not linked to any other." and shows the list.
  - `a_related_line_goes_to_its_story`: `GoTo` acts like `focus_article` for an article with a story; the view sends `OpenArticle` for one without.
  - `a_deleted_category_resets_to_all` and loads again.
  - In `app.rs`: opening an article from the page and `MapArticle` route as they did for the graph.
- [ ] **Step 2:** `cargo test -p juttusihti story_view` → fails.
- [ ] **Step 3: Implement state and view.** `sensor` around the list gives `Sized`; spacers above and below stand in for rows outside `visible`. An opened story shows every article as its own card, also those of a sources card, then **Show less**.
  - Filters: "Last 7 days", "Last 30 days", "Last 90 days", "Last 365 days", "All time"; "All categories"; "All link types"; placeholder "Find a story, name or source". Text applies on Enter or with the next filter change, as on the Timeline.
  - Heading: `Border closure` + note `14 articles · 16.11.–21.12.`, with the year when it is not this year, and one date when both are the same day.
  - Card: `16.11. 18:32 · Yle` ("fetched 16.11. 18:32" when not dated), headline up to three lines and whole in a tooltip (iced 0.14 cannot end a text in "…", so cut it with `feeds_menu::shorten` at a length that fits, and clip the card), "Untitled" when empty, left edge in the source's colour (the four of `data_colors` by first appearance in the row, then again). A sources card says `5 sources` instead of the source.
  - Line: link type of the first of `links_between` above, `format::later` of the two cards' first articles below, `kind_label` for names. Solid or dashed 2 px when linked, otherwise a thin plain line with only the time. Next to a More card: thin, no text.
  - Related lines: `Related: War in Ukraine · 9 articles ›`, or the other headline; the word is the link's `kind_label`. Folded rows show three and "+ N more".
  - Empty: "No linked articles yet. AI analysis finds them when Linked stories is on." with **Open AI analysis**; "Nothing in the last 30 days." with **Show all time**; "Nothing matches these filters." with **Clear filters**.
- [ ] **Step 4:** `cargo test --workspace` → PASS.
- [ ] **Step 5:** Commit: `Relationship map: stories in rows instead of a graph`.

### Task 5: See why, and correct it

**Files:** Modify `story_view.rs`, `story_row.rs`.

**Interfaces — Consumes:** `Store::decide_review(ReviewTarget::Relationship(id), Status) -> Result<ReviewUndo>`, `Store::undo_review(&ReviewUndo)`, `ReviewUndo::len`. **Produces:** `Msg::{Why(Pair), CloseWhy, Decide(i64, Status), Decided(Result<ReviewUndo, String>), Undo, Undone(Result<usize, String>)}`, where `Pair` names the story by its first article and the two cards, or a Related line by its link id.

- [ ] **Step 1: Write failing tests:**
  - `the_reason_lists_every_link_of_the_pair`: two articles with SameEvent and Related → both, strong first.
  - `wrong_splits_and_undo_brings_back`: decide Rejected on a pair's only link → the story is gone after the reload and "Link marked wrong." stays with Undo; Undo brings it back.
  - `correct_makes_the_line_solid`: status is Confirmed after the reload, and the reason stays open.
  - `a_second_click_keeps_undo`: a second `Decide` that changes nothing (`len() == 0`) does not replace the first undo.
  - `a_failed_decision_shows_its_error` and changes nothing.
- [ ] **Step 2:** `cargo test -p juttusihti story_view` → the new tests fail.
- [ ] **Step 3: Implement.** Clicking a linked line, or the small "Why?" beside a Related line, opens a panel of fixed height under the row; clicking again closes it, and only one is open. For each link: type, "AI suggestion" or "Confirmed", the quote (or "The AI gave no quote."), **Correct** and **Wrong**. More text than fits scrolls inside the panel. An open story lists its links between cards that are not neighbours, as `Same event: headline — headline`, each with the same panel.
- [ ] **Step 4:** `cargo test --workspace` → PASS. Commit: `Relationship map: see why articles are linked, and correct it`.

### Task 6: Remove the graph, update the texts, look at it

**Files:** Delete `crates/core/src/graph.rs` and the graph and layout tests in `crates/core/tests/visual.rs` (the file too if nothing else is left); modify `lib.rs`, `help.rs`, `review.rs`, `research/page.rs`, `style.rs` comment, `docs/guide.md`, `docs/development.md`, `BENCHMARKS.md`, `CHANGELOG.md`.

- [ ] **Step 1:** Delete. Drop `find_entities` too if nothing else uses it. `grep -rn "graph::\|graph_view\|Hops" crates --include=*.rs` finds nothing of the old map.
- [ ] **Step 2: Texts.**
  - `task_about(Related)` stays. `Entities`: "Finds who and what is mentioned, for the Map, the reports and searching the Relationship map".
  - `ABOUT_NAMES`: "People, organisations, places and topics the AI found. Reports count them, and the relationship map's search finds them. Wrong removes the name from those articles, there and in the reports. Pins on the Map are not affected."
  - `ABOUT_LINKS`: "Articles the AI thinks belong together. The timeline and the relationship map show them as stories. Wrong separates them; Correct turns the dashed line solid."
  - Help and guide: rows, folding, sources card, Related lines, Why with Correct and Wrong, search, and that only analysed articles have links. The guide's tables at "People and places", "Names" and "Linked stories" follow the texts above. Say that "part of a story" on the Timeline follows the same rule.
  - Development notes: replace the Canvas graph entry with the story rules and the fixed row heights.
  - Changelog, under Changed: the new map, and that a loose "Related" link no longer joins long stories on the Timeline. `BENCHMARKS.md`: replace the Graph rows with Task 2's measured numbers.
- [ ] **Step 3:** `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` → all pass. Commit: `Docs: the relationship map's stories`.
- [ ] **Step 4: Look at it.** Ask the user when a test window is fine. Then in one session, on a copy of their database: all time shows 20 stories, one with three cards and the rest with two (fewer or more if they have run an analysis since 2026-12-22); check dark and light theme, a narrow window, and opening from an article. For folding and a sources card, add links to the copy only. Compare the pictures with mockup A and fix what differs.
