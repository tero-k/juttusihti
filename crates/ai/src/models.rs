//! Model lists from each provider's "list models" endpoint.

use std::time::Duration;

use juttusihti_core::pricing::Provider;
use serde_json::Value;

use crate::valid_model_for;

/// Request timeout for a list request (also used by Test connection).
pub const TIMEOUT: Duration = Duration::from_secs(10);
/// Most pages followed.
pub const MAX_PAGES: usize = 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelInfo {
    pub id: String,
    pub name: Option<String>,
}

/// Id fragments of models that do not produce text.
const NON_TEXT: [&str; 14] = [
    "embed",
    "moderation",
    "tts",
    "whisper",
    "transcribe",
    "audio",
    "realtime",
    "image",
    "dall-e",
    "sora",
    "ocr",
    "imagen",
    "veo",
    "speech",
];

/// The URL of one page of the list; `token` is the previous page's continuation.
pub(crate) fn page_url(provider: Provider, base: &str, token: Option<&str>) -> String {
    let (path, limit, param) = match provider {
        Provider::Anthropic => ("/v1/models", Some(("limit", "1000")), "after_id"),
        Provider::Gemini => ("/v1beta/models", Some(("pageSize", "1000")), "pageToken"),
        _ => ("/v1/models", None, ""),
    };
    let mut params: Vec<(&str, &str)> = limit.into_iter().collect();
    if let Some(t) = token {
        params.push((param, t));
    }
    let raw = format!("{base}{path}");
    if params.is_empty() {
        return raw;
    }
    match reqwest::Url::parse_with_params(&raw, &params) {
        Ok(u) => u.to_string(),
        Err(_) => raw,
    }
}

fn id_of(provider: Provider, entry: &Value) -> Option<String> {
    match provider {
        Provider::Gemini => entry["name"].as_str().map(|n| n.strip_prefix("models/").unwrap_or(n).to_string()),
        _ => entry["id"].as_str().map(str::to_string),
    }
}

/// Whether a list entry is a model that answers text prompts. Servers (OpenaiCompatible) are
/// never filtered: the user knows what they host.
pub fn is_text_model(provider: Provider, info_json: &Value) -> bool {
    if provider == Provider::OpenaiCompatible {
        return true;
    }
    let Some(id) = id_of(provider, info_json) else { return false };
    let id = id.to_ascii_lowercase();
    if NON_TEXT.iter().any(|k| id.contains(k)) {
        return false;
    }
    match provider {
        Provider::Mistral => info_json["capabilities"]["completion_chat"] != false,
        Provider::Gemini => {
            info_json["supportedGenerationMethods"].as_array().is_some_and(|m| m.iter().any(|v| v == "generateContent"))
        }
        _ => true,
    }
}

