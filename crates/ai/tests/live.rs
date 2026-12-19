//! Opt-in live API tests. They are ignored by default and never run in
//! normal test runs. Each sends one tiny request (a single made-up headline)
//! and costs a fraction of a cent.
//!
//! Run one provider:
//!   JUTTUSIHTI_LIVE_ANTHROPIC_KEY=... cargo test -p juttusihti-ai --test live -- --ignored anthropic
//!   JUTTUSIHTI_LIVE_OPENAI_KEY=...    cargo test -p juttusihti-ai --test live -- --ignored openai
//!   JUTTUSIHTI_LIVE_GEMINI_KEY=...    cargo test -p juttusihti-ai --test live -- --ignored gemini
//! Optional JUTTUSIHTI_LIVE_MODEL overrides the model.
//!
//! Mistral and self-hosted servers also list their models first:
//!   MISTRAL_API_KEY=...               cargo test -p juttusihti-ai --test live -- --ignored mistral_live
//!   JUTTUSIHTI_SERVER_URL=http://192.168.1.50:11434 cargo test -p juttusihti-ai --test live -- --ignored server_live
//! A server may also set JUTTUSIHTI_SERVER_KEY and JUTTUSIHTI_SERVER_MODEL (default: its first model).

use std::collections::BTreeSet;

use juttusihti_ai::prompts::{extraction_request, validate_extraction};
use juttusihti_ai::{Client, Endpoint, Outcome, RetryPolicy};
use juttusihti_core::analysis::{ArticleRecord, Task};
use juttusihti_core::pricing::Provider;

fn record() -> ArticleRecord {
    ArticleRecord {
        id: 1,
        feed_id: 1,
        effective_at: 0,
        title: "Helsinki city council approves new tram line to Malmi".into(),
        body: "The council voted 45 to 20 on Tuesday.".into(),
        truncated: false,
        content_hash: String::new(),
        dedup_key: String::new(),
    }
}

async fn live(provider: Provider, env: &str, default_model: &str) {
    let Ok(key) = std::env::var(env) else {
        eprintln!("{env} not set; skipping");
        return;
    };
    let model = std::env::var("JUTTUSIHTI_LIVE_MODEL").unwrap_or_else(|_| default_model.into());
    let client = Client::new(Endpoint::official(provider, key), RetryPolicy::default()).unwrap();
    let tasks: BTreeSet<Task> = [Task::Labels, Task::Entities].into_iter().collect();
    let rec = record();
    let req = extraction_request(&model, &tasks, &[&rec], &[], None, 1_024);

    let counted = client.count_tokens(&req).await.expect("token counting");
    let local = juttusihti_core::estimate::approx_tokens(&req.system)
        + juttusihti_core::estimate::approx_tokens(&req.user)
        + juttusihti_core::estimate::approx_tokens(&req.schema.to_string());
    eprintln!("{provider:?} {model}: provider count {counted}, local estimate {local}");
    assert!(counted > 0);

    let reply = client.complete(&req).await.expect("completion");
    eprintln!("usage {:?}, reasoning {}", reply.usage, reply.reasoning_tokens);
    match reply.outcome {
        Outcome::Json(v) => {
            let items = validate_extraction(&v, &[&rec], &tasks).expect("valid output");
            eprintln!("{items:?}");
            assert_eq!(items.len(), 1);
        }
        other => panic!("unexpected outcome {other:?}"),
    }
}

#[tokio::test]
#[ignore = "calls the real Anthropic API; needs JUTTUSIHTI_LIVE_ANTHROPIC_KEY"]
async fn anthropic() {
    live(Provider::Anthropic, "JUTTUSIHTI_LIVE_ANTHROPIC_KEY", "claude-haiku-5-5").await;
}

#[tokio::test]
#[ignore = "calls the real OpenAI API; needs JUTTUSIHTI_LIVE_OPENAI_KEY"]
async fn openai() {
    live(Provider::Openai, "JUTTUSIHTI_LIVE_OPENAI_KEY", "gpt-6-luna").await;
}

#[tokio::test]
#[ignore = "calls the real Gemini API; needs JUTTUSIHTI_LIVE_GEMINI_KEY"]
async fn gemini() {
    live(Provider::Gemini, "JUTTUSIHTI_LIVE_GEMINI_KEY", "gemini-3.8-flash").await;
}

/// List the models, then run one tiny extraction on `model` (or the first listed).
async fn list_and_complete(client: Client, model: Option<String>) {
    let models = client.list_models().await.expect("model list");
    eprintln!("{} models listed", models.len());
    assert!(!models.is_empty(), "the model list is empty");
    let model = model.unwrap_or_else(|| models[0].id.clone());
    let tasks: BTreeSet<Task> = [Task::Labels].into_iter().collect();
    let rec = record();
    let req = extraction_request(&model, &tasks, &[&rec], &[], None, 1_024);
    let reply = client.complete(&req).await.expect("completion");
    eprintln!("{model}: usage {:?}", reply.usage);
    match reply.outcome {
        Outcome::Json(v) => {
            let items = validate_extraction(&v, &[&rec], &tasks).expect("valid output");
            assert_eq!(items.len(), 1);
        }
        other => panic!("unexpected outcome {other:?}"),
    }
}

#[tokio::test]
#[ignore = "calls the real Mistral API; needs MISTRAL_API_KEY"]
async fn mistral_live() {
    let Ok(key) = std::env::var("MISTRAL_API_KEY") else {
        eprintln!("MISTRAL_API_KEY not set; skipping");
        return;
    };
    let model = std::env::var("JUTTUSIHTI_LIVE_MODEL").unwrap_or_else(|_| "mistral-small-4-0-26-03".into());
    let client = Client::new(Endpoint::official(Provider::Mistral, key), RetryPolicy::default()).unwrap();
    list_and_complete(client, Some(model)).await;
}

#[tokio::test]
#[ignore = "calls your own OpenAI-compatible server; needs JUTTUSIHTI_SERVER_URL"]
async fn server_live() {
    let Ok(url) = std::env::var("JUTTUSIHTI_SERVER_URL") else {
        eprintln!("JUTTUSIHTI_SERVER_URL not set; skipping");
        return;
    };
    let key = std::env::var("JUTTUSIHTI_SERVER_KEY").ok().filter(|k| !k.is_empty());
    let model = std::env::var("JUTTUSIHTI_SERVER_MODEL").ok().filter(|m| !m.is_empty());
    let url = juttusihti_ai::server_address::normalize(&url).expect("valid server address");
    let reach = juttusihti_ai::server_address::check(&url).await.expect("address allowed");
    let client = Client::new(Endpoint::server(url, key, reach.home), RetryPolicy::default()).unwrap();
    list_and_complete(client, model).await;
}
