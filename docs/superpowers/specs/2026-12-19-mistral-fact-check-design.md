# Fact check on Mistral

## Intent

The user wants fact checks to work with Mistral, as they do with OpenAI, Anthropic and Gemini.
Mistral publishes no price for its web search, so the panel says so and the cost is an estimate.

## What we know (tested with a real key, 2026-12-19)

- Mistral's `web_search` tool works only on the Conversations API (`POST /v1/conversations`),
  not on `/v1/chat/completions`, which the app uses for everything else on Mistral.
- With `store: false`, `tools: [{"type": "web_search"}]` and `completion_args.response_format`
  set to a strict JSON schema, Small 4 answers valid JSON in 3–4 s.
- Every search result comes back in the `tool.execution` entry: `info.result` is a JSON string
  of results keyed by a short id (`{"Y246gd3X": {"url", "title", "snippets", ...}}`).
  In strict-JSON mode the model cites those ids, not URLs.
- `usage` adds `connector_tokens` (5,400–6,300 per search seen) and `connectors.web_search`
  (number of searches). Mistral documents no price for either, nor whether a Pro plan's
  allowance covers them.
- Conversations are stored on Mistral's servers unless `store: false` is sent; Mistral's
  zero-data-retention option does not cover Conversations.

## Approaches

1. **Conversations API for fact-check claims only (chosen).** Claim checks with search go to
   `/v1/conversations`; extraction and everything else stays on Chat Completions.
2. Fact check without web search on Mistral (Wikipedia and Google Fact Check only). Rejected:
   web search is the main evidence; this is what "not available" already avoids.
3. JSON described in the prompt so the model cites URLs. Rejected: less reliable than a strict
   schema, and the result list is in the reply either way.

## Design

- **Provider:** Mistral supports web search for fact checks (`supports_web_search`).
- **Request:** a Mistral request with web search is sent to `/v1/conversations` with `model`,
  `instructions` (system prompt), `inputs` (user text), `tools: [{"type": "web_search"}]`,
  `store: false`, and `completion_args` holding `response_format` (the strict schema),
  `max_tokens` and the least `reasoning_effort` the model accepts (same fallback as today).
- **Reply:** the answer is the `message.output` entry (a string or text chunks). Sources are the
  results in `tool.execution` `info.result` (URL and title). Cited result ids in the answer are
  replaced with their URLs before the existing source check, so a link the search did not return
  is still dropped. `searches` is `connectors.web_search`.
- **Cost (estimate):** connector tokens are counted as input tokens at the model's input price;
  searches themselves have no per-call price (treated as $0). The fact-check estimate keeps its
  existing conservative 12,000 search tokens per search. Costs from Mistral fact checks are
  shown as estimates ("about"), never as exact.
- **Panel note** (Mistral only): "Mistral doesn't publish a price for web search. Its search
  results are counted as input tokens (about 6,000 per search), so the cost is an estimate."
- **Limits:** Mistral cannot cap searches per request; like Gemini, a call may exceed its
  reservation, and the existing per-check dollar limit still stops later claims.
- **Copy:** remove "Fact check needs web search, which isn't available with Mistral AI" and the
  AI setup note; update the guide and changelog. The guide notes that fact checks on Mistral send
  `store: false` and that Mistral's zero-data-retention does not cover them.

## Left to the builder

Exact type names, where the Conversations body/parse functions live (next to
`chat_completions.rs`), and test fixtures (built from the recorded real replies above).
