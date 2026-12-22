# AI providers and models Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Fresh default models, model lists fetched from providers, Mistral as a provider, and any number of self-hosted OpenAI-compatible servers.

**Architecture:** `Provider` gains `Mistral` and `OpenaiCompatible`; both use one new Chat Completions wire format in `juttusihti-ai`. Self-hosted servers are named records under `OpenaiCompatible`; a server at a home/private address bills as a new `Billing::OwnServer` (known zero price), a public one as `Billing::ApiKey` with no catalog price (cost unknown). Models without a catalog price run when a token limit is set.

**Tech Stack:** Rust workspace, iced UI (`crates/app`), reqwest, serde_json, SQLite store (`crates/core`), OS keyring (`crates/app/src/secrets.rs`).

**Spec:** `docs/superpowers/specs/2026-12-19-ai-providers-and-models-design.md`

## Global Constraints

- Unknown prices stay `None`, never 0. Only `Billing::OwnServer` (home-address server) and `Billing::ChatGptPlan` are known zero.
- Plain `http` only to loopback, RFC 1918, link-local, IPv6 ULA/loopback/link-local, CGNAT `100.64.0.0/10`; `https` to any host. Checked at save/test time and again before each run.
- New serde names: `mistral`, `openai_compatible`, `own_server`. Existing stored values must still deserialize.
- Keyring accounts: `mistral-api-key`, `openai-compatible-api-key-<server id>`.
- Mistral base `https://api.mistral.ai`; auth `Authorization: Bearer <key>`. Server key header only when a key is set.
- OpenAI-compatible request timeout 15 minutes (900 s); connect timeout stays 15 s; default `parallel_requests` 1 when a server is chosen.
- Fact check and web search: never on `Mistral` or `OpenaiCompatible`. Fact check stays priced-only.
- No native Ollama/vLLM/llama.cpp APIs; only `/v1/models` and `/v1/chat/completions`.
- Windows and Linux only.
- Existing cache keys for Anthropic/OpenAI/Gemini must not change.
- User-facing copy is fixed where this plan quotes it.

## Review Focus

1. A home server with a name (`spark.local`) that resolves to both a private and a public address → refused for plain http (all addresses must be home). Test in Task 3.
2. A server address entered as `http://192.168.1.50:11434/v1/` → stored as `http://192.168.1.50:11434`, requests go to `/v1/chat/completions` once (no `/v1/v1`). Test in Task 3.
3. A llama.cpp/Ollama server that rejects `response_format: json_schema` → one retry with schema in prompt, later requests skip json_schema. Test in Task 4.
4. Default server deleted while it is the default → readiness says to pick a provider, nothing panics (`recommended()` no longer panics for `OpenaiCompatible`). Test in Task 6.
5. Saved sessions from before this change (no `server`, billing missing) load and show unchanged; old cache entries still hit. Test in Task 6.

---

### Task 1: New providers and billing in core

**Files:**
- Modify: `crates/core/src/pricing.rs` (Provider, Billing, Price, `price_for`)
- Modify: `crates/core/src/ai_defaults.rs` (RECOMMENDED, `recommended`, `PayWith::of`, `AiDefaults::model`, `billing`)
- Modify: `crates/core/pricing/catalog.json` (Mistral entries)
- Modify: every non-exhaustive `match` on `Provider`/`Billing` the compiler reports in `crates/core`, `crates/ai`, `crates/app`, `crates/bench` (temporary arms allowed in `crates/ai`: return `AiError::Unsupported("not yet")` until Task 4)
- Test: unit tests in `pricing.rs` and `ai_defaults.rs`

**Interfaces:**
- Produces:
  - `Provider::{Mistral, OpenaiCompatible}`; labels `"Mistral AI"`, `"OpenAI-compatible server"`; `Provider::ALL` has 5 entries in order Anthropic, Openai, Gemini, Mistral, OpenaiCompatible.
  - `Provider::supports_web_search(self) -> bool` (false for Mistral, OpenaiCompatible).
  - `Billing::OwnServer`, label `"your server"`.
  - `Price::own_server(model: &str) -> Price` (provider OpenaiCompatible, all rates `Some(0)`, search price `None`).
  - `Catalog::price_for(..)`: `Billing::OwnServer` → `Some(Price::own_server(model))` only when provider is OpenaiCompatible.
  - `recommended(provider, tier) -> Option<&'static Recommendation>` (None for OpenaiCompatible).
  - `AiDefaults::model(&self) -> Option<String>`: explicit model, else recommendation, else None.
  - `AiDefaults::billing()`: OpenAI → stored; OpenaiCompatible → stored if `ApiKey | OwnServer` else `ApiKey`; others → `ApiKey`.

