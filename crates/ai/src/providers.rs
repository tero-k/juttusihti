//! Provider wire formats: request bodies, auth headers and response parsing.
//!
//! - Anthropic Messages API (`anthropic-version: 2026-10-21`), structured
//!   output via `output_config.format`.
//! - OpenAI Responses API with `text.format` JSON schema; `store: false` so
//!   article text is not retained as a stored response.
//! - Gemini `generateContent` with `responseMimeType` + `responseJsonSchema`.
//! - OpenAI on a ChatGPT plan: the same Responses API, but streaming is
//!   required, `max_output_tokens` is rejected and system text goes in
//!   `instructions`. The stream is read to its terminal event, whose
//!   `response` object is parsed like a normal reply.

use juttusihti_core::pricing::{Provider, Usage};
use serde_json::{Value, json};

use crate::{chat_completions, conversations};

use crate::{AiError, Auth, Endpoint, Outcome, Reply, Request, WebEvidence, WebSearch, WebSource};

pub const ANTHROPIC_VERSION: &str = "2026-10-21";

/// Request headers for a credential. A server without a key gets none.
pub fn auth_headers(provider: Provider, token: Option<&str>) -> Vec<(&'static str, String)> {
    let Some(token) = token else { return Vec::new() };
    match provider {
        Provider::Anthropic => vec![("x-api-key", token.into()), ("anthropic-version", ANTHROPIC_VERSION.into())],
        Provider::Openai | Provider::Mistral | Provider::OpenaiCompatible => {
            vec![("authorization", format!("Bearer {token}"))]
        }
        Provider::Gemini => vec![("x-goog-api-key", token.into())],
    }
}

fn base(e: &Endpoint) -> &str {
    e.base_url.trim_end_matches('/')
}

fn anthropic_body(req: &Request) -> Value {
    if req.schema_in_prompt {
        let system = format!("{} Answer only with JSON that matches this JSON Schema: {}", req.system, req.schema);
        return json!({
            "model": req.model,
            "system": [{"type": "text", "text": system, "cache_control": {"type": "ephemeral"}}],
            "messages": [{"role": "user", "content": req.user}],
        });
    }
    json!({
        "model": req.model,
        "system": [{"type": "text", "text": req.system, "cache_control": {"type": "ephemeral"}}],
        "messages": [{"role": "user", "content": req.user}],
        "output_config": {"format": {"type": "json_schema", "schema": req.schema}},
    })
}

fn openai_input(req: &Request) -> Value {
    json!([
        {"role": "system", "content": req.system},
        {"role": "user", "content": req.user},
    ])
}

fn openai_format(req: &Request) -> Value {
    json!({"format": {"type": "json_schema", "name": req.schema_name, "schema": req.schema, "strict": true}})
}

fn gemini_request(req: &Request) -> Value {
    json!({
        "systemInstruction": {"parts": [{"text": req.system}]},
        "contents": [{"role": "user", "parts": [{"text": req.user}]}],
        "generationConfig": {
            "responseMimeType": "application/json",
            "responseJsonSchema": req.schema,
            "maxOutputTokens": req.max_output_tokens,
        },
    })
}

pub fn completion(e: &Endpoint, req: &Request) -> (String, Value) {
    let (url, mut body) = completion_body(e, req);
    if let Some(search) = req.web_search {
        add_search(e, &mut body, search);
    }
    if let Some(effort) = req.reasoning_effort {
        match e.provider {
            Provider::Openai => body["reasoning"] = json!({"effort": effort}),
            // Claude thinks by default and the thinking counts toward
            // max_tokens, so without this small caps truncate the answer.
            Provider::Anthropic => body["output_config"]["effort"] = json!(effort),
            Provider::Gemini | Provider::Mistral | Provider::OpenaiCompatible => {}
        }
    }
    (url, body)
}

/// Removes the effort setting from a built request body, for models that
/// reject it.
pub fn strip_effort(body: &mut Value) {
    if let Some(o) = body.as_object_mut() {
        o.remove("reasoning");
    }
    remove_config_key(body, "effort");
}

/// Removes one key from `output_config`, and the object itself once empty.
fn remove_config_key(body: &mut Value, key: &str) {
    let Some(o) = body.as_object_mut() else { return };
    if let Some(c) = o.get_mut("output_config").and_then(Value::as_object_mut) {
        c.remove(key);
        if c.is_empty() {
            o.remove("output_config");
        }
    }
}

/// True when a built request body carries an effort setting.
pub fn has_effort(body: &Value) -> bool {
    body.get("reasoning").is_some() || body["output_config"].get("effort").is_some()
}

/// Adds the provider's web search tool fields to a request body.
/// One place per provider for the tool shapes.
fn add_search(e: &Endpoint, body: &mut Value, search: WebSearch) {
    let max_uses = search.max_uses;
    match e.provider {
        // Mistral's search tool is part of the Conversations body; servers have none.
        Provider::Mistral | Provider::OpenaiCompatible => {}
        Provider::Anthropic => {
            body["tools"] = json!([{"type": "web_search_20250305", "name": "web_search", "max_uses": max_uses}]);
            // Search citations cannot be combined with structured outputs.
            remove_config_key(body, "format");
        }
        Provider::Openai => {
            body["tools"] = if search.low_context {
                json!([{"type": "web_search", "search_context_size": "low"}])
            } else {
                json!([{"type": "web_search"}])
            };
            // The ChatGPT plan backend rejects max_tool_calls; the run is
            // charged to the plan there, so the cap is not needed for cost.
            if !matches!(e.auth, Auth::ChatGpt(_)) {
                body["max_tool_calls"] = json!(max_uses);
            }
            body["include"] = json!(["web_search_call.action.sources"]);
        }
        Provider::Gemini => {
            body["tools"] = json!([{"google_search": {}}]);
            // Grounding cannot be combined with a JSON response schema.
            if let Some(g) = body["generationConfig"].as_object_mut() {
                g.remove("responseMimeType");
                g.remove("responseJsonSchema");
            }
        }
    }
}

