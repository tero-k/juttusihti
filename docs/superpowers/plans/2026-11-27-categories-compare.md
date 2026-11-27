# Compare the AI's categories with your own: Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Replace "Suggest categories" with "✨ Compare with AI": the AI proposes its own category set blind, the app pairs it with the user's categories by shared terms, and the user picks Yours / AI / Both / Add / Skip per row before one Apply.

**Architecture:** A new core module `category_compare.rs` owns the types, the input queries, the pure pairing/row/move logic and the apply transaction. `crates/ai/src/categorize.rs` is rewritten to one blind request that returns an `AiProposal`. A new app module `organise_compare.rs` replaces `organise_draft.rs` (consent panel + comparison view). The old draft code (`category_draft.rs`, `organise_draft.rs`) is deleted at the end.

**Tech Stack:** Rust, rusqlite, iced 0.14, serde_json; existing `juttusihti_ai::Client`, `budget::Guard`, `ai_suggestions` table.

**Spec:** `docs/superpowers/specs/2026-11-27-categories-compare-design.md`

## Global Constraints

- The AI never sees category names or mappings; it sees term ids, term texts, feed titles, up to 150 headlines from feeds with no terms, and group names with ids.
- Terms sent: up to `MAX_TERMS` (400) non-ignored terms, mapped and unsorted, ordered by `BY_ARTICLES`.
- A term moves into an accepted AI category only if it is unsorted or its current category is on a row set to **AI** or **Both**. Ignored terms are never touched. Terms not sent are never touched.
- The user's categories are never deleted; ids are kept on rename, so manual article categories, favourites, hidden state, feed defaults, group and position survive.
- Defaults: paired rows **Yours**, unpaired AI categories **Add**.
- Nothing is saved before Apply; Apply is one transaction; stale ids are skipped and counted.
- Draft kind `category_compare`; it stores the validated proposal plus the user's edits, never the computed pairing.
- Usage is recorded with operation `categorize`; estimate, consent and per-run limits as today (`run_limits`, `over_limit`, `limit_line`).
- UI copy: button "✨ Compare with AI"; view heading "✨ AI suggestions — nothing is saved until you apply"; match line "The AI's categories match yours."

## Review Focus

1. **A term the AI lists in two categories** — keep the first, drop the second (Task 4 parse test).
2. **User has categories but no groups and the AI returns `new:` groups** — new groups are created only when a category actually lands in them; his paired ungrouped categories go into them (Task 3 apply test).
3. **User has groups and the AI still returns a `new:` group ref** — the category falls back to Ungrouped, no group is created (Task 4 parse test).
4. **A mapping changed between the run and Apply** (term now ignored, or now in a Yours category) — the term stays put and is counted as skipped (Task 3 apply test).
5. **The AI returns zero categories, or only vague terms** — the run reports "The AI suggested no categories. Nothing was saved." and no draft is stored (Task 5 test).

---

## File Structure

| File | Responsibility |
|---|---|
| `crates/core/src/category_compare.rs` (new) | Types, input queries, pairing, rows, moves, apply, draft storage |
| `crates/core/migrations/0013_category_compare.sql` (new) | Sets aside pending `category_plan` drafts |
| `crates/core/tests/compare.rs` (new) | Store-level tests for the module |
| `crates/ai/src/categorize.rs` (rewrite) | One blind request: build, estimate, parse, send |
| `crates/ai/tests/categorize.rs` (rewrite) | Request shape and parse validation |
| `crates/app/src/organise_compare.rs` (new) | Consent panel and the comparison view |
| `crates/app/src/organise.rs` (modify) | Wire the new module in place of `organise_draft` |
| `crates/app/src/organise_draft.rs`, `crates/core/src/category_draft.rs` (delete) | Old draft |
| `crates/app/src/help.rs`, `docs/guide.md`, `docs/development.md`, `CHANGELOG.md` (modify) | Copy |

---

### Task 1: Core types, input queries and draft storage

**Files:**
- Create: `crates/core/src/category_compare.rs`, `crates/core/migrations/0013_category_compare.sql`, `crates/core/tests/compare.rs`
- Modify: `crates/core/src/lib.rs` (add `pub mod category_compare;`), `crates/core/src/db.rs` (register 0013 after 0012)

