# AI Suggestions That Fit the Group Limits — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Compare with AI ("AI suggestions") is told each group's limit and the user's categories, and answers with pairings (`into`), merges of the user's categories that make room, and new groups as a last resort, so its suggestions fit without hand-fixing.

**Architecture:** The answer gains `into` per category and a `merges` list; both are validated leniently in `crates/ai/src/categorize.rs`. In core, a *merged view* (the user's categories and group fill as they would be after the accepted merges) feeds the existing `rows`/`overfull`/`moves` unchanged in spirit. Apply runs the accepted merges first (with `merge_set` + one History entry), after which the existing Apply code sees the merged state from the database.

**Tech Stack:** Rust, rusqlite, serde_json, iced (app).

**Spec:** `docs/superpowers/specs/2026-11-29-ai-suggestions-fit-limits-design.md`

## Global Constraints

- The request keeps `schema_in_prompt: true` (Anthropic gets the schema described, not enforced — commit 3ae0f62).
- Schema stays OpenAI-strict: every property in `required`, `additionalProperties: false`; "no value" is `""` or `[]`.
- Parsing never fails because `merges`, `into` or `groups` are missing or malformed: they count as empty. Only a non-object answer or a missing `categories` array is an error (as today).
- Refs: user categories `"mine:<id>"`, groups `"id:<n>"`, new groups `"new:<n>"`, AI categories `"cat:<n>"`.
- A merge: ≥ 2 distinct members, all the user's, all in the same group (or all ungrouped), each category in at most one merge, and only in a group that would otherwise be over its limit.
- Kept category of a merge: the member with the most terms; ties → lowest id. Empty merge name → the kept category's name.
- Merges are recorded as one History entry of kind `HistoryKind::Simplify`, summary `"AI suggestions: merged <n> categories into <m>."`
- Nothing is saved before Apply; old saved drafts (without the new fields) must still load (`#[serde(default)]`).
- Consent line for Compare: `"Sends {terms}{headlines}, your group names and limits, and your {n} category names to {provider}."` (`{n}` = `1 category name` / `n category names`; with 0 categories: `"… and your group names and limits to {provider}."`). Article text is still never sent.
- Run `cargo fmt --all`, `cargo clippy --workspace --all-targets` (no new warnings) and `cargo test --workspace` before each commit.

## Review Focus

1. A merge whose members are paired with AI categories (Pair rows pointing at a member that disappears) → the pairing must follow to the kept category, not vanish or crash. Test in Task 2.
2. The user skips a merge in the dialog → the group's count goes back up and "X is full" returns; Apply stays blocked. Test in Task 2.
3. A merge name equal to another of the user's categories (outside the merge) → flagged and Apply blocked, not a SQL unique error at Apply. Test in Task 2 and Task 3.
4. Categories changed between the AI answer and Apply (a member deleted or moved to another group) → that merge is skipped and counted in `report.skipped`, the rest applies. Test in Task 3.
5. Claude answering with no `merges` key and `into: null` → parses as no merges / no into. Test in Task 4.

---

### Task 1: Core types and what Compare sends

**Files:**
- Modify: `crates/core/src/category_compare.rs` (types near lines 23–121, `compare_input` at 145)
- Test: `crates/core/tests/compare.rs`, unit tests in `category_compare.rs`

**Interfaces:**
- Produces:
  - `AiCategory { …, into: Option<CategoryId> }` (`#[serde(default)]` on the field)
  - `pub struct AiMerge { pub temp: u32, pub name: String, pub kept: CategoryId, pub members: Vec<CategoryId> }` (members include `kept`; serde)
  - `AiProposal { …, merges: Vec<AiMerge> }` (`#[serde(default)]`)
  - `#[serde(default)] pub struct MergeEdit { pub skip: bool, pub name: Option<String> }`
  - `CompareDraft { …, merges: BTreeMap<u32, MergeEdit> }` keyed by `AiMerge::temp`
  - `CompareInput { …, mine: Vec<Mine>, fill: Fill, detail: Detail }` (`Fill` already derives `Debug, Clone, PartialEq, Eq` and implements `Default`, which `CompareInput`'s derives need)
  - `impl CompareDraft { pub fn from_proposal(p: AiProposal) -> CompareDraft }`: for each category with `into: Some(id)`, an edit with `pairing: Pairing::With(id)` and `choice: Some(Choice::Yours)`.

- [ ] **Step 1: Write the failing tests**

```rust
// category_compare.rs tests
#[test]
fn a_draft_without_merges_or_into_still_reads() {
    let old = r#"{"proposal":{"groups":[],"categories":[{"temp":1,"name":"A","group":null,"terms":[]}],"vague":[]},"edits":{}}"#;
    let d: CompareDraft = serde_json::from_str(old).unwrap();
    assert!(d.proposal.merges.is_empty() && d.merges.is_empty());
    assert_eq!(d.proposal.categories[0].into, None);
}

#[test]
fn into_becomes_a_yours_pairing() {
    let mut c = ai(1, "Koulutus", &[1]);
    c.into = Some(7);
    let d = CompareDraft::from_proposal(AiProposal { categories: vec![c], ..Default::default() });
    assert_eq!(d.edits[&1].pairing, Pairing::With(7));
    assert_eq!(d.edits[&1].choice, Some(Choice::Yours));
}

// tests/compare.rs
#[test]
fn input_sends_categories_limits_and_fill() {
    // store with group "Sport" (limit 3) holding "Hockey" (term "jääkiekko")
    // compare_input(400, 150): input.mine has Hockey with group Some(sport) and its term;
    // input.fill.of(Some(sport)) == GroupFill { count: 1, limit: 3, own_limit: Some(3) };
    // input.detail == Detail::Balanced
}
```

- [ ] **Step 2: Run** `cargo test -p juttusihti-core compare` — Expected: compile errors / FAIL.
- [ ] **Step 3: Add the types and fields; fill `mine`, `fill`, `detail` in `compare_input` with `mine_of`, `fill_of`, `detail_of`.** Update every constructor of `AiCategory`/`CompareInput` in the workspace (tests and `crates/ai`) with `into: None` / `..Default::default()`.
- [ ] **Step 4: Run** `cargo test --workspace` — Expected: PASS.
- [ ] **Step 5: Commit** `git commit -m "Compare: merge and into types, send categories and limits in the input"`

### Task 2: The merged view in rows and the full check

**Files:**
- Create: `crates/core/src/category_compare_merge.rs` (add `pub mod category_compare_merge;` in `lib.rs`)
- Modify: `crates/core/src/category_compare.rs` (`rows` at 390, `overfull` at 458, `moves` at 555, `Rows` at 306)
- Test: unit tests in `category_compare_merge.rs` and `category_compare.rs`

**Interfaces:**
- Consumes: Task 1 types.
- Produces (in `category_compare_merge`):
  - `pub fn accepted(draft: &CompareDraft) -> Vec<(&AiMerge, String)>` — merges not skipped, with the name to use (edit name trimmed, else `AiMerge::name`, else kept's name is resolved by the caller).
  - `pub fn merged_mine(draft: &CompareDraft, mine: &[Mine]) -> Vec<Mine>` — accepted merges applied: members other than `kept` removed, their terms appended to `kept`, `kept` renamed. A merge with a member missing from `mine` or members in different groups is left out (treated as skipped).
  - `pub fn merged_fill(draft: &CompareDraft, mine: &[Mine], fill: &Fill) -> Fill` — each applied merge lowers its group's (or Ungrouped's) `count` by `members.len() - 1`. Needs a `pub(crate) fn with_count(&mut self, group: Option<GroupId>, count: usize)` on `Fill`.
  - `pub fn redirect(draft: &CompareDraft) -> CompareDraft` — `Pairing::With(m)` for a merged-away member becomes `Pairing::With(kept)` for applied merges.
  - `Rows { …, merge_name_taken: BTreeSet<u32> }` — merge temps whose final name (normalised) equals a category in `merged_mine` other than the merge's kept, or another merge's name.
- `rows(draft, mine, fill, detail)` keeps its signature and internally works on `redirect(draft)`, `merged_mine`, `merged_fill`. `moves` likewise. `apply_blocked` in the app adds `merge_name_taken` (Task 5).

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn an_accepted_merge_makes_room() {
    // fill: group 1 count 3 limit 3; mine: A(10,[1]) B(11,[2]) C(12,[3]) in group 1
    // merge temp 1: kept 10, members [10, 11], name "AB"; AI new row "D" into Existing(1), Add
    // rows(...).full is empty; merged_mine has 2 categories, "AB" holds terms [1, 2]
}
#[test]
fn skipping_the_merge_brings_back_full() {
    // same, draft.merges[1] = MergeEdit { skip: true, .. } → rows(...).full contains D's temp
}
#[test]
fn a_pairing_to_a_merged_member_follows_the_kept() {
    // AI cat paired With(11) → its Pair row has mine == 10
}
#[test]
fn a_merge_name_taken_by_another_category_is_flagged() {
    // merge name "C" → rows(...).merge_name_taken == {1}
}
#[test]
fn a_merge_with_a_missing_member_is_left_out() {
    // members [10, 99] → merged_mine unchanged, fill unchanged
}
```

- [ ] **Step 2: Run** `cargo test -p juttusihti-core category_compare` — Expected: FAIL.
- [ ] **Step 3: Implement the module and route `rows`/`overfull`/`moves` through it.**
- [ ] **Step 4: Run** `cargo test --workspace` — Expected: PASS, existing compare tests unchanged.
- [ ] **Step 5: Commit** `git commit -m "Compare: merged view so accepted merges make room"`

### Task 3: Apply runs the merges

**Files:**
- Modify: `crates/core/src/category_compare.rs` (`apply_compare_draft` at 740, `CompareReport`, `report_text`)
- Test: `crates/core/tests/compare.rs`

**Interfaces:**
- Consumes: Task 2 `accepted`, `redirect`, `merge_name_taken`; `category_history::{merge_set, save_history, HistoryKind}`.
- Produces: `CompareReport { …, merged: usize }` (categories removed by merges); `report_text` adds `"merged {n} categories"` after `renamed`.

Order in the transaction: refuse `merge_name_taken` with `Error::Invalid("name taken: …")`; for each accepted merge whose members all still exist and share a group → `merge_set(&tx, kept, &members, &name)`, else `report.skipped += 1`; if any merged, `save_history(&tx, HistoryKind::Simplify, "AI suggestions: merged {n} categories into {m}.", &records)`; then the existing code with `let draft = &redirect(draft);` and `mine_of`/`fill_of` re-read after merging.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn apply_merges_then_adds_into_the_room() {
    // Sport limit 2 with Hockey[jääkiekko], Jääkiekko[nhl]; merge both → "Jääkiekko"; AI adds "Golf" to Sport
    // save_and_apply ok; report.merged == 1, report.added == 1; Sport holds 2; filed("nhl") == the kept
}
#[test]
fn undo_brings_the_merged_categories_back() {
    // after the above, history().first() kind Simplify; undo → Hockey exists again with its term
}
#[test]
fn a_merge_whose_member_is_gone_is_skipped() {
    // delete Hockey before Apply → report.skipped == 1, no history entry, the rest applies
}
#[test]
fn apply_refuses_a_taken_merge_name() { /* Error::Invalid, nothing changed */ }
```

- [ ] **Step 2: Run** `cargo test -p juttusihti-core --test compare` — Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `cargo test --workspace` — Expected: PASS.
- [ ] **Step 5: Commit** `git commit -m "Compare: Apply runs the accepted merges with Undo"`

### Task 4: The request and the lenient parser

**Files:**
- Modify: `crates/ai/src/categorize.rs` (consts at 30–46, `schema` 56, `system` 76, `message` 81, `output_budget` 96, `parse` 143)
- Test: `crates/ai/tests/categorize.rs`

**Interfaces:**
- Consumes: Task 1 `CompareInput.mine/fill/detail`, `AiMerge`, `AiCategory.into`.
- Produces: `parse(v, input) -> Result<AiProposal, AiError>` filling `into` and `merges`.

Request: data `groups` entries gain `"limit"` and `"count"`; new `"categories"`: `{ref: "mine:<id>", name, group: "id:<n>"|"", term_ids}` with only sent term ids; the system prompt states Ungrouped's limit (`detail.limit()`). `GROUPS_LISTED` is replaced by a prompt that gives the order of preference from the spec (into → merges → new group) and says a group must not end over its limit. With no groups, `GROUPS_NONE` stays, plus `into` explained. Schema: categories gain `"into"` (string), top level gains `"merges": [{ "name", "members": [string] }]`, all required. Output budget: `+ 40 * input.mine.len()`, cap stays 32 000.

Parser rules (spec "Validation"): `into` must name a sent `mine:` id, else `None`; at most one AI category per `into` target (later ones → `None`). `new:` groups accepted with or without existing groups. Merges per Global Constraints; the "would be over" check: count of the group + AI categories filed there with no `into` > limit, else the merge is dropped. Merge temps are 1.. in answer order.

- [ ] **Step 1: Update the two tests whose premise changes** — `request_sends_terms_headlines_and_groups_but_no_category_names` → `request_sends_categories_and_limits` (data contains `"mine:"`, `"limit"`); `new_groups_are_only_offered_without_groups` → `new_groups_are_accepted_with_groups`.
- [ ] **Step 2: Write the failing tests**

```rust
#[test] fn into_must_name_a_sent_category()            // "mine:999" → None; "mine:7" → Some(7)
#[test] fn a_missing_merges_key_or_null_into_is_fine()  // answer without "merges", into: null → Ok, empty
#[test] fn merges_across_groups_are_dropped()
#[test] fn a_one_member_merge_is_dropped()
#[test] fn a_category_in_two_merges_keeps_the_first()
#[test] fn a_merge_in_a_group_with_room_is_dropped()
#[test] fn the_kept_member_has_the_most_terms()
#[test] fn schema_requires_every_key()                  // walk schema: required == all property keys
#[test] fn claude_is_told_the_schema_instead_of_being_held_to_it() // unchanged, still passes
```

- [ ] **Step 3: Run** `cargo test -p juttusihti-ai --test categorize` — Expected: FAIL.
- [ ] **Step 4: Implement.**
- [ ] **Step 5: Run** `cargo test --workspace` — Expected: PASS.
- [ ] **Step 6: Commit** `git commit -m "Compare request: limits, your categories, into, merges and new groups"`

### Task 5: The dialog

**Files:**
- Modify: `crates/app/src/organise_compare.rs` (`sends_line` 78, `run` 180–194, `apply_blocked` 319, `CompareMsg`, `view` ~540, `frozen` 302), `crates/app/src/organise.rs` (sends-line test at 2694)
- Test: unit tests in `organise_compare.rs`

**Interfaces:**
- Consumes: Tasks 1–3 (`CompareDraft::from_proposal`, `accepted`, `merged_mine`, `Rows::merge_name_taken`, `CompareReport::merged`).
- Produces: `CompareMsg::MergeChoice(u32, bool)` (true = merge), `CompareMsg::EditMergeName(u32, String)`; both set `dirty` and save the draft like the existing row edits.

`run` builds the draft with `CompareDraft::from_proposal`. `apply_blocked` also checks `merge_name_taken`. A "Make room in {group}" section above the rows, one line per merge: `"{member names joined by ' + '} → [name field]   [Merge | Skip]"`, in the same segmented style as Yours/AI/Both; a taken name shows `"Same name as your {name}"` in `style::danger`. Kept rows are not shown for merged-away members. `frozen` carries the merge edits unchanged.

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn sends_line_names_categories_and_limits() // exact text from Global Constraints
#[test] fn skipping_a_merge_blocks_apply_again()     // group full without the merge → Apply → Outcome::None
#[test] fn a_taken_merge_name_blocks_apply()
#[test] fn the_view_renders_merges()                 // let _ = c.view(...) with a merge present
```

- [ ] **Step 2: Run** `cargo test -p juttusihti organise_compare` — Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `cargo test --workspace` — Expected: PASS.
- [ ] **Step 5: Commit** `git commit -m "AI suggestions dialog: make-room merges"`

### Task 6: Help, guide, changelog and a real run

**Files:**
- Modify: `crates/app/src/help.rs:62` (Compare paragraph), `docs/guide.md` (Compare section), `CHANGELOG.md` (Unreleased → Added)

- [ ] **Step 1: Rewrite the help/guide text**: what is now sent (group names and limits, your category names; never article text), that the AI fits its suggestions to the limits by pairing, merging (shown under "Make room", Merge or Skip, undoable from History) and, last, new groups.
- [ ] **Step 2: CHANGELOG** entry: "**AI suggestions fit your limits.** …"
- [ ] **Step 3: Manual check** on a copy of the real database (memory: drive the app via its window + DB copy, never screen clicks): Detailed level, Kotimaa at 12; run AI suggestions with Anthropic and OpenAI; expect merges under "Make room", Apply enabled, Undo restores.
- [ ] **Step 4: Run** `cargo test --workspace` and clippy — Expected: PASS, no new warnings.
- [ ] **Step 5: Commit** `git commit -m "Docs: AI suggestions that fit the group limits"`
