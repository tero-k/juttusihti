# Fact check on Mistral Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Fact checks run on Mistral with its web search, with an estimated cost and a note that Mistral publishes no search price.

**Architecture:** A Mistral request that asks for web search goes to `/v1/conversations` (new `crates/ai/src/conversations.rs`, beside `chat_completions.rs`); every other Mistral request stays on Chat Completions. The reply's search results become `WebEvidence`, cited result ids are swapped for URLs, and connector tokens are billed as input tokens. The catalog prices Mistral searches at $0 per call so the existing fact-check budget logic applies.

**Tech Stack:** Rust, serde_json, reqwest (existing `Client`), iced.

**Spec:** `docs/superpowers/specs/2026-12-19-mistral-fact-check-design.md`

## Global Constraints

- Every Conversations request sends `"store": false`.
- Request: `model`, `instructions` (= `Request::system`), `inputs` (= `Request::user`), `tools: [{"type": "web_search"}]`, `store: false`, `completion_args: {response_format: {type: "json_schema", json_schema: {name, schema, strict: true}}, max_tokens, reasoning_effort}`.
- Connector tokens count as input tokens at the model's input price; a search has no per-call price (catalog `web_search_per_1k: 0.0` for Mistral models).
- Panel note, Mistral only, verbatim: "Mistral doesn't publish a price for web search. Its search results are counted as input tokens (about 6,000 per search), so the cost is an estimate."
- Reasoning effort on Conversations uses the same least-thinking fallback as Chat Completions (`MISTRAL_EFFORTS`), placed in `completion_args.reasoning_effort`.
- Windows and Linux only; no new dependencies.

## Review Focus

- A reply with several `tool.execution` entries (more than one search): all their results become sources and `searches` is their count — test in Task 2.
- `info.result` missing, not a string, or not JSON: no sources, no crash — test in Task 2.
- The model cites a URL instead of an id: kept as is, still matched by the existing source check — test in Task 2.
- A Conversations request rejected with a json_schema error must not be swapped for a Chat Completions body (which has no search) — test in Task 2.
- A Mistral fact check whose model rejects `reasoning_effort: "none"` steps to `"low"` inside `completion_args` — test in Task 2.

---

### Task 1: Mistral searches are offered and priced

**Files:**
- Modify: `crates/core/src/pricing.rs` (`Provider::supports_web_search`, tests)
- Modify: `crates/core/pricing/catalog.json` (both Mistral entries: `"web_search_per_1k": 0.0`)

**Interfaces:**
- Produces: `Provider::Mistral.supports_web_search() == true`; Mistral catalog prices have `web_search_per_1k == Some(0)`.

- [ ] **Step 1: Failing test** `mistral_searches_are_offered_at_no_per_call_price` in `pricing.rs` tests:
  `assert!(Provider::Mistral.supports_web_search()); assert!(!Provider::OpenaiCompatible.supports_web_search());`
  and for `mistral-small-2603` and `mistral-large-4-0` on 2026-12-19: `price.search_cost(3) == Some(0)`.
- [ ] **Step 2:** `cargo test -p juttusihti-core --lib mistral_searches` fails.
- [ ] **Step 3:** Implement (`supports_web_search` excludes only `OpenaiCompatible`; catalog field).
- [ ] **Step 4:** Test passes. Commit with Task 2 (the provider flag alone would offer an unworking check).

### Task 2: Conversations API for Mistral searches

**Files:**
- Create: `crates/ai/src/conversations.rs`
- Modify: `crates/ai/src/lib.rs` (module; `complete`: effort placement, json_schema fallback guard)
- Modify: `crates/ai/src/providers.rs` (`completion_body` route, `parse_completion` route, `add_search` comment)
- Test: `crates/ai/src/conversations.rs` unit tests; `crates/ai/tests/runner.rs` mock test

**Interfaces:**
- Produces: `conversations::body(req: &Request) -> Value`; `conversations::parse(v: &Value) -> Result<Reply, AiError>`; `providers::completion` returns `"{base}/v1/conversations"` for `Provider::Mistral` with `req.web_search.is_some()`; `parse_completion` uses `conversations::parse` when `v["object"] == "conversation.response"`.