**Interfaces:**
- Produces (all in `juttusihti_core::category_compare`, `Serialize`/`Deserialize`/`Clone`/`Debug`/`PartialEq` on the data types):
  - `pub const COMPARE_KIND: &str = "category_compare"; pub const COMPARE_PROMPT_VERSION: &str = "compare-1"; pub const MAX_HEADLINES: usize = 150;`
  - `pub enum GroupRef { Existing(GroupId), New(u32) }`
  - `pub struct AiGroup { pub temp: u32, pub name: String }`
  - `pub struct AiCategory { pub temp: u32, pub name: String, pub group: Option<GroupRef>, pub terms: Vec<TermId> }`
  - `pub struct AiProposal { pub groups: Vec<AiGroup>, pub categories: Vec<AiCategory>, pub vague: Vec<TermId> }` with `fn is_empty(&self) -> bool` (no categories)
  - `pub enum Choice { Yours, Ai, Both, Add, Skip }`
  - `pub enum Pairing { Auto, With(CategoryId), None }`
  - `pub struct RowEdit { pub choice: Option<Choice>, pub name: Option<String>, pub group: Option<Option<GroupRef>>, pub pairing: Pairing }` (`Default`: all `None`, `Pairing::Auto`)
  - `pub struct CompareDraft { pub proposal: AiProposal, pub edits: BTreeMap<u32, RowEdit> }` keyed by `AiCategory::temp`; `#[serde(default)]` on `edits`
  - `pub struct CompareInput { pub groups: Vec<Group>, pub terms: Vec<TermRow>, pub headlines: Vec<String>, pub more_terms: usize }`
  - `pub struct Mine { pub id: CategoryId, pub name: String, pub group_id: Option<GroupId>, pub hidden: bool, pub terms: Vec<TermId> }`
  - `impl Store`: `compare_input(&self, max_terms: usize, max_headlines: usize) -> Result<CompareInput>`, `compare_mine(&self) -> Result<Vec<Mine>>`, `save_compare_draft(&self, d: &CompareDraft, provider: Provider, model: &str) -> Result<i64>`, `pending_compare_draft(&self) -> Result<Option<(i64, CompareDraft)>>`, `update_compare_draft(&self, id: i64, d: &CompareDraft) -> Result<()>`, `discard_compare_draft(&self, id: i64) -> Result<()>`

- [ ] **Step 1: Write the failing tests** in `crates/core/tests/compare.rs` (copy the `feed`/`entry`/`ingest_unsorted` helpers from `tests/categories.rs`):
  - `input_sends_mapped_and_unsorted_but_not_ignored_terms`: terms "a" (mapped to category X), "b" (unsorted), "c" (ignored) → `compare_input(400, 150).terms` names == `{"a","b"}`, `more_terms == 0`.
  - `input_caps_terms_and_counts_the_rest`: 5 non-ignored terms, `compare_input(2, 150)` → `terms.len() == 2`, `more_terms == 3`.
  - `headlines_come_only_from_feeds_without_terms`: feed A with a term-bearing article "Alpha", feed B with a termless article "Beta" → `headlines == vec!["Beta"]`; `compare_input(400, 0).headlines` is empty.
  - `mine_lists_every_category_with_its_mapped_terms`: categories X (mapped term a, hidden) and Y (none) → `compare_mine()` contains `Mine { name: "X", hidden: true, terms: vec![a], .. }` and `Mine { name: "Y", terms: vec![], .. }`.
  - `draft_round_trips_and_discard_hides_it`: save → `pending_compare_draft()` returns an equal draft; `update_compare_draft` with an edit → pending reflects it; discard → `None`; update after discard → `Err(Error::NotFound)`.
  - `upgrade_sets_aside_a_pending_category_plan`: insert an `ai_suggestions` row with kind `category_plan`, status `suggested` into a DB at user_version 12, run migrations → its status is `rejected`.

- [ ] **Step 2: Run and see them fail**

Run: `cargo test -p juttusihti-core --test compare`
Expected: compile errors (module missing).