- [ ] **Step 1: Write failing tests**

```rust
// pricing.rs
#[test]
fn new_providers_round_trip_and_old_values_load() {
    assert_eq!(serde_json::to_string(&Provider::OpenaiCompatible).unwrap(), "\"openai_compatible\"");
    assert_eq!(serde_json::to_string(&Provider::Mistral).unwrap(), "\"mistral\"");
    assert_eq!(serde_json::to_string(&Billing::OwnServer).unwrap(), "\"own_server\"");
    assert_eq!(serde_json::from_str::<Provider>("\"gemini\"").unwrap(), Provider::Gemini);
}
#[test]
fn own_server_is_known_zero_and_public_server_unknown() {
    let c = Catalog::builtin();
    let day = "2026-12-19".parse().unwrap();
    let p = c.price_for(Provider::OpenaiCompatible, "llama3", Billing::OwnServer, day).unwrap();
    assert_eq!(p.rates.input, Some(0));
    assert!(c.price_for(Provider::OpenaiCompatible, "llama3", Billing::ApiKey, day).is_none());
    assert!(c.price_for(Provider::Mistral, "no-such-model", Billing::ApiKey, day).is_none());
}
// ai_defaults.rs
#[test]
fn server_has_no_recommendation_and_no_default_model() {
    assert!(recommended(Provider::OpenaiCompatible, Tier::Fast).is_none());
    let d = AiDefaults { provider: Provider::OpenaiCompatible, billing: Billing::OwnServer, ..Default::default() };
    assert_eq!(d.model(), None);
    assert_eq!(d.billing(), Billing::OwnServer);
    let m = AiDefaults { provider: Provider::Mistral, billing: Billing::OwnServer, ..Default::default() };
    assert_eq!(m.billing(), Billing::ApiKey);
    assert!(m.model().is_some());
}
```

Update `every_recommendation_has_a_known_price` to iterate providers with recommendations (all but OpenaiCompatible) on day `2026-12-19`.

- [ ] **Step 2: Run, expect compile failure** — `cargo test -p juttusihti-core pricing ai_defaults`
- [ ] **Step 3: Implement.** Mistral recommendations: Fast = Mistral Small 4, Quality = Mistral Large 4. Before writing ids, confirm exact model ids and prices on https://docs.mistral.ai/models and https://docs.mistral.ai/inference/pricing (design read Small 4 id `mistral-small-4-0-26-03`, $0.15/$0.60; Large 4 $0.70 in / $0.07 cached / $2.10 out). Add catalog entries with `source` and `verified_on`. Notes, e.g. `"Mistral Small 4: fast and cheap ($0.15 / $0.60 per million tokens in/out)."`. Callers of `model()` that need a `String` handle `None` with the readiness message from Task 8 (temporarily `.unwrap_or_default()` is not allowed in run paths; return the error string `"Pick a model under AI setup."`).
- [ ] **Step 4: Fix every compiler-reported match** across the workspace; `cargo build --workspace` passes.
- [ ] **Step 5: Run** `cargo test --workspace` — PASS.
- [ ] **Step 6: Commit** `git commit -am "Core: Mistral and OpenAI-compatible providers, own-server billing"`

---

### Task 2: Refresh OpenAI, Anthropic and Gemini recommendations and prices

**Files:**
- Modify: `crates/core/pricing/catalog.json`, `crates/core/src/ai_defaults.rs` (`RECOMMENDED`, its date comment), tests referencing old model ids (`grep -rn "gpt-6-luna\|claude-haiku-5-5\|gemini-3.5-flash-lite" crates`)

