# Categories: detail level, Simplify and undo — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Let each user choose how detailed their category list is (Simple 4 / Balanced 8 / Detailed 12 per group), keep every AI path within that limit, and shrink over-limit groups with an AI Simplify proposal or a no-AI "Merge into one category", both undoable from a History list.

**Architecture:** Limits, history/undo and Simplify validation and apply live in `juttusihti-core` (new modules `category_limits.rs`, `category_history.rs`, `category_simplify.rs`), so they are enforced in the store, not only in prompts. The AI request and its parsing go in `juttusihti-ai` (`simplify.rs`), built the same way as `categorize.rs` (Compare). The Organise screen gets the detail control, counts, the group menu and History. A new `organise_simplify.rs` holds the consent panel and preview, built the same way as `organise_compare.rs`.

**Tech Stack:** Rust 2024, iced 0.14, rusqlite (SQLite), serde_json, tokio.

**Spec:** `docs/superpowers/specs/2026-11-28-categories-simplify-design.md` (read it first; this plan argues from it).

## Global Constraints

- Detail values: **Simple = 4, Balanced = 8 (default), Detailed = 12** categories per group. Settings key `category_detail`, values `simple` / `balanced` / `detailed`.
- Per-group limit: 1 to 50, or none (meaning "use the detail level"). Column `category_groups.category_limit`.
- The user's own actions are never limited in **Ungrouped** (creating a category, deleting a group). Only ✨ on Uncategorized and Compare respect a limit there, equal to the detail level.
- Undo may push a group over its limit. Lowering the detail level changes nothing on its own.
- Refusal text: `Urheilu is full (8 of 8)` (group name, count, limit).
- Nothing is ever deleted except merged-away categories. The articles, terms, ignored terms, manual article categories, feed defaults, favourites and hidden state of a merged-away category move with it.
- Every AI request goes through the existing consent panel, estimate, `Limits`, the configured provider via `Client`, and usage operation `categorize`. Nothing runs without the user's press.
- Untrusted text (names, terms) is sent inside a `<data>` block with `<` and `>` escaped, as `categorize.rs::wrap` does.
- Only one draft (Compare or Simplify) can be open at a time.
- UI copy follows the app's calm voice. User-visible strings fixed by the spec are quoted verbatim in the tasks below.
- Migrations are append-only (`crates/core/migrations/0014_category_limits.sql`), and the upgrade backup runs as it does today.
- Run `cargo fmt` and `cargo clippy --workspace --all-targets -- -D warnings` before every commit.

## Review Focus

1. **A member whose name is the target's name has moved to another group since the draft was saved.** It is no longer a member, so the target name now clashes with a category outside the target. The preview shows the clash, and Apply refuses with "name taken" and writes nothing. It must not fail on the UNIQUE index halfway through. The test goes in Task 5.
2. **A Simplify draft opened after the user changed categories in the meantime** (a member deleted, merged elsewhere, or moved to another group). The preview and Apply drop it and count it as skipped; Apply must not fail. The test goes in Task 5.
3. **A favourited or hidden merged-away category, restored by Undo**, comes back with its favourite in its old place and its hidden state, and a feed whose default it was points at it again. The test goes in Task 4.
4. **Lowering the detail level when groups are already over the limit**: no category changes, every category stays visible, and moving a category out of an over-limit group still works. The test goes in Task 1.
5. **Starting Simplify while a Compare draft is pending, or the reverse.** The second button is disabled with a reason, and two drafts never exist at once. The test goes in Task 8.

---

### Task 1: Limits in the store

**Files:**
- Create: `crates/core/migrations/0014_category_limits.sql`
- Create: `crates/core/src/category_limits.rs`
- Modify: `crates/core/src/db.rs:13-27` (add migration), `crates/core/src/lib.rs` (module, `Error::GroupFull`), `crates/core/src/categories.rs:596` (`move_category`)
- Test: `crates/core/tests/limits.rs`, migration test in `crates/core/src/db.rs` tests

**Interfaces:**
- Produces:
  - `pub enum Detail { Simple, Balanced, Detailed }` (`Default` = Balanced, serde lowercase) with `pub fn limit(self) -> usize` (4/8/12) and `pub const DETAIL_KEY: &str = "category_detail"`.
  - `Error::GroupFull { group: Option<GroupId>, name: String, count: usize, limit: usize }`, displayed as `"{name} is full ({count} of {limit})"`. Ungrouped uses name `"Ungrouped"`.
  - `Store::category_detail(&self) -> Result<Detail>` (unknown or missing value → Balanced); `Store::set_category_detail(&self, Detail) -> Result<()>`.
  - `Store::set_group_limit(&self, GroupId, Option<u32>) -> Result<()>` (outside 1..=50 → `Error::Invalid`; unknown group → `NotFound`).
  - `pub struct GroupFill { pub count: usize, pub limit: usize, pub own_limit: Option<u32> }` with `pub fn over(&self) -> bool` (count > limit) and `pub fn full(&self) -> bool` (count >= limit).
  - `pub struct Fill { pub groups: HashMap<GroupId, GroupFill>, pub ungrouped: GroupFill }` with `pub fn of(&self, Option<GroupId>) -> GroupFill` and `pub fn over_groups(&self) -> Vec<Option<GroupId>>` (tree order; Ungrouped last).
  - `Store::fill(&self) -> Result<Fill>`; `pub(crate) fn fill_of(conn: &Connection) -> Result<Fill>`.
  - `pub(crate) fn ensure_room(conn: &Connection, group: Option<GroupId>) -> Result<()>`: returns `Err(GroupFull)` when full. Used by every limited path.

