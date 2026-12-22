//! Mistral's Conversations API (`/v1/conversations`), used only for requests that search the
//! web: Mistral's `web_search` tool is not available on Chat Completions.

use std::collections::HashMap;

use juttusihti_core::pricing::Usage;
use serde_json::{Value, json};

use crate::chat_completions::content_text;
use crate::providers::{json_or_text, u};
use crate::{AiError, Outcome, Reply, Request, WebEvidence, WebSource};

/// At most this many distinct sources are kept from one reply.
const MAX_SOURCES: usize = 50;

/// The request body. Never stored on Mistral's side (`store: false`). The reasoning effort is
/// added by the client (`completion_args.reasoning_effort`).
pub fn body(req: &Request) -> Value {
    json!({
        "model": req.model,
        "instructions": req.system,
        "inputs": req.user,
        "tools": [{"type": "web_search"}],
        "store": false,
        "completion_args": {
            "max_tokens": req.max_output_tokens,
            "response_format": {
                "type": "json_schema",
                "json_schema": {"name": req.schema_name, "schema": req.schema, "strict": true},
            },
        },
    })
}

/// The answer, the searched pages and the usage. Search results (`connector_tokens`) are counted
/// as input: Mistral publishes no separate price for them.
pub fn parse(v: &Value) -> Result<Reply, AiError> {
    let outputs = v["outputs"].as_array().map(Vec::as_slice).unwrap_or_default();
    let searches: Vec<&Value> = outputs.iter().filter(|o| o["type"] == "tool.execution").collect();
    let answer = outputs
        .iter()
        .rev()
        .find(|o| o["type"] == "message.output")
        .ok_or_else(|| AiError::Malformed("no answer in the conversation reply".into()))?;

    // Result id -> page, in the order the searches returned them.
    let mut by_id: HashMap<String, String> = HashMap::new();
    let mut sources: Vec<WebSource> = Vec::new();
    for s in &searches {
        let Some(results) = s["info"]["result"].as_str().and_then(|r| serde_json::from_str::<Value>(r).ok()) else {
            continue;
        };
        let Some(results) = results.as_object() else { continue };
        for (id, page) in results {
            let Some(url) = page["url"].as_str().filter(|u| u.starts_with("https://") || u.starts_with("http://"))
            else {
                continue;
            };
            by_id.insert(id.clone(), url.to_string());
            if sources.len() < MAX_SOURCES && !sources.iter().any(|s| s.url == url) {
                let title = page["title"].as_str().unwrap_or_default().to_string();
                sources.push(WebSource { url: url.to_string(), title, site: None });
            }
        }
    }

    let mut outcome = json_or_text(content_text(&answer["content"]));
    // With a strict schema the model cites search results by id: name the pages instead.
    if let Outcome::Json(value) = &mut outcome {
        swap_ids(value, &by_id);
    }

    let usage = &v["usage"];
    let searched = usage["connectors"]["web_search"].as_u64().map_or(searches.len() as u32, |n| n as u32);
    let usage = Usage {
        input: u(&usage["prompt_tokens"]) + u(&usage["connector_tokens"]),
        cached_input: 0,
        cache_write: 0,
        output: u(&usage["completion_tokens"]),
    };
    Ok(Reply { outcome, usage, reasoning_tokens: 0, web: WebEvidence { searches: searched, sources } })
}