- [ ] **Step 1:** Read the official pages: https://developers.openai.com/api/docs/pricing, https://platform.claude.com/docs/en/about-claude/pricing, https://ai.google.dev/gemini-api/docs/pricing (and each provider's models page). For each provider pick Fast = cheapest current model good at short structured extraction, Quality = the step up. Record what you found (model id, in/cached/out, web search price, long-context rules, date) in the commit message.
- [ ] **Step 2:** Update/add catalog entries with `verified_on: "<today>"`; remove entries whose `valid_until` is past (e.g. `gemini-4-argon`, until 2026-12-01) per the catalog's date rules; keep old models still offered.
- [ ] **Step 3:** Update `RECOMMENDED` notes and the "Recommendations as of" comment; update tests that assert old defaults.
- [ ] **Step 4: Run** `cargo test --workspace` — PASS (incl. `every_recommendation_has_a_known_price`).
- [ ] **Step 5: Commit** `"Pricing: refresh recommended models and prices"`

---

### Task 3: Server address rules

**Files:**
- Create: `crates/ai/src/server_address.rs` (pub mod in `lib.rs`)
- Test: in-module unit tests + `crates/ai/tests/server_address.rs` for DNS-dependent case using `localhost`

**Interfaces:**
- Produces:
  - `pub fn normalize(input: &str) -> Result<String, AddressError>`: trims, requires `http`/`https`, host required, no userinfo/query/fragment, strips trailing `/` and a trailing `/v1`; returns e.g. `"http://192.168.1.50:11434"`.
  - `pub fn is_home_ip(ip: IpAddr) -> bool` (ranges in Global Constraints; IPv4-mapped IPv6 judged as IPv4).
  - `pub async fn check(base_url: &str) -> Result<Reach, AddressError>`; `pub struct Reach { pub home: bool }`. Resolves host (tokio `lookup_host` with port); `home` = every resolved address is home; `http` with `home == false` → `Err(AddressError::PlainHttpPublic)`.
  - `pub enum AddressError { Invalid(String), PlainHttpPublic, Unresolved(String) }` with `Display`:
    - PlainHttpPublic: `"Plain http is only allowed to servers on your home network. Use https for this address."`
    - Unresolved: `"Couldn't find <host>. Check the address."`

- [ ] **Step 1: Write failing tests**

```rust
#[test] fn normalizes_trailing_v1_and_slash() {
    assert_eq!(normalize(" http://192.168.1.50:11434/v1/ ").unwrap(), "http://192.168.1.50:11434");
    assert_eq!(normalize("https://ai.example.com/").unwrap(), "https://ai.example.com");
    assert!(normalize("ftp://x").is_err());
    assert!(normalize("http://user:pw@10.0.0.2").is_err());
    assert!(normalize("192.168.1.5:8080").is_err());
}
#[test] fn home_ranges() {
    for ip in ["127.0.0.1","10.1.2.3","172.16.0.1","192.168.1.50","169.254.1.1","100.64.0.1","100.127.255.254","::1","fd00::1","fe80::1","::ffff:192.168.1.2"] {
        assert!(is_home_ip(ip.parse().unwrap()), "{ip}");
    }
    for ip in ["8.8.8.8","100.128.0.1","172.32.0.1","2001:db8::1","::ffff:8.8.8.8"] {
        assert!(!is_home_ip(ip.parse().unwrap()), "{ip}");
    }
}
#[tokio::test] async fn plain_http_to_public_ip_is_refused_https_allowed() {
    assert!(matches!(check("http://8.8.8.8:80").await, Err(AddressError::PlainHttpPublic)));
    assert_eq!(check("https://8.8.8.8").await.unwrap().home, false);
    assert_eq!(check("http://localhost:11434").await.unwrap().home, true);
}
```

Mixed resolution (Review Focus 1): factor `fn judge(scheme_is_http: bool, addrs: &[IpAddr]) -> Result<Reach, AddressError>` and test `judge(true, &["192.168.1.2".parse()?, "8.8.8.8".parse()?])` → `PlainHttpPublic`; `judge(true, &[])` → `Unresolved`.

- [ ] **Step 2:** `cargo test -p juttusihti-ai server_address` — FAIL
- [ ] **Step 3:** Implement with `reqwest::Url` for parsing.
- [ ] **Step 4:** Run — PASS
- [ ] **Step 5: Commit** `"AI: address rules for self-hosted servers"`

---

### Task 4: Chat Completions wire format, endpoints for Mistral and servers