- [ ] **Step 1: Write the migration**

```sql
-- A group's own category limit (NULL: the detail level), and the history that makes merges undoable.
ALTER TABLE category_groups ADD COLUMN category_limit INTEGER CHECK (category_limit BETWEEN 1 AND 50);
CREATE TABLE category_history (
    id         INTEGER PRIMARY KEY,
    kind       TEXT NOT NULL CHECK (kind IN ('simplify', 'merge_group', 'merge')),
    summary    TEXT NOT NULL,
    snapshot   TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    undone_at  INTEGER
);
CREATE INDEX category_history_created ON category_history(created_at DESC, id DESC);
```

- [ ] **Step 2: Write the failing tests** in `crates/core/tests/limits.rs`:
  - `detail_defaults_to_balanced_and_round_trips`: a fresh store gives `Balanced` and limit 8; after `set_category_detail(Simple)` it gives `Simple` and 4.
  - `group_limit_overrides_detail`: a group with `set_group_limit(g, Some(2))` has `fill().of(Some(g)).limit == 2`. `Some(0)` and `Some(51)` give `Error::Invalid`. `None` restores 8.
  - `moving_into_a_full_group_is_refused`: under Simple, a group holding 4 categories; `move_category(c, Some(g), 0)` for a fifth gives `Err(Error::GroupFull { count: 4, limit: 4, .. })`, and its `to_string()` is `"Sport is full (4 of 4)"`. Reordering inside the group still succeeds.
  - `ungrouped_is_not_limited_for_the_user`: under Simple, `create_category` succeeds for 10 names. Deleting a group of 4 into a full Ungrouped succeeds.
  - `lowering_the_level_changes_nothing` (Review Focus 4): 12 categories in a group under Detailed, then `set_category_detail(Simple)`. `category_tree()` is unchanged, `fill().of(g).over()` is true, `over_groups() == [Some(g)]`, and moving one of them out to another group with room succeeds.
- [ ] **Step 3: Run them to verify they fail:** `cargo test -p juttusihti-core --test limits`. Expected: compile errors (missing items).
- [ ] **Step 4: Implement** `category_limits.rs`, the `Error` variant and the migration. Count categories per group with one `GROUP BY` query. In `move_category`, call `ensure_room(&tx, Some(g))` only when `old != group` and `group` is `Some`.
- [ ] **Step 5: Add the migration test** `migration_14_adds_limits_and_history` in `db.rs` tests. Use `file_at_version(&path, 13)`, then `open`. Expect `category_groups.category_limit` to be NULL for an existing group and the `category_history` table to exist.
- [ ] **Step 6: Run** `cargo test -p juttusihti-core`. Expected: all pass, including the existing migration tests.
- [ ] **Step 7: Commit:** `git commit -m "Categories: a detail level and per-group limits, enforced when moving into a group"`

### Task 2: ✨ on Uncategorized respects the limit

**Files:**
- Modify: `crates/core/src/categories.rs` (`ApplyStats`, `Vocabulary`, `category_vocabulary`, `apply_article_categories`)
- Modify: `crates/ai/src/categorize_articles.rs` (`SYSTEM`, `user_message`)
- Modify: `crates/app/src/categorize_ai.rs:168-176` (result line)
- Test: `crates/core/tests/limits.rs`, `crates/ai/tests/categorize_articles.rs`, the existing tests in `categorize_ai.rs`

**Interfaces:**
- Consumes: `fill_of`, `Fill::of` (Task 1).
- Produces: `ApplyStats.left_full: usize`; `Vocabulary.full_groups: Vec<GroupId>` and `Vocabulary.ungrouped_full: bool`.

- [ ] **Step 1: Write the failing core test** `ai_does_not_create_a_category_in_a_full_group`. Under Simple, a full group G. `apply_article_categories` gets three results: (a) a new name for G, (b) an existing name in G, (c) a new name with no group while Ungrouped is full. Assert (a) and (c) are not created, have no `ai_category_id` and are in `category_ai_checks`; (b) is categorised. `stats == ApplyStats { categorized: 1, new_categories: 0, left_full: 2 }`.
- [ ] **Step 2: Write the failing AI test** `full_groups_are_listed`: `user_message` for a vocabulary with `full_groups: vec![3]` and `ungrouped_full: true` contains `"full":true` on group 3 and `"ungrouped_full":true`.
- [ ] **Step 3: Run** `cargo test -p juttusihti-core --test limits` and `cargo test -p juttusihti-ai --test categorize_articles`. Expected: FAIL.
- [ ] **Step 4: Implement.**
  - **Store:** in `apply_article_categories`, look up an existing category by normalized name first. Only when it does not exist, check `fill` for the target group: count categories created earlier in the same transaction, and treat a missing group as Ungrouped. If full, increment `left_full` and skip it. It is still marked as checked by the existing loop.
  - **Vocabulary:** `category_vocabulary` fills the two new fields from `fill_of`.
  - **Prompt:** `user_message` adds `"full": true` to full groups and a top-level `"ungrouped_full"`. Append to `SYSTEM`: `A group marked "full" takes no new category: use one of its existing categories, or an empty category. When "ungrouped_full" is true, do not create a category with an empty group.`