/// Replaces every string that is a search result id with that result's URL.
fn swap_ids(value: &mut Value, by_id: &HashMap<String, String>) {
    match value {
        Value::String(s) => {
            if let Some(url) = by_id.get(s.as_str()) {
                *s = url.clone();
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|i| swap_ids(i, by_id)),
        Value::Object(fields) => fields.values_mut().for_each(|f| swap_ids(f, by_id)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::{Outcome, WebSearch};

    fn req() -> Request {
        Request {
            model: "mistral-small-2603".into(),
            system: "sys".into(),
            user: "usr".into(),
            schema_name: "verdict".into(),
            schema: json!({"type": "object"}),
            max_output_tokens: 800,
            reasoning_effort: None,
            web_search: Some(WebSearch { max_uses: 3, low_context: true }),
            schema_in_prompt: false,
        }
    }

    fn search(results: Value) -> Value {
        json!({"object": "entry", "type": "tool.execution", "name": "web_search",
               "arguments": "{\"query\": \"q\"}", "info": {"result": results.to_string()}})
    }

    fn answer(content: Value) -> Value {
        json!({"object": "entry", "type": "message.output", "role": "assistant", "content": content})
    }

    #[test]
    fn body_asks_for_search_without_storing() {
        let b = body(&req());
        assert_eq!(b["model"], "mistral-small-2603");
        assert_eq!(b["store"], false);
        assert_eq!(b["tools"], json!([{"type": "web_search"}]));
        assert_eq!(b["instructions"], "sys");
        assert_eq!(b["inputs"], "usr");
        assert_eq!(b["completion_args"]["response_format"]["type"], "json_schema");
        assert_eq!(b["completion_args"]["response_format"]["json_schema"]["name"], "verdict");
        assert_eq!(b["completion_args"]["response_format"]["json_schema"]["strict"], true);
        assert_eq!(b["completion_args"]["max_tokens"], 800);
        assert!(b.get("messages").is_none());
    }

    #[test]
    fn parse_swaps_cited_ids_for_urls() {
        let v = json!({
            "object": "conversation.response",
            "outputs": [
                search(json!({"Y246gd3X": {"url": "https://en.wikipedia.org/wiki/Tallinn", "title": "Tallinn - Wikipedia"},
                              "zz": {"url": "ftp://x", "title": "not web"}})),
                search(json!({"A1": {"url": "https://news.err.ee/1", "title": "ERR"}})),
                answer(json!("{\"verdict\":\"true\",\"cited\":[\"Y246gd3X\",\"https://news.err.ee/1\"]}")),
            ],
            "usage": {"prompt_tokens": 788, "completion_tokens": 87, "connector_tokens": 5393,
                      "connectors": {"web_search": 2}}
        });
        let r = parse(&v).unwrap();
        assert_eq!(
            r.outcome,
            Outcome::Json(
                json!({"verdict": "true", "cited": ["https://en.wikipedia.org/wiki/Tallinn", "https://news.err.ee/1"]})
            )
        );
        assert_eq!(r.web.searches, 2);
        let urls: Vec<_> = r.web.sources.iter().map(|s| (s.url.as_str(), s.title.as_str())).collect();
        assert_eq!(
            urls,
            [("https://en.wikipedia.org/wiki/Tallinn", "Tallinn - Wikipedia"), ("https://news.err.ee/1", "ERR")]
        );
        assert_eq!(r.usage.input, 788 + 5393, "search results are counted as input");
        assert_eq!(r.usage.output, 87);
    }

    #[test]
    fn parse_without_results_has_no_sources() {
        let v = json!({
            "object": "conversation.response",
            "outputs": [
                {"object": "entry", "type": "tool.execution", "name": "web_search"},
                {"object": "entry", "type": "tool.execution", "name": "web_search", "info": {"result": "not json"}},
                answer(json!("{\"a\":1}")),
            ],
            "usage": {"prompt_tokens": 5, "completion_tokens": 2}
        });
        let r = parse(&v).unwrap();
        assert!(r.web.sources.is_empty());
        assert_eq!(r.web.searches, 2, "counted from the entries when usage has no connectors");
        assert_eq!(r.outcome, Outcome::Json(json!({"a": 1})));
    }

    #[test]
    fn parse_reads_a_chunked_answer() {
        let v = json!({
            "object": "conversation.response",
            "outputs": [answer(json!([
                {"type": "text", "text": "{\"a\":"},
                {"type": "tool_reference", "tool": "web_search", "title": "t", "url": "https://e.x"},
                {"type": "text", "text": "1}"}
            ]))],
            "usage": {"prompt_tokens": 5, "completion_tokens": 2}
        });
        assert_eq!(parse(&v).unwrap().outcome, Outcome::Json(json!({"a": 1})));
    }

    #[test]
    fn parse_without_an_answer_is_malformed() {
        let v = json!({"object": "conversation.response", "outputs": [], "usage": {}});
        assert!(matches!(parse(&v), Err(AiError::Malformed(_))));
    }
}
