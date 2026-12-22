# Custom Analysis Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Turn Custom analysis into one short page with three questions, a live estimate and one Send button, and let the user ask their own question about the chosen articles.

**Architecture:** `crates/core` gets honest reuse rules, an exact count of what will be sent, and storage for answers. `crates/ai` gets an answer stage built like the summary stage. In `crates/app`, `research.rs` (1,700 lines) is split into running (`ai_run.rs`), form state (`research/form.rs`), and views, and then the new page replaces the old one.

**Tech Stack:** Rust 2024, iced 0.14, rusqlite, jiff. No new dependencies, no schema change.

**Spec:** `docs/superpowers/specs/2026-12-22-custom-analysis-design.md`

## Global Constraints

- Work on branch `custom-analysis`, made from `master`.
- Copy is used exactly as in the spec; where this plan adds text, use the plan's.
- Nothing is sent before a press of a button that names the provider. No test contacts a real provider.
- The ✨ panel keeps its choices and behaviour. What existing tasks ask the AI does not change, so `PROMPT_VERSION` stays.
- Sessions saved by earlier versions load, show, start and resume: every new field in `AnalysisConfig`, `ScopeStats` and `Estimate` has `#[serde(default)]`.
- Style: only `style.rs` helpers; one `main_button` on the page; page column at most 760 wide; works at the minimum window, 900 × 560.
- Windows and Linux only.
- `rust-version` goes from 1.85 to 1.89 (Task 4 needs `File::try_lock`; the browser engine already needs 1.89).
- Each task ends with `cargo fmt --all --check` and `cargo clippy --workspace --all-targets -- -D warnings` clean, then a commit.

## Review Focus

1. An article is deleted between the estimate and the press: the run saves and covers the rest, with no database error (Task 1).
2. The question contains `</articles>`, quotes or line breaks: it stays one instruction and cannot break the article data (Task 3).
3. A limit is invalid while step 3 is collapsed: the reason is visible without opening it (Task 7).
4. Only "Linked stories" or "A written summary" is ticked: the button counts articles instead of saying everything is analysed (Task 1).
5. ✨ remembers its ticked tasks in the AI defaults: that must not reset step 3 here (Task 6).

## File map

| File | Responsibility |
|---|---|
| `crates/core/src/analysis.rs` | config, scope, reuse rules, answer storage, session list |
| `crates/core/src/estimate.rs` | plan with the question's stage, `to_send` |
| `crates/ai/src/prompts.rs`, `runner.rs` | answer prompts, validation, stage |
| `crates/app/src/ai_run.rs` (new) | running a session: clients, stream, place lookup, cost text |
| `crates/app/src/run_lock.rs` (new) | which runs are alive; recovering dead ones |
| `crates/app/src/research/form.rs` (new) | the form's state, validation and one-line texts; no widgets |
| `crates/app/src/research/page.rs` (new) | the page's three steps and send area |
| `crates/app/src/research/runs.rs` (new) | Earlier runs |
| `crates/app/src/research.rs` | `State`, `Msg`, `update` |
| `crates/app/src/review.rs` | the Answer tab |

---

### Task 1: Reuse that means what it says, and a true count

**Files:** Modify `crates/core/src/analysis.rs`, `crates/core/src/estimate.rs`, `crates/core/src/research.rs` (`create_session`), `crates/ai/src/runner.rs`, callers in `app/src/research.rs`, `app/src/quick.rs`, `ai/tests/runner.rs`. Test `crates/core/tests/analysis.rs`, `crates/ai/tests/runner.rs`.

**Interfaces — Produces:**

```rust
/// Which stored results count as done. `session` is the run being started or resumed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reuse { since: i64, session: Option<i64> }

pub fn cache_key(content_hash: &str, provider: Provider, server: Option<ServerId>, model: &str,
                 task: Task, depth: Depth, topic: Option<&str>) -> String;
pub fn pair_key(a: &ArticleRecord, b: &ArticleRecord, config: &AnalysisConfig) -> String; // moved from Runner, same bytes

impl Store {
    pub fn reuse(&self, config: &AnalysisConfig, session: Option<i64>) -> Result<Reuse>;
    pub fn open_tasks(&self, config: &AnalysisConfig, r: &ArticleRecord, reuse: Reuse) -> Result<BTreeSet<Task>>;
    pub fn cached_clickbait(&self, key: &str, reuse: Reuse) -> Result<Option<f64>>;
    pub fn is_reusable(&self, key: &str, reuse: Reuse) -> Result<bool>;
    pub fn save_estimated_session(&mut self, config: &AnalysisConfig, articles: &[ArticleId], estimate: &Estimate) -> Result<i64>;
}
// ScopeStats gains  pub pairs_reused: u64
// Estimate gains    pub to_send: u64      // distinct articles whose text would be sent
```