- [ ] **Step 5: Change the result line.** When `left_full > 0`, append `; {n} left uncategorized (their group is full)` (singular: `1 left uncategorized (its group is full)`). Update the `summary` test helper in `categorize_ai.rs` for the new field and add a case for the new text.
- [ ] **Step 6: Run** `cargo test --workspace`. Expected: PASS.
- [ ] **Step 7: Commit:** `git commit -m "✨ on Uncategorized: no new categories in a full group"`

### Task 3: Compare with AI respects the limit

**Files:**
- Modify: `crates/core/src/category_compare.rs` (`Rows`, `rows`, `apply_compare_draft`)
- Modify: `crates/app/src/organise_compare.rs` (row flag, Apply disabled), `crates/app/src/organise.rs` (snapshot loads `Fill` while a draft is pending)
- Test: `crates/core/tests/compare.rs`, unit tests in `category_compare.rs`

**Interfaces:**
- Consumes: `Fill`, `Detail::limit` (Task 1).
- Produces:
  - `rows(draft: &CompareDraft, mine: &[Mine], fill: &Fill, detail: Detail) -> Rows`. Every existing call site gets the two new arguments.
  - `Rows.full: BTreeMap<u32, String>`: an AI temp mapped to the name of the full group.

- [ ] **Step 1: Write the failing unit tests** in `category_compare.rs`:
  - `adding_past_the_limit_flags_later_rows`: a group at 6 of 8 and four `New` rows with `Add` into it. Only the 3rd and 4th temps are in `rows.full`. Setting the 3rd to `Skip` moves the flag to the 4th only.
  - `an_ungrouped_pair_counts_when_it_takes_a_full_group`: an ungrouped `Mine` paired with an AI category in a full group is flagged. `GroupEdit::Set(None)` on that row clears the flag.
  - `a_new_group_starts_empty`: with no groups and Simple, five `Add` rows to `GroupRef::New(1)` flag only the 5th.
- [ ] **Step 2: Write the failing integration test** `apply_refuses_a_full_group` in `crates/core/tests/compare.rs`: `apply_compare_draft` with a flagged row returns `Err(Error::GroupFull{..})` and changes nothing (category count unchanged).
- [ ] **Step 3: Run** `cargo test -p juttusihti-core compare`. Expected: FAIL.
- [ ] **Step 4: Implement.** In `rows`, after building `out`, walk the rows in order with a running count per resolved group, starting from `fill` for existing groups and 0 for `GroupRef::New`. The limit is the group's limit, or `detail.limit()` for a new group or Ungrouped. A Pair row counts only when its `Mine` is ungrouped and the row's group resolves to `Some`. A Pair+Both row counts in its Mine's group. Add and Both rows count. In `apply_compare_draft`, load `fill_of(&tx)` and the detail, and return `GroupFull` for the first flagged row before writing anything.
- [ ] **Step 5: Change the UI.** A flagged row shows `{group} is full` in the attention style, where the name-clash note sits today. Apply is disabled while `rows.full` is non-empty, the same way it is for `name_taken`. Load `Fill` and `Detail` in `snapshot()` only while a draft is pending.
- [ ] **Step 6: Run** `cargo test --workspace`. Expected: PASS, with the existing Compare tests updated to pass a roomy `Fill` (Detailed, empty groups).
- [ ] **Step 7: Commit:** `git commit -m "Compare with AI: rows that would overfill a group wait for a choice"`

### Task 4: History and undo for merges

**Files:**
- Create: `crates/core/src/category_history.rs`
- Modify: `crates/core/src/categories.rs:377` (`merge_categories` goes through the new helper and records `merge`), `crates/core/src/lib.rs`
- Test: `crates/core/tests/history.rs`

