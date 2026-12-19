//! OpenAI-compatible Chat Completions (`/v1/chat/completions`): Mistral's API and
//! self-hosted servers (Ollama, llama.cpp, vLLM and similar).

use juttusihti_core::pricing::Usage;
use serde_json::{Value, json};

use crate::providers::{json_or_text, u};
use crate::{AiError, Outcome, Reply, Request, WebEvidence};

/// The request body. With `json_schema` the answer is constrained to the schema; without it
/// (servers that reject `response_format` json_schema, or `schema_in_prompt`) the schema is
/// described in the system prompt and the server is asked for a JSON object.
pub fn body(req: &Request, json_schema: bool) -> Value {
    if json_schema && !req.schema_in_prompt {
        return json!({
            "model": req.model,
            "messages": [
                {"role": "system", "content": req.system},
                {"role": "user", "content": req.user},
            ],
            "max_tokens": req.max_output_tokens,
            "response_format": {
                "type": "json_schema",
                "json_schema": {"name": req.schema_name, "schema": req.schema, "strict": true},
            },
        });
    }
    let system = format!("{} Answer only with JSON that matches this JSON Schema: {}", req.system, req.schema);
    json!({
        "model": req.model,
        "messages": [
            {"role": "system", "content": system},
            {"role": "user", "content": req.user},
        ],
        "max_tokens": req.max_output_tokens,
        "response_format": {"type": "json_object"},
    })
}

pub fn parse(v: &Value) -> Result<Reply, AiError> {
    let usage = &v["usage"];
    let prompt = u(&usage["prompt_tokens"]);
    // Servers that do not report cached tokens send no details, or null.
    let cached = u(&usage["prompt_tokens_details"]["cached_tokens"]).min(prompt);
    let usage =
        Usage { input: prompt - cached, cached_input: cached, cache_write: 0, output: u(&usage["completion_tokens"]) };
    let choice = &v["choices"][0];
    if !choice.is_object() {
        return Err(AiError::Malformed("no choices".into()));
    }
    let outcome = match choice["finish_reason"].as_str() {
        Some("length" | "model_length") => Outcome::Truncated,
        Some("content_filter") => Outcome::Refused("content filter".into()),
        _ => match choice["message"]["refusal"].as_str().filter(|r| !r.is_empty()) {
            Some(r) => Outcome::Refused(r.chars().take(300).collect()),
            None => json_or_text(choice["message"]["content"].as_str().unwrap_or_default().to_string()),
        },
    };
    Ok(Reply { outcome, usage, reasoning_tokens: 0, web: WebEvidence::default() })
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
            max_output_tokens: 800,
            reasoning_effort: None,
            web_search: None,
            schema_in_prompt: false,
        }
    }

    fn reply(finish: &str, content: &str, usage: Value) -> Value {
        json!({"choices": [{"message": {"role": "assistant", "content": content}, "finish_reason": finish}], "usage": usage})
    }

    #[test]
    fn chat_body_uses_json_schema_and_system_message() {
        let b = body(&req(), true);
        assert_eq!(b["response_format"]["type"], "json_schema");
        assert_eq!(b["response_format"]["json_schema"]["strict"], true);
        assert_eq!(b["messages"][0]["role"], "system");
        assert_eq!(b["messages"][1]["content"], "usr");
        assert_eq!(b["max_tokens"], 800);
    }

    #[test]
    fn chat_body_without_schema_describes_it_in_prompt() {
        for (b, label) in
            [(body(&req(), false), "fallback"), (body(&Request { schema_in_prompt: true, ..req() }, true), "in prompt")]
        {
            assert_eq!(b["response_format"]["type"], "json_object", "{label}");
            let system = b["messages"][0]["content"].as_str().unwrap();
            assert!(system.starts_with("sys ") && system.contains("JSON Schema"), "{system}");
        }
    }

    #[test]
    fn parses_ollama_llamacpp_vllm_replies() {
        let ollama =
            reply("stop", "{\"a\":1}", json!({"prompt_tokens": 10, "completion_tokens": 4, "total_tokens": 14}));
        let mut llama = reply("stop", "{\"a\":1}", json!({"prompt_tokens": 10, "completion_tokens": 4}));
        llama["timings"] = json!({"prompt_n": 10, "predicted_per_second": 33.1});
        let vllm = reply(
            "stop",
            "{\"a\":1}",
            json!({"prompt_tokens": 10, "completion_tokens": 4, "prompt_tokens_details": null}),
        );
        for v in [ollama, llama, vllm] {
            let r = parse(&v).unwrap();
            assert_eq!(r.outcome, Outcome::Json(json!({"a": 1})));
            assert_eq!((r.usage.input, r.usage.cached_input, r.usage.output), (10, 0, 4));
        }
        let cached = reply(
            "stop",
            "{}",
            json!({"prompt_tokens": 10, "completion_tokens": 4, "prompt_tokens_details": {"cached_tokens": 6}}),
        );
        let r = parse(&cached).unwrap();
        assert_eq!((r.usage.input, r.usage.cached_input), (4, 6));
    }

    #[test]
    fn length_finish_is_truncated() {
        assert_eq!(parse(&reply("length", "{\"a\"", json!({}))).unwrap().outcome, Outcome::Truncated);
    }

    #[test]
    fn content_filter_is_refused() {
        assert!(matches!(parse(&reply("content_filter", "", json!({}))).unwrap().outcome, Outcome::Refused(_)));
    }
}