**Files:**
- Create: `crates/ai/src/chat_completions.rs` (private module)
- Modify: `crates/ai/src/lib.rs` (Auth, Endpoint, `official_base`, `Client::complete`, `count_tokens`, `post_once` 402 mapping, `RetryPolicy::for_provider`), `crates/ai/src/providers.rs` (`auth_headers`, `completion_body`, `count_tokens`, `parse_completion` dispatch)
- Test: unit tests in `chat_completions.rs`; mock-server tests in `crates/ai/tests/runner.rs` following its existing `Endpoint { provider, base_url: m.base.clone(), .. }` pattern

**Interfaces:**
- Consumes: Task 1 providers/billing.
- Produces:
  - `Auth::Server { key: Option<String>, home: bool }`; `Endpoint::billing()` → `OwnServer` if `home`, else `ApiKey`. `Debug` still hides keys.
  - `Endpoint::server(base_url: String, key: Option<String>, home: bool) -> Endpoint` (provider OpenaiCompatible). `Endpoint::official(Provider::Mistral, key)` uses `https://api.mistral.ai`. `official_base(OpenaiCompatible)` returns `""`; document that server endpoints are built only with `Endpoint::server` (the app never calls `official` for OpenaiCompatible — Task 8).
  - `RetryPolicy::for_provider(p: Provider) -> RetryPolicy`: default, with `timeout: Duration::from_secs(900)` for OpenaiCompatible.
  - `AiError::NoCredit` reused for Mistral HTTP 402 with message: `"Your Mistral plan's API allowance is used up. Requests stop until next month unless pay-as-you-go is enabled at https://console.mistral.ai."`
  - `chat_completions::body(req: &Request, json_schema: bool) -> Value`, `chat_completions::parse(v: &Value) -> Result<Reply, AiError>`.

Body (json_schema = true):
```json
{"model": m, "messages": [{"role":"system","content": system},{"role":"user","content": user}],
 "max_tokens": n, "response_format": {"type":"json_schema","json_schema":{"name": schema_name,"schema": schema,"strict": true}}}
```
json_schema = false: system text = `"{system} Answer only with JSON that matches this JSON Schema: {schema}"` (same wording as `anthropic_body`), `response_format: {"type":"json_object"}`. `req.schema_in_prompt` also selects false.

Parse: `choices[0].message.content` via existing `json_or_text`; `finish_reason == "length"` → same truncated outcome other providers use; `"content_filter"` → `Outcome::Refused`; usage from `usage.prompt_tokens`, `usage.completion_tokens`, cached from `usage.prompt_tokens_details.cached_tokens` when present. Verify Mistral field names against https://docs.mistral.ai/api before finalizing; adjust fixtures to match.

Fallback: in `Client::complete`, for Mistral/OpenaiCompatible, a 400 or 422 whose lowercased message contains `response_format`, `json_schema` or `schema` → set a `no_json_schema: AtomicBool` and resend once with `body(req, false)`; later requests use false directly.

- [ ] **Step 1: Write failing tests** (names and key assertions):
  - `chat_body_uses_json_schema_and_system_message` — `b["response_format"]["type"] == "json_schema"`, `b["messages"][0]["role"] == "system"`, `b["max_tokens"] == 800`.
  - `chat_body_without_schema_describes_it_in_prompt` — `type == "json_object"`, system contains `"JSON Schema"`.
  - `parses_ollama_llamacpp_vllm_replies` — three fixtures (Ollama: no cached details; llama.cpp: `timings` extra fields; vLLM: `prompt_tokens_details: null`) all yield `Outcome::Json`, input/output tokens.
  - `length_finish_is_truncated`, `content_filter_is_refused`.
  - `server_url_has_single_v1` — `completion(&Endpoint::server("http://h:1".into(), None, true), &req()).0 == "http://h:1/v1/chat/completions"`.
  - `server_without_key_sends_no_auth_header` — `auth_headers` empty for `Auth::Server{key: None,..}`; Bearer when `Some`.
  - runner.rs mock: `json_schema_rejection_falls_back_once` — mock returns 400 `{"error":{"message":"response_format json_schema not supported"}}` first, then a valid reply; assert 2 requests, the second has `response_format.type == "json_object"`; a second `complete` sends `json_object` immediately (3 requests total).
  - runner.rs mock: `mistral_402_is_allowance_message`.
  - `count_tokens_unsupported_for_chat_providers` — `AiError::Unsupported`.
  - `own_server_endpoint_bills_own_server` — `Endpoint::server(.., true).billing() == Billing::OwnServer`, `false` → `ApiKey`.