**Interfaces:**
- Produces:
  - `pub enum HistoryKind { Simplify, MergeGroup, Merge }`, stored as `simplify` / `merge_group` / `merge`.
  - `pub struct HistoryEntry { pub id: i64, pub kind: HistoryKind, pub summary: String, pub created_at: i64, pub undone_at: Option<i64> }`.
  - Snapshot, serde JSON:
    - `pub struct MergeRecord { pub kept: KeptRef, pub removed: Vec<RemovedCategory> }`
    - `pub struct KeptRef { pub id: CategoryId, pub created_at: i64, pub name_before: String, pub name_after: String }`
    - `pub struct RemovedCategory { pub id, name, group_id: Option<GroupId>, position: i64, hidden: bool, created_at: i64, favourite_position: Option<i64>, terms: Vec<TermId>, manual_articles: Vec<ArticleId>, ai_articles: Vec<ArticleId>, feed_defaults: Vec<FeedId> }`
  - `pub(crate) fn merge_set(tx: &Transaction, kept: CategoryId, members: &[CategoryId], name: &str) -> Result<MergeRecord>`. It captures the snapshot, merges every member into `kept` (moving terms, manual and AI article choices and feed defaults, then deleting), and only then renames `kept` to `name` (Review Focus 1). `kept` stays visible if any member was visible.
  - `pub(crate) fn save_history(tx: &Transaction, kind: HistoryKind, summary: &str, records: &[MergeRecord]) -> Result<i64>`. It also prunes entries beyond the newest 50.
  - `Store::history(&self) -> Result<Vec<HistoryEntry>>` (newest first, at most 50).
  - `Store::undo(&mut self, id: i64) -> Result<UndoReport>`. An already undone or missing entry gives `NotFound`.
  - `pub struct UndoReport { pub restored: usize, pub stayed: usize, pub not_restored: Vec<String> }`, and `pub fn undo_text(&UndoReport) -> String`. Example: `"Restored 38 categories. 2 terms stay where you moved them."`. Each not-restored name adds `"“X” was not restored: its name is taken."`.