/// Models on one page and the token for the next page, if any.
pub fn parse(provider: Provider, v: &Value) -> (Vec<ModelInfo>, Option<String>) {
    let key = if provider == Provider::Gemini { "models" } else { "data" };
    let models = v[key]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|e| is_text_model(provider, e))
        .filter_map(|e| {
            let id = id_of(provider, e).filter(|id| valid_model_for(provider, id))?;
            let name = match provider {
                Provider::Anthropic => e["display_name"].as_str(),
                Provider::Gemini => e["displayName"].as_str(),
                _ => None,
            }
            .filter(|n| !n.is_empty())
            .map(str::to_string);
            Some(ModelInfo { id, name })
        })
        .collect();
    let next = match provider {
        Provider::Anthropic if v["has_more"] == true => v["last_id"].as_str().map(str::to_string),
        Provider::Gemini => v["nextPageToken"].as_str().filter(|t| !t.is_empty()).map(str::to_string),
        _ => None,
    };
    (models, next)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn ids(v: &[ModelInfo]) -> Vec<&str> {
        v.iter().map(|m| m.id.as_str()).collect()
    }

    #[test]
    fn openai_list_filters_non_text() {
        let v = json!({"data": [
            {"id": "gpt-6-luna"}, {"id": "text-embedding-3-small"}, {"id": "whisper-1"},
            {"id": "gpt-image-2"}, {"id": "gpt-6-mini"}, {"id": "bad/id"}
        ]});
        let (m, next) = parse(Provider::Openai, &v);
        assert_eq!(ids(&m), ["gpt-6-luna", "gpt-6-mini"]);
        assert_eq!(next, None);
    }

    #[test]
    fn server_list_keeps_ollama_and_hugging_face_ids() {
        let v = json!({"data": [
            {"id": "llama3.2:latest"}, {"id": "meta-llama/Llama-3.1-8B-Instruct"}, {"id": "bad id"}, {"id": ""}
        ]});
        let (m, _) = parse(Provider::OpenaiCompatible, &v);
        assert_eq!(ids(&m), ["llama3.2:latest", "meta-llama/Llama-3.1-8B-Instruct"]);
        let (m, _) = parse(Provider::Mistral, &json!({"data": [{"id": "ft:open-mistral:abc"}]}));
        assert_eq!(ids(&m), ["ft:open-mistral:abc"]);
    }

    #[test]
    fn gemini_list_strips_prefix_and_needs_generate_content() {
        let v = json!({"models": [
            {"name": "models/gemini-3.8-flash", "displayName": "Gemini Flash", "supportedGenerationMethods": ["generateContent", "countTokens"]},
            {"name": "models/gemini-embedding-1", "supportedGenerationMethods": ["embedContent"]},
            {"name": "models/old-model", "supportedGenerationMethods": ["predict"]}
        ], "nextPageToken": "tok"});
        let (m, next) = parse(Provider::Gemini, &v);
        assert_eq!(m, [ModelInfo { id: "gemini-3.8-flash".into(), name: Some("Gemini Flash".into()) }]);
        assert_eq!(next.as_deref(), Some("tok"));
    }

    #[test]
    fn anthropic_list_reads_next_page() {
        let v = json!({"data": [{"id": "claude-haiku-5-5", "display_name": "Claude Haiku"}], "has_more": true, "last_id": "claude-haiku-5-5"});
        let (m, next) = parse(Provider::Anthropic, &v);
        assert_eq!(m[0].name.as_deref(), Some("Claude Haiku"));
        assert_eq!(next.as_deref(), Some("claude-haiku-5-5"));
        let (_, next) = parse(Provider::Anthropic, &json!({"data": [], "has_more": false, "last_id": "x"}));
        assert_eq!(next, None);
    }

    #[test]
    fn mistral_list_drops_non_chat() {
        let v = json!({"data": [
            {"id": "mistral-small-4-0-26-03", "capabilities": {"completion_chat": true}},
            {"id": "codestral-x", "capabilities": {"completion_chat": false}},
            {"id": "mistral-embed", "capabilities": {"completion_chat": false}},
            {"id": "mistral-ocr-latest", "capabilities": {"completion_chat": true}},
            {"id": "mistral-nocaps"}
        ]});
        let (m, _) = parse(Provider::Mistral, &v);
        assert_eq!(ids(&m), ["mistral-small-4-0-26-03", "mistral-nocaps"]);
    }

    #[test]
    fn server_list_is_unfiltered() {
        let v = json!({"data": [{"id": "nomic-embed-text"}, {"id": "llama3.2"}]});
        let (m, _) = parse(Provider::OpenaiCompatible, &v);
        assert_eq!(ids(&m), ["nomic-embed-text", "llama3.2"]);
    }

    #[test]
    fn page_urls() {
        assert_eq!(page_url(Provider::Openai, "http://h", None), "http://h/v1/models");
        assert_eq!(
            page_url(Provider::Anthropic, "http://h", Some("a b")),
            "http://h/v1/models?limit=1000&after_id=a+b"
        );
        assert_eq!(page_url(Provider::Gemini, "http://h", None), "http://h/v1beta/models?pageSize=1000");
    }
}
