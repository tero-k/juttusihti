# Places on the Map Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Places found by an AI run get town-level coordinates automatically from a built-in country list and Wikidata, saved locally, off until the user turns it on, with every source shown.

**Architecture:** The extraction prompt gains three fields per place and a language per article. `juttusihti_core::places` holds the built-in country and town-type data, the saved-places table and the store functions. `juttusihti_ai::places` holds a serial Wikidata client, the candidate-picking rules and `lookup_places`, which the app calls at the end of every run (`run_session`) and from the Map's "Look up places" button.

**Tech Stack:** Rust, rusqlite (SQL migrations in `crates/core/migrations`), reqwest 0.13, iced, a Python generator for the data files.

**Spec:** `docs/superpowers/specs/2026-12-20-places-on-map-design.md`

## Global Constraints

- Lookups are off until the user turns them on; setting key `place_lookups_enabled`, value `"1"` = on. When off, nothing is sent to Wikidata.
- Never use Nominatim or any OpenStreetMap search.
- Wikidata requests one at a time, never in parallel; `maxlag=5`; gzip; the existing User-Agent `concat!("Juttusihti/", env!("CARGO_PKG_VERSION"), " (https://github.com/tero-k/juttusihti)")`.
- Coordinates never come from the AI. `coordinate_source` values: `wikidata:<QID>`, `country-list`, `user`, `cleared` (no coordinates), `not-found` (no coordinates).
- AI places stay `suggested`; lookups never change `status`, and never touch rejected, `user` or `cleared` places.
- Sent to Wikidata: the place name and the language to search in; the country only chooses which results count and is not sent. Never article text, titles or links.
- Saved places unused for 180 days are deleted; not-found saved places are retried after 30 days.
- At most 4 Wikidata requests per uncached place; at most 200 places per lookup pass.
- UI copy is in the app's existing plain style; source labels exactly: "Wikidata", "Country list (from Wikidata)", "Placed by you", "Not found on Wikidata", "Not placed (cleared)", "Not placed".

## Review Focus

- Wikidata unreachable or rate limiting mid-pass: the AI run still finishes as completed, places stay pending, one note is shown, and the next pass picks them up (test in Task 5).
- The same town in 40 articles: one Wikidata search, the other 39 from saved places (test in Task 5).
- The user places, clears or rejects a place while a lookup is running: the lookup result must not overwrite it (test in Task 2).
- The AI returns junk in the new fields ("Finland" as country, "XX", fields on a person): junk is dropped and the place is still looked up by name (test in Task 3).
- Lookups turned off: `lookup_places` sends nothing even if called (test in Task 5).

---

### Task 1: Built-in country list and town types

**Files:**
- Create: `packaging/make_places_data.py`, `crates/core/data/countries.json`, `crates/core/data/town_types.json`, `crates/core/src/places.rs`
- Modify: `crates/core/src/lib.rs` (add `pub mod places;`)
- Test: `crates/core/tests/places.rs`

