//! AI provider clients (OpenAI, Anthropic, Gemini) and the runner that
//! executes a user-approved analysis session.
//!
//! All provider traffic goes through [`Client`], which speaks each
//! provider's HTTP API directly, requests JSON-schema-constrained output,
//! bounds response sizes and retries only transient failures. Model output
//! is untrusted: [`prompts`] validates every response before anything is
//! stored, and nothing in a response is ever executed.

pub mod categorize;
pub mod categorize_articles;
mod chat_completions;
pub mod chatgpt;
mod conversations;
pub mod decisions;
pub mod factcheck;
pub mod models;
pub mod places;
pub mod prompts;
mod providers;
pub mod runner;
pub mod server_address;
pub mod simplify;
pub mod sources;

use std::sync::Arc;
use std::time::Duration;

use juttusihti_core::pricing::{Billing, Provider, Usage};
use reqwest::StatusCode;
use serde_json::Value;

pub use runner::{Approval, Control, Progress, RunError, RunSummary, Runner, usable};

/// What to tell the user when the OpenAI API account is empty; callers add
/// what to do next.
pub(crate) const NO_CREDIT: &str = "Your OpenAI API account has no credit left. Add credit at https://platform.openai.com/settings/organization/billing/";

/// Shown when Mistral answers 402.
pub(crate) const MISTRAL_NO_CREDIT: &str = "Your Mistral plan's API allowance is used up. Requests stop until next month unless pay-as-you-go is enabled at https://console.mistral.ai.";

/// Shown when Google says a Gemini key's quota is used up.
pub(crate) const GEMINI_NO_QUOTA: &str = "Google says your Gemini API key's quota is used up. A free-tier key's daily limit resets at midnight Pacific time; set up billing for the key's project at https://aistudio.google.com/ to raise it.";

/// Mistral reasoning levels tried in order, least thinking first; past the end the field is left out.
const MISTRAL_EFFORTS: [&str; 2] = ["none", "low"];

/// Sets the effort on a Chat Completions body, or in `completion_args` on a Conversations body.
fn set_mistral_effort(body: &mut Value, level: usize) {
    let target = if body.get("inputs").is_some() { &mut body["completion_args"] } else { body };
    match MISTRAL_EFFORTS.get(level) {
        Some(effort) => target["reasoning_effort"] = Value::from(*effort),
        None => {
            if let Some(o) = target.as_object_mut() {
                o.remove("reasoning_effort");
            }
        }
    }
}

/// Upper bound for a provider response body.
pub const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;

/// How requests are authorized.
#[derive(Clone)]
pub enum Auth {
    ApiKey(String),
    /// Sign in with ChatGPT: OpenAI requests charged to the user's plan.
    ChatGpt(Arc<chatgpt::Session>),
    /// An OpenAI-compatible server. `key` is sent only when set; `home` marks a server on the
    /// user's own network, which costs nothing per request.
    Server {
        key: Option<String>,
        home: bool,
    },
}

/// Where and how to reach a provider. Credentials are never logged.
#[derive(Clone)]
pub struct Endpoint {
    pub provider: Provider,
    pub base_url: String,
    pub auth: Auth,
}

impl std::fmt::Debug for Endpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Endpoint")
            .field("provider", &self.provider)
            .field("base_url", &self.base_url)
            .field("billing", &self.billing())
            .finish_non_exhaustive()
    }
}

fn official_base(provider: Provider) -> &'static str {
    match provider {
        Provider::Anthropic => "https://api.anthropic.com",
        Provider::Openai => "https://api.openai.com",
        Provider::Gemini => "https://generativelanguage.googleapis.com",
        Provider::Mistral => "https://api.mistral.ai",
        // Server endpoints are built only with `Endpoint::server`; the address comes from settings.
        Provider::OpenaiCompatible => "",
    }
}

impl Endpoint {
    /// The provider's public API with an API key.
    pub fn official(provider: Provider, api_key: String) -> Self {
        Self { provider, base_url: official_base(provider).into(), auth: Auth::ApiKey(api_key) }
    }