- [ ] **Step 2:** `cargo test -p juttusihti-ai` — FAIL
- [ ] **Step 3:** Implement; web search `add_search` is a no-op for these providers (callers never request it; `debug_assert!` not used).
- [ ] **Step 4:** Run — PASS; `cargo test --workspace` — PASS
- [ ] **Step 5: Commit** `"AI: Chat Completions for Mistral and self-hosted servers"`

---

### Task 5: Fetching model lists

**Files:**
- Create: `crates/ai/src/models.rs` (pub mod)
- Modify: `crates/ai/src/lib.rs` (`Client::list_models`, a GET path sharing auth/size limits with `post_once`)
- Test: unit tests with fixtures in `models.rs`; one mock-server test for pagination in `crates/ai/tests/runner.rs`

**Interfaces:**
- Produces:
  - `pub struct ModelInfo { pub id: String, pub name: Option<String> }`
  - `Client::list_models(&self) -> Result<Vec<ModelInfo>, AiError>`; uses a 10 s request timeout (also used by Test connection). ChatGPT-plan endpoints return `AiError::Unsupported` (plan models come from `plan::models()`).
  - `models::parse(provider: Provider, v: &Value) -> (Vec<ModelInfo>, Option<String> /* next page token */)`
  - `models::is_text_model(provider: Provider, info_json: &Value) -> bool`

URLs: OpenAI/Mistral/OpenaiCompatible `GET {base}/v1/models` (`data[].id`); Anthropic `GET {base}/v1/models?limit=1000`, follow `has_more`/`last_id` via `after_id`; Gemini `GET {base}/v1beta/models?pageSize=1000`, follow `nextPageToken` as `pageToken`, keep `supportedGenerationMethods` containing `generateContent`, strip `models/`, `name` from `displayName`. Cap at 20 pages. Drop ids failing `valid_model`.

Filter (not applied to OpenaiCompatible): drop ids containing any of `embed`, `moderation`, `tts`, `whisper`, `transcribe`, `audio`, `realtime`, `image`, `dall-e`, `sora`, `ocr`, `imagen`, `veo`, `speech`; Mistral also drop entries where `capabilities.completion_chat == false`.

- [ ] **Step 1: Write failing tests:** `openai_list_filters_non_text` (fixture with `gpt-…`, `text-embedding-3-small`, `whisper-1`, `gpt-image-…` → only gpt text ids); `gemini_list_strips_prefix_and_needs_generate_content`; `anthropic_list_reads_next_page`; `mistral_list_drops_non_chat`; `server_list_is_unfiltered` (`nomic-embed-text` kept for OpenaiCompatible); mock `list_models_follows_pages` (two Anthropic pages → combined).
- [ ] **Step 2:** `cargo test -p juttusihti-ai models` — FAIL
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run — PASS
- [ ] **Step 5: Commit** `"AI: fetch model lists from providers"`

---

### Task 6: Servers, model cache and run records in core

**Files:**
- Create: `crates/core/src/servers.rs` (pub mod), `crates/core/migrations/0016_usage_server.sql`
- Modify: `crates/core/src/db.rs` (register migration), `crates/core/src/ai_defaults.rs` (`server` field), `crates/core/src/analysis.rs` (`AnalysisConfig.server`, `cache_key`, usage insert), `crates/analytics/src/lib.rs` (usage report grouping + CSV column), `crates/core/src/estimate.rs` if it reads usage
- Test: unit tests in `servers.rs`, `analysis.rs`, `ai_defaults.rs`; `crates/analytics/tests/reports.rs`