**Interfaces:**
- Produces: `pub const KEY_PLACE_LOOKUPS: &str = "place_lookups_enabled";`
- Produces: `pub struct Country { pub code: String, pub qid: String, pub lat: f64, pub lon: f64 }`
- Produces: `pub fn country_by_name(name: &str) -> Option<&'static Country>` (matches any language's label or alias via `normalize_text`), `pub fn country_by_code(code: &str) -> Option<&'static Country>` (case-insensitive ISO 3166-1 alpha-2), `pub fn country_by_qid(qid: &str) -> Option<&'static Country>`, `pub fn is_town_type(qid: &str) -> bool`.

- [ ] **Step 1: Write the generator.** `packaging/make_places_data.py` (standard library only, run with `python -I packaging/make_places_data.py`) queries `https://query.wikidata.org/sparql` with the project User-Agent and writes:
  - `countries.json`: `[{"code": "FI", "qid": "Q33", "lat": 64.0, "lon": 26.0, "names": ["Suomi", "Finland", "Finnland", …]}]` for items with ISO 3166-1 alpha-2 (P297) and coordinates (P625), all `rdfs:label` and `skos:altLabel` in every language, deduplicated, sorted by code.
  - `town_types.json`: a sorted array of QIDs of `wd:Q486972` (human settlement) and `wd:Q15284` (municipality) and all their `wdt:P279*` subclasses.
  Write both with sorted keys and one entry per line so diffs stay readable.
- [ ] **Step 2: Run it and commit the output.** Expected: `countries.json` has 240–260 entries; `town_types.json` contains `Q515` (city), `Q3957` (town), `Q532` (village), `Q856076` (municipality of Finland is a subclass, check it's present).
- [ ] **Step 3: Write the failing tests** in `crates/core/tests/places.rs`:

```rust
#[test] fn finds_countries_by_any_language_name() {
    assert_eq!(places::country_by_name("Ruotsi").unwrap().code, "SE");
    assert_eq!(places::country_by_name("sverige").unwrap().code, "SE");
    assert_eq!(places::country_by_name(" Suomi ").unwrap().code, "FI");
    assert!(places::country_by_name("Oulu").is_none());
}
#[test] fn finds_countries_by_code_and_qid() {
    assert_eq!(places::country_by_code("fi").unwrap().qid, "Q33");
    assert!(places::country_by_code("XX").is_none());
    assert_eq!(places::country_by_qid("Q34").unwrap().code, "SE");
}
#[test] fn knows_town_types() {
    assert!(places::is_town_type("Q515"));
    assert!(places::is_town_type("Q532"));
    assert!(!places::is_town_type("Q16970")); // church building
    assert!(!places::is_town_type("Q23397")); // lake
}
```

- [ ] **Step 4: Run** `cargo test -p juttusihti-core --test places`. Expected: FAIL, `places` not found.
- [ ] **Step 5: Implement** `crates/core/src/places.rs`: data via `include_str!("../data/…")`, parsed once into `OnceLock` maps (normalised name → index, code → index, qid → index; types in a `HashSet`). A name shared by two countries maps to neither.
- [ ] **Step 6: Run** the tests. Expected: PASS.
- [ ] **Step 7: Commit** `Places: built-in country list and town types from Wikidata`.

### Task 2: Saved places and lookup state in the store

**Files:**
- Create: `crates/core/migrations/0017_places.sql`
- Modify: `crates/core/src/db.rs:29` (add the migration; update the version assert at `db.rs:175` to 17), `crates/core/src/research.rs:24-36,530-565` (`NewLocation`, `add_location`), `crates/core/src/review.rs:275-345` (`LocationRow`, `locations`, `set_location_coordinates`), `crates/core/src/places.rs`
- Test: `crates/core/tests/places.rs`, existing `crates/core/tests/review.rs`, `crates/core/tests/store.rs`

**Interfaces:**
- Consumes: Task 1's `places` module.
- Produces (migration): `article_locations` gains `lookup_name TEXT`, `town TEXT`, `language TEXT`, `lookup_note TEXT`. New table:

```sql
CREATE TABLE saved_places (
    query             TEXT NOT NULL,           -- normalize_text of the query
    country           TEXT NOT NULL DEFAULT '', -- ISO code or ''
    latitude          REAL,
    longitude         REAL,
    source            TEXT NOT NULL,           -- 'wikidata:Q…' or 'not-found'
    ambiguous         INTEGER NOT NULL DEFAULT 0,
    note              TEXT,                    -- "Also possible: …"
    looked_up_at      INTEGER NOT NULL,
    last_mentioned_at INTEGER NOT NULL,
    PRIMARY KEY (query, country),
    CHECK ((latitude IS NULL) = (longitude IS NULL))
);
```

- Produces: `NewLocation` gains `pub lookup_name: Option<String>, pub town: Option<String>, pub language: Option<String>` (existing `country` holds the ISO code). Every existing `NewLocation { … }` literal gets `None` for them.
- Produces: `LocationRow` gains `pub lookup_note: Option<String>`.
- Produces in `places.rs`:
  - `pub struct PendingPlace { pub id: i64, pub name: String, pub lookup_name: Option<String>, pub town: Option<String>, pub country: Option<String>, pub language: Option<String> }`
  - `pub struct SavedPlace { pub query: String, pub country: String, pub coordinates: Option<(f64, f64)>, pub source: String, pub ambiguous: bool, pub note: Option<String>, pub looked_up_at: i64 }`
  - `impl Store { pub fn pending_places(&self, limit: u32) -> Result<Vec<PendingPlace>>; pub fn saved_place(&self, query: &str, country: &str) -> Result<Option<SavedPlace>>; pub fn save_place(&self, p: &SavedPlace) -> Result<()>; pub fn apply_place(&self, location: i64, coordinates: Option<(f64, f64)>, source: &str, ambiguous: bool, note: Option<&str>) -> Result<bool>; pub fn prune_saved_places(&self, unused_days: u32) -> Result<usize> }`

- [ ] **Step 1: Write the failing tests:**

```rust
#[test] fn pending_places_skip_placed_cleared_user_and_rejected() {
    // five AI places: plain, user-placed, cleared, rejected, not-found
    // pending_places(200) returns the plain one and the not-found one, oldest first
}
#[test] fn apply_place_never_overwrites_a_users_decision() {
    // place a location by hand, then apply_place(id, Some((65.0, 25.5)), "wikidata:Q3315", false, None)
    // returns Ok(false); row still has coordinate_source 'user' and the hand-placed coordinates.
    // Same for a cleared and a rejected location.
}
#[test] fn apply_place_keeps_status_suggested() {
    // apply_place on a suggested place returns Ok(true); status stays 'suggested',
    // coordinates and source 'wikidata:Q3315' are set, ambiguous and lookup_note as given
}
#[test] fn clearing_coordinates_marks_cleared() {
    // set_location_coordinates(id, None) → latitude NULL, coordinate_source 'cleared'
}
#[test] fn saved_places_round_trip_and_bump_on_use() {
    // save_place then saved_place("oulu", "FI") returns it; touch_saved_place("oulu", "FI")
    // sets last_mentioned_at to now and keeps looked_up_at
}
#[test] fn prune_removes_only_long_unused_saved_places() {
    // entries with last_mentioned_at 181 days ago removed, 179 days ago kept; prune returns 1;
    // article_locations coordinates untouched
}
```

- [ ] **Step 2: Run** `cargo test -p juttusihti-core`. Expected: the new tests FAIL to compile.
- [ ] **Step 3: Implement.** `pending_places`: `status <> 'rejected' AND latitude IS NULL AND (coordinate_source IS NULL OR coordinate_source = 'not-found')`, ordered by `id`, `LIMIT`. `apply_place` updates with the same `WHERE` plus `id = ?`, returns whether a row changed (this is what keeps a user's decision from being overwritten). `apply_place` takes no saved-place key; the caller bumps `last_mentioned_at` through `save_place` (an upsert that keeps `looked_up_at` when only `last_mentioned_at` changes; give it a separate `pub fn touch_saved_place(&self, query: &str, country: &str) -> Result<()>` for that). `set_location_coordinates(id, None)` writes `coordinate_source = 'cleared'`. `prune_saved_places` deletes where `last_mentioned_at < now - days*86400`.
- [ ] **Step 4: Run** `cargo test -p juttusihti-core`. Expected: all PASS, including the existing migration-version test now at 17.
- [ ] **Step 5: Commit** `Places: saved places and lookup state in the store`.

### Task 3: The AI writes places in a lookup-friendly form

**Files:**
- Modify: `crates/ai/src/prompts.rs:111-160,185-191,255-300` (schema, prompt text, validation), `crates/ai/src/runner.rs:853-905` (`persist_extraction`, cache payload)
- Test: the `#[cfg(test)]` module in `crates/ai/src/prompts.rs` (next to the test at line ~600), `crates/ai/tests/runner.rs`

**Interfaces:**
- Consumes: `places::country_by_code`, `sources::valid_lang`.
- Produces: `pub struct PlaceHint { pub lookup_name: Option<String>, pub town: Option<String>, pub country: Option<String> }`; `EntityHit` gains `pub place: Option<PlaceHint>` (only for `kind == Place`); `Extraction` gains `pub language: Option<String>`.

- [ ] **Step 1: Write the failing tests:**

```rust
#[test] fn place_hints_are_kept_and_cleaned() {
    // model output: {"name":"Helsingissä","kind":"place","role":"event_location","evidence":"…",
    //   "lookup_name":"Helsinki","town":"","country":"fi"}, article "language":"fi"
    // → place == Some(PlaceHint{lookup_name: Some("Helsinki"), town: None, country: Some("FI")}),
    //   language == Some("fi")
}
#[test] fn junk_place_hints_are_dropped() {
    // country "Finland" → None; "XX" → None; lookup_name of 300 chars → None;
    // hints on a person entity → place == None; language "Finnish" → None
}
#[test] fn runner_stores_place_hints_on_the_location() {
    // in tests/runner.rs, with the existing fake provider: after a run, the article_locations
    // row has lookup_name 'Helsinki', country 'FI', language 'fi', coordinates NULL
}
```

- [ ] **Step 2: Run** `cargo test -p juttusihti-ai`. Expected: FAIL to compile.
- [ ] **Step 3: Implement.** The schema's entity object gets `lookup_name`, `town`, `country` (strings, required, may be empty); the article object gets `language` (required when entities are asked for). Append to the entities step text: "For each place also give lookup_name: the place's own name in English or its usual local form, in base form, not inflected (Helsingissä → Helsinki); town: for a place smaller than a town (district, street, building, venue) the town it is in, else empty; country: the ISO 3166-1 alpha-2 code of its country. Leave a field empty rather than guess. Also give language: the article's ISO 639-1 code." Validation: trim, empty → `None`, names capped at `MAX_NAME_CHARS`, country kept only if `country_by_code` knows it (stored upper-case), language kept only if `valid_lang(l) == l`. The cached payload's entity objects include the three fields and the article's language, so replays from cache keep them.
- [ ] **Step 4: Run** `cargo test -p juttusihti-ai`. Expected: PASS; existing prompt tests updated only for the new required fields.
- [ ] **Step 5: Commit** `AI runs: places come with a lookup name, town and country`.

### Task 4: Wikidata client and picking the right town

**Files:**
- Create: `crates/ai/src/places.rs`
- Modify: `crates/ai/src/lib.rs` (`pub mod places;`), `crates/ai/Cargo.toml:11` (add reqwest feature `"gzip"`)
- Test: `crates/ai/tests/places.rs` (copy the local `serve` helper from `crates/ai/tests/sources.rs`)

**Interfaces:**
- Consumes: `places::is_town_type`, `places::country_by_qid`.
- Produces:
  - `pub struct Candidate { pub qid: String, pub label: Option<String>, pub coordinates: Option<(f64, f64)>, pub countries: Vec<String> /* P17 QIDs */, pub types: Vec<String> /* P31 QIDs */, pub population: Option<f64> }`
  - `pub struct Pick { pub qid: String, pub coordinates: (f64, f64), pub ambiguous: bool, pub others: Vec<String> /* labels of other qualifying candidates, at most 3 */ }`
  - `pub fn pick(candidates: &[Candidate], country_qid: Option<&str>) -> Option<Pick>`
  - `pub struct Wikidata { … }` with `pub fn new() -> Result<Self, String>`, `pub fn with_base(base: &str) -> Result<Self, String>`, `pub async fn search(&self, query: &str, lang: &str) -> Result<Vec<String>, String>` (QIDs), `pub async fn candidates(&self, qids: &[String], lang: &str) -> Result<Vec<Candidate>, String>`.

- [ ] **Step 1: Write the failing tests:**

```rust
#[test] fn picks_the_most_populous_town_in_the_country() {
    // Q1 city in Q33 pop 200_000; Q2 city in Q33 pop 5_000; Q3 city in Q30 pop 9_000_000
    // pick(&c, Some("Q33")) → qid "Q1", ambiguous false, others ["Q2 label"]
}
#[test] fn skips_candidates_that_are_not_towns_or_have_no_coordinates() {
    // a lake (Q23397) with coordinates and a city without coordinates → None
}
#[test] fn close_populations_or_no_populations_are_ambiguous() {
    // two cities 100_000 and 60_000 → ambiguous (second ≥ half of first); 100_000 and 40_000 → not
    // two cities with no population → first one, ambiguous
}
#[test] fn no_country_filter_when_none_given() { /* Q3 wins */ }
#[tokio::test] async fn search_sends_one_polite_request() {
    // request line contains action=wbsearchentities, search=Oulu, language=fi, type=item,
    // limit=10, format=json, maxlag=5; headers carry the Juttusihti User-Agent and Accept-Encoding gzip
}
#[tokio::test] async fn candidates_batch_ids_and_parse_claims() {
    // ids=Q1%7CQ2 (or Q1|Q2), props=claims|labels; parses P625 lat/lon, P17, P31, P1082 (largest
    // value when several), label in the given language else English
}
#[tokio::test] async fn backs_off_on_maxlag_and_ratelimited_then_gives_up() {
    // replies: {"error":{"code":"maxlag"}}, {"error":{"code":"ratelimited"}}, then 200 → Ok after 3 requests;
    // four errors in a row → Err after 4 requests. Use a test-only short backoff (with_base sets it).
}
```

- [ ] **Step 2: Run** `cargo test -p juttusihti-ai --test places` and the unit tests. Expected: FAIL.
- [ ] **Step 3: Implement.** Base `https://www.wikidata.org/w/api.php`; GET only; 15 s timeouts and no redirects as in `Sources::with_bases`; body cap 1 MiB. Backoff: up to 3 retries on `maxlag`/`ratelimited`/HTTP 429/503, waiting `Retry-After` when given, else 5 s, 10 s, 20 s. Error text never includes the URL. `pick`: qualifying = has coordinates, any type `is_town_type`, and (no country filter or `countries` contains it); sort by population descending, `None` last; ambiguous when no candidate has a population and more than one qualifies, or the second's population ≥ 0.5 × the first's.
- [ ] **Step 4: Run** the tests. Expected: PASS.
- [ ] **Step 5: Commit** `Places: Wikidata client and town picking`.

### Task 5: Looking up pending places

**Files:**
- Modify: `crates/ai/src/places.rs`
- Test: `crates/ai/tests/places.rs`

**Interfaces:**
- Consumes: Task 2's store functions, Task 4's `Wikidata` and `pick`, Task 1's country functions.
- Produces:
  - `pub struct LookupSummary { pub placed: u32, pub not_found: u32, pub from_saved: u32, pub requests: u32, pub stopped: Option<String> }`
  - `pub async fn lookup_places(db: &Arc<Mutex<Store>>, wd: &Wikidata, limit: u32, progress: impl FnMut(usize, usize)) -> LookupSummary` (`progress(done, total)`).

- [ ] **Step 1: Write the failing tests** (temp store + local server):

```rust
#[tokio::test] async fn does_nothing_when_lookups_are_off() {
    // setting absent → summary all zero, server saw 0 requests, places untouched
}
#[tokio::test] async fn countries_never_reach_wikidata() {
    // place "Ruotsi" (no hints) → coordinates from countries.json, source 'country-list', 0 requests
}
#[tokio::test] async fn one_town_in_many_articles_is_looked_up_once() {
    // 3 articles mention "Oulu" (country FI) → placed 3, from_saved 2, server saw exactly 2 requests
    // (search + candidates); saved_places has one row
}
#[tokio::test] async fn falls_back_to_the_article_language_then_records_not_found() {
    // English search returns nothing, Finnish search returns nothing → 2 requests,
    // location source 'not-found'; saved place 'not-found'; a second pass sends 0 requests;
    // with looked_up_at 31 days ago, a pass searches again
}
#[tokio::test] async fn uses_the_town_for_places_smaller_than_a_town() {
    // name "Pohjantie", town "Oulu" → search query is "Oulu"
}
#[tokio::test] async fn stops_on_network_failure_and_leaves_places_pending() {
    // server unreachable → stopped Some(..), placed 0, pending_places still returns both
}
#[tokio::test] async fn ambiguity_and_alternatives_reach_the_location() {
    // pick ambiguous with others ["Springfield (Missouri)"] → ambiguous 1, lookup_note "Also possible: Springfield (Missouri)"
}
```

- [ ] **Step 2: Run** the tests. Expected: FAIL.
- [ ] **Step 3: Implement** per place, in order, holding the store lock only between requests:
  1. If `setting(KEY_PLACE_LOOKUPS)` isn't `"1"`, return the empty summary.
  2. Country check: `country_by_name(lookup_name or name)`, or the hint's country when the name itself is that country → `apply_place(…, "country-list", false, None)`.
  3. Query = `town` or `lookup_name` or `name`; key = (`normalize_text(query)`, country or `""`). A saved place found less than 30 days ago (for `not-found`) or any time (for a match) → apply it, `touch_saved_place`, count `from_saved`.
  4. Else search English, then `language` if set and not `en`; after each search, `candidates` for its QIDs and `pick` with the country's QID; stop at the first pick. Save the result (match or `not-found`) and apply it.
  5. On a request error: set `stopped`, stop the pass; already-applied places stay applied.
- [ ] **Step 4: Run** the tests. Expected: PASS.
- [ ] **Step 5: Commit** `Places: look up pending places through saved places and Wikidata`.

### Task 6: Lookups after every AI run, disclosure, cleanup at start

**Files:**
- Modify: `crates/app/src/research.rs:1204-1253` (`run_session`), `crates/app/src/research.rs:1162-1180` (consent text), `crates/app/src/quick.rs:~456` (quick-run note), `crates/app/src/app.rs:~1577-1610` (startup housekeeping)
- Test: `crates/app` unit test next to `model_to_send`'s tests for the consent text helper

**Interfaces:**
- Consumes: `lookup_places`, `Wikidata::new`, `KEY_PLACE_LOOKUPS`, `prune_saved_places`.
- Produces: `pub(crate) fn places_note(lookups_on: bool) -> Option<&'static str>` in `research.rs`.

- [ ] **Step 1: Write the failing test:** `places_note(false) == None`; `places_note(true) == Some("Place names found are then looked up on Wikidata to put them on the map; only the names and a language code are sent.")`.
- [ ] **Step 2: Run** `cargo test -p juttusihti-app places_note`. Expected: FAIL.
- [ ] **Step 3: Implement.** In `run_session`, after the runner finishes with `Ok` and the session's tasks include `Task::Entities`, call `lookup_places(&shared, &wd, 200, …)` inside the stream, sending `RunEvent::Progress(Progress::Stage { name: "Looking up places on Wikidata", requests: total })` first and `Progress::Note(format!("Looking up places on Wikidata · {done} of {total}"))` every 10 places and at the end; a `stopped` reason becomes one `Progress::Note("Place lookup stopped: {reason}. The rest stay unplaced and are tried next time.")`. The run's result is unchanged by the lookup. Show `places_note` under the consent checkbox in research and under the quick run's "Sends the headline…" note, reading the setting when each screen loads. At startup, next to `apply_retention`, run `prune_saved_places(180)` and log the count.
- [ ] **Step 4: Run** `cargo test -p juttusihti-app` and `cargo build -p juttusihti-app`. Expected: PASS.
- [ ] **Step 5: Commit** `Places: look up places after AI runs, say so before the run`.

### Task 7: Map screen: turn-on notice, look-up button, sources shown

**Files:**
- Modify: `crates/app/src/map_view.rs` (whole file: state, `Msg`, `view`, `view_places`, credit strip), `crates/app/src/app.rs:614` if `State::new` changes
- Test: unit tests at the bottom of `crates/app/src/map_view.rs`

**Interfaces:**
- Consumes: `KEY_PLACE_LOOKUPS`, `lookup_places`, `Wikidata`, `LocationRow.lookup_note`.
- Produces: `fn source_label(source: Option<&str>, has_coordinates: bool) -> &'static str`; `fn wikidata_url(source: &str) -> Option<String>`; new `Msg` variants `EnableLookups`, `LookUp`, `LookedUp(Result<LookupSummary, String>)`, `OpenLink(String)`.

- [ ] **Step 1: Write the failing tests:**

```rust
#[test] fn source_labels() {
    assert_eq!(source_label(Some("wikidata:Q1757"), true), "Wikidata");
    assert_eq!(source_label(Some("country-list"), true), "Country list (from Wikidata)");
    assert_eq!(source_label(Some("user"), true), "Placed by you");
    assert_eq!(source_label(Some("not-found"), false), "Not found on Wikidata");
    assert_eq!(source_label(Some("cleared"), false), "Not placed (cleared)");
    assert_eq!(source_label(None, false), "Not placed");
}
#[test] fn wikidata_links() {
    assert_eq!(wikidata_url("wikidata:Q1757").as_deref(), Some("https://www.wikidata.org/wiki/Q1757"));
    assert_eq!(wikidata_url("wikidata:Q1757x"), None);
    assert_eq!(wikidata_url("user"), None);
}
```

- [ ] **Step 2: Run** `cargo test -p juttusihti-app map_view`. Expected: FAIL.
- [ ] **Step 3: Implement.**
  - `load` also reads `KEY_PLACE_LOOKUPS`. While off, `view` returns only the title and a card: "The map needs place lookups. To put places on the map, Juttusihti looks up the names of places found by AI on Wikidata, run by the Wikimedia Foundation. Only place names and the language to search in are sent, never article text, titles or links. Found coordinates are saved on this computer and deleted after 180 days unused." with the main button "Turn on place lookups".
  - `EnableLookups` saves `"1"`, reloads, and shows "Look up the {n} places already found" when places are unplaced.
  - Above the map: "{n} places found, {m} on the map" and, when some are pending and no lookup runs, "Look up places"; while it runs, "Looking up places on Wikidata…"; afterwards one line from the summary ("Placed 41 · 12 not found on Wikidata · 3 from saved places") or the stop reason.
  - `view_places`: replace the "AI-suggested places have no coordinates…" note with "Places looked up automatically are AI suggestions: check them, then Confirm, Place on map or Clear."; the coordinate line becomes "{lat:.4}, {lon:.4} · {source_label}", a Wikidata source is a link button (`OpenLink(wikidata_url)`), ambiguous places show "⚠ Several places have this name" plus `lookup_note`.
  - The credit strip always shows "Places: Wikidata" (opens `https://www.wikidata.org/`), next to the OSM credit when tiles are on.
  - Update the module doc comment at the top of the file.
- [ ] **Step 4: Run** `cargo test -p juttusihti-app` and `cargo clippy -p juttusihti-app -- -D warnings`. Expected: PASS. Then run the app against a copy of a database (`JUTTUSIHTI_DATA_DIR`), turn lookups on, press "Look up places", and check markers appear.
- [ ] **Step 5: Commit** `Map: turn-on notice, place lookups and where each place came from`.

### Task 8: Docs and help

**Files:**
- Modify: `docs/development.md:264-267`, `docs/guide.md:455-457`, `crates/app/src/help.rs:123`, `CHANGELOG.md`

- [ ] **Step 1: Update** `development.md`: replace "There is no geocoder…" with how lookups work (Wikidata only, serial with `maxlag`, saved places, 180/30-day rules, Nominatim not used because its policy forbids automatic lookups) and the data generator.
- [ ] **Step 2: Update** the guide and help with a "Where map data comes from" paragraph: the AI finds places and rewrites names; Wikidata gives coordinates and the built-in country list; OpenStreetMap gives tiles when on; what is sent, when, and what is kept. Replace "Places named by AI have no coordinates: check the evidence and use Place on map."
- [ ] **Step 3: Add** a CHANGELOG entry under the unreleased section.
- [ ] **Step 4: Run** `cargo test --workspace`. Expected: PASS (help text has no tests that pin the old wording; fix any that do).
- [ ] **Step 5: Commit** `Docs: where map data comes from`.