    /// An OpenAI-compatible server at `base_url` (already normalized, no `/v1`).
    pub fn server(base_url: String, key: Option<String>, home: bool) -> Self {
        Self { provider: Provider::OpenaiCompatible, base_url, auth: Auth::Server { key, home } }
    }

    /// OpenAI's public API, charged to the signed-in ChatGPT plan.
    pub fn chatgpt(session: Arc<chatgpt::Session>) -> Self {
        let base_url = session.api_base().trim_end_matches('/').trim_end_matches("/v1").to_string();
        Self { provider: Provider::Openai, base_url, auth: Auth::ChatGpt(session) }
    }

    pub fn billing(&self) -> Billing {
        match self.auth {
            Auth::ApiKey(_) => Billing::ApiKey,
            Auth::ChatGpt(_) => Billing::ChatGptPlan,
            Auth::Server { home: true, .. } => Billing::OwnServer,
            Auth::Server { home: false, .. } => Billing::ApiKey,
        }
    }
}

/// One structured-output request.
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub model: String,
    pub system: String,
    pub user: String,
    pub schema_name: String,
    pub schema: Value,
    pub max_output_tokens: u32,
    /// Reasoning effort for OpenAI reasoning models ("low" keeps simple
    /// extraction fast and cheap). Dropped automatically if the model
    /// rejects it; ignored by the other providers.
    pub reasoning_effort: Option<&'static str>,
    /// Lets the model search the web (the provider's own search tool).
    pub web_search: Option<WebSearch>,
    /// Anthropic only: describe `schema` in the system prompt instead of constraining the answer
    /// to it. With the constraint, Claude (Sonnet 5.5) skips thinking and answers large
    /// list-building requests with a near-empty object; without it, it does the task. The answer
    /// still has to pass the caller's validation. Other providers keep their constrained output.
    pub schema_in_prompt: bool,
}

/// Provider web search for one request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WebSearch {
    /// Cap on searches where the provider supports one (Gemini has none).
    pub max_uses: u32,
    /// Ask for less search result text in the model's context (OpenAI
    /// `search_context_size: "low"`), which is most of a search call's tokens.
    pub low_context: bool,
}

/// What a reply says about the web searches the provider ran.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WebEvidence {
    pub searches: u32,
    /// Distinct http(s) sources, at most 50.
    pub sources: Vec<WebSource>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WebSource {
    pub url: String,
    pub title: String,
    /// The source's domain when the URL is a redirect (Gemini).
    pub site: Option<String>,
}

/// Whether a failed request rejected the `search_context_size` search
/// option, so the caller may retry with the default search context.
pub fn is_context_size_rejected(e: &AiError) -> bool {
    matches!(e, AiError::Status { status: 400, message } if message.contains("search_context_size"))
}

/// Whether a failed request was rejected because its input is too long for
/// the model's context window (OpenAI, Anthropic and Gemini wordings).
pub fn is_context_window_exceeded(e: &AiError) -> bool {
    let AiError::Status { status: 400 | 413, message } = e else { return false };
    let m = message.to_ascii_lowercase();
    ["context length", "context_length", "context window", "prompt is too long", "input token count", "too many tokens"]
        .iter()
        .any(|k| m.contains(k))
}