**Interfaces:**
- Produces:
  - `pub type ServerId = u32;`
  - `pub struct Server { pub id: ServerId, pub name: String, pub base_url: String, pub home: bool }` (serde; `home` as last checked).
  - `pub struct ServerRef { pub id: ServerId, pub name: String }`
  - `Store::servers(&self) -> Result<Vec<Server>>`, `Store::save_server(&self, s: Server) -> Result<Server>` (id 0 = new: assigns `max(existing)+1`, never reuses a removed id — keep `next_id` in the setting), `Store::remove_server(&self, id: ServerId) -> Result<()>`. Setting key `"ai_servers"`.
  - `pub struct ModelList { pub fetched_at: jiff::Timestamp, pub models: Vec<String> }`; `Store::model_list(&self, key: &str) -> Result<Option<ModelList>>`, `Store::set_model_list(&self, key: &str, l: &ModelList) -> Result<()>`; key = `"models:<provider serde name>"` or `"models:openai_compatible:<id>"`; setting key prefix `"model_list:"`.
  - `ModelList::is_stale(&self, now: jiff::Timestamp) -> bool` (older than 24 h).
  - `AiDefaults.server: Option<ServerId>` (`#[serde(default)]`).
  - `AnalysisConfig.server: Option<ServerRef>` (`#[serde(default)]`).
  - `cache_key(content_hash, provider, server: Option<ServerId>, model, task, depth) -> String`: provider part is the existing serde string, or `"openai_compatible:<id>"` when `server` is `Some` — existing keys unchanged.
  - Migration `0016_usage_server.sql`: `ALTER TABLE usage_ledger ADD COLUMN server_name TEXT;` Usage insert writes `config.server.name`. Usage report groups by provider, server_name, model; CSV adds a `Server` column after `Provider` (empty when null). Mirror the column in analytics' DuckDB `CREATE TABLE usage_ledger` and its copy query.

- [ ] **Step 1: Write failing tests:**
  - `servers_add_rename_remove_never_reuse_ids` — add A (id 1), B (2), remove 2, add C → id 3; rename A keeps id 1.
  - `model_list_is_stale_after_a_day`.
  - `cache_key_for_servers_differs_and_cloud_keys_unchanged` — assert `cache_key("h", Anthropic, None, "m", Labels, Headlines)` equals a hard-coded hex captured from the current code before the change (compute it first); `Some(1)` vs `Some(2)` differ.
  - `old_sessions_load_without_server` — deserialize a config JSON without `server`/`billing` → `server == None`, `billing == ApiKey`.
  - `defaults_without_server_load` and `server_default_with_removed_server_has_no_model` (Review Focus 4: `AiDefaults{provider: OpenaiCompatible, server: Some(9), model: None}` → `model() == None`, no panic).
  - reports: `usage_report_shows_server_name`.
- [ ] **Step 2:** `cargo test -p juttusihti-core -p juttusihti-analytics` — FAIL
- [ ] **Step 3:** Implement; update all `cache_key` callers (pass `config.server.as_ref().map(|s| s.id)`).
- [ ] **Step 4:** Run `cargo test --workspace` — PASS
- [ ] **Step 5: Commit** `"Core: self-hosted server records, model list cache, server in run records"`

---

### Task 7: Unpriced models and fact check

**Files:**
- Modify: `crates/core/src/ai_defaults.rs` (`quick_config`), `crates/app/src/organise_compare.rs:115`, the approval/estimate text (`crates/core/src/estimate.rs` and/or `crates/app/src/research.rs` approval view), `crates/app/src/fact_check.rs` (`fact_check_model`, provider guard), `crates/ai/src/factcheck/run.rs` (unchanged rule; message only)
- Test: `ai_defaults.rs`, `estimate.rs` tests, `crates/app/src/fact_check.rs` tests

**Interfaces:**
- Consumes: Task 1 `Catalog::price_for`, `recommended` (Option).
- Produces:
  - `quick_config`: `allow_unknown_cost: self.max_tokens.is_some()`. Same in `organise_compare.rs`.
  - `pub fn unknown_price_note(model: &str, max_tokens: Option<u64>, max_cost: Option<Micros>) -> String` in `estimate.rs`:
    - with tokens: `"No price is known for {model}. This run is limited to {tokens} tokens instead of {cost}; cost will show as unknown."` (`{cost}` via `format_usd`, or `"a dollar limit"` if none)
    - without: `"No price is known for {model}. Set a token limit under AI setup to run it."`
  - `fact_check_model(d: &AiDefaults, catalog: &Catalog, day: Date) -> Option<String>`: the current rule, but if that model has no price for `(d.provider, d.billing())`, fall back to `recommended(d.provider, Quality)`; `None` if the provider doesn't support web search or nothing priced.
  - Fact check unavailable copy: `"Fact check needs web search, which isn't available with {provider}."` / `"Fact check needs a model with a known price. Pick one under AI setup."`