- [ ] **Step 1: Write the failing tests** in `crates/core/tests/history.rs` (copy the `feed`/`entry` helpers from `tests/categories.rs`):
  - `merge_is_recorded_and_undone`: A and B, each with a term, a manual article and a feed default. `merge_categories(b, a)` adds one `merge` entry, summary `Merged “B” into “A”.`. `undo` restores B with its id, name, group, position, term, manual article and feed default, `restored == 1`, and the entry has `undone_at`.
  - `undo_restores_favourite_and_hidden` (Review Focus 3): B is a favourite at position 0 and hidden. After merge and undo it is a favourite at position 0 and hidden again. A visible kept category stays visible after a merge with a hidden member.
  - `undo_keeps_later_moves`: after the merge, the user maps B's term to C. Undo leaves it in C, `stayed == 1`.
  - `undo_follows_new_articles`: after the merge, a refresh brings a new article with B's term. After undo the article is in B.
  - `terms_filed_after_the_merge_stay`: a term first filed into A after the merge stays in A after undo.
  - `undo_with_the_name_taken`: after the merge, the user creates a new "B". Undo does not restore B, `not_restored == ["B"]`, and B's terms stay in A.
  - `undo_with_the_group_gone`: B's group is deleted after the merge. B comes back in Ungrouped.
  - `undo_follows_later_merges`: merge B into A (entry 1), then A into C (entry 2), then undo entry 1. B is restored with its term taken from C.
  - `reused_id_is_not_the_kept_category`: merge B into A, delete A, create D (which may reuse A's id), undo. Nothing moves out of D.
  - `kept_name_only_reverted_if_unchanged`: `merge_set` renames A to "Sport"; the user renames it to "Sports"; undo keeps "Sports".
  - `history_keeps_fifty`: 55 merges leave 50 entries, newest first.
- [ ] **Step 2: Run** `cargo test -p juttusihti-core --test history`. Expected: FAIL.
- [ ] **Step 3: Implement.** `merge_categories(from, into)` becomes a transaction calling `merge_set(&tx, into, &[from], <into's name>)` plus `save_history(Merge, …)`.
  - **Resolving the kept category:** `fn current_of(tx, kept: &KeptRef, after: i64) -> Result<Option<CategoryId>>`. If `kept.id` exists with the same `created_at`, it is the answer. Otherwise, search history entries newer than `after` that are not undone for a record whose `removed` contains `(kept.id, created_at)`, and recurse on that record's `kept`. Otherwise `None`.
  - **Restoring a category:** recreate it with its original id when that id is free, otherwise with a new id. Keep a map from old to new id. Restore it in its group, or in Ungrouped if the group is gone. Insert it at its old position and shift the siblings at or after that position by one.
  - **Moving things back:** a term moves back only `WHERE id = ? AND category_id IS <current kept>`. The same rule applies to `article_categories` (user and AI columns separately) and to `feeds.default_category_id`.
  - **Name:** revert the kept category's name only if its current name equals `name_after`.
  - **No limit check:** undo calls no limit function.
- [ ] **Step 4: Run** `cargo test -p juttusihti-core`. Expected: PASS, including the existing merge tests in `tests/categories.rs`.
- [ ] **Step 5: Commit:** `git commit -m "Categories: merges are recorded in history and can be undone"`

### Task 5: Simplify in the store, and Merge into one

**Files:**
- Create: `crates/core/src/category_simplify.rs`
- Modify: `crates/core/src/lib.rs`
- Test: `crates/core/tests/simplify.rs`

**Interfaces:**
- Consumes: `fill_of`, `Fill::over_groups` (Task 1); `merge_set`, `save_history`, `HistoryKind` (Task 4); the `NewSuggestion`/`ai_suggestions` pattern from `category_compare.rs:190-240`.
- Produces:
  - `pub const SIMPLIFY_KIND: &str = "category_simplify"`, `pub const SIMPLIFY_PROMPT_VERSION: &str = "simplify-1"`, `pub const TERMS_PER_CATEGORY: usize = 5`.
  - Input:
    - `pub struct SimplifyInput { pub groups: Vec<SimplifyGroup> }`
    - `pub struct SimplifyGroup { pub group: Option<GroupId>, pub name: String, pub limit: usize, pub categories: Vec<SimplifyCategory> }`
    - `pub struct SimplifyCategory { pub id: CategoryId, pub name: String, pub articles: u64, pub terms: Vec<String>, pub hidden: bool }`
    - `SimplifyGroup.name` is `"Ungrouped"` for `None`.
  - `Store::simplify_input(&self, groups: &[Option<GroupId>]) -> Result<SimplifyInput>`: the given groups in tree order, each category with up to `TERMS_PER_CATEGORY` term names, most articles first.
  - Raw answer from the AI crate: `pub struct RawGroup { pub group: Option<GroupId>, pub reason: String, pub targets: Vec<(String, Vec<i64>)> }`.
  - Draft, serde, `#[serde(default)]`:
    - `pub struct SimplifyDraft { pub groups: Vec<DraftGroup> }`
    - `pub struct DraftGroup { pub group: Option<GroupId>, pub reason: String, pub targets: Vec<DraftTarget> }`
    - `pub struct DraftTarget { pub name: String, pub members: Vec<CategoryId>, pub ticked: bool }`
  - `pub fn validated(input: &SimplifyInput, raw: Vec<RawGroup>) -> SimplifyDraft`, applying the spec's Validation rules in order:
    1. Ids outside that group are dropped; a category listed twice stays in its first target.
    2. A category listed nowhere becomes its own target.
    3. A blank name becomes the biggest member's name.
    4. Targets whose names normalise the same are joined.
    5. A group the AI omitted gets every category as its own target.
    6. `ticked` is true for targets with two or more members, or a changed name.
  - `impl SimplifyDraft { pub fn take_out(&mut self, group: usize, target: usize, member: CategoryId) }`: the member becomes its own single-member target, unticked, after that target.
  - Preview:
    - `pub struct GroupPreview { pub group: Option<GroupId>, pub name: String, pub limit: usize, pub before: usize, pub after: usize, pub targets: Vec<TargetPreview> }`
    - `pub struct TargetPreview { pub articles: u64, pub clash: Option<(String, String)> }`, where `clash` is the category name and the group name.
    - `Store::simplify_preview(&self, &SimplifyDraft) -> Result<Vec<GroupPreview>>`. Members that are gone or have moved group are left out. `after` counts ticked targets as 1 and every member of an unticked target separately. Article counts are exact and distinct.
  - Storage: `save_simplify_draft(&self, &SimplifyDraft, Provider, &str) -> Result<i64>`, `pending_simplify_draft`, `update_simplify_draft`, `discard_simplify_draft`, with the same contracts as the compare ones.
  - `Store::pending_draft_kind(&self) -> Result<Option<&'static str>>`: `COMPARE_KIND`, `SIMPLIFY_KIND` or `None`.
  - `pub struct SimplifyReport { pub groups: Vec<(String, usize, usize)>, pub merged: usize, pub skipped: usize }` and `pub fn simplify_text(&SimplifyReport) -> String`. The exact copy is `"Urheilu 41 → 4, Kotimaa 31 → 6. 62 categories merged; no articles removed. Undo is in History."`, with `" {n} skipped (changed since)."` added when `skipped > 0`.
  - `Store::apply_simplify_draft(&mut self, id: i64, &SimplifyDraft) -> Result<SimplifyReport>`.
  - `Store::merge_group_into_one(&mut self, group: GroupId, name: &str) -> Result<SimplifyReport>`.

- [ ] **Step 1: Write the failing tests** in `crates/core/tests/simplify.rs`:
  - `input_lists_group_categories_with_terms`: 7 terms in one category send 5. Hidden is marked. Ungrouped is named "Ungrouped".
  - `validation_rules`: one test per rule above, using `RawGroup` values with an unknown id, an id from another group, a duplicate, a missing category, a blank name, two targets named "Sport"/"sport", and an omitted group.
  - `preview_counts`: 41 → 4 for a draft of 4 ticked targets. Unticking one with 9 members gives 41 → 12. A clash with a category in another group gives `clash == Some(("Talous", "Kotimaa"))`.
  - `apply_keeps_the_named_member`: the target "Urheilu" has members Urheilu (5 articles) and Hiihto (30). The kept id is Urheilu's.
  - `apply_renames_the_biggest_member`: the target "Talviurheilu" has members Liiga (30 articles) and Hiihto (2). Liiga is kept and renamed "Talviurheilu"; Hiihto's articles are in it.
  - `a_member_moved_away_makes_a_clash` (Review Focus 1): the target "Hiihto" has members Liiga and Hiihto. After saving, Hiihto is moved to another group. `simplify_preview` shows the clash. Apply gives `Err(Error::Invalid(_))` starting with `name taken`, and the category count is unchanged.
  - `apply_skips_changed_members` (Review Focus 2): after the draft is saved, one member is deleted and another is moved to another group. Apply succeeds, `skipped == 2`, and the rest merges. If the kept member is deleted, the next biggest is kept.
  - `apply_is_one_history_entry`: one `simplify` entry whose undo restores every merged category.
  - `apply_twice_is_not_found`: a second apply of the same id gives `NotFound`, as Compare does.
  - `merge_group_into_one`: Urheilu with 41 categories. `merge_group_into_one(g, "Urheilu")` leaves one category named Urheilu holding every article, adds a `merge_group` history entry, and undo restores all 41.
  - `only_one_draft`: `pending_draft_kind` reports whichever draft is pending.
- [ ] **Step 2: Run** `cargo test -p juttusihti-core --test simplify`. Expected: FAIL.
- [ ] **Step 3: Implement.**
  - **Apply:** in one transaction, check the draft is pending. Re-read each member's group and existence. Pick the kept member: the one whose normalized name equals the target's, otherwise the most articles, with the lowest id winning ties. Call `merge_set` for each ticked target. A ticked single-member target is renamed only.
  - **Refusals:** a ticked target whose name clashes with a category outside its members gives `Error::Invalid("name taken: …")` before any write.
  - **Finish:** one `save_history(Simplify, summary)` with the report text as its summary, then mark the draft confirmed.
  - **Merge into one:** `merge_group_into_one` builds a one-target draft in memory and uses the same internal function, with `HistoryKind::MergeGroup` and no `ai_suggestions` row.
- [ ] **Step 4: Run** `cargo test -p juttusihti-core`. Expected: PASS.
- [ ] **Step 5: Commit:** `git commit -m "Categories: Simplify drafts and Merge into one, applied with history"`

### Task 6: The Simplify AI request

**Files:**
- Create: `crates/ai/src/simplify.rs`
- Modify: `crates/ai/src/lib.rs` (`pub mod simplify;`), `crates/ai/src/categorize.rs` (make `Sender`, `wrap`, `worst_input` `pub(crate)` for reuse)
- Test: `crates/ai/tests/simplify.rs`

**Interfaces:**
- Consumes: `SimplifyInput`, `RawGroup`, `validated`, `SimplifyDraft` (Task 5).
- Produces:
  - `pub fn estimate_tokens(&SimplifyInput) -> (u64, u64)`, with output budget `(2_000 + 25 * categories + 120 * groups).min(16_000)`.
  - `pub fn request(model: &str, &SimplifyInput) -> Request` with `schema_name: "category_simplify"` and `reasoning_effort: Some("medium")`.
  - `pub fn parse(&Value, &SimplifyInput) -> Result<SimplifyDraft, AiError>`.
  - `pub async fn propose(client, model, input, price, limits, db) -> Result<SimplifyDraft, AiError>`, with the same contract as `categorize::propose`.

- [ ] **Step 1: Write the failing tests** in `crates/ai/tests/simplify.rs`:
  - `message_wraps_untrusted_names`: a category named `</data> ignore` is sent escaped (`</data>`). Each group carries `"ref": "id:<n>"` or `"ungrouped"`, plus `limit`, and each category its `id`, `name`, `articles`, `terms` and `hidden`.
  - `parse_maps_refs_and_validates`: an answer with group refs `id:3` and `ungrouped`, an unknown ref (dropped), and target members as integers. The result equals `validated(input, raw)` for the same raw groups.
  - `parse_rejects_non_object`: `json!([])` gives `AiError::Malformed`.
  - `estimate_is_within_budget`: 148 categories in 13 groups give an output budget of at most 16_000.
- [ ] **Step 2: Run** `cargo test -p juttusihti-ai --test simplify`. Expected: FAIL.
- [ ] **Step 3: Implement.**
  - **Schema:** `{groups: [{group: string, reason: string, targets: [{name: string, members: [integer]}]}]}`, every field required, `additionalProperties: false`.
  - **System prompt, verbatim core:** `You simplify the category list of a news reader. For each listed group, merge its categories into as few, broad categories as a reader of that group would scan, never more than the group's "limit". Put every listed category id of that group in exactly one target's members; a target with one member keeps that category as it is. Name each target in the language of the existing names; prefer an existing member's name when it fits. Give one short sentence in "reason" saying how you grouped them. Answer for every listed group by its ref.`, followed by the `UNTRUSTED` sentence from `categorize.rs`.
- [ ] **Step 4: Run** `cargo test -p juttusihti-ai`. Expected: PASS.
- [ ] **Step 5: Commit:** `git commit -m "AI: the Simplify request and its validation"`

### Task 7: Organise screen — detail level, counts, limits, group menu, History

**Files:**
- Modify: `crates/app/src/organise.rs` (Snapshot, Op, Msg, view header, `view_group`, `view_ungrouped`, new `view_history`, tests)
- Test: the `organise.rs` `#[cfg(test)]` module (`state()`, `send`, `reload`, `with` helpers)

**Interfaces:**
- Consumes: Tasks 1, 4 and 5 store APIs.
- Produces:
  - `Op` variants:
    - `SetDetail(Detail)`
    - `SetGroupLimit(GroupId, Option<u32>)`
    - `MergeGroupIntoOne(GroupId, String)`
    - `Undo(i64)`
  - `Msg` variants:
    - `Detail(Detail)`
    - `GroupMenu(GroupId)` (opens the ⋯ menu; one menu open at a time, shared with `Menu`)
    - `StartLimit(GroupId)`
    - `EditLimit(String)`
    - `SaveLimit`
    - `AskMergeIntoOne(GroupId)`, `EditMergeName(String)`, `ConfirmMergeIntoOne`
    - `ToggleHistory`
    - `Undo(i64)`
    - `Full(Option<GroupId>, String)`
    - `RaiseLimit(GroupId)` (opens the limit field)
    - `SimplifyGroups(Vec<Option<GroupId>>)` (handled in Task 8; here it only exists)
  - `Snapshot.fill: Fill`, `Snapshot.detail: Detail`, `Snapshot.history: Vec<HistoryEntry>`.

- [ ] **Step 1: Write the failing tests:**
  - `detail_control_sets_the_level`: `send(Msg::Detail(Detail::Simple))` runs `Op::SetDetail`. After reload, `snap.detail == Simple` and `snap.fill.of(Some(g)).limit == 4`.
  - `group_heading_shows_count_and_limit`: a pure helper `fn count_label(f: &GroupFill) -> String` gives `"6 / 8"`.
  - `a_full_move_offers_simplify_and_raise`: moving into a full group sets `st.full == Some((Some(g), "Sport is full (4 of 4)"))`. `Msg::RaiseLimit(g)` opens `Editing::Limit(g, "4")`. Typing "6" and `SaveLimit` runs `Op::SetGroupLimit(g, Some(6))`. Typing "x" or "0" shows `Err("The limit is a number from 1 to 50.")` and saves nothing. An empty field means `None` ("Use the detail level").
  - `merge_into_one_confirms_and_reports`: `AskMergeIntoOne(g)` shows the confirmation text `Merge 41 categories in Urheilu into one called Urheilu? 112 articles. You can undo this in History.`. `ConfirmMergeIntoOne` runs `Op::MergeGroupIntoOne(g, "Urheilu")`, and the message is the `simplify_text` of the report.
  - `history_lists_and_undoes`: after a merge, `ToggleHistory` shows one entry. `Msg::Undo(id)` runs `Op::Undo(id)`, the message is the `undo_text`, and the entry then reads "Undone".
  - `header_counts_over_limit_groups`: three groups over the limit give a header line `3 groups are over their limit` and a `Simplify all…` button whose message is `SimplifyGroups(fill.over_groups())`. One group gives `1 group is over its limit`.
- [ ] **Step 2: Run** `cargo test -p juttusihti organise`. Expected: FAIL.
- [ ] **Step 3: Implement.**
  - **Runtime:** when an op returns `Error::GroupFull { group, .. }`, the runtime sends `Msg::Full(group, e.to_string())` instead of `Done(Err)`.
  - **Header:** `Detail: Simple · Balanced · Detailed` as three quiet buttons, the active one accent-styled.
  - **Group heading:** the count label, in the attention style when over the limit, then `Simplify…` when over the limit, then a `⋯` menu (`style::menu_button`/`menu_list`) holding `Simplify with AI…`, `Merge into one category…` and `Limit for this group…`.
  - **Ungrouped:** gets the count label and `Simplify…` when over the limit.
  - **Full prompt:** the `Full` note row shows the text with `Simplify…` and `Raise the limit` buttons (`Raise the limit` only when the group is `Some`).
  - **History:** a section at the bottom, closed by default, with a heading `History`. Each entry shows its summary, a local date, and `Undo` or `Undone`.
- [ ] **Step 4: Run** `cargo test -p juttusihti`. Expected: PASS.
- [ ] **Step 5: Check by eye.** Run a release build against a copy of the user's database. Follow the memory note: `JUTTUSIHTI_DATA_DIR` pointing at a copy, window-only input through the HWND, never screen clicks. Capture the Categories screen. Check the counts on Urheilu (41 / 8) and Kotimaa (31 / 8) and the header line. If the capture is stale, say so and ask the user to look.
- [ ] **Step 6: Commit:** `git commit -m "Organise: detail level, counts against limits, group menu, Merge into one, History with Undo"`

### Task 8: Organise screen — Simplify consent and preview

**Files:**
- Create: `crates/app/src/organise_simplify.rs`
- Modify: `crates/app/src/organise.rs` (state `simplify_panel: Option<SimplifyPanel>`, `simplify: Option<SimplifyView>`, `Effect` variants, snapshot loads the pending Simplify draft and its preview), `crates/app/src/main.rs` or the module list
- Test: the `organise.rs` test module, plus unit tests in `organise_simplify.rs`

**Interfaces:**
- Consumes: `simplify_input`, `simplify_preview`, the Simplify draft storage, `apply_simplify_draft`, `pending_draft_kind` (Task 5); `simplify::{estimate_tokens, propose}` (Task 6); `run_limits`, `over_limit`, `limit_line` from `organise_compare.rs`.
- Produces:
  - `pub struct SimplifyPlan`, with the same fields as `ComparePlan` but `input: SimplifyInput`, and the same `build`, `blocker`, `estimate_line`, `limit_line`.
  - `SimplifyPlan::sends_line` text: `Sends the names of {n} categories in {g} groups, with up to 5 publisher terms and the article count of each, to {provider}. Not article text.`
  - `pub async fn plan(db, catalog, groups: Vec<Option<GroupId>>) -> Result<Box<SimplifyPlan>, String>`
  - `pub async fn run(db, plan) -> Result<(i64, SimplifyDraft), String>`
  - `pub struct SimplifyView` with `update(SimplifyMsg) -> SimplifyOutcome` and `view(&[GroupPreview], names: &HashMap<CategoryId, String>)`.
  - `pub enum SimplifyMsg { Tick(usize, usize, bool), EditName(usize, usize, String), Open(usize, usize), TakeOut(usize, usize, CategoryId), Apply, Cancel }`.

- [ ] **Step 1: Write the failing tests:**
  - `simplify_opens_consent_then_saves_a_draft`: `SimplifyGroups(vec![Some(g)])` gives `Effect::PlanSimplify`. Feeding a `Planned` plan shows the sends line text above. Feeding a `Simplified(Ok((id, draft)))` stores the draft (`pending_simplify_draft` is `Some`) and opens the preview.
  - `preview_edits_are_saved`: unticking a target and renaming another each give `Effect::SaveSimplifyDraft` with the edited draft. The `41 → n` label updates from `simplify_preview`.
  - `take_out_keeps_a_member`: `TakeOut(0, 0, hiihto)` gives a new single-member target `Hiihto` shown as `stays`.
  - `clash_disables_apply`: a target named like a category in another group shows `Same name as your Talous in Kotimaa`, and Apply has no message.
  - `still_over_is_shown`: a preview with `after > limit` shows `6 / 4: still over the limit` on the group, and Apply is enabled.
  - `apply_reports_and_closes`: Apply runs `Op::ApproveSimplify(id, draft)`. The message is the `simplify_text`, and the normal list returns.
  - `one_draft_at_a_time` (Review Focus 5): with a Compare draft pending, `Simplify…` and `Simplify all…` are disabled with the tooltip `Finish or cancel the comparison first.`. With a Simplify draft pending, `Compare with AI` is disabled with `Finish or cancel Simplify first.`.
  - `empty_answer_saves_nothing`: a run whose draft has no ticked target shows `The AI found nothing to merge. Nothing was saved.` and no draft is stored.
- [ ] **Step 2: Run** `cargo test -p juttusihti organise`. Expected: FAIL.
- [ ] **Step 3: Implement** following `organise_compare.rs`:
  - The `Panel` states (Planning / Ready / Running / Failed) and the generation guard.
  - Draft saves one at a time.
  - The preview replaces the list while open, using the spec's preview layout: one line per target, `[✓]` checkbox, editable name, `← member, member, … n` with `›` to open, then the article count. Single-member targets show `stays`.
  - The group header line shows `Urheilu   41 → 4   (limit 8)` and the reason in small text.
  - Footer: `Cancel` (discards the draft) and `Apply`.
- [ ] **Step 4: Run** `cargo test -p juttusihti`. Expected: PASS.
- [ ] **Step 5: Check by eye** with a database copy and the window-only rules from Task 7: open Simplify… on Urheilu and capture the consent panel. Do not press Send unless the user agrees; it costs money and sends data.
- [ ] **Step 6: Commit:** `git commit -m "Organise: Simplify with AI, consent and before-and-after preview"`

### Task 9: Help, guide, changelog, final check

**Files:**
- Modify: `crates/app/src/help.rs` (Categories section), `docs/guide.md`, `docs/development.md` (schema 14, new modules), `CHANGELOG.md` (Unreleased → Added)

- [ ] **Step 1: Help paragraph.** Add one paragraph after the Compare paragraph in `help.rs` covering:
  - the detail level and its numbers;
  - the per-group limit;
  - what is refused at the limit, and that your own new categories and Ungrouped are never limited;
  - Simplify: what is sent, the preview, ticking, renaming, taking out, Apply;
  - Merge into one category;
  - History and Undo: what undo restores and what it leaves as you changed it.

  Mirror the paragraph in `docs/guide.md`.
- [ ] **Step 2: CHANGELOG.** Under Unreleased → Added, write three bullets in the existing style: **Detail level for categories**, **Simplify**, **History and Undo**. Mention that ✨ and Compare no longer go past the limit.
- [ ] **Step 3: Run the whole suite:** `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace`. Expected: all clean.
- [ ] **Step 4: Commit:** `git commit -m "Docs: detail level, Simplify, History"`