/// Whether a failed request means the model or credential cannot use the
/// web search tool, so the caller may retry without it.
pub fn is_tool_unsupported(e: &AiError) -> bool {
    match e {
        AiError::Unsupported(_) => true,
        AiError::Status { status: 400 | 404, message } => {
            let m = message.to_ascii_lowercase();
            // A rejected request field (e.g. max_tool_calls) is a request
            // shape bug, not a model that cannot search; do not hide it.
            if m.contains("unsupported parameter") {
                return false;
            }
            ["tool", "web_search", "google_search"].iter().any(|k| m.contains(k))
        }
        _ => false,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// Parsed JSON text from the model (not yet validated against the task).
    Json(Value),
    /// The provider declined (safety classifier, content filter, block).
    Refused(String),
    /// Output hit the token limit; content is incomplete.
    Truncated,
    /// Text that is not JSON despite the schema.
    NotJson(String),
}

/// A provider reply with billed usage.
#[derive(Debug, Clone, PartialEq)]
pub struct Reply {
    pub outcome: Outcome,
    /// Billing categories; `output` includes reasoning tokens.
    pub usage: Usage,
    pub reasoning_tokens: u64,
    /// Empty for requests without search.
    pub web: WebEvidence,
}

#[derive(Debug, thiserror::Error)]
pub enum AiError {
    /// The request never reached the provider (no charge possible).
    #[error("could not reach provider: {0}")]
    NotSent(String),
    /// The request may have been processed but the outcome is unknown
    /// (timeout, connection dropped mid-response). Treat as possibly charged.
    #[error("provider did not answer in time: {0}")]
    Unknown(String),
    #[error("provider returned {status}: {message}")]
    Status { status: u16, message: String },
    #[error("unexpected provider response: {0}")]
    Malformed(String),
    #[error("provider response exceeded {MAX_RESPONSE_BYTES} bytes")]
    TooLarge,
    #[error("invalid model id")]
    InvalidModel,
    /// Credentials could not be obtained (ChatGPT sign-in); nothing was sent.
    #[error("{0}")]
    Auth(#[from] chatgpt::AuthError),
    /// The ChatGPT plan (or this app's weekly cap) is used up for now.
    #[error("ChatGPT plan usage limit reached: {0}")]
    PlanLimit(String),
    /// The account has no credit (OpenAI) or allowance (Mistral) left; the message says which
    /// and where to add more. Retrying cannot help.
    #[error("{0}")]
    NoCredit(String),
    /// The feature is not available with this kind of credential.
    #[error("{0}")]
    Unsupported(&'static str),
}

/// `message` followed by what to do once more credit is available ("resume", "check again").
pub(crate) fn then(message: &str, next: &str) -> String {
    match message.strip_suffix('.') {
        Some(_) => {
            let mut chars = next.chars();
            let upper: String = chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default();
            format!("{message} {upper}.")
        }
        None => format!("{message}, {next}."),
    }
}

impl AiError {
    /// Whether the provider may have billed this request.
    pub fn possibly_charged(&self) -> bool {
        matches!(self, AiError::Unknown(_) | AiError::Malformed(_) | AiError::TooLarge)
    }

    fn retryable(&self) -> bool {
        match self {
            AiError::NotSent(_) => true,
            AiError::Auth(chatgpt::AuthError::Network(_)) => true,
            AiError::Status { status, .. } => matches!(status, 408 | 409 | 429 | 500 | 502 | 503 | 504 | 529),
            _ => false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct RetryPolicy {
    pub max_attempts: u32,
    pub initial_backoff: Duration,
    pub max_backoff: Duration,
    pub timeout: Duration,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_attempts: 3,
            initial_backoff: Duration::from_secs(2),
            max_backoff: Duration::from_secs(60),
            timeout: Duration::from_secs(300),
        }
    }
}

impl RetryPolicy {
    /// The default policy; self-hosted models are slow, so they get 15 minutes per request.
    pub fn for_provider(p: Provider) -> Self {
        let mut policy = Self::default();
        if p == Provider::OpenaiCompatible {
            policy.timeout = Duration::from_secs(900);
        }
        policy
    }
}

#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    endpoint: Endpoint,
    policy: RetryPolicy,
    /// Name of the self-hosted server, for the usage ledger.
    server_name: Option<String>,
    /// Set once the model rejected a reasoning effort, so later requests
    /// do not repeat the failed attempt.
    no_reasoning_effort: Arc<std::sync::atomic::AtomicBool>,
    /// Mistral: index into [`MISTRAL_EFFORTS`] of the least-thinking level this model accepted.
    mistral_effort: Arc<std::sync::atomic::AtomicUsize>,
    /// Set once a Chat Completions server rejected `json_schema` output.
    no_json_schema: Arc<std::sync::atomic::AtomicBool>,
}

/// Strict model id check for ids that may go into a URL path (Gemini puts them there); allows
/// only safe characters.
pub(crate) fn valid_model(model: &str) -> bool {
    !model.is_empty()
        && model.len() <= 128
        && model.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_'))
}

/// Whether `model` is a valid id for `provider`. Chat Completions providers (Mistral and
/// self-hosted servers) send the id only in the JSON body, so ids such as `qwen3:14b` (Ollama)
/// or `meta-llama/Llama-3.1-8B-Instruct` (vLLM) are fine there: any printable text without
/// whitespace, up to 256 characters. The other providers keep the strict rule.
pub fn valid_model_for(provider: Provider, model: &str) -> bool {
    match provider {
        Provider::Mistral | Provider::OpenaiCompatible => {
            !model.is_empty() && model.len() <= 256 && model.chars().all(|c| !c.is_whitespace() && !c.is_control())
        }
        Provider::Openai | Provider::Anthropic | Provider::Gemini => valid_model(model),
    }
}

impl Client {
    pub fn new(endpoint: Endpoint, policy: RetryPolicy) -> Result<Self, AiError> {
        let http = reqwest::Client::builder()
            .user_agent(concat!("Juttusihti/", env!("CARGO_PKG_VERSION")))
            .timeout(policy.timeout)
            .connect_timeout(Duration::from_secs(15))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| AiError::NotSent(e.to_string()))?;
        Ok(Self {
            http,
            endpoint,
            policy,
            server_name: None,
            no_reasoning_effort: Default::default(),
            mistral_effort: Default::default(),
            no_json_schema: Default::default(),
        })
    }

    /// Names the self-hosted server this client talks to, so the usage ledger can record it.
    pub fn with_server_name(mut self, name: Option<String>) -> Self {
        self.server_name = name;
        self
    }

    /// The self-hosted server's name, if this client talks to one.
    pub fn server_name(&self) -> Option<&str> {
        self.server_name.as_deref()
    }

    pub fn provider(&self) -> Provider {
        self.endpoint.provider
    }

    pub fn billing(&self) -> Billing {
        self.endpoint.billing()
    }

    /// A failed request in words for the user. For a self-hosted server, "nothing answered"
    /// and "model not loaded" replace the raw error ([`server_address::failure_message`]).
    pub fn describe_error(&self, model: &str, e: &AiError) -> String {
        match self.endpoint.provider {
            Provider::OpenaiCompatible => server_address::failure_message(&self.endpoint.base_url, model, e),
            _ => None,
        }
        .unwrap_or_else(|| e.to_string())
    }

    /// Sends a structured-output request, retrying transient failures.
    pub async fn complete(&self, req: &Request) -> Result<Reply, AiError> {
        if !valid_model_for(self.endpoint.provider, &req.model) {
            return Err(AiError::InvalidModel);
        }
        use std::sync::atomic::Ordering;
        let (url, mut body) = providers::completion(&self.endpoint, req);
        if self.no_reasoning_effort.load(Ordering::Relaxed) {
            providers::strip_effort(&mut body);
        }
        // Chat Completions only: a Mistral search goes to the Conversations API, which has no
        // JSON-object fallback without losing the search.
        let chat = url.ends_with("/v1/chat/completions");
        if chat && self.no_json_schema.load(Ordering::Relaxed) {
            body = chat_completions::body(req, false);
        }
        let mistral = self.endpoint.provider == Provider::Mistral;
        // The level this request sent; parallel requests share what they learn.
        let mut level = self.mistral_effort.load(Ordering::Relaxed);
        if mistral {
            set_mistral_effort(&mut body, level);
        }
        let mut sent = self.post_with_retries(&url, &body, None).await;
        // Mistral reasoning models think at "high" unless told otherwise, and the thinking uses up
        // the reply length: ask for the least each model accepts (Small 4: "none", Large 4: "low").
        // Each rejection moves this request to a later level, so this ends after at most two retries.
        while mistral && matches!(sent, Err(AiError::Status { status: 400 | 422, .. })) {
            let rejected = match &sent {
                Err(AiError::Status { status: 400 | 422, message })
                    if level < MISTRAL_EFFORTS.len() && {
                        let m = message.to_ascii_lowercase();
                        m.contains("reasoning") || m.contains("effort")
                    } =>
                {
                    tracing::info!(model = %req.model, %message, "Mistral model rejected the reasoning effort; trying the next level");
                    true
                }
                _ => false,
            };
            if !rejected {
                break;
            }
            // Step down from the level this request sent. Requests turned down together all land on
            // the same next level, not one level further each.
            level = self.mistral_effort.fetch_max(level + 1, Ordering::Relaxed).max(level + 1);
            set_mistral_effort(&mut body, level);
            sent = self.post_with_retries(&url, &body, None).await;
        }
        let json = match sent {
            // Some servers do not support `json_schema` output; ask for a JSON object instead.
            Err(AiError::Status { status: 400 | 422, message })
                if chat && body["response_format"]["type"] == "json_schema" && {
                    let m = message.to_ascii_lowercase();
                    m.contains("response_format") || m.contains("json_schema") || m.contains("schema")
                } =>
            {
                tracing::info!(model = %req.model, %message, "server rejected json_schema output; retrying with a JSON object");
                self.no_json_schema.store(true, Ordering::Relaxed);
                body = chat_completions::body(req, false);
                if mistral {
                    set_mistral_effort(&mut body, level);
                }
                self.post_with_retries(&url, &body, None).await?
            }
            // Not every model accepts every effort level; a rejected request is not billed.
            Err(AiError::Status { status: 400, message })
                if providers::has_effort(&body) && {
                    let m = message.to_ascii_lowercase();
                    m.contains("reasoning") || m.contains("effort")
                } =>
            {
                tracing::info!(model = %req.model, %message, "model rejected the reasoning effort; retrying without it");
                self.no_reasoning_effort.store(true, Ordering::Relaxed);
                providers::strip_effort(&mut body);
                self.post_with_retries(&url, &body, None).await?
            }
            other => other?,
        };
        providers::parse_completion(self.endpoint.provider, &json)
    }

    /// Counts input tokens for a request with the provider's own counter.
    /// This sends the request content to the provider: only call it after
    /// the user consented to that.
    pub async fn count_tokens(&self, req: &Request) -> Result<u64, AiError> {
        if !valid_model_for(self.endpoint.provider, &req.model) {
            return Err(AiError::InvalidModel);
        }
        if self.billing() == Billing::ChatGptPlan {
            return Err(AiError::Unsupported("token counting is not available with a ChatGPT plan"));
        }
        let (url, body) = providers::count_tokens(&self.endpoint, req);
        let json = self.post_with_retries(&url, &body, None).await?;
        providers::parse_count(self.endpoint.provider, &json)
    }

    /// Sends a Decisions API request ([`decisions::request`]), retrying
    /// transient failures. Needs OpenAI with an API key.
    pub async fn decide(&self, body: &Value, timeout: Duration) -> Result<Value, AiError> {
        if !body["model"].as_str().is_some_and(valid_model) {
            return Err(AiError::InvalidModel);
        }
        if self.endpoint.provider != Provider::Openai || self.billing() != Billing::ApiKey {
            return Err(AiError::Unsupported("the Decisions API needs an OpenAI API key"));
        }
        let url = format!("{}/v1/decisions", self.endpoint.base_url.trim_end_matches('/'));
        self.post_with_retries(&url, body, Some(timeout)).await
    }

    /// Lists the models this endpoint offers (one attempt per page, 10 s each, so Test
    /// connection stays quick). ChatGPT plan models come from `chatgpt::plan::models()` instead.
    pub async fn list_models(&self) -> Result<Vec<models::ModelInfo>, AiError> {
        if matches!(self.endpoint.auth, Auth::ChatGpt(_)) {
            return Err(AiError::Unsupported("a ChatGPT plan has a fixed model list"));
        }
        let provider = self.endpoint.provider;
        let base = self.endpoint.base_url.trim_end_matches('/');
        let mut out: Vec<models::ModelInfo> = Vec::new();
        let mut token: Option<String> = None;
        for _ in 0..models::MAX_PAGES {
            let url = models::page_url(provider, base, token.as_deref());
            let json = self.send_once(&url, None, Some(models::TIMEOUT)).await.map_err(|(e, _)| e)?;
            let (page, next) = models::parse(provider, &json);
            out.extend(page);
            match next {
                Some(t) if token.as_deref() != Some(&t) => token = Some(t),
                _ => break,
            }
        }
        let mut seen = std::collections::HashSet::new();
        out.retain(|m| seen.insert(m.id.clone()));
        Ok(out)
    }

    /// `timeout` overrides the client's for this request.
    async fn post_with_retries(&self, url: &str, body: &Value, timeout: Option<Duration>) -> Result<Value, AiError> {
        let mut attempt = 0;
        let mut reauthorized = false;
        loop {
            attempt += 1;
            match self.send_once(url, Some(body), timeout).await {
                Ok(v) => return Ok(v),
                // A plan access token can be revoked or expire early: refresh once.
                Err((AiError::Status { status: 401, .. }, _))
                    if !reauthorized && matches!(self.endpoint.auth, Auth::ChatGpt(_)) =>
                {
                    if let Auth::ChatGpt(s) = &self.endpoint.auth {
                        s.expire_access_token().await;
                    }
                    reauthorized = true;
                    attempt -= 1;
                }
                Err((e, retry_after)) if e.retryable() && attempt < self.policy.max_attempts => {
                    let backoff = self.policy.initial_backoff * 2u32.pow(attempt - 1);
                    let wait = retry_after.unwrap_or(backoff).min(self.policy.max_backoff);
                    tracing::debug!(attempt, ?wait, error = %e, "retrying provider request");
                    tokio::time::sleep(wait).await;
                }
                Err((e, _)) => return Err(e),
            }
        }
    }

    /// One request: a POST with a JSON body, or a GET when `body` is `None`. Shared by every
    /// request so auth headers, the size cap and error mapping are the same.
    async fn send_once(
        &self,
        url: &str,
        body: Option<&Value>,
        timeout: Option<Duration>,
    ) -> Result<Value, (AiError, Option<Duration>)> {
        let token = match &self.endpoint.auth {
            Auth::ApiKey(k) => Some(k.clone()),
            Auth::ChatGpt(s) => Some(s.access_token().await.map_err(|e| (AiError::Auth(e), None))?),
            Auth::Server { key, .. } => key.clone().filter(|k| !k.is_empty()),
        };
        let mut req = match body {
            Some(_) => self.http.post(url).header(reqwest::header::CONTENT_TYPE, "application/json"),
            None => self.http.get(url),
        };
        for (k, v) in providers::auth_headers(self.endpoint.provider, token.as_deref()) {
            req = req.header(k, v);
        }
        if let Some(t) = timeout {
            req = req.timeout(t);
        }
        if let Some(b) = body {
            req = req.body(b.to_string());
        }
        let mut resp = req.send().await.map_err(|e| {
            let err = if e.is_connect() || e.is_builder() {
                AiError::NotSent(e.to_string())
            } else {
                AiError::Unknown(e.to_string())
            };
            (err, None)
        })?;
        let status = resp.status();
        let retry_after = resp
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<u64>().ok())
            .map(Duration::from_secs);
        let mut bytes = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(|e| (AiError::Unknown(e.to_string()), None))? {
            if bytes.len() + chunk.len() > MAX_RESPONSE_BYTES {
                return Err((AiError::TooLarge, None));
            }
            bytes.extend_from_slice(&chunk);
        }
        if status != StatusCode::OK {
            if providers::is_plan_limit(&bytes) {
                return Err((AiError::PlanLimit(providers::error_message(&bytes)), None));
            }
            if self.endpoint.provider == Provider::Mistral && status == StatusCode::PAYMENT_REQUIRED {
                return Err((AiError::NoCredit(MISTRAL_NO_CREDIT.into()), None));
            }
            if self.endpoint.provider == Provider::Gemini
                && status == StatusCode::TOO_MANY_REQUESTS
                && providers::is_gemini_quota_used_up(&bytes)
            {
                tracing::info!(message = %providers::error_message(&bytes), "Gemini API key quota used up");
                return Err((AiError::NoCredit(GEMINI_NO_QUOTA.into()), None));
            }
            if self.endpoint.provider == Provider::Openai
                && status == StatusCode::TOO_MANY_REQUESTS
                && providers::is_no_credit(&bytes)
            {
                tracing::info!(message = %providers::error_message(&bytes), "OpenAI API account has no credit");
                return Err((AiError::NoCredit(NO_CREDIT.into()), None));
            }
            return Err((
                AiError::Status { status: status.as_u16(), message: providers::error_message(&bytes) },
                retry_after,
            ));
        }
        if body.is_some_and(|b| b["stream"] == true) {
            return providers::final_response_from_stream(&bytes).map_err(|e| (e, None));
        }
        serde_json::from_slice(&bytes).map_err(|e| (AiError::Malformed(e.to_string()), None))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_ids_are_restricted() {
        assert!(valid_model("claude-haiku-5-5"));
        assert!(valid_model("gemini-3.8-flash"));
        assert!(!valid_model("../../v1/files"));
        assert!(!valid_model("model:generateContent?x"));
        assert!(!valid_model(""));
    }

    #[test]
    fn body_only_providers_accept_server_model_ids() {
        for p in [Provider::OpenaiCompatible, Provider::Mistral] {
            assert!(valid_model_for(p, "qwen3:14b"));
            assert!(valid_model_for(p, "meta-llama/Llama-3.1-8B-Instruct"));
            assert!(valid_model_for(p, "/models/llama.gguf"));
            assert!(!valid_model_for(p, "two words"));
            assert!(!valid_model_for(p, "a\nb"));
            assert!(!valid_model_for(p, ""));
            assert!(!valid_model_for(p, &"x".repeat(257)));
        }
        for p in [Provider::Gemini, Provider::Openai, Provider::Anthropic] {
            assert!(!valid_model_for(p, "model:generateContent?x"));
            assert!(!valid_model_for(p, "../x"));
            assert!(!valid_model_for(p, "qwen3:14b"));
        }
    }

    #[test]
    fn no_credit_messages_say_what_to_do_next() {
        assert_eq!(
            then(NO_CREDIT, "then resume"),
            "Your OpenAI API account has no credit left. Add credit at https://platform.openai.com/settings/organization/billing/, then resume."
        );
        assert_eq!(then("Allowance used up.", "then resume"), "Allowance used up. Then resume.");
        assert_eq!(AiError::NoCredit(MISTRAL_NO_CREDIT.into()).to_string(), MISTRAL_NO_CREDIT);
    }

    #[test]
    fn own_server_endpoint_bills_own_server() {
        assert_eq!(Endpoint::server("http://h".into(), None, true).billing(), Billing::OwnServer);
        assert_eq!(Endpoint::server("http://h".into(), Some("k".into()), false).billing(), Billing::ApiKey);
        assert!(!format!("{:?}", Endpoint::server("http://h".into(), Some("sekret".into()), true)).contains("sekret"));
    }

    #[test]
    fn server_retry_policy_waits_fifteen_minutes() {
        assert_eq!(RetryPolicy::for_provider(Provider::OpenaiCompatible).timeout, Duration::from_secs(900));
        assert_eq!(RetryPolicy::for_provider(Provider::Mistral).timeout, RetryPolicy::default().timeout);
    }

    #[test]
    fn endpoint_debug_hides_key() {
        let e = Endpoint::official(Provider::Openai, "sk-secret".into());
        assert!(!format!("{e:?}").contains("sk-secret"));
    }
}