- [ ] **Step 1: Write failing tests:** `quick_config_allows_unknown_cost_only_with_token_limit`; `unknown_price_note_names_token_limit`; `fact_check_falls_back_to_priced_model` (defaults Quality tier, model `"gpt-unpriced"` → recommended Quality id); `fact_check_unavailable_for_mistral_and_servers`. Budget: existing `Guard` test with `allow_unknown_cost: true` already covers refusal-free run; add `unpriced_run_stops_at_token_limit` in `crates/core/src/budget.rs` (reserve past `max_tokens` with `None` cost → token refusal).
- [ ] **Step 2:** Run — FAIL
- [ ] **Step 3:** Implement; show `unknown_price_note` in the approval view whenever the estimate's cost is `None` for an API-key run.
- [ ] **Step 4:** `cargo test --workspace` — PASS
- [ ] **Step 5: Commit** `"Unpriced models run under the token limit; fact check stays priced"`

---

### Task 8: App plumbing: keys, endpoints, readiness, progress

**Files:**
- Modify: `crates/app/src/secrets.rs`, `crates/app/src/research.rs:1116-1131` (`endpoint`), `crates/app/src/ai_setup.rs`, callers of `RetryPolicy::default()` (`categorize_ai.rs:133`, `fact_check.rs:376`, `organise_compare.rs:193`, `organise_simplify.rs:148`, `research.rs:1084`), `crates/ai/src/runner.rs` (first-request note)
- Test: unit tests in `secrets.rs` (account names), `ai_setup.rs`, `research.rs`; runner test in `crates/ai/tests/runner.rs`

**Interfaces:**
- Consumes: Tasks 3–6.
- Produces:
  - `secrets::get_server_key(id: ServerId) -> Result<Option<String>, String>`, `set_server_key(id, key)`, `delete_server_key(id)`; account `format!("openai-compatible-api-key-{id}")`. `account(Provider::Mistral) == "mistral-api-key"`; `account` is not used for OpenaiCompatible (`status()` skips it).
  - `research::endpoint(provider: Provider, billing: Billing, server: Option<ServerId>) -> Result<Endpoint, String>`: for OpenaiCompatible loads the server, runs `server_address::check`, refuses if `billing == OwnServer` but `home == false` (`"<name> is no longer on your home network, so it can't run as a free server. Check its address under AI setup."`), else `Endpoint::server(base_url, key, home)`. Missing server: `"The server chosen in AI setup no longer exists. Pick one under AI setup."`
  - Every `Client::new(.., RetryPolicy::default())` → `RetryPolicy::for_provider(endpoint.provider)`.
  - `ai_setup::readiness`: OpenaiCompatible needs a server (`"Add a server under AI setup first."`) and a model (`"Pick a model for <name> under AI setup."`); Mistral needs a key (existing message format). `describe`: `"<model> on <server name>"` for servers.
  - `ai_setup::defaults` detection order unchanged, Mistral added after Gemini; servers never auto-selected.
  - Runner: on OpenaiCompatible, before the first request's reply arrives, emit `Progress::Note("Waiting for the model to load…".into())` once per run.
- [ ] **Step 1: Write failing tests:** `server_accounts_are_per_id`; `readiness_names_missing_server_and_model`; `describe_names_server`; runner mock `server_run_notes_model_loading` (first Note equals the copy above); `retry_policy_for_server_waits_15_minutes`.
- [ ] **Step 2:** Run — FAIL
- [ ] **Step 3:** Implement; pass `plan.server` / `config.server` through all `research::endpoint` callers.
- [ ] **Step 4:** `cargo test --workspace` — PASS
- [ ] **Step 5: Commit** `"App: endpoints, keys and readiness for Mistral and servers"`

---

### Task 9: AI setup and custom analysis screens

**Files:**
- Create: `crates/app/src/model_lists.rs` (fetch + cache glue: `async fn models_for(db: &Db, provider: Provider, server: Option<ServerId>, force: bool) -> Result<Vec<ModelChoice>, String>`)
- Create: `crates/app/src/servers_setup.rs` (server list section view/update, to keep `providers.rs` from growing further)
- Modify: `crates/app/src/providers.rs` (Mistral key section, servers section, model picker in defaults), `crates/app/src/research.rs` (model and server pickers), `crates/app/src/fact_check.rs` (unavailable notes)
- Test: unit tests in `model_lists.rs`, `servers_setup.rs`

