# Check AI Findings Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Turn the Review screen into an optional "Check AI findings" screen that says what each click changes, decides names once, and can undo.

**Architecture:** `crates/core/src/review.rs` gets one decision function that returns what it changed, so undo works the same for a row, a name and a bulk click. The report query in `crates/analytics` counts unchecked names. `crates/app/src/review.rs` is rewritten on top of those.

**Tech Stack:** Rust 2024, iced 0.14, rusqlite, DuckDB. No new dependencies.

**Spec:** `docs/superpowers/specs/2026-12-21-check-ai-findings-design.md`

## Global Constraints

- No database schema change; statuses stay suggested / confirmed / rejected.
- A later AI run never overrides a decision on a name in an article.
- Unconfirmed findings stay marked wherever they are used.
- Lists show at most 300 rows; counts, name buttons and bulk buttons cover everything.
- Copy is used exactly as in spec sections 1–5. Buttons: "Correct", "Wrong", "Mark all correct", "Mark all wrong", "Undo". Toggle: "Show checked items".
- Work on branch `check-ai-findings`, made after the picture-line fix is committed (it touches `app.rs` and `CHANGELOG.md` too).
- Each task ends with `cargo fmt --all --check` and `cargo clippy --workspace --all-targets -- -D warnings` clean.

## Review Focus

1. One article mentions a name in two roles: it counts as one article, and the name button decides both roles (Task 2).
2. A run has more than 300 names: "Mark all" still decides every one, and Undo restores every one (Task 1).
3. Changing a link's type and then pressing Undo brings back the old type, not just the old status (Task 1).
4. An item was decided again elsewhere before Undo: the newer decision stays (Task 1).
5. A name is confirmed in one role and unchecked in another in the same article: the report counts the article once, as confirmed (Task 3).

---

### Task 1: Decisions that can be undone

**Files:** Modify `crates/core/src/review.rs`; test `crates/core/tests/review.rs`

**Interfaces — Produces:**

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewTarget {
    Mention(i64),
    Name { session: i64, entity: i64 },          // unchecked mentions only
    Relationship(i64),
    Relevance(i64),
    All { session: i64, kind: ReviewKind },      // unchecked items only
}
/// What one decision changed; opaque to the app.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReviewUndo { /* per row: table, id, status before and after, and for links kind and origin before and after */ }
impl ReviewUndo { pub fn len(&self) -> usize; pub fn is_empty(&self) -> bool; }

impl Store {
    pub fn decide_review(&mut self, target: ReviewTarget, status: Status) -> Result<ReviewUndo>;
    pub fn retype_relationship(&mut self, id: i64, kind: RelationshipKind) -> Result<ReviewUndo>; // was Result<()>
    /// Restores rows still as the decision left them; returns how many.
    pub fn undo_review(&mut self, undo: &ReviewUndo) -> Result<usize>;
}
```

`decide_mention`, `decide_relationship`, `decide_relevance` and `bulk_decide_session` are removed; `decide_review` replaces them. A single-row target that does not exist is `Error::NotFound`; an empty `Name` or `All` is an empty undo. Each call is one transaction. A retype that clashes keeps today's "these articles already have a link of that type" error.

- [ ] **Step 1: Write the failing tests** (use the file's `seeded` and `suggestion` helpers)

```rust
#[test] fn a_name_decision_skips_decided_mentions_and_other_runs()
// Helsinki in ids[0], ids[1], ids[2] from s1 and ids[3] from s2; the ids[0] mention is Confirmed first.
//   let undo = s.decide_review(ReviewTarget::Name { session: s1, entity: hki }, Status::Rejected).unwrap();
//   assert_eq!(undo.len(), 2);
//   ids[0] stays Confirmed; ids[3] stays Suggested.
//   assert_eq!(s.undo_review(&undo).unwrap(), 2);  ids[1] and ids[2] are Suggested again.

#[test] fn bulk_decisions_cover_more_than_a_page_and_undo()
// 301 different names in ids[0] from s1; All { session: s1, kind: Entities } to Rejected.
//   assert_eq!(undo.len(), 301); assert_eq!(s.undo_review(&undo).unwrap(), 301);
//   all 301 are Suggested again.

#[test] fn undo_brings_back_a_links_type()
// AI SameEvent link, retyped to FollowUp, undone:
//   kind is SameEvent and status is Suggested.

#[test] fn undo_leaves_a_newer_decision_alone()
// Mention decided Rejected (undo a), then Confirmed:
//   assert_eq!(s.undo_review(&a).unwrap(), 0); the mention stays Confirmed.