- [ ] **Step 3: Implement.** Migration 0013: `UPDATE ai_suggestions SET status = 'rejected', decided_at = CAST(strftime('%s','now') AS INTEGER) WHERE kind = 'category_plan' AND status = 'suggested';` (check `decided_at`'s unit against `crate::now()` and match it). Terms query is today's `category_plan_input` query with the condition `t.ignored = 0` only. Headlines: `SELECT a.title FROM articles a WHERE NOT EXISTS (SELECT 1 FROM feed_terms t WHERE t.feed_id = a.feed_id) ORDER BY a.effective_at DESC, a.id DESC LIMIT ?`. Storage functions mirror `save_category_draft`/`pending_category_draft`/`update_category_draft`/`discard_category_draft` with `COMPARE_KIND`, including "unreadable draft is set aside".

- [ ] **Step 4: Run the tests**

Run: `cargo test -p juttusihti-core --test compare`
Expected: PASS.

- [ ] **Step 5: Commit** `git commit -am "Compare drafts: types, input and storage"` (add the new files first).

---

### Task 2: Pairing and rows (pure)

**Files:**
- Modify: `crates/core/src/category_compare.rs`
- Test: unit tests in a `#[cfg(test)] mod tests` in the same file

**Interfaces:**
- Consumes: Task 1 types.
- Produces:
  - `pub const MIN_SHARED: usize = 2;` and the rule: an AI category *A* pairs with *U* when shared ≥ `MIN_SHARED` **or** shared × 3 ≥ |T(A)| (and shared ≥ 1).
  - `pub fn auto_pairs(ai: &[AiCategory], mine: &[Mine]) -> BTreeMap<u32, CategoryId>` — greedy one-to-one by highest shared count (ties: lower `temp`, then lower category id), then normalised-name fallback among the still unpaired.
  - `pub enum Row { Pair { ai: u32, mine: CategoryId, shared: usize, choice: Choice }, New { ai: u32, choice: Choice }, Kept { mine: CategoryId } }`
  - `pub struct Rows { pub rows: Vec<Row>, pub matches_yours: bool, pub name_taken: BTreeMap<u32, CategoryId> }`
  - `pub fn rows(draft: &CompareDraft, mine: &[Mine]) -> Rows` — applies `RowEdit::pairing` over `auto_pairs` (`With(id)` wins and removes that id from any other auto pair; a `With` to a category that no longer exists falls back to `Auto`); default choice `Yours` for pairs and `Add` for new; an edit's `choice` is used only when valid for the row kind (Yours/Ai/Both on Pair; Add/Skip on New), else the default. Row order: pairs and new rows in AI order, then kept rows by name.
  - `pub fn ai_name(draft: &CompareDraft, temp: u32) -> &str` (edited name or the AI's).
  - `matches_yours`: no `New` rows and every `Pair` has equal normalised names.
  - `name_taken`: for rows whose choice is **Both** or **Add**, the `ai_name` normalises to an existing category's name → that category id.

- [ ] **Step 1: Write the failing tests:**
  - `pairs_by_shared_terms`: AI "Climate" terms [1,2,3]; mine "Environment" terms [1,2,9], "Economy" [3] → `auto_pairs == {temp: Environment}`.
  - `one_to_one_highest_overlap_wins`: two AI categories both overlapping "Tech" (3 vs 2 shared) → only the 3-shared one pairs.
  - `small_category_pairs_on_a_third`: AI terms [1,2,3], one shared → pairs; AI terms [1..=4], one shared → does not.
  - `name_fallback_pairs_when_no_terms_are_shared`: AI "Sport" with no overlap, mine "sport" with no terms → paired.
  - `manual_pairing_overrides_and_none_unpairs`: `Pairing::With(y)` moves the pair to y; `Pairing::None` yields a `New` row and the former partner a `Kept` row.
  - `defaults_are_yours_and_add`, `invalid_choice_for_row_kind_falls_back` (Add on a Pair → Yours).
  - `matches_yours_when_all_pairs_share_names` and false when one `New` row exists.
  - `both_or_add_with_a_taken_name_is_flagged`: New "Tech" while mine has unpaired "tech" with no shared terms and name fallback disabled by a `Pairing::None` edit → `name_taken[&temp] == tech_id`.

- [ ] **Step 2: Run** `cargo test -p juttusihti-core category_compare::tests` — Expected: FAIL (missing functions).

- [ ] **Step 3: Implement** the functions above with `normalize_text` for names.

- [ ] **Step 4: Run** the same command — Expected: PASS.

- [ ] **Step 5: Commit** `git commit -am "Compare: pair AI categories with yours by shared terms"`

---

### Task 3: Moves and Apply

**Files:**
- Modify: `crates/core/src/category_compare.rs`
- Test: `crates/core/tests/compare.rs`

**Interfaces:**
- Consumes: `rows`, `ai_name`, Task 1 storage.
- Produces:
  - `pub enum Target { Mine(CategoryId), NewFrom(u32) }`
  - `pub struct Move { pub term: TermId, pub from: Option<CategoryId>, pub to: Target }`
  - `pub struct Stay { pub term: TermId, pub ai: u32, pub kept_in: CategoryId }` (an AI term that stays where it is, for the row's "stays in X" line)
  - `pub fn moves(draft: &CompareDraft, mine: &[Mine], rows: &Rows) -> (Vec<Move>, Vec<Stay>)` — the term rule: for each AI category whose row is accepted (Pair+Ai → `Mine(paired)`; Pair+Both or New+Add → `NewFrom(temp)`), each of its terms moves if currently unsorted or currently in a category on a Pair row set to Ai or Both; otherwise it is a `Stay`. For Pair+Yours rows, the AI category's **unsorted** terms move to `Mine(paired)`. Terms already in their target produce nothing. Rows flagged in `name_taken` contribute nothing.
  - `pub struct CompareReport { pub renamed: usize, pub added: usize, pub grouped: usize, pub moved: usize, pub skipped: usize, pub names_kept: Vec<String> }`
  - `impl Store { pub fn apply_compare_draft(&mut self, id: i64, draft: &CompareDraft) -> Result<CompareReport> }` — in one transaction: fail with `NotFound` unless the draft is pending; recompute `compare_mine` and `rows` inside the transaction; refuse with `Error::Invalid("…name taken…")` if `name_taken` is non-empty; create AI groups (`GroupRef::New`) lazily on first use via the same find-or-create-by-normalised-name as `make_group`; for Pair+Ai rename unless the name is taken by another category (then push his name to `names_kept`); for Pair rows whose category is ungrouped, place it in the row's group (edited group or the AI category's) and count `grouped`; create categories for Both (in his category's group) and Add (in the row's group); then apply `moves`, each as `UPDATE feed_terms SET category_id = ?, settled = 1 WHERE id = ? AND ignored = 0 AND category_id IS ?from` (count `skipped` when 0 rows change); mark the draft `confirmed`.
  - `pub fn report_text(r: &CompareReport) -> String` — e.g. "Renamed 2, added 5 categories, moved 41 terms." with zero parts left out; "Nothing changed." when all zero; append " Kept your name for X (name taken)." per kept name and " N changes were skipped because things changed meanwhile." when `skipped > 0`.

- [ ] **Step 1: Write the failing tests** (store-level, seeding with ingest + `map_term` + `set_term_ignored`):
  - `yours_fills_gaps_but_keeps_mapped_terms`: AI "Climate" [a(unsorted), b(in mine Economy)], paired with Environment, choice Yours → a in Environment, b still in Economy, Environment's name unchanged.
  - `ai_renames_and_takes_terms_only_from_released_rows`: Environment paired + Ai; AI terms include b (in Economy, Kept row) and c (in Tech, Pair+Ai elsewhere) → Environment renamed "Climate & Energy", c moved in, b stays, `moves` lists b as a `Stay` with `kept_in == economy`.
  - `ai_keeps_id_so_manual_article_category_survives`: article manually set to Environment → after Ai on its row, `article_category` still returns the same id with the new name.
  - `both_adds_next_to_his_in_the_same_group`.
  - `add_creates_in_chosen_group_and_skip_does_nothing`.
  - `ignored_and_unsent_terms_are_never_touched`.
  - `rename_to_a_taken_name_keeps_his_name_and_reports_it`.
  - `name_taken_on_add_refuses_apply` → `Err`, nothing changed.
  - `ungrouped_paired_category_takes_the_ai_group`: no groups; AI proposes group "Sport" (New) for its category paired with ungrouped "Football" → Football ends up in a new group "Sport"; an AI group with no category landing in it is not created.
  - `stale_term_is_skipped_and_counted`: after saving the draft, ignore a term the draft would move → `skipped == 1`, term unchanged.
  - `apply_twice_is_not_found`.
  - `report_text` cases: `{renamed:2, added:5, moved:41}` → "Renamed 2, added 5 categories, moved 41 terms."; all zero → "Nothing changed."

- [ ] **Step 2: Run** `cargo test -p juttusihti-core --test compare` — Expected: FAIL.
- [ ] **Step 3: Implement** as specified. Reuse `insert_category` (check the name is free first, so it never merges silently) and `place` (move it from `category_draft.rs` into `category_compare.rs` or `categories.rs`).
- [ ] **Step 4: Run** the same command, then `cargo test -p juttusihti-core` — Expected: PASS.
- [ ] **Step 5: Commit** `git commit -am "Compare: apply choices row by row"`

---

### Task 4: The blind AI request

**Files:**
- Rewrite: `crates/ai/src/categorize.rs`, `crates/ai/tests/categorize.rs`

**Interfaces:**
- Consumes: `CompareInput`, `AiProposal`, `AiCategory`, `AiGroup`, `GroupRef`.
- Produces (`juttusihti_ai::categorize`): `pub const MAX_TERMS: usize = 400;` `pub fn request(model: &str, input: &CompareInput) -> Request`, `pub fn estimate_tokens(input: &CompareInput) -> (u64, u64)`, `pub fn parse(v: &Value, input: &CompareInput) -> Result<AiProposal, AiError>`, `pub async fn propose(client: &Client, model: &str, input: &CompareInput, price: Option<&Price>, limits: Limits, db: Arc<Mutex<Store>>) -> Result<AiProposal, AiError>`. The old `suggest`, `groups_request`, `terms_request`, `lopsided` are removed.

Prompt requirements (wording is the builder's): design the reader's own set of about 10 to 40 categories from the terms and headlines, broad enough to scan in a sidebar; put each listed term id in at most one category; leave vague terms out; name categories in the language of the terms; file each category under a listed group by `"id:<n>"`, or `""` for none; only when no groups are listed, propose groups as `"new:<n>"` with names; include the existing `UNTRUSTED` sentence and the `wrap()` data block. Schema: `{"groups":[{"ref","name"}], "categories":[{"ref","name","group","term_ids":[int]}]}`, all required, `additionalProperties: false`. `reasoning_effort: Some("medium")`. Output budget: `2_000 + 12 * terms + 60 * 40` capped at 32_000. Send/settle/ledger exactly as today's `Sender` (operation `categorize`).

- [ ] **Step 1: Write the failing tests:**
  - `request_sends_terms_headlines_and_groups_but_no_category_names`: user message contains a term name, a headline and a group name; contains no key `"categories"` in the data block.
  - `new_groups_are_only_offered_without_groups`: with groups the system prompt does not invite `new:`; without groups it does.
  - `parse_keeps_known_terms_once`: a term in two categories stays in the first; unknown term ids dropped; vague = sent terms in no category.
  - `parse_drops_new_group_refs_when_groups_exist`: category with `"new:1"` while input has groups → `group == None`, `groups` empty.
  - `parse_merges_duplicate_names_and_skips_empty_ones`.
  - `propose_round_trips_through_the_mock` using `common::mock` returning a valid answer → `AiProposal` with the expected categories; and a `max_tokens` stop → `AiError::Malformed(... output limit ...)`.

- [ ] **Step 2: Run** `cargo test -p juttusihti-ai --test categorize` — Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** the same, then `cargo test -p juttusihti-ai` — Expected: PASS (the app will not compile yet; that is Task 5).
- [ ] **Step 5: Commit** `git commit -am "AI: one blind request for a category set"`

---

### Task 5: The comparison view in Organise

**Files:**
- Create: `crates/app/src/organise_compare.rs`
- Modify: `crates/app/src/organise.rs`, `crates/app/src/main.rs` (module list)
- Delete: `crates/app/src/organise_draft.rs`, `crates/core/src/category_draft.rs` (move `run_limits`, `over_limit`, `limit_line`, used by `categorize_ai.rs`, into `organise_compare.rs` as `pub(crate)`; drop `pub mod category_draft` and its tests in `crates/core/tests/categories.rs`)

**Interfaces:**
- Consumes: Tasks 1–4.
- Produces:
  - `pub struct ComparePlan` (as `SuggestPlan`: provider, billing, model, `input: CompareInput`, tokens, cost, price, limits, ready) with `build`, `blocker` ("No publisher terms to compare yet." when `input.terms` is empty), `sends_line` → "Sends N publisher terms with their feed names, M headlines and your group names to {provider}. Not your category names." (omit the headline clause when M = 0), `estimate_line`, `limit_line`.
  - `pub enum Panel { Planning, Ready(Box<ComparePlan>), Running(Box<ComparePlan>), Failed(String) }`
  - `pub async fn plan(db: Db, catalog: Catalog) -> Result<Box<ComparePlan>, String>`; `pub async fn run(db: Db, plan: ComparePlan) -> Result<(i64, Box<CompareDraft>), String>` — an empty proposal returns `Err("The AI suggested no categories. Nothing was saved.")` and stores nothing.
  - `pub enum CompareMsg { Choose(u32, Choice), AllAi, AllMine, StartRename(u32), EditName(String), SaveName, Escape, SetGroup(u32, Option<GroupRef>), PairWith(u32, Pairing), ToggleTerms(u32), Apply, Cancel }`
  - `pub struct Compare { pub id: i64, pub draft: CompareDraft, .. }` with `new`, `update(&mut self, msg, mine: &[Mine]) -> Outcome` (reuse today's `Outcome` enum and the one-save-at-a-time `saving`/`dirty`/`closing` logic from `Draft`), `view(&self, mine: &[Mine], groups: &[Group]) -> Element<CompareMsg>`.
  - `AllAi` sets every Pair row to Ai; `AllMine` sets every Pair row to Yours; New rows unchanged.
  - Organise `Snapshot` gains `mine: Vec<Mine>` and `pending: Option<Box<(i64, CompareDraft)>>`; `Op::ApproveDraft`/`DiscardDraft` call `apply_compare_draft`/`discard_compare_draft`, with `report_text` as the status line. Header button label "✨ Compare with AI".
  - View per the spec sketch: header line and bulk buttons; a three-column row (yours with term count · AI name with term count and "N shared terms · Pair with… ▾" pick list · choice segmented control, or Add/Skip, or "kept"); "N terms ›" expands to the AI terms, each with "moves in", "stays in X" or "from Y"; group pick list on New rows and on ungrouped paired rows; hidden categories show the existing hidden marker; the match line when `matches_yours`; a danger line "Same name as your X" on `name_taken` rows; Apply disabled while `name_taken` is non-empty; "N terms too vague" count; "N more terms will be offered next time." when `more_terms > 0` right after a run.

- [ ] **Step 1: Write the failing tests** (unit tests in `organise_compare.rs` and adapt the Organise tests near `organise.rs:1727` and `:1850`):
  - `consent_line_names_terms_headlines_and_groups_not_categories`.
  - `blocker_when_no_terms`.
  - `empty_proposal_saves_nothing` (run against `common`-style mock is not available in the app; instead test the pure helper that maps an empty `AiProposal` to the error text).
  - `choose_marks_the_draft_changed_and_saves_once`: two `Choose` in a row while saving → one `Outcome::Changed`, then `saved()` returns true once.
  - `all_ai_and_all_mine_flip_only_pairs`.
  - `apply_is_blocked_while_a_name_is_taken`: `update(Apply)` returns `Outcome::None` when `rows(..).name_taken` is non-empty.
  - Organise: pressing the button opens the consent panel; a pending compare draft in the snapshot opens the view; Apply runs `Op::ApproveDraft`.

- [ ] **Step 2: Run** `cargo test -p juttusihti organise` — Expected: FAIL / compile errors.
- [ ] **Step 3: Implement** the module and wiring; delete the old files.
- [ ] **Step 4: Run** `cargo test --workspace` and `cargo clippy --workspace --all-targets -- -D warnings` — Expected: PASS, no warnings.
- [ ] **Step 5: Check it by eye:** run the release app on a DB copy (`JUTTUSIHTI_DATA_DIR`, see `docs/development.md`) with demo data (`cargo run -p juttusihti-core --example demo_data -- <dir>`), open Organise, confirm the consent panel text. Without an AI key, render the view by saving a hand-made `CompareDraft` into the copy (a one-off `examples/` snippet or a test helper) and confirm rows, bulk buttons, the match line and the name-taken line. Window-only input per the project's screenshot rules.
- [ ] **Step 6: Commit** `git commit -am "Organise: compare the AI's categories with yours"`

---

### Task 6: Copy and docs

**Files:**
- Modify: `crates/app/src/help.rs:62`, `docs/guide.md` (the Suggest categories section), `docs/development.md:281-286`, `CHANGELOG.md` (Unreleased)

- [ ] **Step 1:** Replace the Suggest categories paragraph in Help and the guide with: what Compare with AI sends (terms with feed names, headlines from feeds without categories, group names; never category names or article text), the side-by-side view, Yours/AI/Both/Add/Skip, that AI renames and reshapes and keeps manual article choices, the term rule in one sentence, and that nothing is saved until Apply.
- [ ] **Step 2:** Update `docs/development.md` (one request, local pairing by shared terms, draft kind `category_compare`) and add a CHANGELOG line.
- [ ] **Step 3:** `cargo test -p juttusihti help` (if Help has tests) and `cargo build --release -p juttusihti` — Expected: PASS.
- [ ] **Step 4: Commit** `git commit -am "Docs: Compare with AI"`