fn completion_body(e: &Endpoint, req: &Request) -> (String, Value) {
    match e.provider {
        Provider::Anthropic => {
            let mut body = anthropic_body(req);
            body["max_tokens"] = json!(req.max_output_tokens);
            (format!("{}/v1/messages", base(e)), body)
        }
        Provider::Openai if matches!(e.auth, Auth::ChatGpt(_)) => (
            format!("{}/v1/responses", base(e)),
            json!({
                "model": req.model,
                "instructions": req.system,
                "input": [{"role": "user", "content": req.user}],
                "text": openai_format(req),
                "store": false,
                "stream": true,
            }),
        ),
        Provider::Openai => (
            format!("{}/v1/responses", base(e)),
            json!({
                "model": req.model,
                "input": openai_input(req),
                "max_output_tokens": req.max_output_tokens,
                "text": openai_format(req),
                "store": false,
            }),
        ),
        Provider::Gemini => (format!("{}/v1beta/models/{}:generateContent", base(e), req.model), gemini_request(req)),
        // Mistral's web search is only on the Conversations API.
        Provider::Mistral if req.web_search.is_some() => {
            (format!("{}/v1/conversations", base(e)), conversations::body(req))
        }
        Provider::Mistral | Provider::OpenaiCompatible => {
            (format!("{}/v1/chat/completions", base(e)), chat_completions::body(req, true))
        }
    }
}

pub fn count_tokens(e: &Endpoint, req: &Request) -> (String, Value) {
    match e.provider {
        Provider::Anthropic => (format!("{}/v1/messages/count_tokens", base(e)), anthropic_body(req)),
        Provider::Openai => (
            format!("{}/v1/responses/input_tokens", base(e)),
            json!({"model": req.model, "input": openai_input(req), "text": openai_format(req)}),
        ),
        Provider::Gemini => {
            let mut inner = gemini_request(req);
            inner["model"] = json!(format!("models/{}", req.model));
            (format!("{}/v1beta/models/{}:countTokens", base(e), req.model), json!({"generateContentRequest": inner}))
        }
        // No token counting endpoint on these.
        Provider::Mistral | Provider::OpenaiCompatible => (String::new(), Value::Null),
    }
}

pub fn parse_count(provider: Provider, v: &Value) -> Result<u64, AiError> {
    let field = match provider {
        Provider::Anthropic | Provider::Openai => &v["input_tokens"],
        Provider::Gemini => &v["totalTokens"],
        Provider::Mistral | Provider::OpenaiCompatible => {
            return Err(AiError::Unsupported("token counting is not available for this provider"));
        }
    };
    field.as_u64().ok_or_else(|| AiError::Malformed("token count missing".into()))
}

/// Best-effort error text from a provider error body, bounded.
pub fn error_message(body: &[u8]) -> String {
    let text = match serde_json::from_slice::<Value>(body) {
        Ok(v) => v["error"]["message"].as_str().map(str::to_string).unwrap_or_else(|| v.to_string()),
        Err(_) => String::from_utf8_lossy(body).into_owned(),
    };
    text.chars().take(500).collect()
}

const PLAN_LIMIT_CODES: [&str; 1] = ["subscription_sharing_usage_limit_exceeded"];

/// Whether an error body says the ChatGPT plan allowance is used up.
pub fn is_plan_limit(body: &[u8]) -> bool {
    serde_json::from_slice::<Value>(body)
        .ok()
        .and_then(|v| v["error"]["code"].as_str().map(|c| PLAN_LIMIT_CODES.contains(&c)))
        .unwrap_or(false)
}

/// Whether an OpenAI 429 body says the API account is out of credit
/// (`insufficient_quota`) rather than rate limited.
pub fn is_no_credit(body: &[u8]) -> bool {
    let Ok(v) = serde_json::from_slice::<Value>(body) else { return false };
    let e = &v["error"];
    e["code"] == "insufficient_quota"
        || e["type"] == "insufficient_quota"
        || e["message"].as_str().is_some_and(|m| m.contains("no credits remaining"))
}

/// Whether a Gemini 429 body says the key's quota is used up (a daily or billing limit) rather
/// than a per-minute limit. Google words both "exceeded your current quota". A daily quota is named
/// as one (`...PerDay...`); otherwise a reply that says when to retry (`RetryInfo`) or names a
/// per-minute quota is a short limit.
pub fn is_gemini_quota_used_up(body: &[u8]) -> bool {
    let Ok(v) = serde_json::from_slice::<Value>(body) else { return false };
    let e = &v["error"];
    let exhausted = e["status"] == "RESOURCE_EXHAUSTED"
        || e["message"].as_str().is_some_and(|m| m.contains("exceeded your current quota"));
    let details = e["details"].as_array().map(Vec::as_slice).unwrap_or_default();
    let quota_ids = || {
        details
            .iter()
            .flat_map(|d| d["violations"].as_array().map(Vec::as_slice).unwrap_or_default())
            .filter_map(|q| q["quotaId"].as_str())
    };
    // A daily quota is gone for the day, even though Google also says when to retry.
    let per_day =
        quota_ids().any(|id| id.contains("PerDay")) || e["message"].as_str().is_some_and(|m| m.contains("per day"));
    let per_minute = quota_ids().any(|id| id.contains("PerMinute"))
        || details.iter().any(|d| d["@type"].as_str().is_some_and(|t| t.ends_with("RetryInfo")));
    exhausted && (per_day || !per_minute)
}