#[test] fn deciding_a_missing_row_is_not_found()
//   assert!(matches!(s.decide_review(ReviewTarget::Mention(999), Status::Confirmed), Err(Error::NotFound)));
```

- [ ] **Step 2: Run** `cargo test -p juttusihti-core --test review` — expected: compile errors for the missing types.
- [ ] **Step 3: Implement** the interface above. Read the affected rows, then update, inside the transaction.
- [ ] **Step 4: Move existing callers over**: the older tests in the same file, and `crates/app/src/review.rs`, where the returned undo is dropped for now.
- [ ] **Step 5: Run** `cargo test -p juttusihti-core --test review` and `cargo build -p juttusihti` — expected: pass.
- [ ] **Step 6: Commit** `Review: decisions report what they changed and can be undone`

### Task 2: One row per name, useful findings first

**Files:** Modify `crates/core/src/review.rs`; test `crates/core/tests/review.rs`

**Interfaces — Produces:**

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NameRow {
    pub entity_id: i64,
    pub name: String,
    pub kind: EntityKind,
    pub articles: u64,              // different articles among `mentions`
    pub unchecked: u64,             // mentions still Suggested
    pub mentions: Vec<MentionRow>,  // newest article first
}
pub fn session_names(&self, session: i64, only_pending: bool, limit: u32) -> Result<Vec<NameRow>>;
```

`limit` counts names. Order: most articles, then name ignoring case. `session_names` replaces `session_mentions`. In all three lists, `only_pending = false` now includes rejected rows. `ReviewCounts::entities` counts different names with an unchecked mention. `session_relevance` orders clickbait, duplicate, unrelated, low_information, possibly_relevant, relevant, then newest first.

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn names_are_grouped_with_the_most_mentioned_first()
// s1: Oulu in ids[0]; Helsinki in ids[0] as event_location and as mentioned, and in ids[1].
//   names are ["Helsinki", "Oulu"]; Helsinki has articles 2, unchecked 3, mentions.len() 3.
//   review_counts(s1).entities == 2. With limit 1, only Helsinki, still with 3 mentions.
//   Deciding Name { s1, Helsinki } changes 3 rows.

#[test] fn checked_items_include_the_wrong_ones()
// Reject one name, one link, one relevance row:
//   each list with only_pending = true leaves it out; with false returns it as Rejected.