**Interfaces:**
- Consumes: Tasks 5, 6, 7, 8.
- Produces:
  - `pub struct ModelChoice { pub id: String, pub tag: ModelTag }`, `pub enum ModelTag { RecommendedFast, RecommendedQuality, Priced, Free, CostUnknown }`; `Display` renders `"<id> — recommended (fast)"`, `"— recommended (quality)"`, `""`, `"— free (your server)"`, `"— cost unknown"`.
  - `fn order(provider, billing, fetched: Vec<String>, catalog: &Catalog, day) -> Vec<ModelChoice>`: recommended first, then priced, then the rest alphabetically; catalog models included even if not fetched; on fetch failure use cache, else catalog, and return the reason as a note `"Couldn't fetch the model list: <reason>. Showing <saved|known> models."`.
  - Test connection result copy (map from `AiError`/`AddressError`):
    - connect refused/timeout: `"Nothing answered at <host:port>. Is the server running and reachable from this computer?"`
    - 401/403: `"The server wants a key (or a different one)."`
    - 404: `"No OpenAI-compatible API at this address. Check the port and path."`
    - empty list: `"The server is running but has no models loaded."`
    - success: `"Connected. <n> models available."`
  - Servers help text: `"Works with Ollama, llama.cpp server, vLLM and other servers offering an OpenAI-compatible API. Enter the server's address, e.g. http://192.168.1.50:11434 or http://spark.local:8000. Bigger models give better results."`
  - Mistral note: `"A Mistral Pro or Team plan includes a monthly API allowance. When it runs out, requests stop until next month unless pay-as-you-go is enabled. Costs here are shown at list price, since the app can't see your remaining allowance."`; key steps link `https://console.mistral.ai/api-keys`.
  - Choosing a server as default sets `AiDefaults { provider: OpenaiCompatible, server: Some(id), billing: if home {OwnServer} else {ApiKey}, parallel_requests: 1, .. }`. Removing a server: delete key, clear `AiDefaults.server` if it matched (provider falls back via `ai_setup::defaults` detection), note `"<name> was your default; pick another provider."`.
- [ ] **Step 1: Write failing tests:** `order_puts_recommended_then_priced_then_unknown`; `server_models_are_free_on_home_and_unknown_on_public`; `fetch_failure_falls_back_to_cache_then_catalog`; `connection_errors_map_to_plain_messages` (one per case); `removing_default_server_clears_it`.
- [ ] **Step 2:** Run — FAIL
- [ ] **Step 3:** Implement views following existing `style::` helpers and layout in `providers.rs`/`research.rs`; refresh button per list; lists fetched on screen open when stale.
- [ ] **Step 4:** `cargo test --workspace` — PASS; `cargo clippy --workspace -- -D warnings` clean.
- [ ] **Step 5:** Run the app (per the `app-window-only-input` memory: drive it via its window handle and a DB copy) and check: Mistral section, add a server with `http://8.8.8.8:1` (refused message), `http://127.0.0.1:9` (nothing answered message), model pickers show tags.
- [ ] **Step 6: Commit** `"App: model pickers, Mistral and self-hosted servers in AI setup"`

---

### Task 10: Docs and live tests

**Files:**
- Modify: `docs/guide.md`, `docs/fact-check.md`, `README.md`, `SECURITY.md`, `CHANGELOG.md` (Unreleased), `crates/ai/tests/live.rs`

- [ ] **Step 1:** `live.rs`: add opt-in cases `mistral_live` (env `MISTRAL_API_KEY`) and `server_live` (env `JUTTUSIHTI_SERVER_URL`, optional `JUTTUSIHTI_SERVER_KEY`, `JUTTUSIHTI_SERVER_MODEL`), following existing skip-if-unset pattern; each runs `list_models` and one `complete`.
- [ ] **Step 2:** Docs: AI setup (Mistral, servers, model lists, unpriced models), fact check provider support, README provider list, SECURITY (plain http only to home addresses; server keys in OS keyring), CHANGELOG entries.
- [ ] **Step 3:** `cargo test --workspace` — PASS.
- [ ] **Step 4: Commit** `"Docs: Mistral, self-hosted servers, fetched model lists"`