/// Reads a Responses API event stream (server-sent events) and returns the
/// final `response` object. Only `response.completed` or
/// `response.incomplete` count as an answer; a stream that ends without
/// one has an unknown outcome.
///
/// The terminal event's `output` may be empty when the answer was already
/// streamed (observed on ChatGPT plans), so output items and text deltas
/// are collected along the way and used to fill it in.
pub fn final_response_from_stream(bytes: &[u8]) -> Result<Value, AiError> {
    let text = String::from_utf8_lossy(bytes);
    let mut items: Vec<Value> = Vec::new();
    let mut deltas = String::new();
    let mut handle = |data: &str| -> Option<Result<Value, AiError>> {
        let v: Value = serde_json::from_str(data).ok()?;
        match v["type"].as_str()? {
            "response.output_item.done" => {
                if v["item"].is_object() {
                    items.push(v["item"].clone());
                }
                None
            }
            "response.output_text.delta" => {
                deltas.push_str(v["delta"].as_str().unwrap_or_default());
                None
            }
            "response.completed" | "response.incomplete" => {
                let mut response = v["response"].clone();
                let has_output = response["output"].as_array().is_some_and(|o| !o.is_empty());
                if !has_output && response.is_object() {
                    response["output"] = if !items.is_empty() {
                        Value::Array(std::mem::take(&mut items))
                    } else if !deltas.is_empty() {
                        json!([{"type": "message", "content": [{"type": "output_text", "text": deltas}]}])
                    } else {
                        json!([])
                    };
                }
                Some(Ok(response))
            }
            kind @ ("response.failed" | "error") => {
                let err = if kind == "error" { &v["error"] } else { &v["response"]["error"] };
                let err = if err.is_null() { &v } else { err };
                let code = err["code"].as_str().unwrap_or_default();
                let message: String = err["message"].as_str().unwrap_or(code).chars().take(500).collect();
                Some(Err(if PLAN_LIMIT_CODES.contains(&code) {
                    AiError::PlanLimit(message)
                } else {
                    AiError::Malformed(format!("response failed ({code}): {message}"))
                }))
            }
            _ => None,
        }
    };
    let mut data = String::new();
    for line in text.lines().chain(std::iter::once("")) {
        if line.is_empty() {
            if !data.is_empty()
                && let Some(r) = handle(&data)
            {
                return r;
            }
            data.clear();
        } else if let Some(d) = line.strip_prefix("data:") {
            if !data.is_empty() {
                data.push('\n');
            }
            data.push_str(d.strip_prefix(' ').unwrap_or(d));
        }
    }
    Err(AiError::Unknown("the response stream ended before the answer was complete".into()))
}

pub(crate) fn u(v: &Value) -> u64 {
    v.as_u64().unwrap_or(0)
}

/// Parses model text as JSON. Tolerates a Markdown code fence or prose
/// around one JSON object; the result is still validated by the caller.
pub(crate) fn json_or_text(text: String) -> Outcome {
    let t = text.trim();
    let unfenced = t
        .strip_prefix("```json")
        .or_else(|| t.strip_prefix("```"))
        .and_then(|rest| rest.trim_end().strip_suffix("```"))
        .map(str::trim)
        .unwrap_or(t);
    let object = match (unfenced.find('{'), unfenced.rfind('}')) {
        (Some(a), Some(b)) if a < b => Some(&unfenced[a..=b]),
        _ => None,
    };
    for candidate in [Some(unfenced), object].into_iter().flatten() {
        if let Ok(v) = serde_json::from_str::<Value>(candidate) {
            return Outcome::Json(v);
        }
    }
    Outcome::NotJson(text.chars().take(500).collect())
}

const MAX_SOURCES: usize = 50;

/// Collects distinct http(s) sources in first-seen order.
#[derive(Default)]
struct Sources(Vec<WebSource>);

impl Sources {
    fn add(&mut self, url: &Value, title: &Value) {
        self.add_on_site(url, title, None);
    }

    fn add_on_site(&mut self, url: &Value, title: &Value, site: Option<String>) {
        let Some(url) = url.as_str() else { return };
        let lower = url.get(..8).unwrap_or(url).to_ascii_lowercase();
        if !(lower.starts_with("http://") || lower.starts_with("https://"))
            || self.0.len() >= MAX_SOURCES
            || self.0.iter().any(|s| s.url == url)
        {
            return;
        }
        self.0.push(WebSource {
            url: url.into(),
            title: title.as_str().unwrap_or_default().chars().take(300).collect(),
            site,
        });
    }
}

