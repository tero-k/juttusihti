# Map Place Stories Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** One marker per place on the Map; a click shows the place's stories beside the map, and "Show in reading list" filters the reader to them.

**Architecture:** A pure grouping function in core turns `LocationRow`s into `MapPlace`s with their stories; bulk store calls act on a place's row ids. The Map view draws places and a place panel; the app gets a place chip on the reading list, backed by a non-saved `SearchQuery::article_ids` filter.

**Tech Stack:** Rust, rusqlite, iced.

**Spec:** `docs/superpowers/specs/2026-12-20-map-place-stories-design.md`

## Global Constraints

- Packages: `juttusihti-core` and the app `juttusihti`. Never build the whole workspace or `juttusihti-browser`.
- Rejected location rows never appear and are never changed by place actions, except "Not this place", which rejects.
- Grouping: rows with coordinates group by exact coordinates; rows without by `normalize_text(place_name)`.
- Stories are per article, newest first (`effective_at` desc); an article with several rows in a place is one story listing all its roles.
- Selection is the set of location row ids of a place.
- Map location query limit: 50,000 (was 2,000); the side list says when it is reached.
- The place filter is not saved with saved searches; setting it clears search text, label, category and unread-only.
- UI copy: chip "Place: {name} ✕"; buttons "Show in reading list", "Confirm all", "Place on map", "Clear", "Not this place", "‹ All places"; note "Only stories the AI has analysed for people and places are listed."; marker label "{name} · {n}" when n > 1; AI popover adds "at “{name}”".

## Review Focus

- An article with two roles in one place: one story, both roles, and "Not this place" rejects both rows (test in Task 1/Task 3).
- Two places with the same name but different coordinates (Springfield, US vs. Springfield placed by hand): separate places (test in Task 1).
- "Place on map" on a place: the panel stays on the same rows at the new point, and rows from another place aren't pulled in (test in Task 3).
- A place filter with more ids than SQLite's parameter limit (40,000 ids): the reader query still works (test in Task 2).
- Changing the Map's session choice while a place is selected: the selection drops rows not in the session, or deselects when none remain (test in Task 3).

---

### Task 1: Places and stories in core

**Files:**
- Create: `crates/core/src/map_places.rs`
- Modify: `crates/core/src/lib.rs` (`pub mod map_places;`), `crates/core/src/review.rs` (`LocationRow`, `locations`, bulk actions)
- Test: `crates/core/tests/map_places.rs`