#[test] fn clickbait_and_repeats_come_first()
// relevant, low_information, clickbait, duplicate on ids[0..4]:
//   classes are ["clickbait", "duplicate", "low_information", "relevant"].
```

- [ ] **Step 2: Run** `cargo test -p juttusihti-core --test review` — expected: `session_names` not found.
- [ ] **Step 3: Implement**; pick the names with a limited query first, then load their mentions, so the limit never cuts a name in half.
- [ ] **Step 4: Update the older test** `queues_are_scoped_to_their_session`: it uses `session_names`, and its "relevant articles are listed first" assertion becomes clickbait first. In the app, show each name's mentions as the flat list it has today, until Task 4.
- [ ] **Step 5: Run** the same test command and `cargo build -p juttusihti` — expected: pass.
- [ ] **Step 6: Commit** `Review: one entry per name, clickbait and repeats first`

### Task 3: The report counts unchecked names

**Files:** Modify `crates/analytics/src/lib.rs:314`, `crates/app/src/reports.rs`; test `crates/analytics/tests/reports.rs` and the tests in `reports.rs`

**Interfaces — Produces:** `CooccurrenceRow` gains `pub confirmed: i64`: articles where both names have a confirmed mention. `articles` counts articles where both have a mention that is not rejected.

- [ ] **Step 1: Write the failing test**

```rust
#[test] fn names_together_count_unchecked_but_never_wrong_ones()
// Three articles inside the window mention Venäjä and Ukraina (link_entity, Origin::Ai).
//   Article 1: both confirmed, and Venäjä also has an unchecked second role.
//   Article 2: both unchecked.  Article 3: Ukraina rejected.
//   One row: articles == 2, confirmed == 1.
```

  In `reports.rs`, test a pure `fn pair_text(c: &CooccurrenceRow) -> String`:
  `"Venäjä + Ukraina: 5 articles (2 confirmed)"`.

- [ ] **Step 2: Run** `cargo test -p juttusihti-analytics --test reports` — expected: no field `confirmed`.
- [ ] **Step 3: Implement** the query (group mentions by article and entity with `bool_or(status = 'confirmed')` before joining) and `pair_text`. The CSV headers become `entity_a, entity_b, articles, confirmed`. The section title becomes "Names appearing together". The intro's second sentence becomes: "Label charts count confirmed labels only. Names the AI found are counted unless you marked them wrong, with the confirmed number shown."
- [ ] **Step 4: Run** `cargo test -p juttusihti-analytics` and `cargo test -p juttusihti reports` — expected: pass.
- [ ] **Step 5: Commit** `Reports: names together count unchecked findings, marked as such`

### Task 4: The screen

**Files:** Modify `crates/app/src/review.rs`, `crates/app/src/app.rs` (Review messages, status bar button), `crates/app/src/rail.rs:37`, `crates/app/src/research.rs:1206`; any review button in `quick.rs`. Tests in `crates/app/src/review.rs` and `app.rs`.

**Interfaces — Consumes:** everything from Tasks 1 and 2. **Produces:**

```rust
pub enum Tab { Clickbait, Names, Links, Summary }
pub enum Msg { /* existing ones, plus */ Decide(ReviewTarget, Status), Decided(Result<(String, ReviewUndo), String>), Undo, Expand(i64), OpenScreen(Screen) }
fn first_tab(c: ReviewCounts) -> Tab;
fn done_text(what: &str, status: Status, articles: u64) -> String;
```

- [ ] **Step 1: Write the failing tests**

```rust
// first_tab: relevance > 0 → Clickbait; else entities > 0 → Names; else relationships > 0 → Links;
//            else has_summary → Summary; else Clickbait.
// done_text("Venäjä", Status::Rejected, 8) == "Venäjä marked wrong in 8 articles."
// done_text("Venäjä", Status::Confirmed, 1) == "Venäjä marked correct in 1 article."
// Decided(Ok(..)) stores the text and undo; an empty undo shows no Undo; Undo clears it;
//   Select(another run) clears it; Decided(Err(e)) keeps the previous undo and shows e.
// Reloading after a decision keeps the current tab, even when it is now empty.
// Expand(id) twice opens and closes the name.
// In app.rs: Review(OpenScreen(Screen::Labels)) shows the Labels screen.
// view() builds for every tab, with and without a run.
```

- [ ] **Step 2: Run** `cargo test -p juttusihti review` — expected: compile errors.
- [ ] **Step 3: Implement** the screen as in spec sections 1–4:
  - Title, introduction and the line with links to Labels, Categories (`Screen::Organise`) and Map, all visible without hovering.
  - Tab labels "Clickbait & repeats (n)", "Names (n)", "Linked stories (n)", "Summary"; each tab opens with its text from the spec's table.
  - `first_tab` is used only when a run is opened or picked.
  - A name row shows "Venäjä · place · 8 articles", an arrow, Correct and Wrong; opened, it lists each article with role, quote and its own buttons. With nothing unchecked it shows its state instead of both buttons: "Correct", "Wrong" or "Mixed".
  - For a decided row, only the other choice is offered, as today.
  - Messages for the rest: "Link marked wrong.", "Article marked correct.", "Link type changed.", "241 names marked correct." (also "links" and "articles").
  - "Mark all" buttons are both quiet buttons; "n not checked" replaces "n pending".
- [ ] **Step 4: Rename the ways in**: the rail, the button in Custom analysis, and the buttons after a run all say "Check AI findings".
- [ ] **Step 5: Run** `cargo test -p juttusihti` — expected: pass.
- [ ] **Step 6: Look at it** in the real app on a copy of the data, input to its own window only: each tab, one name opened, Wrong then Undo, and a 900 px wide window, where nothing may be cut off.
- [ ] **Step 7: Commit** `Check AI findings: say what each choice does, group names, undo`

### Task 5: Help, guide, changelog

**Files:** Modify `crates/app/src/help.rs:108`, `docs/guide.md:436`, `CHANGELOG.md` (Unreleased), `docs/development.md:234`

- [ ] **Step 1: Rewrite the Review section** in help and guide as "Check AI findings": what it holds, that it is optional, what Correct and Wrong change per tab, Undo, and where labels, categories and map places are checked. Drop the claim that summaries are confirmed. Keep that ✨ on Uncategorized saves directly and never changes a category the user chose.
- [ ] **Step 2: Find leftovers**: `grep -rnE "\bReview\b|Review suggestions" crates/app/src/help.rs docs/guide.md docs/development.md README.md`. Update those that mean this screen. In `help.rs:54` and `docs/guide.md:62`, "without Review" becomes "without asking you to check them".
- [ ] **Step 3: Changelog**, under Changed: the new screen and name, and that the names report now includes unchecked names. Under Fixed: findings marked wrong can be shown and changed again.
- [ ] **Step 4: Run** `cargo test --workspace` — expected: pass.
- [ ] **Step 5: Commit** `Docs: Check AI findings in help, guide and changelog`