fn items(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn anthropic_web(v: &Value) -> WebEvidence {
    let mut sources = Sources::default();
    for block in items(&v["content"]) {
        if block["type"] == "web_search_tool_result" {
            for r in items(&block["content"]) {
                sources.add(&r["url"], &r["title"]);
            }
        }
        for c in items(&block["citations"]) {
            sources.add(&c["url"], &c["title"]);
        }
    }
    let searches = u(&v["usage"]["server_tool_use"]["web_search_requests"]) as u32;
    WebEvidence { searches, sources: sources.0 }
}

fn openai_web(v: &Value) -> WebEvidence {
    let mut sources = Sources::default();
    let mut searches = 0;
    for item in items(&v["output"]) {
        match item["type"].as_str() {
            Some("web_search_call") => {
                searches += 1;
                for s in items(&item["action"]["sources"]) {
                    sources.add(&s["url"], &s["title"]);
                }
            }
            Some("message") => {
                for c in items(&item["content"]) {
                    for a in items(&c["annotations"]) {
                        if a["type"] == "url_citation" {
                            sources.add(&a["url"], &a["title"]);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    WebEvidence { searches, sources: sources.0 }
}

fn gemini_web(cand: &Value) -> WebEvidence {
    let meta = &cand["groundingMetadata"];
    let mut sources = Sources::default();
    for c in items(&meta["groundingChunks"]) {
        // The URI is a Google redirect; the chunk's title is the source's domain.
        let title = &c["web"]["title"];
        let site = title.as_str().map(str::trim).filter(|t| !t.is_empty()).map(|t| t.chars().take(300).collect());
        sources.add_on_site(&c["web"]["uri"], title, site);
    }
    WebEvidence { searches: items(&meta["webSearchQueries"]).len() as u32, sources: sources.0 }
}

pub fn parse_completion(provider: Provider, v: &Value) -> Result<Reply, AiError> {
    match provider {
        Provider::Mistral if v["object"] == "conversation.response" => conversations::parse(v),
        Provider::Mistral | Provider::OpenaiCompatible => chat_completions::parse(v),
        Provider::Anthropic => {
            let usage = &v["usage"];
            let usage = Usage {
                input: u(&usage["input_tokens"]),
                cached_input: u(&usage["cache_read_input_tokens"]),
                cache_write: u(&usage["cache_creation_input_tokens"]),
                output: u(&usage["output_tokens"]),
            };
            let stop = v["stop_reason"].as_str().unwrap_or_default();
            let text: String = v["content"]
                .as_array()
                .ok_or_else(|| AiError::Malformed("missing content".into()))?
                .iter()
                .filter(|b| b["type"] == "text")
                .filter_map(|b| b["text"].as_str())
                .collect();
            let outcome = match stop {
                "refusal" => Outcome::Refused(
                    v["stop_details"]["category"]
                        .as_str()
                        .map_or_else(|| "declined".to_string(), |c| format!("declined ({c})")),
                ),
                // A server-side search turn was paused; the caller retries.
                "max_tokens" | "pause_turn" => Outcome::Truncated,
                _ => json_or_text(text),
            };
            // Anthropic bills thinking as output but does not split it out.
            Ok(Reply { outcome, usage, reasoning_tokens: 0, web: anthropic_web(v) })
        }
        Provider::Openai => {
            let usage = &v["usage"];
            let input = u(&usage["input_tokens"]);
            let cached = u(&usage["input_tokens_details"]["cached_tokens"]).min(input);
            let usage_out = Usage {
                input: input - cached,
                cached_input: cached,
                cache_write: 0,
                output: u(&usage["output_tokens"]),
            };
            let reasoning = u(&usage["output_tokens_details"]["reasoning_tokens"]);
            let mut text = String::new();
            let mut refusal = None;
            for item in v["output"].as_array().map(Vec::as_slice).unwrap_or_default() {
                if item["type"] != "message" {
                    continue;
                }
                for c in item["content"].as_array().map(Vec::as_slice).unwrap_or_default() {
                    match c["type"].as_str() {
                        Some("output_text") => text.push_str(c["text"].as_str().unwrap_or_default()),
                        Some("refusal") => refusal = Some(c["refusal"].as_str().unwrap_or("declined").to_string()),
                        _ => {}
                    }
                }
            }
            let outcome = if let Some(r) = refusal {
                Outcome::Refused(r.chars().take(300).collect())
            } else if v["status"] == "incomplete" {
                match v["incomplete_details"]["reason"].as_str() {
                    Some("content_filter") => Outcome::Refused("content filter".into()),
                    _ => Outcome::Truncated,
                }
            } else if v["status"] == "completed" {
                json_or_text(text)
            } else {
                return Err(AiError::Malformed(format!("unexpected status {}", v["status"])));
            };
            Ok(Reply { outcome, usage: usage_out, reasoning_tokens: reasoning, web: openai_web(v) })
        }
        Provider::Gemini => {
            let m = &v["usageMetadata"];
            let prompt = u(&m["promptTokenCount"]);
            let cached = u(&m["cachedContentTokenCount"]).min(prompt);
            let thoughts = u(&m["thoughtsTokenCount"]);
            let usage = Usage {
                input: prompt - cached,
                cached_input: cached,
                cache_write: 0,
                output: u(&m["candidatesTokenCount"]) + thoughts,
            };
            if let Some(reason) = v["promptFeedback"]["blockReason"].as_str() {
                return Ok(Reply {
                    outcome: Outcome::Refused(format!("blocked ({reason})")),
                    usage,
                    reasoning_tokens: thoughts,
                    web: WebEvidence::default(),
                });
            }
            let cand = &v["candidates"][0];
            if cand.is_null() {
                return Err(AiError::Malformed("no candidates".into()));
            }
            let text: String = cand["content"]["parts"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default()
                .iter()
                .filter(|p| p["thought"] != true)
                .filter_map(|p| p["text"].as_str())
                .collect();
            let outcome = match cand["finishReason"].as_str().unwrap_or("STOP") {
                "STOP" => json_or_text(text),
                "MAX_TOKENS" => Outcome::Truncated,
                other => Outcome::Refused(format!("stopped ({other})")),
            };
            Ok(Reply { outcome, usage, reasoning_tokens: thoughts, web: gemini_web(cand) })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req() -> Request {
        Request {
            model: "m-1".into(),
            system: "sys".into(),
            user: "usr".into(),
            schema_name: "s".into(),
            schema: json!({"type": "object"}),
            max_output_tokens: 100,
            reasoning_effort: None,
            web_search: None,
            schema_in_prompt: false,
        }
    }

    #[test]
    fn effort_reaches_claude_and_openai() {
        let mut r = req();
        r.reasoning_effort = Some("low");
        let (_, mut b) = completion(&ep(Provider::Anthropic), &r);
        assert_eq!(b["output_config"]["effort"], "low");
        assert_eq!(b["output_config"]["format"]["type"], "json_schema");
        assert!(has_effort(&b));
        strip_effort(&mut b);
        assert!(!has_effort(&b));
        assert_eq!(b["output_config"]["format"]["type"], "json_schema");

        let (_, mut b) = completion(&ep(Provider::Openai), &r);
        assert_eq!(b["reasoning"]["effort"], "low");
        strip_effort(&mut b);
        assert!(b.get("reasoning").is_none() && b.get("output_config").is_none());

        r.web_search = Some(WebSearch { max_uses: 1, low_context: false });
        let (_, b) = completion(&ep(Provider::Anthropic), &r);
        assert_eq!(b["output_config"], json!({"effort": "low"}));
    }

    #[test]
    fn schema_in_prompt_describes_the_schema_to_claude_only() {
        let mut r = req();
        r.schema = json!({"type": "object", "properties": {"groups": {"type": "array"}}});
        r.reasoning_effort = Some("medium");
        r.schema_in_prompt = true;
        let (_, b) = completion(&ep(Provider::Anthropic), &r);
        assert!(b["output_config"].get("format").is_none(), "the answer is not constrained");
        assert_eq!(b["output_config"]["effort"], "medium");
        let system = b["system"][0]["text"].as_str().unwrap();
        assert!(system.starts_with("sys "), "{system}");
        assert!(system.contains(r#"Answer only with JSON that matches this JSON Schema: {"properties""#), "{system}");
        let (_, count) = count_tokens(&ep(Provider::Anthropic), &r);
        assert_eq!(count["system"], b["system"], "the token count sees the same prompt");
        assert!(count.get("output_config").is_none());

        // The other providers keep their constrained output.
        let (_, b) = completion(&ep(Provider::Openai), &r);
        assert_eq!(b["text"]["format"]["strict"], true);
        assert_eq!(b["input"][0]["content"], "sys");
        let (_, b) = completion(&ep(Provider::Gemini), &r);
        assert_eq!(b["generationConfig"]["responseJsonSchema"], r.schema);
    }

    #[test]
    fn server_url_has_single_v1() {
        let e = Endpoint::server("http://h:1".into(), None, true);
        assert_eq!(completion(&e, &req()).0, "http://h:1/v1/chat/completions");
        let (url, _) = completion(&Endpoint::official(Provider::Mistral, "k".into()), &req());
        assert_eq!(url, "https://api.mistral.ai/v1/chat/completions");
    }

    #[test]
    fn server_without_key_sends_no_auth_header() {
        assert!(auth_headers(Provider::OpenaiCompatible, None).is_empty());
        let h = auth_headers(Provider::OpenaiCompatible, Some("abc"));
        assert_eq!(h, vec![("authorization", "Bearer abc".to_string())]);
    }

    #[test]
    fn count_tokens_unsupported_for_chat_providers() {
        for p in [Provider::Mistral, Provider::OpenaiCompatible] {
            assert!(matches!(parse_count(p, &json!({})), Err(AiError::Unsupported(_))));
        }
    }

    fn ep(p: Provider) -> Endpoint {
        Endpoint { provider: p, base_url: "http://x/".into(), auth: Auth::ApiKey("k".into()) }
    }

    #[test]
    fn builds_provider_requests() {
        let (url, b) = completion(&ep(Provider::Anthropic), &req());
        assert_eq!(url, "http://x/v1/messages");
        assert_eq!(b["max_tokens"], 100);
        assert_eq!(b["output_config"]["format"]["type"], "json_schema");
        assert!(b["output_config"].get("effort").is_none());
        assert!(b.get("temperature").is_none(), "sampling params are removed in 2026-10-21");

        let (url, b) = completion(&ep(Provider::Openai), &req());
        assert_eq!(url, "http://x/v1/responses");
        assert_eq!(b["store"], false);
        assert_eq!(b["text"]["format"]["strict"], true);

        let (url, b) = completion(&ep(Provider::Gemini), &req());
        assert_eq!(url, "http://x/v1beta/models/m-1:generateContent");
        assert_eq!(b["generationConfig"]["maxOutputTokens"], 100);

        let (url, b) = count_tokens(&ep(Provider::Gemini), &req());
        assert_eq!(url, "http://x/v1beta/models/m-1:countTokens");
        assert_eq!(b["generateContentRequest"]["model"], "models/m-1");
    }

    #[test]
    fn reads_the_final_response_from_a_stream() {
        let completed = json!({"type": "response.completed", "response": {"status": "completed",
            "output": [{"type": "message", "content": [{"type": "output_text", "text": "{\"a\":1}"}]}],
            "usage": {"input_tokens": 9, "output_tokens": 3}}});
        let sse = format!(
            "event: response.created\ndata: {}\n\nevent: response.output_text.delta\ndata: {}\n\nevent: response.completed\ndata: {}\n\n",
            json!({"type": "response.created", "response": {"status": "in_progress"}}),
            json!({"type": "response.output_text.delta", "delta": "{\"a\""}),
            completed
        );
        let v = final_response_from_stream(sse.as_bytes()).unwrap();
        let r = parse_completion(Provider::Openai, &v).unwrap();
        assert_eq!(r.outcome, Outcome::Json(json!({"a": 1})));
        assert_eq!(r.usage.total(), 12);

        let limit = format!(
            "data: {}\n\n",
            json!({"type": "response.failed", "response": {"error": {"code": "subscription_sharing_usage_limit_exceeded", "message": "limit"}}})
        );
        assert!(matches!(final_response_from_stream(limit.as_bytes()), Err(AiError::PlanLimit(_))));
        let cut = format!("data: {}\n\n", json!({"type": "response.output_text.delta", "delta": "x"}));
        assert!(matches!(final_response_from_stream(cut.as_bytes()), Err(AiError::Unknown(_))));
        assert!(is_plan_limit(br#"{"error":{"code":"subscription_sharing_usage_limit_exceeded","message":"m"}}"#));
        assert!(!is_plan_limit(br#"{"error":{"code":"rate_limit_exceeded"}}"#));
        assert!(is_no_credit(br#"{"error":{"type":"insufficient_quota","code":"insufficient_quota","message":"m"}}"#));
        assert!(is_no_credit(
            br#"{"error":{"message":"You have no credits remaining. Add credits to continue using the API."}}"#
        ));
        assert!(!is_no_credit(br#"{"error":{"code":"rate_limit_exceeded","type":"requests","message":"slow down"}}"#));
        assert!(is_gemini_quota_used_up(
            br#"{"error":{"status":"RESOURCE_EXHAUSTED","message":"m","details":[{"@type":"type.googleapis.com/google.rpc.QuotaFailure","violations":[{"quotaId":"GenerateRequestsPerDayPerProjectPerModel-FreeTier"}]}]}}"#
        ));
        assert!(!is_gemini_quota_used_up(
            br#"{"error":{"status":"RESOURCE_EXHAUSTED","message":"m","details":[{"@type":"type.googleapis.com/google.rpc.QuotaFailure","violations":[{"quotaId":"GenerateRequestsPerMinutePerProjectPerModel"}]}]}}"#
        ));
        // The free tier's daily limit also says when to retry; the day's quota is still gone.
        assert!(is_gemini_quota_used_up(
            br#"{"error":{"code":429,"status":"RESOURCE_EXHAUSTED","message":"You exceeded your current quota, please check your plan and billing details.\n* Quota exceeded for metric: generativelanguage.googleapis.com/generate_content_free_tier_requests, limit: 20, model: gemini-3.8-flash","details":[{"@type":"type.googleapis.com/google.rpc.QuotaFailure","violations":[{"quotaMetric":"generativelanguage.googleapis.com/generate_content_free_tier_requests","quotaId":"GenerateRequestsPerDayPerProjectPerModel-FreeTier"}]},{"@type":"type.googleapis.com/google.rpc.RetryInfo","retryDelay":"35s"}]}}"#
        ));
    }

    #[test]
    fn rebuilds_output_missing_from_the_completed_event() {
        let item = json!({"type": "message", "content": [{"type": "output_text", "text": "{\"a\":2}"}]});
        let empty_done = json!({"type": "response.completed",
            "response": {"status": "completed", "output": [], "usage": {"input_tokens": 5, "output_tokens": 4}}});
        let from_items =
            format!("data: {}\n\ndata: {}\n\n", json!({"type": "response.output_item.done", "item": item}), empty_done);
        let v = final_response_from_stream(from_items.as_bytes()).unwrap();
        assert_eq!(parse_completion(Provider::Openai, &v).unwrap().outcome, Outcome::Json(json!({"a": 2})));

        let from_deltas = format!(
            "data: {}\n\ndata: {}\n\ndata: {}\n\n",
            json!({"type": "response.output_text.delta", "delta": "{\"a\":"}),
            json!({"type": "response.output_text.delta", "delta": "3}"}),
            empty_done
        );
        let v = final_response_from_stream(from_deltas.as_bytes()).unwrap();
        let r = parse_completion(Provider::Openai, &v).unwrap();
        assert_eq!(r.outcome, Outcome::Json(json!({"a": 3})));
        assert_eq!(r.usage.total(), 9);
    }

    #[test]
    fn json_in_fences_or_prose_is_accepted() {
        assert_eq!(json_or_text("```json\n{\"a\":1}\n```".into()), Outcome::Json(json!({"a": 1})));
        assert_eq!(json_or_text("```\n{\"a\":1}\n```".into()), Outcome::Json(json!({"a": 1})));
        assert_eq!(json_or_text("Here you go: {\"a\":1} done".into()), Outcome::Json(json!({"a": 1})));
        assert!(matches!(json_or_text("no json".into()), Outcome::NotJson(_)));
        assert!(matches!(json_or_text(String::new()), Outcome::NotJson(_)));
    }

    #[test]
    fn parses_anthropic() {
        let v = json!({"content": [{"type": "thinking", "thinking": ""}, {"type": "text", "text": "{\"a\":1}"}],
                       "stop_reason": "end_turn",
                       "usage": {"input_tokens": 10, "cache_read_input_tokens": 5, "cache_creation_input_tokens": 2, "output_tokens": 7}});
        let r = parse_completion(Provider::Anthropic, &v).unwrap();
        assert_eq!(r.outcome, Outcome::Json(json!({"a": 1})));
        assert_eq!(r.usage, Usage { input: 10, cached_input: 5, cache_write: 2, output: 7 });
        let refused =
            json!({"content": [], "stop_reason": "refusal", "stop_details": {"category": "cyber"}, "usage": {}});
        assert_eq!(
            parse_completion(Provider::Anthropic, &refused).unwrap().outcome,
            Outcome::Refused("declined (cyber)".into())
        );
    }

    #[test]
    fn parses_openai() {
        let v = json!({"status": "completed",
                       "output": [{"type": "reasoning"}, {"type": "message", "content": [{"type": "output_text", "text": "{\"a\":2}"}]}],
                       "usage": {"input_tokens": 100, "input_tokens_details": {"cached_tokens": 40}, "output_tokens": 30,
                                 "output_tokens_details": {"reasoning_tokens": 20}}});
        let r = parse_completion(Provider::Openai, &v).unwrap();
        assert_eq!(r.outcome, Outcome::Json(json!({"a": 2})));
        assert_eq!((r.usage.input, r.usage.cached_input, r.usage.output, r.reasoning_tokens), (60, 40, 30, 20));
        let inc = json!({"status": "incomplete", "incomplete_details": {"reason": "max_output_tokens"}, "output": [], "usage": {}});
        assert_eq!(parse_completion(Provider::Openai, &inc).unwrap().outcome, Outcome::Truncated);
    }

    #[test]
    fn parses_gemini() {
        let v = json!({"candidates": [{"content": {"parts": [{"text": "plan", "thought": true}, {"text": "{\"a\":3}"}]}, "finishReason": "STOP"}],
                       "usageMetadata": {"promptTokenCount": 50, "cachedContentTokenCount": 10, "candidatesTokenCount": 5, "thoughtsTokenCount": 15}});
        let r = parse_completion(Provider::Gemini, &v).unwrap();
        assert_eq!(r.outcome, Outcome::Json(json!({"a": 3})));
        assert_eq!((r.usage.input, r.usage.cached_input, r.usage.output, r.reasoning_tokens), (40, 10, 20, 15));
        let blocked = json!({"promptFeedback": {"blockReason": "SAFETY"}, "usageMetadata": {"promptTokenCount": 5}});
        assert!(matches!(parse_completion(Provider::Gemini, &blocked).unwrap().outcome, Outcome::Refused(_)));
    }

    fn search_req() -> Request {
        Request { web_search: Some(crate::WebSearch { max_uses: 3, low_context: true }), ..req() }
    }

    #[test]
    fn builds_web_search_requests() {
        let (_, b) = completion(&ep(Provider::Anthropic), &search_req());
        assert_eq!(b["tools"][0]["type"], "web_search_20250305");
        assert_eq!(b["tools"][0]["name"], "web_search");
        assert_eq!(b["tools"][0]["max_uses"], 3);
        assert!(b.get("output_config").is_none());
        let (_, b) = completion(&ep(Provider::Openai), &search_req());
        assert_eq!(b["tools"][0]["type"], "web_search");
        assert_eq!(b["tools"][0]["search_context_size"], "low");
        assert_eq!(b["max_tool_calls"], 3);
        let full = Request { web_search: Some(crate::WebSearch { max_uses: 3, low_context: false }), ..req() };
        let (_, b) = completion(&ep(Provider::Openai), &full);
        assert_eq!(b["tools"][0], json!({"type": "web_search"}));
        assert_eq!(b["include"][0], "web_search_call.action.sources");
        let chatgpt = Endpoint {
            provider: Provider::Openai,
            base_url: "http://x/".into(),
            auth: Auth::ChatGpt(std::sync::Arc::new(
                crate::chatgpt::Session::resume(
                    crate::chatgpt::Servers::default(),
                    "c".into(),
                    "r".into(),
                    std::sync::Arc::new(|_| Ok(())),
                )
                .unwrap(),
            )),
        };
        let (_, b) = completion(&chatgpt, &search_req());
        assert_eq!(b["stream"], true);
        assert_eq!(b["tools"][0]["type"], "web_search");
        // The ChatGPT backend rejects max_tool_calls ("Unsupported parameter").
        assert!(b.get("max_tool_calls").is_none());
        assert_eq!(b["tools"][0]["search_context_size"], "low");
        assert_eq!(b["include"][0], "web_search_call.action.sources");
        let (_, b) = completion(&ep(Provider::Gemini), &search_req());
        assert_eq!(b["tools"][0], json!({"google_search": {}}));
        assert!(b["generationConfig"].get("responseMimeType").is_none());
        assert!(b["generationConfig"].get("responseJsonSchema").is_none());
        assert_eq!(b["generationConfig"]["maxOutputTokens"], 100);
        assert_eq!(completion(&ep(Provider::Openai), &search_req()).1["text"]["format"]["strict"], true);
    }

    #[test]
    fn requests_without_search_have_no_tools() {
        for p in [Provider::Anthropic, Provider::Openai, Provider::Gemini] {
            let (_, b) = completion(&ep(p), &req());
            assert!(
                b.get("output_config").is_some()
                    || b.get("text").is_some()
                    || b["generationConfig"]["responseMimeType"] == "application/json"
            );
            assert!(b.get("tools").is_none() && b.get("max_tool_calls").is_none() && b.get("include").is_none());
        }
    }

    #[test]
    fn parses_anthropic_web_evidence() {
        let v = json!({"stop_reason": "end_turn", "usage": {"server_tool_use": {"web_search_requests": 2}},
            "content": [
                {"type": "server_tool_use", "name": "web_search"},
                {"type": "web_search_tool_result", "content": [
                    {"type": "web_search_result", "url": "https://a.example/1", "title": "A"},
                    {"type": "web_search_result", "url": "ftp://bad.example/x", "title": "Bad"}]},
                {"type": "text", "text": "{\"a\":1}", "citations": [
                    {"url": "https://a.example/1", "title": "A again"},
                    {"url": "https://b.example/2", "title": "B"}]}]});
        let r = parse_completion(Provider::Anthropic, &v).unwrap();
        assert_eq!(r.outcome, Outcome::Json(json!({"a": 1})));
        assert_eq!(r.web.searches, 2);
        let urls: Vec<_> = r.web.sources.iter().map(|s| s.url.as_str()).collect();
        assert_eq!(urls, ["https://a.example/1", "https://b.example/2"]);
        assert_eq!(r.web.sources[0].title, "A");
        assert_eq!(r.web.sources[0].site, None);
    }

    #[test]
    fn parses_openai_web_evidence() {
        let v = json!({"status": "completed", "usage": {}, "output": [
            {"type": "web_search_call", "action": {"type": "search", "sources": [
                {"type": "url", "url": "https://a.example/1"}, {"url": "javascript:x"}]}},
            {"type": "web_search_call", "action": {"sources": [{"url": "https://c.example/3"}]}},
            {"type": "message", "content": [{"type": "output_text", "text": "{\"a\":2}", "annotations": [
                {"type": "url_citation", "url": "https://a.example/1", "title": "A"},
                {"type": "url_citation", "url": "https://b.example/2", "title": "B"}]}]}]});
        let r = parse_completion(Provider::Openai, &v).unwrap();
        assert_eq!(r.outcome, Outcome::Json(json!({"a": 2})));
        assert_eq!(r.web.searches, 2);
        let urls: Vec<_> = r.web.sources.iter().map(|s| s.url.as_str()).collect();
        assert_eq!(urls, ["https://a.example/1", "https://c.example/3", "https://b.example/2"]);
    }

    #[test]
    fn parses_gemini_grounding() {
        let v = json!({"candidates": [{"content": {"parts": [{"text": "{\"a\":3}"}]}, "finishReason": "STOP",
            "groundingMetadata": {"webSearchQueries": ["q1", "q2", "q3"], "groundingChunks": [
                {"web": {"uri": "https://vertexaisearch.cloud.google.com/grounding-api-redirect/abc", "title": "a.example"}},
                {"web": {"uri": "https://vertexaisearch.cloud.google.com/grounding-api-redirect/abc", "title": "dup"}},
                {"web": {"uri": "not a url", "title": "x"}}]}}],
            "usageMetadata": {}});
        let r = parse_completion(Provider::Gemini, &v).unwrap();
        assert_eq!(r.web.searches, 3);
        assert_eq!(r.web.sources.len(), 1);
        assert_eq!(r.web.sources[0].title, "a.example");
        assert_eq!(r.web.sources[0].site.as_deref(), Some("a.example"), "the chunk title is the source's domain");
        let plain = json!({"candidates": [{"content": {"parts": []}, "finishReason": "STOP"}], "usageMetadata": {}});
        assert_eq!(parse_completion(Provider::Gemini, &plain).unwrap().web, crate::WebEvidence::default());
    }

    #[test]
    fn a_paused_search_turn_is_truncated() {
        let v = json!({"stop_reason": "pause_turn", "usage": {}, "content": [{"type": "text", "text": "{\"a\":1}"}]});
        assert_eq!(parse_completion(Provider::Anthropic, &v).unwrap().outcome, Outcome::Truncated);
    }

    #[test]
    fn caps_sources_at_fifty() {
        let results: Vec<_> = (0..60).map(|i| json!({"url": format!("https://e.example/{i}"), "title": "t"})).collect();
        let v = json!({"stop_reason": "end_turn", "usage": {},
            "content": [{"type": "web_search_tool_result", "content": results}, {"type": "text", "text": "{}"}]});
        assert_eq!(parse_completion(Provider::Anthropic, &v).unwrap().web.sources.len(), 50);
    }

    #[test]
    fn tool_errors_are_recognized() {
        let st = |status, m: &str| AiError::Status { status, message: m.into() };
        assert!(crate::is_tool_unsupported(&st(400, "Tool web_search is not supported")));
        assert!(crate::is_tool_unsupported(&st(404, "no google_search here")));
        assert!(crate::is_tool_unsupported(&AiError::Unsupported("x")));
        assert!(!crate::is_tool_unsupported(&st(400, "bad schema")));
        assert!(!crate::is_tool_unsupported(&st(400, "Unsupported parameter: reasoning.effort")));
        assert!(!crate::is_tool_unsupported(&st(400, "{\"detail\":\"Unsupported parameter: max_tool_calls\"}")));
        assert!(!crate::is_tool_unsupported(&st(400, "max_tokens must be at most 8192")));
        assert!(!crate::is_tool_unsupported(&st(500, "tool exploded")));
    }
}