**Interfaces:**
- Produces: `LocationRow` gains `pub feed_name: String` and `pub effective_at: i64` (from the article's feed title and `a.effective_at`; the `locations` query joins feeds).
- Produces in `map_places.rs`:
  - `pub struct PlaceStory { pub article_id: ArticleId, pub title: String, pub feed_name: String, pub effective_at: i64, pub roles: Vec<LocationRole>, pub status: Status, pub evidence: Option<String>, pub row_ids: Vec<i64> }` (`status`: confirmed only when all its rows are confirmed, else suggested; `evidence`: the first non-empty).
  - `pub struct MapPlace { pub name: String, pub coordinates: Option<(f64, f64)>, pub coordinate_source: Option<String>, pub ambiguous: bool, pub lookup_note: Option<String>, pub confirmed: bool, pub role: LocationRole, pub row_ids: Vec<i64>, pub stories: Vec<PlaceStory> }`
  - `pub fn group_places(rows: &[LocationRow]) -> Vec<MapPlace>`
- Produces in `review.rs` (`impl Store`), each in one transaction, never touching rejected rows except `reject_locations`:
  - `pub fn confirm_locations(&mut self, ids: &[i64]) -> Result<usize>` (suggested → confirmed only)
  - `pub fn reject_locations(&mut self, ids: &[i64]) -> Result<usize>`
  - `pub fn set_locations_coordinates(&mut self, ids: &[i64], coordinates: Option<(f64, f64)>) -> Result<usize>` (same per-row effect as `set_location_coordinates`; validates range once)

- [ ] **Step 1: Write the failing tests:**

```rust
#[test] fn rows_with_the_same_coordinates_are_one_place() {
    // 3 rows at (65.0121, 25.4651), names "Oulu", "Oulu", "Oulussa" → 1 place, name "Oulu",
    // row_ids all three, stories per article
}
#[test] fn same_name_different_coordinates_are_two_places() { /* Springfield ×2 */ }
#[test] fn unplaced_rows_group_by_normalised_name() { /* "Pohjantie", "pohjantie " → 1 place, coordinates None */ }
#[test] fn one_article_with_two_roles_is_one_story() {
    // article 7 has rows Event and Mentioned in the same place → 1 story, roles [Event, Mentioned], row_ids both
}
#[test] fn stories_are_newest_first_and_status_needs_all_rows_confirmed() {}
#[test] fn place_is_confirmed_only_when_every_row_is() {}
#[test] fn place_role_is_the_most_common_role() {}
#[test] fn bulk_actions_skip_rejected_rows() {
    // confirm_locations on [suggested, confirmed, rejected] → returns 1; rejected stays rejected;
    // set_locations_coordinates(ids, Some(..)) changes only the two non-rejected rows, source 'user';
    // set_locations_coordinates(ids, None) → 'cleared'; reject_locations rejects both
}
#[test] fn locations_carry_feed_name_and_date() {}
```

- [ ] **Step 2: Run** `cargo test -p juttusihti-core --test map_places`. Expected: FAIL to compile.
- [ ] **Step 3: Implement.** Name ties go to the first row in date order (newest first). Place order: placed places first, then by name (`COLLATE NOCASE`-like, via `normalize_text`). Update every `LocationRow { .. }` literal in the workspace.
- [ ] **Step 4: Run** `cargo test -p juttusihti-core`. Expected: PASS.
- [ ] **Step 5: Commit** `Map: places and their stories`.

### Task 2: A non-saved article-id filter in search

**Files:**
- Modify: `crates/core/src/search.rs:462-500` (`SearchQuery`), `crates/core/src/search.rs:~595` (filter SQL)
- Test: `crates/core/tests/` file that already tests `search` (find it by `SearchQuery {`)

**Interfaces:**
- Produces: `SearchQuery` gains `#[serde(skip)] pub article_ids: Vec<i64>` — when non-empty, only those articles match.

- [ ] **Step 1: Write the failing tests:** `article_ids_limit_the_results` (3 articles, ids [a, c] → exactly a and c); `article_ids_are_not_saved` (serialize a query with ids, deserialize → empty); `many_article_ids_still_work` (40,000 ids including 2 real ones → 2 results).
- [ ] **Step 2: Run** them. Expected: FAIL.
- [ ] **Step 3: Implement** as ` AND a.id IN (…)` with the ids inlined as integers (they are `i64`, so no injection), not as bound parameters.
- [ ] **Step 4: Run** `cargo test -p juttusihti-core`. Expected: PASS.
- [ ] **Step 5: Commit** `Search: filter by a list of articles`.

### Task 3: Map: one marker per place and the place panel

**Files:**
- Modify: `crates/app/src/map_view.rs` (state, `Msg`, marker drawing and hit-test, side panel), `crates/app/src/app.rs` (Esc → deselect on the Map; route `ShowInReader`)
- Test: unit tests at the bottom of `crates/app/src/map_view.rs`

**Interfaces:**
- Consumes: `group_places`, `MapPlace`, `PlaceStory`, `confirm_locations`, `reject_locations`, `set_locations_coordinates`.
- Produces: `Msg::SelectPlace(Vec<i64>)` (row ids), `Msg::Deselect`, `Msg::ConfirmPlace`, `Msg::PlacePlaceMode`, `Msg::ClearPlace`, `Msg::NotThisPlace(Vec<i64>)`, and `Msg::ShowInReader(String, Vec<ArticleId>)` ("Handled by the app", like `OpenArticle`). `pub fn select_matching(places: &[MapPlace], selected: &[i64]) -> Option<usize>`: the place sharing the most row ids with `selected`, `None` if none share any.

- [ ] **Step 1: Write the failing tests:**

```rust
#[test] fn selection_follows_rows_after_they_move() {
    // places before: Oulu rows [1,2] at A; after "Place on map": rows [1,2] at B → select_matching → the B place
}
#[test] fn selection_ignores_other_places_rows() {
    // selected [1,2]; places: X rows [1,2], Y rows [3] → X; never Y
}
#[test] fn selection_drops_when_no_rows_remain() {
    // selected [1,2]; places without those ids (session changed / rejected) → None
}
#[test] fn marker_label_shows_count_only_above_one() {
    // marker_label("Oulu", 5) == "Oulu · 5"; marker_label("Oulu", 1) == "Oulu"
}
```

- [ ] **Step 2: Run** `cargo test -p juttusihti map_view`. Expected: FAIL.
- [ ] **Step 3: Implement.**
  - Load with limit 50,000; after every load, `places = group_places(&rows)` and re-resolve the selection with `select_matching` (clear it when `None`). When the row count equals the limit, the side list notes "Showing the first 50,000 places."
  - Markers: one per placed `MapPlace`, today's style (filled when `confirmed`), colour by `role`, label `marker_label`. Hit-test returns the place's row ids; overlapping markers: the topmost drawn wins.
  - Side list without a selection: one entry per place — name, "{n} stories", source line with the existing `source_label`.
  - Place panel, as sketched in the spec §3, with the exact copy in Global Constraints; a Wikidata source links to the item; ambiguity line only for `wikidata:` sources. Title click → `OpenArticle`. "Not this place" → `reject_locations(story.row_ids)`. "Confirm all" → `confirm_locations(row_ids)`. "Place on map" → next map click → `set_locations_coordinates(row_ids, Some(..))`, then the selection follows the rows. "Clear" → `set_locations_coordinates(row_ids, None)` and deselect. "‹ All places", a click on empty map, and Esc (in `app.rs`, `Message::Key` Escape while the screen is Map) → `Deselect`. "Show in reading list" → `ShowInReader(place.name, article ids of the listed stories)`.
  - Remove the per-row actions and messages that the place panel replaces (`Select(i64)`, `PlaceMode(i64)`, `Decide`, `ClearCoordinates`, `CenterOn`) unless still used; keep "Go to" as a place-level button when the place has coordinates.
- [ ] **Step 4: Run** `cargo test -p juttusihti` and `cargo clippy -p juttusihti -- -D warnings`. Expected: PASS.
- [ ] **Step 5: Commit** `Map: one marker per place, and the stories behind it`.

### Task 4: Place chip on the reading list, and docs

**Files:**
- Modify: `crates/app/src/app.rs` (state, `list_query`, `is_filtered`, `quick_label`, chip view next to the label filter at ~2013-2075, `Message::Map(ShowInReader)` routing), `docs/guide.md` (Map paragraph ~455), `crates/app/src/help.rs` (~123)
- Test: unit tests in `crates/app/src/app.rs` next to `label_filter_narrows_the_list` (~2866)

**Interfaces:**
- Consumes: `Msg::ShowInReader(String, Vec<ArticleId>)` from Task 3; `SearchQuery::article_ids` from Task 2.
- Produces: `App.place_filter: Option<(String, Vec<i64>)>`.

- [ ] **Step 1: Write the failing tests:**

```rust
#[test] fn show_in_reader_filters_to_the_place_and_clears_other_filters() {
    // set search terms, a label, a category and unread_only; send ShowInReader("Oulu", [a, b])
    // → screen Reader, list_query().article_ids == [a, b], text empty, label_ids empty,
    //   category All, unread_only false, is_filtered() true
}
#[test] fn clearing_the_place_chip_removes_the_filter() {}
#[test] fn quick_label_names_the_place() { /* contains "at “Oulu”" */ }
```

- [ ] **Step 2: Run** `cargo test -p juttusihti show_in_reader`. Expected: FAIL.
- [ ] **Step 3: Implement** the chip "Place: {name} ✕" in the reader toolbar where the label chip sits; ✕ clears `place_filter` and reloads. Picking a feed, category or label, or the existing "Clear" button, also clears it. Update the guide's and help's Map paragraph: a click on a place lists its stories beside the map with why each matched; "Show in reading list" opens them in the reading list with a place chip; only stories the AI has analysed are listed.
- [ ] **Step 4: Run** `cargo test -p juttusihti` and clippy. Expected: PASS.
- [ ] **Step 5: Commit** `Reading list: filter to a map place`.
