# AI providers and models: fresh models, fetched model lists, Mistral, self-hosted servers

Date: 2026-12-19

## Intent

Keep Juttusihti's AI setup current without hand-editing model names, and give people more ways to run the analysis:

- Newer, more efficient default models for OpenAI, Anthropic and Gemini.
- Model lists fetched from each provider, so users can pick any model, not only the built-in ones.
- **Mistral** as a provider. Mistral's Pro and Team plans now include a monthly API allowance
  ([subscriptions](https://docs.mistral.ai/admin/billing-usage/subscriptions)), so a Pro user can use it here.
- **Self-hosted "OpenAI-compatible servers"** (any number): people who run models at home, often on a separate machine such as an
  NVIDIA DGX Spark or an AMD Ryzen AI Max box, using Ollama, llama.cpp or vLLM. The app owner has no such setup; this
  is for users who do.

## Goals

1. Refresh the built-in Fast/Quality recommendations and the price catalog for OpenAI, Anthropic and Gemini against
   the official pricing pages; add Mistral entries.
2. Fetch each provider's model list from its API and let the user pick from it, in AI setup (defaults) and on the
   custom analysis screen.
3. Allow models with no known price (user's choice "B"): listed after priced ones, marked "cost unknown", and
   bounded by the token limit instead of the dollar limit.
4. Add Mistral (API key from console.mistral.ai).
5. Let users add any number of OpenAI-compatible servers (name + address + optional key + model from the server's
   list), typically on the home network.

## Non-goals

- Native Ollama / vLLM / llama.cpp APIs, or anything specific to one server. Only the OpenAI-compatible interface
  (`/v1/models`, `/v1/chat/completions`). Ollama, llama.cpp and vLLM are named in help text as known to work.
- Paid cloud services behind a custom OpenAI-compatible address (OpenRouter, Together…) as first-class priced
  providers. They can be added as a server, but their cost is unknown (see §4).
- Tracking how much of a Mistral plan allowance is left.
- Web search (fact-check, research web evidence) on Mistral or the self-hosted server.
- Batch API for Mistral or the self-hosted server.
- macOS (not a target platform).

## Anti-goals (failures even if it "works")

- An unpriced model shown or recorded as costing $0. Unknown stays unknown (`pricing.rs` rule); only the
  a server at a home/private address is a *known* zero.
- Article text sent unencrypted across the internet: plain `http` only to private/home addresses.
- A fetched-list failure that leaves the user unable to pick any model.
- Raw HTTP errors as the only feedback when a home server is unreachable.

## Current state (what the change touches)

- `crates/core/src/pricing.rs`: `Provider` enum {Anthropic, Openai, Gemini}, `Provider::ALL`, serde `snake_case`
  (stored in saved defaults and analyses). `Catalog` from `pricing/catalog.json`; `Catalog::models(provider)`;
  `Price::chatgpt_plan` is the existing pattern for a known-zero price. `Billing` {ApiKey, ChatGptPlan}.
- `crates/core/src/ai_defaults.rs`: `Tier` {Fast, Quality}, `RECOMMENDED` (one per provider × tier, test requires a
  catalog price), `AiDefaults` (provider, billing, tier, optional model override, limits, parallel requests).
  `quick_config` sets `allow_unknown_cost: false`.
- `crates/core/src/budget.rs`: `Guard` refuses unknown cost unless `allow_unknown_cost`.
  Other callers hard-code `false`: `crates/ai/src/factcheck/run.rs`, `crates/app/src/organise_compare.rs`.
  `crates/app/src/research.rs` has an "accept unknown cost" checkbox.
- `crates/ai/src/lib.rs`: `Endpoint {provider, base_url, auth}`, `official_base`, `Client` (timeouts: 300 s request,
  15 s connect, retry policy), `count_tokens` returns `AiError::Unsupported` for some providers.
- `crates/ai/src/providers.rs`: per-provider wire formats (Anthropic Messages, OpenAI Responses, Gemini
  generateContent), auth headers, web-search tools, response parsing.
- `crates/app/src/providers.rs`: AI setup screen (key rows per provider, defaults, ChatGPT sign-in, fact-check).
- `crates/app/src/ai_setup.rs`: effective defaults, readiness messages, `describe`.
- `crates/app/src/secrets.rs`: one OS-keyring account per provider.
- `crates/app/src/research.rs`: custom analysis; model pick list from catalog (or ChatGPT plan models) plus free-text
  model id.

## Approaches considered

- **A. Two more `Provider` variants: `Mistral` and `OpenaiCompatible`, sharing one new Chat Completions wire format.**
  Exhaustive matches make the compiler flag every place needing a decision; saved analyses and prices keep working.
  On its own, limited to one self-hosted server.
- **B. User-defined list of any number of servers.** As a general mechanism for any endpoint (including paid cloud
  ones) it would mean reworking prices, saved analyses and secrets, which assume a fixed provider set.
- C. Support only a gateway (LiteLLM) and tell users to put everything behind it. Least code, but pushes setup onto
  users and does not give Mistral as a real choice. Rejected.

**Chosen: A + B, with B limited to OpenAI-compatible servers.** Mistral is a built-in provider. `OpenaiCompatible` is
one `Provider` variant, and the user keeps a list of named servers under it. Because every server shares one wire
format and pricing is decided by address (home = known zero, public = unknown), prices and saved analyses need no
per-server rework: they record `openai_compatible` plus the server's id/name. Only setup, secrets and model choice
know there are several servers.

## Design

### 1. Providers

- `Provider` gains `Mistral` (label "Mistral AI") and `OpenaiCompatible` (label "OpenAI-compatible server",
  serde `openai_compatible`). Add to `Provider::ALL`. Existing stored values deserialize unchanged.
- Mistral: base `https://api.mistral.ai`, `Authorization: Bearer <key>`, keyring account `mistral-api-key`.
- OpenAI-compatible: base URL from the chosen server (see §5), optional key sent as `Authorization: Bearer <key>`
  only when set, keyring account `openai-compatible-api-key-<server id>` per server.
- `Endpoint` for this provider is built from a server record. `AiDefaults` gains `server: Option<ServerId>` (serde
  default `None`), required when `provider == OpenaiCompatible`; the custom analysis screen gets the same server
  picker. Saved analyses/runs record the server id and its name at run time (name for display, since a server can be
  renamed or deleted later).
- *(Designer's call.)* The chosen model is stored in `AiDefaults.model` next to `AiDefaults.server`, as for other
  providers. The model picker on a server row in AI setup is for browsing and Test connection only; choosing a model
  there for the default server sets `AiDefaults.model`. `recommended()` returns `Option` (no recommendation for
  `OpenaiCompatible`); `AiDefaults::model()` for a server with no chosen model returns nothing, and readiness says
  "Pick a model for <server name> under AI setup." If the chosen model disappears from the server's list, the run fails
  with the server's own error turned into "The server doesn't have <model> loaded."
- *(Designer's call.)* Where the server is recorded:
  - `AnalysisConfig` gains `server: Option<ServerRef { id, name }>` (serde default), so saved sessions show it.
  - The result cache key includes the server id for `OpenaiCompatible` (two servers serving `llama3` at different
    quantizations must not share results). Build the provider part of `cache_key` as `openai_compatible:<id>`; other
    providers' keys are unchanged so existing cache entries stay valid.
  - New migration adds a nullable `server_name` column to `usage_ledger`; the Usage report and CSV show it after the
    provider when set. `ai_suggestions` and the fact-check table get nothing (servers aren't used by fact check;
    suggestions keep provider + model).
- `Billing` for both is `ApiKey` (only OpenAI has a plan billing mode).

### 2. Chat Completions wire format (shared)

One request/response format in `crates/ai/src/providers.rs` for Mistral and OpenAI-compatible:

- `POST {base}/v1/chat/completions` with `model`, `messages` (system + user), `max_tokens`,
  `response_format: {"type": "json_schema", "json_schema": {"name", "schema", "strict": true}}`.
- Parse `choices[0].message.content` as the JSON answer, `finish_reason` (`length` → truncated, content filter →
  refused), `usage.prompt_tokens` / `completion_tokens` (and cached tokens where reported).
- If a server rejects `json_schema` response format, fall back once to `schema_in_prompt`-style (schema described in
  the system prompt, `{"type":"json_object"}` or no format). The existing validation still decides whether the answer
  is usable. *(Builder's call how to detect rejection; record it in the test fixtures.)*
- No `reasoning_effort`, no web search, no batch. `count_tokens` returns `Unsupported` (the estimator already
  handles that path; confirm).
- Verify exact Mistral field names (`json_schema` shape, cached-token field) against
  https://docs.mistral.ai/api before implementing — the research for this design did not see the raw schema.

### 3. Model lists fetched from providers

- Endpoints: OpenAI `GET /v1/models`; Anthropic `GET /v1/models` (paged); Gemini `GET /v1beta/models` (paged; keep
  those with `generateContent` in `supportedGenerationMethods`, strip `models/` prefix); Mistral `GET /v1/models`;
  OpenAI-compatible `GET {base}/v1/models` per server. ChatGPT plan keeps its existing plan-model list.
- Filter out non-text-generation models (embeddings, image, audio/speech, moderation, transcription, OCR) by
  provider metadata where present, otherwise by id patterns. The OpenAI-compatible server's list is **not** filtered
  (the user chose what to load).
- Order: catalog-priced models first (recommended Fast and Quality marked), then the rest alphabetically, marked
  "cost unknown". For a server at a home address every model is "free (your server)"; at a public address, "cost
  unknown".
- Cache the last fetched list per provider (per server for OpenAI-compatible) in the store (settings), with fetch time. Fetch when AI setup or the
  custom-analysis screen opens if the cache is older than a day, and on a Refresh button. On failure: show the cached
  list, or the catalog models if there is no cache, plus a one-line reason. The free-text "any model id" field on the
  custom analysis screen stays.
- AI setup's defaults section gets a model picker per provider: "Recommended (Fast)", "Recommended (Quality)", or any
  fetched model (stored in `AiDefaults.model`, which already exists).

### 4. Unpriced models (choice B)

- `Price` lookup stays the source of truth. An OpenAI-compatible server whose host is a home/private address (same
  test as the http rule in §5) gets a known-zero price (mirror `Price::chatgpt_plan`); cost shows "$0 (your server)".
  A server at a public address (https to a public host) has no price: it follows the unpriced rules below.
- For any other model with no catalog price: runs are allowed **when a token limit is set**; the dollar limit cannot
  apply. Apply this where `allow_unknown_cost: false` is hard-coded today for runs that have a token limit (quick run
  `quick_config`, `organise_compare.rs`): set `allow_unknown_cost = max_tokens.is_some()`. Custom analysis keeps its
  explicit checkbox.
- **Fact check stays priced-only** (user's decision). It has only a dollar limit. If the default model has no catalog
  price, fact check uses that provider's recommended Quality model *(or Fast — builder picks per what fact check uses
  today)*; if that is unavailable, it says plainly that fact check needs a model with a known price. No new settings.
- Before the run starts, the approval/estimate says: "No price is known for <model>. This run is limited to
  <N> tokens instead of $<X>; cost will show as unknown." Afterwards cost shows "unknown", never $0.
- If neither a token limit nor a price exists, refuse with a message pointing to the token limit setting.

### 5. OpenAI-compatible servers

- AI setup section "Your own servers (OpenAI-compatible)": a list of servers, each with name (e.g. "Spark"), address,
  optional key, Test connection button and model picker (from that server's `/v1/models`). Add / edit / remove.
  Removing a server deletes its key from the keyring; if it was the default, defaults fall back as today (detected
  provider) with a note.
- Server records (id, name, address) are stored in the store's settings as JSON; ids are stable (e.g. random or
  incrementing), not derived from the name.
- Help text: "Works with Ollama, llama.cpp server, vLLM and other servers offering an OpenAI-compatible API. Enter
  the server's address, e.g. http://192.168.1.50:11434 or http://spark.local:8000. Bigger models give better
  results." No per-server presets.
- Address rules: must be `http` or `https`, with host and optional port; a trailing `/v1` is accepted and stripped.
  `https` allowed to any host. Plain `http` allowed only if the host is an IP literal or resolves (all addresses) to
  loopback, RFC 1918 private, link-local, IPv6 ULA/loopback/link-local, or CGNAT `100.64.0.0/10` (Tailscale).
  Resolve at save/test time and again before each run (DNS can change); refuse with a clear message otherwise.
- Key per server in the keyring.
- Test connection: GET `/v1/models` with a short timeout (~10 s). Plain messages:
  connection refused / timeout → "Nothing answered at <host:port>. Is the server running and reachable from this
  computer?"; 401/403 → "The server wants a key (or a different one)."; 404 → "No OpenAI-compatible API at this
  address. Check the port and path."; empty list → "The server is running but has no models loaded."
- Timeouts and parallelism: request timeout for this provider much longer than cloud (suggest 15 minutes; builder may
  tune), connect timeout stays short. Default `parallel_requests` to 1 when switching to this provider (user can
  raise it). While waiting on the first response, progress says "Waiting for the model to load…".
- Fact check and web-evidence features are disabled for this provider with a note ("Web search isn't available on a
  self-hosted server").

### 6. Mistral setup

- AI setup section with key field, steps (create key at https://console.mistral.ai/api-keys) and a note: "A Mistral
  Pro or Team plan includes a monthly API allowance. When it runs out, requests stop until next month unless
  pay-as-you-go is enabled. Costs here are shown at list price, since the app can't see your remaining allowance."
  Map HTTP 402 to that message.
- Fact check disabled for Mistral with a note, until API web search is confirmed.
- Recommendations: Fast `mistral-small-4…` (Mistral Small 4, $0.15/$0.60), Quality Mistral Large 4 ($0.70/$2.10),
  per https://docs.mistral.ai/inference/pricing on 2026-12-19. Use exact model ids from the docs/`/v1/models`
  (prefer the `-latest` alias if Mistral offers one for these). Consider Mistral 5 Nano/Flash if their ids are stable.

### 7. Refreshed recommendations and catalog

- Re-check OpenAI, Anthropic, Gemini pricing pages; update `catalog.json` entries (with `verified_on`) and
  `RECOMMENDED`, choosing the cheapest strong-enough model per tier. Add Mistral entries. `RECOMMENDED` gains a
  Mistral pair; the OpenAI-compatible provider has no recommendations (the user picks from their server) — adjust
  `recommended()` to return `Option` or treat this provider specially, and its `every_recommendation_has_a_known_price`
  test accordingly.
- Remove or mark expired entries (e.g. `gemini-4-argon` valid_until 2026-12-01) as the catalog's date rules require.

### 8. Docs

Update `docs/guide.md` (AI setup), `docs/fact-check.md` (which providers support it), `CHANGELOG.md`, README provider
list, and `SECURITY.md` (plain http to home servers, where keys are stored).

## Testing

- Wire-format unit tests with recorded fixtures: Mistral and OpenAI-compatible (Ollama-, llama.cpp- and vLLM-shaped
  replies, including json_schema rejection and `finish_reason: length`).
- Model-list parsing and filtering per provider, from fixtures.
- Address validation (IPs, hostnames resolving private/public, `/v1` stripping, CGNAT, IPv6).
- Budget: unpriced model with/without token limit; home-address server is known zero, public-address server unknown.
- Server list: add/rename/remove, default pointing at a removed server, key cleanup.
- Existing `crates/ai/tests/live.rs` gains opt-in Mistral and OpenAI-compatible cases (env vars), so a real run against
  Ollama can be done before release by anyone with a server.

## Left to the builder

- Module layout (e.g. a `chat_completions` module vs. extending `providers.rs`).
- Exact filter patterns for model lists; cache key/format.
- How the 15-minute timeout and "waiting for model" message fit the existing retry/progress code.
- UI layout details within the existing AI setup and custom analysis screens, following current style.