- [ ] **Step 1: Failing unit tests** in `conversations.rs`, fixtures shaped like the recorded replies:
  - `body_asks_for_search_without_storing`: `body["store"] == false`, `tools == [{"type":"web_search"}]`, `instructions == req.system`, `inputs == req.user`, `completion_args.response_format.json_schema.strict == true`, `completion_args.max_tokens == req.max_output_tokens`, no top-level `messages`.
  - `parse_swaps_cited_ids_for_urls`: two `tool.execution` entries whose `info.result` strings hold ids `Y246gd3X` → `https://en.wikipedia.org/wiki/Tallinn` and `A1` → `https://news.err.ee/1`; answer text `{"verdict":"true","cited":["Y246gd3X","https://news.err.ee/1"]}`; usage `prompt_tokens 788, completion_tokens 87, connector_tokens 5393, connectors.web_search 2`. Assert outcome JSON `cited == [wiki URL, err URL]`, `web.searches == 2`, both sources with titles, `usage.input == 788 + 5393`, `usage.output == 87`.
  - `parse_without_results_has_no_sources`: `info` missing / `result` not JSON → `web.sources` empty, outcome still parsed.
  - Answer as text chunks (`[{"type":"text","text":"{\"a\":"},{"type":"tool_reference",...},{"type":"text","text":"1}"}]`) → `Outcome::Json({"a":1})`.
- [ ] **Step 2: Failing mock test** `mistral_fact_check_search_uses_conversations` in `tests/runner.rs`: Mistral client, request with `web_search: Some(WebSearch{max_uses:3, low_context:true})`; first reply 400 `{"message":"reasoning_effort none is not supported"}` when `completion_args.reasoning_effort == "none"`, else a conversation reply. Assert path `/v1/conversations`, retry has `completion_args.reasoning_effort == "low"` and no top-level `reasoning_effort`, `store == false`. Second mock: a 400 naming `json_schema` on `/v1/conversations` is returned as an error, never retried as `/v1/chat/completions`. A request without `web_search` still goes to `/v1/chat/completions`.
- [ ] **Step 3:** Run; both fail.
- [ ] **Step 4: Implement.** `parse`: answer = last `message.output` entry content (string, or concatenated `text` chunks), then `json_or_text`; sources from every `tool.execution` entry's `info.result` (parse the string as an object of `{url, title}`; keep http(s) URLs, distinct, at most 50); in a parsed JSON outcome replace every string value equal to a result id with its URL (recursive); `searches` = `usage.connectors.web_search` (else number of `tool.execution` entries); `Usage { input: prompt_tokens + connector_tokens, output: completion_tokens, .. }`. In `lib.rs`, `set_mistral_effort` writes into `completion_args` when the body has `inputs`; the json_schema→json_object fallback applies only to `/v1/chat/completions` bodies.
- [ ] **Step 5:** `cargo test -p juttusihti-ai` and `cargo test -p juttusihti-core` pass.
- [ ] **Step 6: Commit** Tasks 1–2: "Mistral: web search through the Conversations API for fact checks".

### Task 3: Fact-check panel and copy

**Files:**
- Modify: `crates/app/src/fact_check.rs` (note, over-limit line, unavailable message, tests)
- Modify: `crates/app/src/providers.rs` (`no_web_search` keeps only servers)
- Modify: `docs/guide.md`, `CHANGELOG.md`

**Interfaces:**
- Consumes: `Provider::supports_web_search` (Task 1).
- Produces: `fn search_price_note(p: Provider) -> Option<&'static str>` in `fact_check.rs`.

- [ ] **Step 1: Failing tests:** `search_price_note(Provider::Mistral)` equals the Global Constraints note verbatim; `None` for OpenAI/Anthropic/Gemini. `fact_check_model` for Mistral defaults (Fast) returns `Some("mistral-small-2603")`. `no_web_search(Provider::Mistral) == None`. Replace the old "isn't available with Mistral AI" assertion.
- [ ] **Step 2:** Run `cargo test -p juttusihti --bin juttusihti fact_check`; fails.
- [ ] **Step 3: Implement.** In `view_consent` push the note after the estimate line; "Web searches can run slightly over the limit." also for Mistral. Guide: fact check works on Mistral, cost is an estimate, requests send `store: false`, Mistral's zero-data-retention doesn't cover them. Changelog: replace the "not available on Mistral" wording.
- [ ] **Step 4:** `cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings` pass.
- [ ] **Step 5: Commit** "Fact check: available on Mistral, with an estimated cost".

### Task 4: Real check

- [ ] Run one fact check end to end against Mistral with the saved key on a database copy (temporary test, not committed): it completes, claims have web sources with real URLs, the ledger cost is set. Rebuild release and start the test app.