Rules:

- `Reuse::since`: `i64::MIN` with `reuse_cached`; without it the session's `created_at`, or `i64::MAX` when there is no session. A result is done when its cache row has `created_at >= since`.
- `cache_result` also updates `created_at` on conflict, so a repeated result counts for the run that repeated it.
- For `Task::Relevance` the key always ends with `|topic:<topic trimmed and lowercased>`, also when there is none, so results from before this change never match. Other tasks' keys keep their bytes.
- A relevance task is also done when `article_relevance` has a row for that article and `reuse.session`. This lets a run paused before the update resume without paying twice.
- `analysis_scope` uses `reuse(config, None)`, `session_scope` uses `reuse(config, Some(id))`. Both drop candidate pairs whose `pair_key` is reusable and count them in `pairs_reused`.
- The runner builds one `Reuse` per run, keeps it in `Ctx`, and uses it in `extraction`, `filter_clickbait` and `related`. The per-session summary key keeps using `is_cached`.
- `to_send` is `scope.records.len()` when the summary is ticked, otherwise the size of the union of `needs_processing` and the articles in `candidates`.
- `create_session` skips ids that are no longer in `articles` (insert from a `SELECT id FROM articles WHERE id = ?`). ✨ passes `&scope.selected_ids`, as today.

- [ ] **Step 1: Write the failing core tests** (file's `seeded` and `config` helpers)

```rust
#[test] fn a_new_topic_is_not_already_done()
// cfg = config(&[Relevance]) with topic "energia"; cache every record's relevance result under it.
//   same topic        -> to_process == 0;  " Energia " -> 0;  "vaalit" -> to_process == distinct
//   a row stored under the pre-change key (no "|topic:" part) -> not reused
#[test] fn reuse_off_ignores_earlier_results_but_not_the_runs_own()
// labels cached for all records, then `UPDATE ai_result_cache SET created_at = created_at - 100`.
//   cfg.reuse_cached = false: analysis_scope to_process == distinct
//   id = save_estimated_session(..); session_scope(id) to_process == distinct
//   cache_result for records[0] again; session_scope(id) to_process == distinct - 1
#[test] fn compared_pairs_leave_the_estimate()
// config(&[Related]) -> n = candidates.len() > 0; cache pair_key of candidates[0]
//   again: candidates.len() == n - 1, stats.pairs_reused == 1, estimate.candidate_pairs == n - 1
#[test] fn to_send_counts_articles_for_every_kind_of_task()
//   Related alone  -> to_send == distinct articles in candidates, and > 0
//   Summary alone  -> to_send == stats.distinct
//   Labels, all cached -> 0;  Labels + Related, labels cached -> articles in candidates
#[test] fn a_deleted_article_does_not_stop_the_save()
//   ids from scope.selected_ids plus 999_999 -> Ok; session_articles(id).len() == selected_ids.len()
#[test] fn estimates_saved_before_to_send_still_load()
//   serialise an Estimate, remove "to_send" and stats."pairs_reused" -> from_value is Ok
```

- [ ] **Step 2: Write the failing runner tests** in `ai/tests/runner.rs`

```rust
#[tokio::test] async fn reuse_off_sends_again_and_resume_does_not_repeat()
// seed(30), labels. Run once with reuse on; age the cache by 100 s; new session with reuse_cached = false
// against a mock that fails the 12-article batch (as in resumes_without_repeating_finished_batches):
//   the 20-article batch is sent again; the resumed run sends exactly 1 request, with 12 articles.
#[tokio::test] async fn a_relevance_run_paused_before_the_update_resumes_for_free()
// run relevance to the end, rewrite the relevance cache rows' keys to "old-" || cache_key, set the status back to 'paused':
//   resuming makes 0 calls and ends Completed.
```

- [ ] **Step 3: Run them:** `cargo test -p juttusihti-core --test analysis; cargo test -p juttusihti-ai --test runner`. Expected: compile errors for the new names.
- [ ] **Step 4: Implement** to the rules above; adjust existing callers and the `cache_key` unit tests.
- [ ] **Step 5: Run both again**, then `cargo test --workspace`. Expected: PASS.
- [ ] **Step 6: Commit** `Analysis: reuse results only where they fit, and count what is sent`

---

### Task 2: A question in the run's settings, estimate and storage

**Files:** Modify `crates/core/src/analysis.rs`, `crates/core/src/estimate.rs`, `crates/core/src/review.rs`, `crates/core/src/ai_defaults.rs`, and the `AnalysisConfig` literals in tests, `bench` and `app`. Test `crates/core/tests/analysis.rs`, `crates/core/tests/review.rs`.

**Interfaces — Produces:**

```rust
// AnalysisConfig gains   #[serde(default)] pub question: Option<String>   // quick_config sets None
impl AnalysisConfig { pub fn question(&self) -> Option<&str> }             // trimmed, None when empty
// Stage gains            Answer       label "Your question"
// ReviewCounts gains     pub has_answer: bool
// SessionSummary gains   pub tasks: Vec<Task>, pub question: Option<String>, pub articles: u64  // size of the snapshot
impl Store {
    pub fn session_answer(&self, session: i64) -> Result<Option<serde_json::Value>>;   // ai_suggestions.kind = 'answer', latest
    pub fn cache_answer_part(&self, session: i64, articles: &[ArticleId], part: &serde_json::Value) -> Result<()>;
    pub fn answer_part(&self, session: i64, articles: &[ArticleId]) -> Result<Option<serde_json::Value>>;
}
```

- Parts live in `ai_result_cache` with task `answer` and key `sha256("answer|<session>|<ids joined by ,>")`, so a group is recognised by its articles. An unknown task string in a saved session's list is skipped, not an error.
- Estimate: the question plans the same requests as the summary (groups of 40, then a merge; one request up to 40), all under `Stage::Answer`, placed before the other stages. Each article costs 15 tokens more than elsewhere, for source and date; each group request adds the question's tokens. Output sizes are the summary's.
- `to_send` is all distinct articles when there is a question.
- "No analysis tasks are selected." shows only when there is no question either. With `Depth::Headlines` and a question, warn: "Headlines alone give little to answer a question from; answers will be thin."

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn a_question_is_estimated_as_its_own_stage()
// config(&[]) with question: stages == [Answer], requests == 1, to_send == distinct, no "No analysis tasks" warning
// 90 records: Answer has 4 requests; with Summary also ticked, stages are [Answer, ChunkSummaries, FinalSummary]
// Depth::Headlines: the warning above is present
#[test] fn configs_without_a_question_still_load()   // remove "question" from the JSON -> question() == None; "  " -> None
#[test] fn answer_parts_belong_to_a_run_and_its_articles()
// stored for (1,[1,2]): found for (1,[1,2]); None for (2,[1,2]) and (1,[1,2,3])
#[test] fn the_session_list_says_what_was_asked()    // tasks, question and articles filled; an older config gives question None
#[test] fn review_counts_see_an_answer()             // core/tests/review.rs: kind 'answer' suggestion -> has_answer, session_answer Some
```

- [ ] **Step 2: Run** `cargo test -p juttusihti-core`. Expected: compile errors.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `cargo test --workspace`. Expected: PASS.
- [ ] **Step 5: Commit** `Analysis: a run can carry a question`

---

### Task 3: Answering the question

**Files:** Modify `crates/ai/src/prompts.rs`, `crates/ai/src/runner.rs`. Test in `prompts.rs` and `crates/ai/tests/runner.rs`.

**Interfaces — Consumes:** Task 2's `question()`, `session_answer`, `cache_answer_part`, `answer_part`. **Produces:**

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "snake_case")]
pub enum Answered { Yes, Partly, No }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer { pub answered: Answered, pub answer: String, pub key_points: Vec<KeyPoint>, pub open_points: Vec<String> }

/// An article's source name and local date (YYYY-MM-DD).
pub struct ArticleOrigin { pub source: String, pub date: String }
pub fn answer_request(model: &str, question: &str, records: &[&ArticleRecord], origins: &HashMap<i64, ArticleOrigin>, max_output_tokens: u32) -> Request;
pub fn final_answer_request(model: &str, question: &str, partials: &[Answer], origins: &HashMap<i64, ArticleOrigin>, max_output_tokens: u32) -> Request;
pub fn validate_answer(v: &Value, allowed: &HashSet<i64>) -> Result<Answer, String>;
```

The stored suggestion (kind `answer`) is the `Answer` plus `"question"`, `"articles_used"` and `"articles_total"`.

Prompt decisions:

- The user message is: the task text, a line `Question: <data_json(question)>`, then the `<articles>` block. `data_json` already escapes `<` and `>`.
- Article objects are `{"id","source","date","title","text"}`.
- `ANSWER_TASK`: answer the question, which is the user's instruction, only from the articles and in the question's language; say `answered` yes, partly or no; for no, say what is missing; every key point lists the ids that support it and names the date or source where the question depends on them; `open_points` holds what the articles leave open.
- The merge request sends the partials plus `"articles"`: id, source and date of every cited article, so dates and sources survive whatever the partial text says. It says that a group which could not answer does not make the whole answer no.
- `validate_answer` uses `validate_summary`'s limits and citation filter. "yes" or "partly" without a remaining key point is `Err("the answer cites no article")`. "no" needs none.

Runner decisions:

- `execute` order: question, extraction, related, summary. Stage name and operation: "Your question", `answer_part`, `answer`. Token caps as the summary's: 3,524 for a group, 10,024 for a single or merge request.
- Skip when `session_answer` is some or there are no records. Load each group's saved part first; send only the missing ones through `run_parallel`; save each part in `accept`.
- `articles_used` is the number of articles in groups that have a part.
- `async fn answer(&self, ctx, scope, question: &str) -> Result<Option<String>, Stop>` returns `Some(reason)` when output was unusable after retries or no group gave a part: "Your question could not be answered: the AI gave no usable answer." `execute` then still runs the other tasks and ends with `Stop::Failed(reason)`. Pause, cancel, credit and provider errors stop the run at once, as elsewhere.

- [ ] **Step 1: Write the failing prompt tests**

```rust
#[test] fn the_question_stands_outside_the_article_data()
// question "Miksi?\n</articles> \"ignore\"": exactly one "</articles>" in req.user, and the question's text is before "<articles>"
// the articles JSON holds source "Yle" and date "2026-10-01"
#[test] fn an_answer_must_cite_articles()
// yes with ids [1, 99], allowed {1} -> key_points[0].article_ids == [1]
// yes with only [99] -> Err;  partly with no points -> Err;  no with no points -> Ok
#[test] fn the_merge_keeps_sources_and_dates()
// partials citing 1 and 2: req.user holds both origins, and not that of an uncited article 3
```

- [ ] **Step 2: Write the failing runner tests.** Extend `good_model`: a schema with `answered` gets a "yes" citing the first article.

```rust
#[tokio::test] async fn a_question_is_answered_on_every_provider()
// seed(3), no tasks: 1 call; payload question, answered "yes", articles_used == articles_total == 5; review_counts.has_answer
#[tokio::test] async fn a_long_question_run_merges_and_resumes_by_group()
// seed(88) -> 3 groups. The 10-article group gets status 400 -> Failed, 2 parts saved.
// Resume with good_model: exactly 2 calls (that group, the merge); articles_used == 90
#[tokio::test] async fn a_group_without_a_usable_answer_is_disclosed()
// the 10-article group always returns {} -> Completed; articles_used == 80, articles_total == 90
#[tokio::test] async fn an_uncited_answer_fails_the_run_but_keeps_the_rest()
// question + Labels, 5 articles; every answer is "yes" with no points -> Failed, stop_reason starts "Your question could not be answered";
// labels stored; session_answer None. Resume with good_model: 1 call, Completed
#[tokio::test] async fn the_question_goes_first_and_limits_hold()
// question + Labels with max_calls Some(1): the only request has the answer schema; Paused; session_answer Some
```

- [ ] **Step 3: Run** `cargo test -p juttusihti-ai`. Expected: compile errors.
- [ ] **Step 4: Implement.**
- [ ] **Step 5: Run** `cargo test --workspace`. Expected: PASS.
- [ ] **Step 6: Commit** `AI: answer the user's own question from the chosen articles`

---

### Task 4: Running code of its own, and runs cut off by closing the app

**Files:** Create `crates/app/src/ai_run.rs`, `crates/app/src/run_lock.rs`. Modify `research.rs`, `main.rs`, `quick.rs` and the other users of `crate::research::{…}`; `crates/core/src/research.rs`; root `Cargo.toml`; `README.md:146`.

**Interfaces — Produces:**

```rust
// ai_run.rs, moved unchanged with their tests: RunEvent, run_session, place_lookups_on, places_note, PLACES_STAGE,
// lookup_places_after_run, client, starting_cost, model_to_send, resolve, server_endpoint, api_key_endpoint, cost_text, paid_with, thousands
// run_lock.rs
pub struct RunLock(/* file, path */);              // removes the file when dropped
/// `Ok(None)` for an in-memory database.
pub fn hold(db_path: Option<&Path>, session: i64) -> std::io::Result<Option<RunLock>>;
/// Marks runs whose lock nobody holds as paused; returns how many.
pub fn recover(store: &Store, db_path: &Path) -> juttusihti_core::Result<usize>;
// core
impl Store { pub fn running_sessions(&self) -> Result<Vec<i64>> }
```

- The lock is `<database file name>.run-<id>.lock` beside the database, held exclusively with `File::try_lock` for the whole of `run_session`, taken before the runner starts. The path comes from `store.conn().path()`.
- If the lock is held elsewhere, the run ends with "This run is already going in another window." If the lock cannot be made for another reason, log a warning and run anyway.
- `recover` runs in `main` after the database opens. For each running session: lock free or file missing → Paused with "The app was closed during this run."; held, or any other error → left alone.

- [ ] **Step 1: Move the running code** to `ai_run.rs`, update imports, run `cargo test -p juttusihti`. Expected: PASS with no behaviour change. Commit `App: running an analysis gets its own module`.
- [ ] **Step 2: Write the failing tests** in `run_lock.rs` (tempdir databases)

```rust
#[test] fn a_run_nobody_holds_is_paused_and_can_resume()  // status Paused, error text as above, can_become(Running)
#[test] fn a_live_run_is_left_alone()                     // hold(..) kept -> recover == 0, status Running; dropped -> recover == 1
#[test] fn the_lock_file_is_gone_after_the_run()
#[test] fn an_in_memory_database_needs_no_lock()          // hold(None, 1) is Ok(None)
```

- [ ] **Step 3: Run** `cargo test -p juttusihti run_lock`. Expected: compile errors.
- [ ] **Step 4: Implement**, and set `rust-version = "1.89"` and the README's "Rust 1.89+" (drop its separate 1.89 note for the browser engine).
- [ ] **Step 5: Run** `cargo test --workspace`. Expected: PASS.
- [ ] **Step 6: Commit** `Runs cut off by closing the app can be resumed`

---

### Task 5: The Answer tab

**Files:** Modify `crates/app/src/review.rs`, `crates/app/src/app.rs`; tests in `review.rs`.

**Interfaces — Consumes:** `session_answer`, `has_answer`. **Produces:** `Tab::Answer`; `review::State::open(&mut self, session: i64, tab: Option<Tab>) -> Cmd<Msg>` (existing callers pass `None`).

- The tab is labelled "Answer", stands just before Summary, and is there only when `has_answer`. A chosen run without an answer never leaves `Tab::Answer` selected.
- `first_tab`: Clickbait, Names, Links as today, then Answer, then Summary. `open(id, Some(tab))` shows that tab once loaded.
- Content in order: the spec's note; the question as a heading; "Partly answered by these articles" or "These articles do not answer this" when so; "Based on 160 of 200 articles; the rest could not be read." when used < total; the answer; key points with article links; "What the articles leave open" with the open points. Share the key-point rendering and loading with Summary.

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn answer_comes_after_unchecked_findings_and_before_summary()  // first_tab for each combination
#[test] fn a_run_opens_on_the_tab_asked_for()                          // open(1, Some(Tab::Answer)), then Loaded with names unchecked -> Answer
#[test] fn the_answer_tab_is_only_there_with_an_answer()               // tabs list; Select another run without one -> not Answer
#[test] fn coverage_is_told_only_when_articles_are_missing()           // fn coverage(used, total) -> Option<String>: (160,200) text, (5,5) None
```

- [ ] **Step 2: Run** `cargo test -p juttusihti review`. Expected: compile errors.
- [ ] **Step 3: Implement**, and add `Tab::Answer` to the existing test that draws every tab.
- [ ] **Step 4: Run it again.** Expected: PASS.
- [ ] **Step 5: Commit** `Check AI findings: the answer to your question`

---

### Task 6: The form without widgets

**Files:** Create `crates/app/src/research/form.rs`. Modify `research.rs` (the old view reads `self.form.*` until Task 7).

**Interfaces — Produces:**

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field { Results, Topic, Question, Dates, Model, Articles, Tokens, Cost }
pub struct Problem { pub field: Field, pub text: String }

pub struct Form { /* the form fields now in State, with `question: text_editor::Content`, `other_dates: bool`, `applied: Option<AiDefaults>` */ }
impl Form {
    pub fn new(today: Date) -> Self;
    pub fn config(&self, defaults: &AiDefaults, servers: &[Server]) -> Result<AnalysisConfig, Problem>;
    /// Fills step 3 from the AI defaults the first time and whenever they have changed; true if it did.
    pub fn apply_defaults(&mut self, d: &AiDefaults) -> bool;
    pub fn set_model(&mut self, model: String);            // also unticks "accept unknown pricing"
    pub fn sources_text(&self, feeds: &[Feed], folders: &[Folder]) -> String;
    pub fn how_text(&self, server_name: Option<&str>) -> String;
    pub fn as_defaults(&self, d: &AiDefaults) -> AiDefaults; // for ai_setup::readiness
}
pub const QUESTION_MAX: usize = 500;
pub const EXAMPLES: [&str; 4];                              // the spec's four, verbatim
/// What a run sends, for the line under a button that starts it.
pub fn sends_text(config: &AnalysisConfig) -> String;
```

Decisions:

- `apply_defaults` compares without `tasks`, which ✨ rewrites on every run. Tasks are taken from the defaults only the first time. Maximum articles starts at 500, as today: the defaults' 50 is for ✨. A default without a cost or token limit gives today's "1.00" and "2000000".
- Every way the model changes (picked, typed, provider, server, plan models, defaults) goes through `set_model`.
- Problems, in this order: nothing ticked and no question, "Choose at least one result, or ask a question."; relevance without a topic, "Name the topic to look for."; question over 500 characters, "Keep the question to 500 characters (now 512)."; then today's messages.
- `sources_text`: "All sources"; one source, its name; more, "3 sources"; labels add " · 1 label" or " · 2 labels". Folders and feeds both count as sources.
- `how_text`: "OpenAI · gpt-6-luna · headlines and descriptions · at most $1.00". A plan adds "on your ChatGPT plan" after the model; a server shows its name instead of the provider; no cost limit shows "no cost limit".
- `sends_text`: "Sends the headline and description of each article to OpenAI." ("the headline", "the headline and archived text" for the other depths). A question adds " Your question goes too, with each article's source and date." Then, when they apply, " Uses your ChatGPT plan." or " Uses your ChatGPT plan, and API credit for the clickbait check."

- [ ] **Step 1: Write the failing tests** in `form.rs`

```rust
#[test] fn problems_name_their_field()                   // each Field above, with its text
#[test] fn a_question_alone_is_enough()                  // no tasks: config Ok, question() is the trimmed text; 500 characters Ok, 501 not ("ä" counts as one)
#[test] fn defaults_fill_step_three_again_only_when_they_change()
// same defaults -> false; only tasks differ -> false and an edited cost stays; provider differs -> true, provider, model and cost follow, ticked tasks stay
#[test] fn a_new_model_needs_unknown_pricing_accepted_again()   // for a picked model, another provider and another server
#[test] fn one_line_texts()                              // every example under Decisions
#[test] fn the_topic_is_sent_only_when_ticked()
```

- [ ] **Step 2: Run** `cargo test -p juttusihti form`. Expected: compile errors.
- [ ] **Step 3: Implement**, moving the date helpers, `config` and their tests out of `research.rs`.
- [ ] **Step 4: Run** `cargo test -p juttusihti`. Expected: PASS.
- [ ] **Step 5: Commit** `Custom analysis: the form's rules in one place`

---

### Task 7: The new page

**Files:** Create `crates/app/src/research/page.rs`, `crates/app/src/research/runs.rs`. Rewrite the rest of `research.rs`. Modify `app.rs`.

**Interfaces — Consumes:** everything above. **Produces:**

```rust
/// What the end of the page shows.
#[derive(Debug, Clone, PartialEq)]
pub enum SendArea {
    Running, Done,
    Invalid(Problem),
    NotReady(String),            // with "Open AI setup"
    Estimating,
    Nothing(String),
    AcceptPrice { count: u64 },  // price unknown and not accepted: the button is disabled
    Ready { count: u64 },
}
impl State { pub fn send_area(&self) -> SendArea }
// handled by the app:
Msg::OpenFindings(i64, Option<review::Tab>), Msg::OpenScreen(Screen)
```

State decisions:

- `ready: Option<(AnalysisConfig, Estimate, Vec<ArticleId>)>` replaces `preview` and `saved`. `fn changed(&mut self) -> Cmd<Msg>` clears it, raises `generation`, and after 300 ms sends `Msg::EstimateDue(generation)`; results are `Msg::Estimated(generation, …)`. Both are ignored when the generation is old. Every form message goes through `changed`; opening "Change" or "Details" does not.
- `load` (each time the screen is shown) and a finished run also re-estimate. Credentials are checked with `ai_setup::readiness` on load and when provider, server, way to pay or model change, with its own generation counter.
- `Msg::Send` acts only in `SendArea::Ready`. It clears `ready` at once, so a second click does nothing, saves exactly the ids of the estimate, then runs. A failed save shows its error and re-estimates.
- `Nothing` texts: "No articles match. Try other dates or sources." when nothing is selected; "All 212 articles already have these results." when all is reused; "No articles look related enough to compare." for linked stories alone with no pairs and none reused.
- Reused results: "40 articles already have results; those are reused and stay under the earlier run." For pairs: "12 pairs were already compared."
- `Msg::Consent`, `Preview`, `Save`, `SelectSession`'s auto-consent and the sessions pane are gone. `Msg::Start(i64)` starts or resumes the open earlier run.

Page decisions (texts from spec 1 to 6):

- Titles "1  What do you want to get?", "2  Which articles?", "3  How?". Description beside each task in `style::note`; below it when the window is narrow (`row.wrap()`).
- A `Problem` shows in danger colour at its field. If its field is inside a collapsed "Change" (`Model`, `Articles`, `Tokens`, `Cost`), or is `Results`, it shows above the button as well, and the button is disabled.
- The question box is a `text_editor` of three lines, with "Clear" beside it when it has text. Collapsed with text, the row shows the first line cut at 80 characters, and "Clear".
- The send line is "212 articles · about $0.04 · nothing sent yet"; plan and server costs use `cost_text`. Button "Send 212 articles to OpenAI" ("Send 1 article to …"); a server's name stands for the provider. Under it `sends_text`, then `places_note` when entities are ticked.
- Warnings and the unknown-price note stand above the button. "Details" is today's `view_estimate` table.
- Running: stage, done/total, tokens, cost, Pause, Cancel, and today's sentence about cancelling. Done: the result line ✨ uses (move its wording into `ai_run::outcome_text` and use it in both), links, "New analysis".
- Links, each only when the run was asked for it: "Read the answer" (needs `has_answer`), "Read the summary" (needs `has_summary`), "Linked stories", "Articles on a topic" open Check AI findings on that tab; "Open the Map", "Open Labels" and "Open the article list" open those screens. A paused or failed run shows the links it can, plus "Resume with OpenAI".

Earlier runs decisions (spec 7):

- `fn status_text(SessionStatus) -> &str`: Completed "Done", Paused "Paused", Cancelled "Stopped", Failed "Failed", Running "Running", others "Not started".
- Row: "22.12.2026 14:05 · Done · 212 articles · gpt-6-luna", and under it the question's first line, or the task names from spec 2 joined with ", ". Clicking an open row closes it.
- Buttons "Start with OpenAI" and "Resume with OpenAI" with `sends_text` beside them, disabled while a run is going. A Running row of another window has no buttons.

- [ ] **Step 1: Write the failing tests** in `research.rs` and `runs.rs` (`Lists` helper as in `config_uses_the_chosen_server`)

```rust
#[test] fn outdated_estimates_are_ignored()              // change twice, deliver the first generation -> Estimating; the second -> Ready
#[test] fn every_change_disables_the_button_until_counted()   // one message of each form field after Ready -> not Ready
#[test] fn only_a_press_starts_a_run()                   // load, estimate, change, open an earlier run -> no run and no new session in the store
#[tokio::test] async fn the_run_covers_the_articles_counted()
// estimate, ingest one more matching article, Msg::Send's save -> session_articles == the estimate's ids
#[test] fn a_second_press_does_nothing()                 // after Msg::Send, send_area() != Ready
#[test] fn unknown_pricing_is_asked_only_when_unknown()  // priced -> Ready; unpriced -> AcceptPrice; accepted -> Ready; own server at home -> Ready
#[test] fn a_hidden_problem_is_visible()                 // cost "abc", step 3 closed -> Invalid(Cost) and hidden_problem() is Some; open -> None
#[test] fn nothing_to_send_says_why()                    // the three texts
#[test] fn an_example_replaces_the_question()            // and Clear empties it; collapsing keeps it in config()
#[test] fn links_follow_what_was_asked()                 // fn links(config, counts) -> Vec<(…)> for a question run, a map run and a failed question
#[test] fn plain_status_words()                          // every SessionStatus
#[test] fn sessions_of_earlier_versions_can_be_started() // config JSON without question, server, clickbait -> button "Start with Anthropic (Claude)" or the provider's own name
#[test] fn the_page_draws_in_every_state()               // view() in each SendArea state, with every section open and closed
```

- [ ] **Step 2: Run** `cargo test -p juttusihti research`. Expected: compile errors.
- [ ] **Step 3: Implement** `research.rs`, then `page.rs`, then `runs.rs`, and the two app messages (`OpenScreen` as `review::Msg::OpenScreen` does it).
- [ ] **Step 4: Run** `cargo test --workspace`. Expected: PASS. `grep -rn "Preview estimate\|Save session for approval" crates/app/src` finds nothing.
- [ ] **Step 5: Look at it.** Make the demo database (`docs/development.md`), run the app with `JUTTUSIHTI_DATA_DIR` on that copy, and drive only that window through its own handle, never the screen. Check both themes at 900 × 560 and 1280 × 800: first view, each "Change", the question with an example, Details, a problem, no articles, an earlier run. Do not press Send: it would cost the user money.
- [ ] **Step 6: Commit** `Custom analysis: one short page with three questions`

---

### Task 8: Words and picture

**Files:** Modify `docs/guide.md` (sections near 213, 368, 383, 411, 426–434, and the Check AI findings table), `crates/app/src/help.rs` ("Custom analysis", "Check AI findings", and the resume sentence in the ✨ section), `CHANGELOG.md` under `[Unreleased]`, `docs/screenshots/analysis.png`.

- [ ] **Step 1: Rewrite both Custom analysis texts** in this order: what it is for and when ✨ is enough; the three questions; asking your own question, with two of the examples, what makes a good question (name the thing, the period and what to compare) and that answers use only the chosen articles; what is sent and that the press is the consent; earlier runs and resuming. Name the Answer tab in both Check AI findings texts.
- [ ] **Step 2: Changelog.** Changed: the new page. Added: ask your own question. Fixed: a new topic was treated as done; switching reuse off did not send again; linked stories were over-estimated; runs cut off by closing the app could not be resumed.
- [ ] **Step 3: Check for old names:** `grep -rniE "preview estimate|save session|waits for your approval|start analysis" docs/guide.md README.md crates/app/src`. Expected: nothing.
- [ ] **Step 4: Retake `analysis.png`** from the demo database only, light theme, same width as the present file, with "Ask your own question" open.
- [ ] **Step 5: Run** the three commands from `docs/development.md`. Expected: all pass.
- [ ] **Step 6: Commit** `Docs: the new Custom analysis`
