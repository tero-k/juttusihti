//! End-to-end runs against a scripted local server that imitates the
//! OpenAI, Anthropic and Gemini wire formats, and OpenAI's Sign in with
//! ChatGPT endpoints. No real provider is contacted and nothing here costs
//! money.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use juttusihti_ai::chatgpt::{AuthError, PendingSignIn, Registration, Servers, Session};
use juttusihti_ai::{AiError, Approval, Auth, Client, Control, Endpoint, Progress, RetryPolicy, RunError, Runner};
use juttusihti_core::analysis::{AnalysisConfig, ClickbaitCheck, Depth, Task, WriteIn};
use juttusihti_core::budget::Limits;
use juttusihti_core::estimate::estimate;
use juttusihti_core::pricing::{Billing, Catalog, Provider};
use juttusihti_core::search::SearchQuery;
use juttusihti_core::store::Store;
use juttusihti_core::{NewArticle, NewFeed, SessionStatus, Status};
use serde_json::{Value, json};

mod common;
use common::{Mock, MockReply, Recorded, mock};

const API_KEY: &str = "test-key-123";

/// Every provider's wire format; Mistral and servers share Chat Completions.
const WIRE_FORMATS: [Provider; 5] =
    [Provider::Anthropic, Provider::Openai, Provider::Gemini, Provider::Mistral, Provider::OpenaiCompatible];

/// Providers with their own token counter (Chat Completions has none).
const COUNTING: [Provider; 3] = [Provider::Anthropic, Provider::Openai, Provider::Gemini];

// ---- provider envelopes --------------------------------------------------------------

fn user_text(provider: Provider, body: &Value) -> String {
    match provider {
        Provider::Anthropic => body["messages"][0]["content"].as_str(),
        // The last input item: after the system message with an API key,
        // the only item on a ChatGPT plan (system text is in `instructions`).
        Provider::Openai => body["input"].as_array().and_then(|a| a.last()).and_then(|m| m["content"].as_str()),
        Provider::Gemini => body["contents"][0]["parts"][0]["text"].as_str(),
        Provider::Mistral | Provider::OpenaiCompatible => body["messages"][1]["content"].as_str(),
    }
    .unwrap_or_default()
    .to_string()
}

/// The articles in a request's data block; merging partial answers sends them
/// beside the partials.
fn articles_in(text: &str) -> Vec<Value> {
    let start = text.find("<articles>\n").map(|i| i + "<articles>\n".len()).unwrap_or(0);
    let end = text.rfind("\n</articles>").unwrap_or(text.len());
    let data = serde_json::from_str::<Value>(&text[start..end]).unwrap_or_default();
    data.as_array().or(data["articles"].as_array()).cloned().unwrap_or_default()
}

fn envelope(provider: Provider, payload: &Value, input: u64, output: u64) -> Value {
    let text = payload.to_string();
    match provider {
        Provider::Anthropic => json!({
            "content": [{"type": "text", "text": text}], "stop_reason": "end_turn",
            "usage": {"input_tokens": input, "output_tokens": output, "cache_read_input_tokens": 0, "cache_creation_input_tokens": 0}
        }),
        Provider::Openai => json!({
            "status": "completed",
            "output": [{"type": "message", "content": [{"type": "output_text", "text": text}]}],
            "usage": {"input_tokens": input, "output_tokens": output, "output_tokens_details": {"reasoning_tokens": output / 2}}
        }),
        Provider::Gemini => json!({
            "candidates": [{"content": {"parts": [{"text": text}]}, "finishReason": "STOP"}],
            "usageMetadata": {"promptTokenCount": input, "candidatesTokenCount": output, "thoughtsTokenCount": 0}
        }),
        Provider::Mistral | Provider::OpenaiCompatible => json!({
            "choices": [{"message": {"content": text}, "finish_reason": "stop"}],
            "usage": {"prompt_tokens": input, "completion_tokens": output}
        }),
    }
}

fn ok(body: Value) -> MockReply {
    MockReply { status: 200, body, delay: Duration::ZERO }
}

/// The properties of the output schema a request asks for.
fn schema_properties(provider: Provider, r: &Recorded) -> Value {
    match provider {
        Provider::Anthropic => r.body["output_config"]["format"]["schema"]["properties"].clone(),
        Provider::Openai => r.body["text"]["format"]["schema"]["properties"].clone(),
        Provider::Gemini => r.body["generationConfig"]["responseJsonSchema"]["properties"].clone(),
        Provider::Mistral | Provider::OpenaiCompatible => {
            r.body["response_format"]["json_schema"]["schema"]["properties"].clone()
        }
    }
}

/// A well-behaved fake model: answers whatever task the request asks for.
fn good_model(provider: Provider) -> impl Fn(&Recorded, usize) -> MockReply + Send + Sync {
    move |r, _| {
        let schema_kind = schema_properties(provider, r);
        let user = user_text(provider, &r.body);
        let items = articles_in(&user);
        let payload = if schema_kind.get("articles").is_some() {
            json!({"articles": items.iter().map(|a| {
                let title = a["title"].as_str().unwrap_or_default();
                let first = title.split_whitespace().next().unwrap_or("x");
                // A rewrite grounded in the article's own description.
                let text = a["text"].as_str().unwrap_or_default().trim_end_matches('.');
                json!({
                    "id": a["id"],
                    "labels": ["Politiikka"],
                    "entities": [{"name": first, "kind": "organization", "role": "subject", "evidence": first}],
                    "relevance": {"class": "relevant", "reason": "On topic."},
                    "headline": format!("{text} kertoo säästä"),
                })
            }).collect::<Vec<_>>()})
        } else if schema_kind.get("pairs").is_some() {
            json!({"pairs": items.iter().map(|p| json!({
                "a": p["a"]["id"], "b": p["b"]["id"], "relation": "follow_up", "evidence": "työttömyysturva", "confidence": 0.8
            })).collect::<Vec<_>>()})
        } else if schema_kind.get("answered").is_some() {
            json!({
                "answered": "yes", "answer": "Esitys muuttuu.", "open_points": [],
                "key_points": [{"text": "Esitys", "article_ids": [items[0]["id"]]}],
            })
        } else {
            let id = items.first().and_then(|a| a["id"].as_i64()).unwrap_or(0);
            json!({"summary": "Hallitus esitti muutoksia.", "key_points": [{"text": "Esitys", "article_ids": [id]}], "open_questions": []})
        };
        ok(envelope(provider, &payload, 1_000, 200))
    }
}

// ---- fixtures -----------------------------------------------------------------------

const OCT1: i64 = 1_790_812_800;
const DAY: i64 = 86_400;

fn model_for(p: Provider) -> &'static str {
    match p {
        Provider::Anthropic => "claude-haiku-5-5",
        Provider::Openai => "gpt-6-luna",
        Provider::Gemini => "gemini-3.8-flash",
        Provider::Mistral => "mistral-small-2603",
        Provider::OpenaiCompatible => "local-model",
    }
}

fn seed(n: usize) -> Arc<Mutex<Store>> {
    let mut s = Store::open_in_memory().unwrap();
    let f =
        s.add_feed(&NewFeed { url: "https://f.example/rss".into(), title: "F".into(), ..Default::default() }).unwrap();
    let mut entries: Vec<NewArticle> = (0..n)
        .map(|i| NewArticle {
            guid: format!("g{i}"),
            url: Some(format!("https://f.example/{i}")),
            title: format!("Uutinen {i} kertoo säästä"),
            summary: Some(format!("Kuvaus numero {i}.")),
            content: None,
            author: None,
            published_at: Some(OCT1 + i as i64 * 600),
            terms: vec![],
        })
        .collect();
    // Two articles that the local candidate generator pairs up.
    entries.push(NewArticle {
        guid: "p1".into(),
        url: Some("https://f.example/p1".into()),
        title: "Hallitus esittää muutoksia työttömyysturvaan".into(),
        summary: Some("Esitys koskee päivärahaa.".into()),
        content: None,
        author: None,
        published_at: Some(OCT1),
        terms: vec![],
    });
    entries.push(NewArticle {
        guid: "p2".into(),
        url: Some("https://f.example/p2".into()),
        title: "Hallituksen esitys työttömyysturvasta herättää kritiikkiä".into(),
        summary: Some("Oppositio arvostelee.".into()),
        content: None,
        author: None,
        published_at: Some(OCT1 + DAY),
        terms: vec![],
    });
    s.ingest(f, &entries).unwrap();
    Arc::new(Mutex::new(s))
}

fn config(provider: Provider, tasks: &[Task]) -> AnalysisConfig {
    AnalysisConfig {
        scope: SearchQuery { from: Some(OCT1 - DAY), to: Some(OCT1 + 30 * DAY), ..Default::default() },
        range_label: "test".into(),
        server: None,
        provider,
        model: model_for(provider).into(),
        depth: Depth::HeadlinesAndDescriptions,
        tasks: tasks.iter().copied().collect::<BTreeSet<_>>(),
        limits: Limits { max_tokens: Some(10_000_000), max_cost: Some(10_000_000), ..Default::default() },
        max_articles: 1_000,
        reuse_cached: true,
        use_batch: false,
        billing: Default::default(),
        relevance_criteria: Some("työttömyysturva".into()),
        clickbait: juttusihti_core::analysis::ClickbaitCheck::off(),
        parallel_requests: 4,
        question: None,
        write_in: None,
    }
}

fn session(db: &Arc<Mutex<Store>>, cfg: &AnalysisConfig) -> i64 {
    let mut s = db.lock().unwrap();
    let scope = s.analysis_scope(cfg).unwrap();
    let e = estimate(cfg, &scope, 0, &Catalog::builtin(), "2026-10-25".parse().unwrap());
    s.save_estimated_session(cfg, &scope.selected_ids, &e).unwrap()
}

fn fast() -> RetryPolicy {
    RetryPolicy {
        max_attempts: 3,
        initial_backoff: Duration::from_millis(5),
        max_backoff: Duration::from_millis(20),
        timeout: Duration::from_secs(10),
    }
}

fn runner(db: &Arc<Mutex<Store>>, provider: Provider, base: &str, control: Control) -> Runner {
    let client =
        Client::new(Endpoint { provider, base_url: base.into(), auth: Auth::ApiKey(API_KEY.into()) }, fast()).unwrap();
    Runner::new(db.clone(), client, Catalog::builtin(), control)
}

/// [`runner`], or for a home server one with a key of its own: free, the key
/// still goes in a header.
fn any_runner(db: &Arc<Mutex<Store>>, provider: Provider, base: &str) -> Runner {
    if provider != Provider::OpenaiCompatible {
        return runner(db, provider, base, Control::default());
    }
    let client = Client::new(Endpoint::server(base.into(), Some(API_KEY.into()), true), fast()).unwrap();
    Runner::new(db.clone(), client, Catalog::builtin(), Control::default())
}

const YES: Approval = Approval { consent_to_send: true };

fn ledger_rows(db: &Arc<Mutex<Store>>) -> Vec<(String, Option<i64>)> {
    let s = db.lock().unwrap();
    let mut stmt = s.conn().prepare("SELECT operation, cost_microunits FROM usage_ledger ORDER BY id").unwrap();
    stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(Result::unwrap).collect()
}

// ---- tests ---------------------------------------------------------------------------

#[tokio::test]
async fn full_run_on_every_provider() {
    for provider in WIRE_FORMATS {
        let db = seed(3);
        let mut cfg = config(provider, &[Task::Labels, Task::Entities, Task::Relevance, Task::Related, Task::Summary]);
        if provider == Provider::OpenaiCompatible {
            cfg.billing = Billing::OwnServer;
        }
        let sid = session(&db, &cfg);
        let m = mock(Arc::new(good_model(provider))).await;
        let run = any_runner(&db, provider, &m.base);
        let summary = run.run(sid, YES).await.unwrap();
        assert_eq!(summary.final_status, Some(SessionStatus::Completed), "{provider:?}");
        assert_eq!(m.count(), 3, "{provider:?}: extraction, related, summary");
        match provider {
            Provider::OpenaiCompatible => assert_eq!(summary.cost, Some(0), "a home server costs nothing"),
            _ => assert!(summary.cost.unwrap() > 0, "{provider:?} priced from the catalog"),
        }

        // Requests carry auth in headers, never the body; OpenAI is told not to store.
        for r in m.requests() {
            assert!(r.headers.to_lowercase().contains(&API_KEY.to_lowercase()), "{provider:?} auth header");
            assert!(!r.body.to_string().contains(API_KEY));
            match provider {
                Provider::Openai => assert_eq!(r.body["store"], false),
                Provider::Anthropic => assert!(r.headers.contains("anthropic-version: 2026-10-21")),
                Provider::Gemini => assert!(r.path.starts_with("/v1beta/models/gemini-3.8-flash:generateContent")),
                Provider::Mistral | Provider::OpenaiCompatible => assert_eq!(r.path, "/v1/chat/completions"),
            }
        }

        let s = db.lock().unwrap();
        let rec = s.session(sid).unwrap();
        assert_eq!(rec.status, SessionStatus::Completed);
        // AI labels are suggestions only.
        let ids = s.session_articles(sid).unwrap();
        let labels = s.article_labels(ids[0]).unwrap();
        assert_eq!(labels[0].label.name, "Politiikka");
        assert_eq!(labels[0].status, Status::Suggested);
        let rels = s.relationships(ids[ids.len() - 1]).unwrap();
        assert!(rels.iter().all(|r| r.status == Status::Suggested && r.origin == juttusihti_core::Origin::Ai));
        assert_eq!(rels.len(), 1, "{provider:?}");
        let ledger: i64 =
            s.conn().query_row("SELECT count(*) FROM usage_ledger WHERE session_id = ?1", [sid], |r| r.get(0)).unwrap();
        assert_eq!(ledger, 3);
        let summaries: i64 =
            s.conn().query_row("SELECT count(*) FROM ai_suggestions WHERE kind = 'summary'", [], |r| r.get(0)).unwrap();
        assert_eq!(summaries, 1);
        let counts = s.review_counts(sid).unwrap();
        assert_eq!(counts.flagged + counts.on_topic, 5, "{provider:?}: one relevance suggestion per distinct article");
        // 3 pairs among the similar "Uutinen N kertoo säästä" headlines + the government pair.
        assert!(counts.entities > 0 && counts.relationships == 4 && counts.has_summary, "{provider:?} {counts:?}");
    }
}

const QUESTION: &str = "Mitä työttömyysturvassa muuttuu?";

fn asking(provider: Provider, tasks: &[Task]) -> AnalysisConfig {
    AnalysisConfig { question: Some(QUESTION.into()), ..config(provider, tasks) }
}

fn is_answer_request(provider: Provider, r: &Recorded) -> bool {
    schema_properties(provider, r).get("answered").is_some()
}

fn answer_parts(db: &Arc<Mutex<Store>>) -> i64 {
    let s = db.lock().unwrap();
    s.conn().query_row("SELECT count(*) FROM ai_result_cache WHERE task = 'answer'", [], |r| r.get(0)).unwrap()
}

#[tokio::test]
async fn a_question_is_answered_on_every_provider() {
    for provider in WIRE_FORMATS {
        let db = seed(3);
        let mut cfg = asking(provider, &[]);
        if provider == Provider::OpenaiCompatible {
            cfg.billing = Billing::OwnServer;
        }
        let sid = session(&db, &cfg);
        let m = mock(Arc::new(good_model(provider))).await;
        let run = any_runner(&db, provider, &m.base);
        let summary = run.run(sid, YES).await.unwrap();
        assert_eq!(summary.final_status, Some(SessionStatus::Completed), "{provider:?}");
        assert_eq!((m.count(), summary.suggestions), (1, 1), "{provider:?}");
        let user = user_text(provider, &m.requests()[0].body);
        assert!(user.contains(QUESTION), "{provider:?}");
        for a in articles_in(&user) {
            assert_eq!(a["source"], "F");
            assert!(a["date"].as_str().unwrap().parse::<jiff::civil::Date>().is_ok(), "{a}");
        }
        let s = db.lock().unwrap();
        let answer = s.session_answer(sid).unwrap().unwrap();
        assert_eq!((&answer["question"], &answer["answered"]), (&json!(QUESTION), &json!("yes")));
        assert_eq!((&answer["articles_used"], &answer["articles_total"]), (&json!(5), &json!(5)));
        assert!(s.review_counts(sid).unwrap().has_answer);
    }
}

#[tokio::test]
async fn a_long_question_run_merges_and_resumes_by_group() {
    const P: Provider = Provider::Anthropic;
    let db = seed(88); // 90 distinct articles → groups of 40, 40 and 10
    let sid = session(&db, &asking(P, &[]));
    let good = good_model(P);
    let failing = mock(Arc::new(move |r: &Recorded, n: usize| {
        if articles_in(&user_text(P, &r.body)).len() == 10 {
            MockReply { status: 400, body: json!({"error": {"message": "bad request"}}), delay: Duration::ZERO }
        } else {
            good(r, n)
        }
    }))
    .await;
    let first = runner(&db, P, &failing.base, Control::default()).run(sid, YES).await.unwrap();
    assert_eq!(first.final_status, Some(SessionStatus::Failed));
    assert!(!first.stop_reason.unwrap().starts_with("Your question"), "a provider error keeps its own reason");
    assert_eq!((failing.count(), answer_parts(&db)), (3, 2));
    // Resumed three days later: finished parts do not depend on the day.
    let days_ago = "UPDATE analysis_sessions SET created_at = created_at - 259200;
                    UPDATE ai_result_cache SET created_at = created_at - 259200;";
    db.lock().unwrap().conn().execute_batch(days_ago).unwrap();

    let m = mock(Arc::new(good_model(P))).await;
    let second = runner(&db, P, &m.base, Control::default()).run(sid, YES).await.unwrap();
    assert_eq!(second.final_status, Some(SessionStatus::Completed));
    let sent: Vec<usize> = m.requests().iter().map(|r| articles_in(&user_text(P, &r.body)).len()).collect();
    assert_eq!(sent, [10, 3], "the missing group, then the merge with the three cited articles");
    for r in failing.requests().iter().chain(&m.requests()) {
        let user = user_text(P, &r.body);
        let (_, rest) = user.split_once("\nToday's date is ").expect("the group and merge requests give the date");
        assert!(rest[..10].parse::<jiff::civil::Date>().is_ok(), "{rest}");
    }
    let answer = db.lock().unwrap().session_answer(sid).unwrap().unwrap();
    assert_eq!((&answer["articles_used"], &answer["articles_total"]), (&json!(90), &json!(90)));
    let operations: Vec<String> = ledger_rows(&db).into_iter().map(|(op, _)| op).collect();
    assert_eq!(operations, ["answer_part", "answer_part", "answer_part", "answer"]);
}

#[tokio::test]
async fn an_article_updated_before_a_resume_does_not_repeat_finished_groups() {
    const P: Provider = Provider::Anthropic;
    let db = seed(88);
    let sid = session(&db, &asking(P, &[]));
    let good = good_model(P);
    let failing = mock(Arc::new(move |r: &Recorded, n: usize| {
        if articles_in(&user_text(P, &r.body)).len() == 10 {
            MockReply { status: 400, body: json!({"error": {"message": "bad request"}}), delay: Duration::ZERO }
        } else {
            good(r, n)
        }
    }))
    .await;
    runner(&db, P, &failing.base, Control::default()).run(sid, YES).await.unwrap();
    assert_eq!(answer_parts(&db), 2);

    // The publisher rewrites the oldest story, which makes it the newest.
    {
        let mut s = db.lock().unwrap();
        let feed = s.feeds().unwrap()[0].id;
        let updated = NewArticle {
            guid: "g0".into(),
            url: Some("https://f.example/0".into()),
            title: "Uutinen 0 kertoo säästä".into(),
            summary: Some("Päivitetty kuvaus.".into()),
            content: None,
            author: None,
            published_at: Some(OCT1 + 10 * DAY),
            terms: vec![],
        };
        assert_eq!(s.ingest(feed, &[updated]).unwrap().updated, 1);
    }

    let m = mock(Arc::new(good_model(P))).await;
    let second = runner(&db, P, &m.base, Control::default()).run(sid, YES).await.unwrap();
    assert_eq!(second.final_status, Some(SessionStatus::Completed));
    let sent: Vec<usize> = m.requests().iter().map(|r| articles_in(&user_text(P, &r.body)).len()).collect();
    assert_eq!(sent, [10, 3], "only the missing group and the merge");
}

/// A run of 90 articles whose written summary stopped with two of its three
/// groups done: the one with ten articles failed.
async fn half_a_summary() -> (Arc<Mutex<Store>>, i64) {
    const P: Provider = Provider::Anthropic;
    let db = seed(88);
    let sid = session(&db, &config(P, &[Task::Summary]));
    let good = good_model(P);
    let failing = mock(Arc::new(move |r: &Recorded, n: usize| {
        if articles_in(&user_text(P, &r.body)).len() == 10 {
            MockReply { status: 400, body: json!({"error": {"message": "bad request"}}), delay: Duration::ZERO }
        } else {
            good(r, n)
        }
    }))
    .await;
    let run = runner(&db, P, &failing.base, Control::default()).run(sid, YES).await.unwrap();
    assert_eq!((run.final_status, failing.count()), (Some(SessionStatus::Failed), 3));
    (db, sid)
}

#[tokio::test]
async fn a_stopped_summary_resumes_with_the_missing_group_and_the_merge() {
    const P: Provider = Provider::Anthropic;
    let (db, sid) = half_a_summary().await;
    // The publisher rewrites the oldest story, which makes it the newest.
    {
        let mut s = db.lock().unwrap();
        let feed = s.feeds().unwrap()[0].id;
        let updated = NewArticle {
            guid: "g0".into(),
            url: Some("https://f.example/0".into()),
            title: "Uutinen 0 kertoo säästä".into(),
            summary: Some("Päivitetty kuvaus.".into()),
            content: None,
            author: None,
            published_at: Some(OCT1 + 10 * DAY),
            terms: vec![],
        };
        assert_eq!(s.ingest(feed, &[updated]).unwrap().updated, 1);
    }
    let m = mock(Arc::new(good_model(P))).await;
    let run = runner(&db, P, &m.base, Control::default()).run(sid, YES).await.unwrap();
    assert_eq!((run.final_status, run.suggestions), (Some(SessionStatus::Completed), 1));
    let sent: Vec<Vec<Value>> = m.requests().iter().map(|r| articles_in(&user_text(P, &r.body))).collect();
    let sizes: Vec<usize> = sent.iter().map(Vec::len).collect();
    assert_eq!(sizes, [10, 3], "the missing group, then the merge of all three parts");
    assert_eq!(sent[0][0]["text"], "Päivitetty kuvaus.", "a group still reads newest first");
    let operations: Vec<String> = ledger_rows(&db).into_iter().map(|(op, _)| op).collect();
    assert_eq!(operations, ["summary_chunk", "summary_chunk", "summary_chunk", "summary"]);

    // Another run of the same articles makes its own summary.
    let other = session(&db, &config(P, &[Task::Summary]));
    runner(&db, P, &m.base, Control::default()).run(other, YES).await.unwrap();
    assert_eq!(m.count(), 2 + 4);
}

/// What a request says of the language to write in, if anything.
fn language_asked(r: &Recorded) -> Option<&'static str> {
    let user = user_text(Provider::Anthropic, &r.body);
    let (instructions, _) = user.split_once("<articles>").unwrap();
    ["Write every text field in English", "Write every text field in the language"]
        .into_iter()
        .find(|s| instructions.contains(s))
}

#[tokio::test]
async fn every_group_and_the_merge_write_in_the_chosen_language() {
    const P: Provider = Provider::Anthropic;
    let choices = [
        (None, None),
        (Some(WriteIn::English), Some("Write every text field in English")),
        (Some(WriteIn::Articles), Some("Write every text field in the language")),
    ];
    for (write_in, asked) in choices {
        let db = seed(48); // 50 distinct articles → groups of 40 and 10
        let sid = session(&db, &AnalysisConfig { write_in, ..asking(P, &[Task::Summary]) });
        let m = mock(Arc::new(good_model(P))).await;
        let run = runner(&db, P, &m.base, Control::default()).run(sid, YES).await.unwrap();
        assert_eq!(run.final_status, Some(SessionStatus::Completed));
        let said: Vec<_> = m.requests().iter().map(language_asked).collect();
        assert_eq!(said, [asked; 6], "two groups and a merge, for the answer and for the summary");
    }
}

#[tokio::test]
async fn a_merge_of_two_groups_is_told_how_many_articles_each_has() {
    const P: Provider = Provider::Anthropic;
    let db = seed(39); // 41 distinct articles → groups of 40 and 1
    // By id the group of 40 comes first; with the oldest story last by id, sorting by date turns them.
    for (write_in, oldest_first) in [(Some(WriteIn::Articles), false), (Some(WriteIn::Articles), true), (None, true)] {
        let sign = if oldest_first { "-" } else { "+" };
        let sql = format!("UPDATE articles SET effective_at = {} {sign} id * 3600", OCT1 + 10 * DAY);
        db.lock().unwrap().conn().execute_batch(&sql).unwrap();
        let sid = session(&db, &AnalysisConfig { write_in, ..asking(P, &[Task::Summary]) });
        let m = mock(Arc::new(good_model(P))).await;
        let run = runner(&db, P, &m.base, Control::default()).run(sid, YES).await.unwrap();
        assert_eq!((run.final_status, m.count()), (Some(SessionStatus::Completed), 6));
        let data = |r: &Recorded| -> Value {
            let user = user_text(P, &r.body);
            let (_, data) = user.split_once("<articles>\n").unwrap();
            serde_json::from_str(data.strip_suffix("\n</articles>").unwrap()).unwrap()
        };
        let counts = |parts: &Value| -> Vec<Option<u64>> {
            parts.as_array().unwrap().iter().map(|p| p["article_count"].as_u64()).collect()
        };
        let requests = m.requests();
        let answer = counts(&data(&requests[2])["partial_answers"]);
        let summary = counts(&data(&requests[5]));
        // The model cites one article of each group, which is not what is counted.
        match (write_in, oldest_first) {
            (None, _) => assert_eq!((answer, summary), (vec![None; 2], vec![None; 2])),
            (_, false) => assert_eq!((answer, summary), (vec![Some(40), Some(1)], vec![Some(40), Some(1)])),
            (_, true) => assert_eq!((answer, summary), (vec![Some(40), Some(1)], vec![Some(1), Some(40)])),
        }
    }
}

#[tokio::test]
async fn a_run_paused_before_the_language_choice_resumes_with_its_own_prompts() {
    const P: Provider = Provider::Anthropic;
    let (db, sid) = half_a_summary().await;
    // As an earlier version saved it.
    let sql = "UPDATE analysis_sessions SET config_json = json_remove(config_json, '$.write_in')";
    db.lock().unwrap().conn().execute_batch(sql).unwrap();
    assert!(db.lock().unwrap().session(sid).unwrap().config.get("write_in").is_none());
    let m = mock(Arc::new(good_model(P))).await;
    let run = runner(&db, P, &m.base, Control::default()).run(sid, YES).await.unwrap();
    assert_eq!(run.final_status, Some(SessionStatus::Completed));
    let sent: Vec<usize> = m.requests().iter().map(|r| articles_in(&user_text(P, &r.body)).len()).collect();
    assert_eq!(sent, [10, 3], "the missing group, then the merge with the two parts made before");
    assert!(m.requests().iter().all(|r| language_asked(r).is_none()));
}

/// The partial summaries in the last request, which merges them.
fn merged_parts(m: &Mock) -> Vec<Value> {
    articles_in(&user_text(Provider::Anthropic, &m.requests().last().unwrap().body))
}

#[tokio::test]
async fn an_article_deleted_before_a_resume_repeats_only_its_group() {
    const P: Provider = Provider::Anthropic;
    for (what, cfg) in [("summary", config(P, &[Task::Summary])), ("question", asking(P, &[]))] {
        let db = seed(88);
        let sid = session(&db, &cfg);
        let good = good_model(P);
        let failing = mock(Arc::new(move |r: &Recorded, n: usize| {
            if articles_in(&user_text(P, &r.body)).len() == 3 {
                MockReply { status: 400, body: json!({"error": {"message": "bad request"}}), delay: Duration::ZERO }
            } else {
                good(r, n)
            }
        }))
        .await;
        let run = runner(&db, P, &failing.base, Control::default()).run(sid, YES).await.unwrap();
        let all_but_the_merge = (Some(SessionStatus::Failed), 4);
        assert_eq!((run.final_status, failing.count()), all_but_the_merge, "{what}");

        // The first article stored is in the last group.
        db.lock().unwrap().conn().execute("DELETE FROM articles WHERE guid = 'g0'", []).unwrap();
        let m = mock(Arc::new(good_model(P))).await;
        let run = runner(&db, P, &m.base, Control::default()).run(sid, YES).await.unwrap();
        assert_eq!(run.final_status, Some(SessionStatus::Completed), "{what}");
        let sent: Vec<usize> = m.requests().iter().map(|r| articles_in(&user_text(P, &r.body)).len()).collect();
        assert_eq!(sent, [9, 3], "{what}: the group it was in, and the merge");
    }
}

#[tokio::test]
async fn a_run_that_cannot_be_prepared_can_still_be_resumed() {
    const P: Provider = Provider::Anthropic;
    let db = seed(3);
    let sid = session(&db, &config(P, &[Task::Labels]));
    let sql = "CREATE TRIGGER full BEFORE UPDATE OF estimate_json ON analysis_sessions
               BEGIN SELECT RAISE(ABORT, 'the disk is full'); END";
    db.lock().unwrap().conn().execute_batch(sql).unwrap();
    let m = mock(Arc::new(good_model(P))).await;
    let run = runner(&db, P, &m.base, Control::default()).run(sid, YES).await;
    assert!(run.unwrap_err().to_string().contains("the disk is full"));
    assert_eq!(m.count(), 0);
    let status = || db.lock().unwrap().session(sid).unwrap().status;
    assert_eq!(status(), SessionStatus::AwaitingApproval, "not running");

    db.lock().unwrap().conn().execute_batch("DROP TRIGGER full").unwrap();
    runner(&db, P, &m.base, Control::default()).run(sid, YES).await.unwrap();
    assert_eq!(status(), SessionStatus::Completed);
}

#[tokio::test]
async fn partial_summaries_are_merged_newest_first_with_their_dates() {
    const P: Provider = Provider::Anthropic;
    let db = seed(88);
    // As from a feed that lists its newest story first: later ids, older stories.
    let sql = format!("UPDATE articles SET effective_at = {} - id * 21600", OCT1 + 30 * DAY);
    db.lock().unwrap().conn().execute_batch(&sql).unwrap();
    let sid = session(&db, &config(P, &[Task::Summary]));
    let m = mock(Arc::new(good_model(P))).await;
    let run = runner(&db, P, &m.base, Control::default()).run(sid, YES).await.unwrap();
    assert_eq!((run.final_status, m.count()), (Some(SessionStatus::Completed), 4));

    let date = |id: i64| {
        let at = jiff::Timestamp::from_second(OCT1 + 30 * DAY - id * 21_600).unwrap();
        at.to_zoned_datetime(jiff::tz::TimeZone::system()).date().to_string()
    };
    let parts = merged_parts(&m);
    // The model cites the first article of each group, which is its newest.
    let cited: Vec<i64> = parts.iter().map(|p| p["key_points"][0]["article_ids"][0].as_i64().unwrap()).collect();
    assert_eq!(cited, [1, 11, 51]);
    let dates: Vec<(&Value, &Value)> = parts.iter().map(|p| (&p["from"], &p["to"])).collect();
    let expected = [(date(10), date(1)), (date(50), date(11)), (date(90), date(51))];
    for ((from, to), (oldest, newest)) in dates.into_iter().zip(expected) {
        assert_eq!((from, to), (&json!(oldest), &json!(newest)));
    }
}

#[tokio::test]
async fn unreadable_saved_summaries_stop_the_run_before_sending() {
    const P: Provider = Provider::Anthropic;
    let (db, sid) = half_a_summary().await;
    db.lock().unwrap().conn().execute_batch("ALTER TABLE ai_result_cache RENAME TO unreadable").unwrap();
    let m = mock(Arc::new(good_model(P))).await;
    let run = runner(&db, P, &m.base, Control::default()).run(sid, YES).await.unwrap();
    assert_eq!((run.final_status, m.count()), (Some(SessionStatus::Failed), 0));
    assert!(run.stop_reason.unwrap().starts_with("could not read the saved summary"));
}

#[tokio::test]
async fn a_damaged_part_is_asked_for_once_more_and_replaced() {
    const P: Provider = Provider::Anthropic;
    // Not JSON, not text, and JSON of another shape.
    for damaged in ["'not json'", "x'00'", "'{}'"] {
        let (db, sid) = half_a_summary().await;
        let damage = format!(
            "UPDATE ai_result_cache SET result_json = {damaged}
             WHERE cache_key = (SELECT cache_key FROM ai_result_cache WHERE task = 'summary_part' LIMIT 1)"
        );
        db.lock().unwrap().conn().execute_batch(&damage).unwrap();
        // The merge fails, so the run stops once more after its groups.
        let good = good_model(P);
        let failing = mock(Arc::new(move |r: &Recorded, n: usize| {
            if articles_in(&user_text(P, &r.body)).len() == 3 {
                MockReply { status: 400, body: json!({"error": {"message": "bad request"}}), delay: Duration::ZERO }
            } else {
                good(r, n)
            }
        }))
        .await;
        let run = runner(&db, P, &failing.base, Control::default()).run(sid, YES).await.unwrap();
        assert_eq!(run.final_status, Some(SessionStatus::Failed));
        let mut sent: Vec<usize> =
            failing.requests().iter().map(|r| articles_in(&user_text(P, &r.body)).len()).collect();
        sent.sort();
        assert_eq!(sent, [3, 10, 40], "{damaged}: the missing group, the damaged one and the merge");

        let m = mock(Arc::new(good_model(P))).await;
        let run = runner(&db, P, &m.base, Control::default()).run(sid, YES).await.unwrap();
        assert_eq!((run.final_status, m.count()), (Some(SessionStatus::Completed), 1), "{damaged}: only the merge");
    }
}

#[tokio::test]
async fn unreadable_saved_answers_stop_the_run_before_sending() {
    const P: Provider = Provider::Anthropic;
    let no_answers = "ALTER TABLE ai_suggestions RENAME COLUMN payload_json TO unreadable";
    let no_parts = "ALTER TABLE ai_result_cache RENAME TO unreadable";
    for (case, sql) in [("the answer", no_answers), ("a group's part", no_parts)] {
        let db = seed(88);
        let sid = session(&db, &asking(P, &[]));
        db.lock().unwrap().conn().execute_batch(sql).unwrap();
        let m = mock(Arc::new(good_model(P))).await;
        let run = runner(&db, P, &m.base, Control::default()).run(sid, YES).await.unwrap();
        assert_eq!((run.final_status, m.count()), (Some(SessionStatus::Failed), 0), "{case}");
        assert!(run.stop_reason.unwrap().starts_with("could not read the saved answer"), "{case}");
    }
}

/// A run of 90 articles that failed with its answer or its summary done and stored, but damaged:
/// after the answer the labels failed, and before the summary the question got no usable answer.
async fn damaged_result(kind: &'static str, damaged: &str) -> (Arc<Mutex<Store>>, i64) {
    const P: Provider = Provider::Anthropic;
    let db = seed(88);
    let task = if kind == "answer" { Task::Labels } else { Task::Summary };
    let sid = session(&db, &asking(P, &[task]));
    let good = good_model(P);
    let failing = mock(Arc::new(move |r: &Recorded, n: usize| match (kind, is_answer_request(P, r)) {
        ("answer", false) => {
            MockReply { status: 400, body: json!({"error": {"message": "bad request"}}), delay: Duration::ZERO }
        }
        ("summary", true) => ok(envelope(P, &json!({}), 1_000, 200)),
        _ => good(r, n),
    }))
    .await;
    let run = runner(&db, P, &failing.base, Control::default()).run(sid, YES).await.unwrap();
    assert_eq!(run.final_status, Some(SessionStatus::Failed), "{:?}", run.stop_reason);
    let sql = format!("UPDATE ai_suggestions SET payload_json = {damaged} WHERE kind = '{kind}'");
    assert_eq!(db.lock().unwrap().conn().execute(&sql, []).unwrap(), 1, "{kind}");
    (db, sid)
}

#[tokio::test]
async fn a_damaged_final_result_is_asked_for_once_more_and_replaced() {
    const P: Provider = Provider::Anthropic;
    for (kind, part) in [("answer", "answer_part"), ("summary", "summary_chunk")] {
        // Not JSON, not text, and JSON of another shape.
        for damaged in ["'not json'", "x'00'", "'{}'"] {
            let (db, sid) = damaged_result(kind, damaged).await;
            let before = ledger_rows(&db).len();
            let m = mock(Arc::new(good_model(P))).await;
            let run = runner(&db, P, &m.base, Control::default()).run(sid, YES).await.unwrap();
            assert_eq!(run.final_status, Some(SessionStatus::Completed), "{kind} {damaged}: {:?}", run.stop_reason);
            let asked: Vec<String> = ledger_rows(&db).drain(before..).map(|(op, _)| op).collect();
            let count = |op: &str| asked.iter().filter(|o| *o == op).count();
            assert_eq!((count(kind), count(part)), (1, 0), "{damaged}: only the merge, from the saved parts");
            let s = db.lock().unwrap();
            let stored = if kind == "answer" { s.session_answer(sid) } else { s.session_summary(sid) };
            assert!(stored.unwrap().unwrap()[kind].is_string(), "{kind} {damaged}");
        }
    }
}

#[tokio::test]
async fn an_unreadable_final_summary_stops_the_run_before_sending() {
    const P: Provider = Provider::Anthropic;
    let (db, sid) = half_a_summary().await;
    let m = mock(Arc::new(good_model(P))).await;
    runner(&db, P, &m.base, Control::default()).run(sid, YES).await.unwrap();
    // As if the run had stopped after its summary, with the summary now out of reach.
    let sql = "UPDATE analysis_sessions SET status = 'paused';
               ALTER TABLE ai_suggestions RENAME COLUMN payload_json TO unreadable";
    db.lock().unwrap().conn().execute_batch(sql).unwrap();
    let sent = m.count();
    let run = runner(&db, P, &m.base, Control::default()).run(sid, YES).await.unwrap();
    assert_eq!((run.final_status, m.count()), (Some(SessionStatus::Failed), sent));
    assert!(run.stop_reason.unwrap().starts_with("could not read the saved summary"));
}

#[tokio::test]
async fn a_group_without_a_usable_answer_is_disclosed() {
    const P: Provider = Provider::Anthropic;
    let db = seed(88);
    let sid = session(&db, &asking(P, &[]));
    let good = good_model(P);
    let m = mock(Arc::new(move |r: &Recorded, n: usize| {
        if articles_in(&user_text(P, &r.body)).len() == 10 {
            ok(envelope(P, &json!({}), 1_000, 200))
        } else {
            good(r, n)
        }
    }))
    .await;
    let run = runner(&db, P, &m.base, Control::default()).run(sid, YES).await.unwrap();
    assert_eq!(run.final_status, Some(SessionStatus::Completed));
    assert_eq!(m.count(), 5, "two groups, two tries of the third, and the merge");
    let answer = db.lock().unwrap().session_answer(sid).unwrap().unwrap();
    assert_eq!((&answer["articles_used"], &answer["articles_total"]), (&json!(80), &json!(90)));
}

#[tokio::test]
async fn an_uncited_answer_fails_the_run_but_keeps_the_rest() {
    const P: Provider = Provider::Anthropic;
    let db = seed(3);
    let sid = session(&db, &asking(P, &[Task::Labels]));
    let good = good_model(P);
    let uncited = mock(Arc::new(move |r: &Recorded, n: usize| {
        if is_answer_request(P, r) {
            let payload = json!({"answered": "yes", "answer": "Kyllä.", "key_points": [], "open_points": []});
            ok(envelope(P, &payload, 1_000, 200))
        } else {
            good(r, n)
        }
    }))
    .await;
    let first = runner(&db, P, &uncited.base, Control::default()).run(sid, YES).await.unwrap();
    assert_eq!(first.final_status, Some(SessionStatus::Failed));
    assert_eq!(
        first.stop_reason.as_deref(),
        Some("Your question could not be answered: the AI gave no usable answer.")
    );
    assert_eq!(uncited.count(), 3, "the question twice, then the labels");
    {
        let s = db.lock().unwrap();
        let ids = s.session_articles(sid).unwrap();
        assert_eq!(s.article_labels(ids[0]).unwrap()[0].label.name, "Politiikka");
        assert_eq!(s.session_answer(sid).unwrap(), None);
    }

    let m = mock(Arc::new(good_model(P))).await;
    let second = runner(&db, P, &m.base, Control::default()).run(sid, YES).await.unwrap();
    assert_eq!(second.final_status, Some(SessionStatus::Completed));
    assert_eq!(m.count(), 1, "only the question is asked again");
}

#[tokio::test]
async fn a_later_stop_keeps_why_the_question_has_no_answer() {
    const P: Provider = Provider::Anthropic;
    const UNANSWERED: &str = "Your question could not be answered: the AI gave no usable answer.";
    for end in [SessionStatus::Paused, SessionStatus::Failed, SessionStatus::Cancelled] {
        let db = seed(3);
        let mut cfg = asking(P, &[Task::Labels]);
        if end == SessionStatus::Paused {
            cfg.limits.max_calls = Some(2); // both tries of the question
        }
        let sid = session(&db, &cfg);
        let control = Control::default();
        let cancel = control.clone();
        let m = mock(Arc::new(move |r: &Recorded, _: usize| {
            if is_answer_request(P, r) {
                return ok(envelope(P, &json!({}), 1_000, 200));
            }
            if end == SessionStatus::Cancelled {
                cancel.cancel();
            }
            MockReply { status: 400, body: json!({"error": {"message": "bad request"}}), delay: Duration::ZERO }
        }))
        .await;
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let run = runner(&db, P, &m.base, control).with_progress(tx).run(sid, YES).await.unwrap();
        assert_eq!(run.final_status, Some(end));

        let mut events = Vec::new();
        while let Ok(p) = rx.try_recv() {
            events.push(p);
        }
        let told = events.iter().position(|p| *p == Progress::Note(UNANSWERED.into()));
        let labels = events
            .iter()
            .position(|p| matches!(p, Progress::Stage { name, .. } if name.starts_with("Labels")))
            .unwrap();
        assert!(told.is_some_and(|told| told < labels), "{end:?}: said when it happens, {events:?}");

        let stored = db.lock().unwrap().session(sid).unwrap().error;
        assert_eq!(run.stop_reason, stored);
        if end == SessionStatus::Cancelled {
            assert_eq!(stored, None);
            continue;
        }
        let reason = stored.unwrap();
        let later = reason.strip_prefix(&format!("{UNANSWERED} After that: ")).expect(&reason);
        let expected = if end == SessionStatus::Paused { "stopped before the next request" } else { "bad request" };
        assert!(later.contains(expected), "{end:?}: {later}");
    }
}

#[tokio::test]
async fn the_question_goes_first_and_limits_hold() {
    const P: Provider = Provider::Anthropic;
    let db = seed(3);
    let mut cfg = asking(P, &[Task::Labels]);
    cfg.limits.max_calls = Some(1);
    let sid = session(&db, &cfg);
    let m = mock(Arc::new(good_model(P))).await;
    let run = runner(&db, P, &m.base, Control::default()).run(sid, YES).await.unwrap();
    assert_eq!(run.final_status, Some(SessionStatus::Paused));
    let requests = m.requests();
    assert_eq!(requests.len(), 1);
    assert!(is_answer_request(P, &requests[0]));
    assert!(db.lock().unwrap().session_answer(sid).unwrap().is_some());
}

#[tokio::test]
async fn resumes_without_repeating_finished_batches() {
    let db = seed(30); // 32 distinct articles → 2 extraction batches
    let cfg = config(Provider::Anthropic, &[Task::Labels]);
    let sid = session(&db, &cfg);
    let good = good_model(Provider::Anthropic);
    // Batches are sent in parallel, so fail the second batch by its size, not arrival order.
    let failing = mock(Arc::new(move |r: &Recorded, n: usize| {
        if articles_in(&user_text(Provider::Anthropic, &r.body)).len() == 20 {
            good(r, n)
        } else {
            MockReply { status: 400, body: json!({"error": {"message": "bad request"}}), delay: Duration::ZERO }
        }
    }))
    .await;
    let first = runner(&db, Provider::Anthropic, &failing.base, Control::default()).run(sid, YES).await.unwrap();
    assert_eq!(first.final_status, Some(SessionStatus::Failed));
    assert_eq!(failing.count(), 2, "400 is not retried");

    let m = mock(Arc::new(good_model(Provider::Anthropic))).await;
    let second = runner(&db, Provider::Anthropic, &m.base, Control::default()).run(sid, YES).await.unwrap();
    assert_eq!(second.final_status, Some(SessionStatus::Completed));
    assert_eq!(m.count(), 1, "only the unfinished batch is sent again");
    let sent = articles_in(&user_text(Provider::Anthropic, &m.requests()[0].body));
    assert_eq!(sent.len(), 12);
}

#[tokio::test]
async fn cached_results_are_reused_by_later_sessions() {
    let db = seed(3);
    let cfg = config(Provider::Gemini, &[Task::Labels, Task::Entities]);
    let m = mock(Arc::new(good_model(Provider::Gemini))).await;
    let s1 = session(&db, &cfg);
    runner(&db, Provider::Gemini, &m.base, Control::default()).run(s1, YES).await.unwrap();
    assert_eq!(m.count(), 1);
    let s2 = session(&db, &cfg);
    let r = runner(&db, Provider::Gemini, &m.base, Control::default()).run(s2, YES).await.unwrap();
    assert_eq!(r.final_status, Some(SessionStatus::Completed));
    assert_eq!(m.count(), 1, "no new provider calls");
    assert_eq!(r.calls, 0);
}

#[tokio::test]
async fn reuse_off_sends_again_and_resume_does_not_repeat() {
    let db = seed(30); // 32 distinct articles → 2 extraction batches
    let mut cfg = config(Provider::Anthropic, &[Task::Labels]);
    let sid = session(&db, &cfg);
    let m = mock(Arc::new(good_model(Provider::Anthropic))).await;
    runner(&db, Provider::Anthropic, &m.base, Control::default()).run(sid, YES).await.unwrap();
    db.lock().unwrap().conn().execute("UPDATE ai_result_cache SET created_at = created_at - 100", []).unwrap();

    cfg.reuse_cached = false;
    let sid = session(&db, &cfg);
    let good = good_model(Provider::Anthropic);
    // Batches are sent in parallel, so fail the second batch by its size, not arrival order.
    let failing = mock(Arc::new(move |r: &Recorded, n: usize| {
        if articles_in(&user_text(Provider::Anthropic, &r.body)).len() == 20 {
            good(r, n)
        } else {
            MockReply { status: 400, body: json!({"error": {"message": "bad request"}}), delay: Duration::ZERO }
        }
    }))
    .await;
    let first = runner(&db, Provider::Anthropic, &failing.base, Control::default()).run(sid, YES).await.unwrap();
    assert_eq!(first.final_status, Some(SessionStatus::Failed));
    let mut sent: Vec<usize> =
        failing.requests().iter().map(|r| articles_in(&user_text(Provider::Anthropic, &r.body)).len()).collect();
    sent.sort();
    assert_eq!(sent, [12, 20], "the earlier results are not reused");

    let m = mock(Arc::new(good_model(Provider::Anthropic))).await;
    let second = runner(&db, Provider::Anthropic, &m.base, Control::default()).run(sid, YES).await.unwrap();
    assert_eq!(second.final_status, Some(SessionStatus::Completed));
    assert_eq!(m.count(), 1, "what this run finished is not sent again");
    assert_eq!(articles_in(&user_text(Provider::Anthropic, &m.requests()[0].body)).len(), 12);
}

/// Makes every stored result older than any run saved from now on.
fn age_results(db: &Arc<Mutex<Store>>) {
    db.lock().unwrap().conn().execute("UPDATE ai_result_cache SET created_at = created_at - 100", []).unwrap();
}

/// The pairs of articles in the requests, in order.
fn pairs_sent(requests: &[Recorded]) -> Vec<(i64, i64)> {
    let id = |v: &Value| v["id"].as_i64().unwrap();
    let mut pairs: Vec<(i64, i64)> = requests
        .iter()
        .flat_map(|r| articles_in(&user_text(Provider::Anthropic, &r.body)))
        .map(|p| (id(&p["a"]), id(&p["b"])))
        .collect();
    pairs.sort();
    pairs
}

#[tokio::test]
async fn reuse_off_compares_pairs_again_and_resume_does_not_repeat() {
    const P: Provider = Provider::Anthropic;
    let db = seed(30);
    let mut cfg = config(P, &[Task::Related]);
    let m = mock(Arc::new(good_model(P))).await;
    runner(&db, P, &m.base, Control::default()).run(session(&db, &cfg), YES).await.unwrap();
    let all = pairs_sent(&m.requests());
    assert!(all.len() > 10, "more than one request");
    age_results(&db);

    cfg.reuse_cached = false;
    let sid = session(&db, &cfg);
    let good = good_model(P);
    let failing = mock(Arc::new(move |r: &Recorded, n: usize| {
        if n == 0 {
            good(r, n)
        } else {
            MockReply { status: 400, body: json!({"error": {"message": "bad request"}}), delay: Duration::ZERO }
        }
    }))
    .await;
    let first = runner(&db, P, &failing.base, Control::default()).run(sid, YES).await.unwrap();
    assert_eq!(first.final_status, Some(SessionStatus::Failed));
    let done = pairs_sent(&failing.requests()[..1]);
    assert_eq!(done.len(), 10, "the earlier comparisons are not reused");

    let m = mock(Arc::new(good_model(P))).await;
    let second = runner(&db, P, &m.base, Control::default()).run(sid, YES).await.unwrap();
    assert_eq!(second.final_status, Some(SessionStatus::Completed));
    let rest: Vec<(i64, i64)> = all.into_iter().filter(|p| !done.contains(p)).collect();
    assert_eq!(pairs_sent(&m.requests()), rest, "every pair but those this run compared");
}

#[tokio::test]
async fn a_compared_pair_stays_compared_when_the_other_story_becomes_the_newer() {
    const P: Provider = Provider::Anthropic;
    let db = seed(0); // one pair
    let mut cfg = config(P, &[Task::Related]);
    let sid = session(&db, &cfg);
    let m = mock(Arc::new(good_model(P))).await;
    runner(&db, P, &m.base, Control::default()).run(sid, YES).await.unwrap();
    let before = pairs_sent(&m.requests());
    assert_eq!(before.len(), 1);
    let relations = || -> Vec<(i64, i64, String)> {
        let s = db.lock().unwrap();
        let mut stmt = s.conn().prepare("SELECT source_id, target_id, kind FROM article_relationships").unwrap();
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().map(Result::unwrap).collect()
    };
    let stored = relations();
    assert_eq!(stored, [(before[0].0, before[0].1, "follow_up".to_string())]);

    // The publisher changes the older story and then takes the change back: the
    // same text as before, with a later date.
    {
        let mut s = db.lock().unwrap();
        let feed = s.feeds().unwrap()[0].id;
        for (summary, day) in [("Korjattu.", 2), ("Esitys koskee päivärahaa.", 3)] {
            let updated = NewArticle {
                guid: "p1".into(),
                url: Some("https://f.example/p1".into()),
                title: "Hallitus esittää muutoksia työttömyysturvaan".into(),
                summary: Some(summary.into()),
                content: None,
                author: None,
                published_at: Some(OCT1 + day * DAY),
                terms: vec![],
            };
            assert_eq!(s.ingest(feed, &[updated]).unwrap().updated, 1);
        }
        s.conn().execute("UPDATE analysis_sessions SET status = 'paused'", []).unwrap();
        // The page counts it as reused, and so does the run.
        let scope = s.analysis_scope(&cfg).unwrap();
        assert_eq!((scope.records[0].id, scope.records[1].id), (before[0].1, before[0].0), "the order has changed");
        assert_eq!((scope.candidates.len(), scope.stats.pairs_reused), (0, 1));
    }
    let again = runner(&db, P, &m.base, Control::default()).run(sid, YES).await.unwrap();
    assert_eq!((again.final_status, again.calls), (Some(SessionStatus::Completed), 0));
    assert_eq!(relations(), stored, "which story follows which stays as it was judged");

    // With reuse off a new run still asks.
    age_results(&db);
    cfg.reuse_cached = false;
    assert_eq!(db.lock().unwrap().analysis_scope(&cfg).unwrap().candidates.len(), 1);
}

#[tokio::test]
async fn an_unreadable_cache_stops_linked_stories_before_sending() {
    const P: Provider = Provider::Anthropic;
    let unreadable = "ALTER TABLE ai_result_cache RENAME TO unreadable";
    // It breaks while the labels are on their way, after the articles were read.
    let db = seed(3);
    let sid = session(&db, &config(P, &[Task::Labels, Task::Related]));
    let (good, breaking) = (good_model(P), db.clone());
    let m = mock(Arc::new(move |r: &Recorded, n: usize| {
        if n == 0 {
            breaking.lock().unwrap().conn().execute_batch(unreadable).unwrap();
        }
        good(r, n)
    }))
    .await;
    let run = runner(&db, P, &m.base, Control::default()).run(sid, YES).await.unwrap();
    assert_eq!((run.final_status, m.count()), (Some(SessionStatus::Failed), 1));
    assert!(run.stop_reason.unwrap().starts_with("could not check which stories were compared"));

    // Broken from the start: the run does not begin, and can be started later.
    let db = seed(3);
    let sid = session(&db, &config(P, &[Task::Related]));
    db.lock().unwrap().conn().execute_batch(unreadable).unwrap();
    let m = mock(Arc::new(good_model(P))).await;
    let run = runner(&db, P, &m.base, Control::default()).run(sid, YES).await;
    assert!(matches!(run, Err(RunError::Store(_))));
    assert_eq!(m.count(), 0);
    assert_eq!(db.lock().unwrap().session(sid).unwrap().status, SessionStatus::AwaitingApproval);
}

#[tokio::test]
async fn an_unreadable_cache_stops_labels_before_sending() {
    const P: Provider = Provider::Anthropic;
    let db = seed(3);
    let sid = session(&db, &asking(P, &[Task::Labels]));
    // It breaks while the question is on its way, after the articles were read.
    let (good, breaking) = (good_model(P), db.clone());
    let m = mock(Arc::new(move |r: &Recorded, n: usize| {
        if n == 0 {
            let sql = "ALTER TABLE ai_result_cache RENAME TO unreadable";
            breaking.lock().unwrap().conn().execute_batch(sql).unwrap();
        }
        good(r, n)
    }))
    .await;
    let run = runner(&db, P, &m.base, Control::default()).run(sid, YES).await.unwrap();
    assert_eq!((run.final_status, m.count()), (Some(SessionStatus::Failed), 1), "only the question is sent");
    assert!(run.stop_reason.unwrap().starts_with("could not check which articles are done"));
}

#[tokio::test]
async fn a_relevance_run_paused_before_the_update_resumes_for_free() {
    let db = seed(3);
    let sid = session(&db, &config(Provider::Anthropic, &[Task::Relevance]));
    let m = mock(Arc::new(good_model(Provider::Anthropic))).await;
    runner(&db, Provider::Anthropic, &m.base, Control::default()).run(sid, YES).await.unwrap();
    assert_eq!(m.count(), 1);
    // As an earlier version left it: results stored under keys that no longer match.
    db.lock()
        .unwrap()
        .conn()
        .execute_batch(
            "UPDATE ai_result_cache SET cache_key = 'old-' || cache_key;
             UPDATE analysis_sessions SET status = 'paused';",
        )
        .unwrap();
    let r = runner(&db, Provider::Anthropic, &m.base, Control::default()).run(sid, YES).await.unwrap();
    assert_eq!(r.final_status, Some(SessionStatus::Completed));
    assert_eq!((r.calls, m.count()), (0, 1), "nothing is paid for twice");
}

#[tokio::test]
async fn runner_stores_place_hints_on_the_location() {
    let db = seed(1);
    let cfg = config(Provider::Anthropic, &[Task::Entities]);
    let sid = session(&db, &cfg);
    let m = mock(Arc::new(|r: &Recorded, _| {
        let items = articles_in(&user_text(Provider::Anthropic, &r.body));
        let payload = json!({"articles": items.iter().map(|a| {
            let first = a["title"].as_str().unwrap_or_default().split_whitespace().next().unwrap_or("x").to_string();
            json!({"id": a["id"], "language": "fi", "entities": [{
                "name": first, "kind": "place", "role": "event_location", "evidence": first,
                "lookup_name": "Helsinki", "town": "", "country": "fi"}]})
        }).collect::<Vec<_>>()});
        ok(envelope(Provider::Anthropic, &payload, 1_000, 200))
    }))
    .await;
    let run = runner(&db, Provider::Anthropic, &m.base, Control::default()).run(sid, YES).await.unwrap();
    assert_eq!(run.final_status, Some(SessionStatus::Completed));
    let s = db.lock().unwrap();
    type Row = (Option<String>, Option<String>, Option<String>, Option<String>, Option<f64>);
    let rows: Vec<Row> = s
        .conn()
        .prepare("SELECT lookup_name, town, country, language, latitude FROM article_locations")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert!(!rows.is_empty());
    for row in rows {
        assert_eq!(row, (Some("Helsinki".into()), None, Some("FI".into()), Some("fi".into()), None));
    }
    let cached: String =
        s.conn().query_row("SELECT result_json FROM ai_result_cache LIMIT 1", [], |r| r.get(0)).unwrap();
    assert!(cached.contains("\"lookup_name\":\"Helsinki\"") && cached.contains("\"language\":\"fi\""), "{cached}");
}

#[tokio::test]
async fn budget_limits_stop_before_sending() {
    let db = seed(3);
    let mut cfg = config(Provider::Openai, &[Task::Labels]);
    cfg.limits.max_tokens = Some(100);
    let sid = session(&db, &cfg);
    let m = mock(Arc::new(good_model(Provider::Openai))).await;
    let r = runner(&db, Provider::Openai, &m.base, Control::default()).run(sid, YES).await.unwrap();
    assert_eq!(r.final_status, Some(SessionStatus::Paused));
    assert_eq!(m.count(), 0, "nothing is sent when the worst case does not fit");
    let rec = db.lock().unwrap().session(sid).unwrap();
    assert!(rec.error.unwrap().contains("token budget"));
}

/// The estimate stored with a run, and what the run has used.
fn stored(db: &Arc<Mutex<Store>>, sid: i64) -> (juttusihti_core::estimate::Estimate, juttusihti_core::budget::Totals) {
    let s = db.lock().unwrap();
    (serde_json::from_value(s.session(sid).unwrap().estimate.unwrap()).unwrap(), s.session_usage(sid).unwrap())
}

#[tokio::test]
async fn a_run_stopped_at_its_limit_goes_on_once_there_is_room() {
    const P: Provider = Provider::Anthropic;
    // By tokens and by cost: each is reached in turn, with the other out of the way.
    for by_cost in [false, true] {
        let db = seed(38); // 40 distinct articles → 2 extraction batches
        let m = mock(Arc::new(good_model(P))).await;
        let run = || async { runner(&db, P, &m.base, Control::default()) };
        let limits = |n: u64| match by_cost {
            true => Limits { max_cost: Some(n), ..Default::default() },
            false => Limits { max_tokens: Some(n), ..Default::default() },
        };
        let amount = |tokens: u64, cost: Option<u64>| if by_cost { cost.unwrap() } else { tokens };
        let mut cfg = config(P, &[Task::Labels]);
        cfg.parallel_requests = 1;
        cfg.limits = limits(1);
        let sid = session(&db, &cfg);
        assert_eq!(stored(&db, sid).0.refused, None, "nothing has been refused yet");
        let first = run().await.run(sid, YES).await.unwrap();
        assert_eq!((first.final_status, m.count()), (Some(SessionStatus::Paused), 0));
        let need = stored(&db, sid).0.refused.expect("the request that did not fit");

        // Room for exactly one request.
        let one = limits(amount(need.tokens, need.cost));
        assert!(db.lock().unwrap().approve_limits(sid, &cfg.limits, &one).unwrap());
        let second = run().await.run(sid, YES).await.unwrap();
        assert_eq!((second.final_status, m.count()), (Some(SessionStatus::Paused), 1));
        let (e, used) = stored(&db, sid);
        let need = e.refused.expect("the second batch did not fit");
        assert!(used.calls == 1 && !one.leave_room(&used, need));
        // As it is, it stops again at once. The request has grown by the labels suggested first.
        run().await.run(sid, YES).await.unwrap();
        assert_eq!(m.count(), 1);
        let need = stored(&db, sid).0.refused.expect("it did not fit this time either");
        assert!(!one.leave_room(&used, need));

        // What was used still counts: one less than that and the request is too much.
        let enough = amount(used.tokens, Some(used.cost)) + amount(need.tokens, need.cost);
        assert!(!limits(enough - 1).leave_room(&used, need) && limits(enough).leave_room(&used, need));
        assert!(db.lock().unwrap().approve_limits(sid, &one, &limits(enough - 1)).unwrap());
        run().await.run(sid, YES).await.unwrap();
        assert_eq!(m.count(), 1);
        assert!(db.lock().unwrap().approve_limits(sid, &limits(enough - 1), &limits(enough)).unwrap());
        let last = run().await.run(sid, YES).await.unwrap();
        assert_eq!((last.final_status, m.count()), (Some(SessionStatus::Completed), 2));
        assert_eq!(stored(&db, sid).0.refused, None, "it went on");
    }
}

#[tokio::test]
async fn a_run_paused_by_the_user_did_not_reach_its_limit() {
    let db = seed(98);
    let sid = session(&db, &config(Provider::Gemini, &[Task::Labels]));
    let control = Control::default();
    let pause = control.clone();
    let good = good_model(Provider::Gemini);
    let m = mock(Arc::new(move |r: &Recorded, n: usize| {
        pause.pause();
        good(r, n)
    }))
    .await;
    let r = runner(&db, Provider::Gemini, &m.base, control).run(sid, YES).await.unwrap();
    assert_eq!(r.final_status, Some(SessionStatus::Paused));
    assert_eq!(stored(&db, sid).0.refused, None);
}

#[tokio::test]
async fn unknown_price_is_refused_without_acceptance() {
    let db = seed(3);
    let mut cfg = config(Provider::Openai, &[Task::Labels]);
    cfg.model = "unpriced-model".into();
    let sid = session(&db, &cfg);
    let m = mock(Arc::new(good_model(Provider::Openai))).await;
    let r = runner(&db, Provider::Openai, &m.base, Control::default()).run(sid, YES).await.unwrap();
    assert_eq!(r.final_status, Some(SessionStatus::Paused));
    assert_eq!(m.count(), 0);
    assert_eq!(r.cost, None, "an unpriced run's cost is unknown from the start, never $0");

    // Accepting unknown pricing lets it run; cost stays unknown, never zero.
    let mut cfg = cfg.clone();
    cfg.limits.allow_unknown_cost = true;
    let sid = session(&db, &cfg);
    let r = runner(&db, Provider::Openai, &m.base, Control::default()).run(sid, YES).await.unwrap();
    assert_eq!(r.final_status, Some(SessionStatus::Completed));
    assert_eq!(r.cost, None);
    assert!(ledger_rows(&db).iter().all(|(_, c)| c.is_none()));
}

#[tokio::test]
async fn an_unpriced_run_without_a_token_limit_sends_nothing() {
    let db = seed(3);
    let mut cfg = config(Provider::Openai, &[Task::Labels]);
    cfg.model = "unpriced-model".into();
    cfg.limits = Limits { max_tokens: None, max_cost: Some(1_000_000), max_calls: None, allow_unknown_cost: true };
    let sid = session(&db, &cfg);
    let m = mock(Arc::new(good_model(Provider::Openai))).await;
    let r = runner(&db, Provider::Openai, &m.base, Control::default()).run(sid, YES).await.unwrap();
    assert_eq!((r.final_status, m.count()), (Some(SessionStatus::Paused), 0));
}

#[tokio::test]
async fn cancel_in_flight_charges_worst_case_and_stops() {
    let db = seed(3);
    let sid = session(&db, &config(Provider::Anthropic, &[Task::Labels, Task::Summary]));
    let slow = good_model(Provider::Anthropic);
    let m =
        mock(Arc::new(move |r: &Recorded, n: usize| MockReply { delay: Duration::from_secs(5), ..slow(r, n) })).await;
    let control = Control::default();
    let run = runner(&db, Provider::Anthropic, &m.base, control.clone());
    let started = std::time::Instant::now();
    let handle = tokio::spawn(async move { run.run(sid, YES).await });
    tokio::time::sleep(Duration::from_millis(300)).await;
    control.cancel();
    let r = handle.await.unwrap().unwrap();
    assert!(started.elapsed() < Duration::from_secs(3), "cancel does not wait for the provider");
    assert_eq!(r.final_status, Some(SessionStatus::Cancelled));
    let rows = ledger_rows(&db);
    assert_eq!(rows.len(), 1);
    assert!(rows[0].0.ends_with(":cancelled_in_flight"));
    assert!(rows[0].1.unwrap() > 0, "worst case is charged, not zero");
    // Cancelled sessions cannot be resumed.
    let again = runner(&db, Provider::Anthropic, &m.base, Control::default()).run(sid, YES).await;
    assert!(matches!(again, Err(RunError::NotRunnable(SessionStatus::Cancelled))));
}

#[tokio::test]
async fn pause_between_calls_then_resume() {
    // 100 articles: 5 extraction batches, more than one wave of parallel requests.
    let db = seed(98);
    let sid = session(&db, &config(Provider::Gemini, &[Task::Labels]));
    let control = Control::default();
    // The user presses Pause while the first wave is in flight.
    let pause_during_first = control.clone();
    let good = good_model(Provider::Gemini);
    let m = mock(Arc::new(move |r: &Recorded, n: usize| {
        if n == 0 {
            pause_during_first.pause();
        }
        good(r, n)
    }))
    .await;
    let r = runner(&db, Provider::Gemini, &m.base, control).run(sid, YES).await.unwrap();
    assert_eq!(r.final_status, Some(SessionStatus::Paused));
    assert_eq!(m.count(), 4, "the in-flight wave finishes; no new request starts");
    let r = runner(&db, Provider::Gemini, &m.base, Control::default()).run(sid, YES).await.unwrap();
    assert_eq!(r.final_status, Some(SessionStatus::Completed));
    assert_eq!(m.count(), 5, "resume sends only the unfinished batch");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn requests_run_in_parallel_waves() {
    let db = seed(98); // 100 articles → 5 extraction batches
    let sid = session(&db, &config(Provider::Openai, &[Task::Labels, Task::Headlines]));
    // Each answer of the first wave waits (up to 2 s) until 4 requests have
    // arrived, which only happens if they are sent at the same time.
    let arrived = Arc::new(AtomicUsize::new(0));
    let seen_together = Arc::new(AtomicUsize::new(0));
    let (count, together) = (arrived.clone(), seen_together.clone());
    let good = good_model(Provider::Openai);
    let m = mock(Arc::new(move |r: &Recorded, n: usize| {
        count.fetch_add(1, Ordering::SeqCst);
        if n < 4 {
            // block_in_place hands this worker's queued tasks to other workers.
            tokio::task::block_in_place(|| {
                let start = std::time::Instant::now();
                while count.load(Ordering::SeqCst) < 4 && start.elapsed() < Duration::from_secs(2) {
                    std::thread::sleep(Duration::from_millis(5));
                }
            });
            together.fetch_max(count.load(Ordering::SeqCst), Ordering::SeqCst);
        }
        good(r, n)
    }))
    .await;
    let r = runner(&db, Provider::Openai, &m.base, Control::default()).run(sid, YES).await.unwrap();
    assert_eq!(r.final_status, Some(SessionStatus::Completed));
    assert_eq!(m.count(), 5);
    assert_eq!(seen_together.load(Ordering::SeqCst), 4, "the first four batches are in flight together");
    let s = db.lock().unwrap();
    let rewritten: i64 = s
        .conn()
        .query_row("SELECT count(*) FROM article_headlines WHERE status = 'suggested'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(rewritten, 98, "every 'Uutinen N' article gets a grounded rewrite");
    let h = s.headline(1).unwrap().unwrap();
    assert_eq!(h.headline, "Kuvaus numero 0 kertoo säästä");
}

#[tokio::test]
async fn low_reasoning_effort_is_dropped_if_the_model_rejects_it() {
    let db = seed(98); // 5 extraction batches
    let sid = session(&db, &config(Provider::Openai, &[Task::Labels]));
    let good = good_model(Provider::Openai);
    let m = mock(Arc::new(move |r: &Recorded, n| {
        if r.body.get("reasoning").is_some() {
            MockReply {
                status: 400,
                body: json!({"error": {"message": "Unsupported value: 'reasoning.effort' does not support 'low'."}}),
                delay: Duration::ZERO,
            }
        } else {
            good(r, n)
        }
    }))
    .await;
    let r = runner(&db, Provider::Openai, &m.base, Control::default()).run(sid, YES).await.unwrap();
    assert_eq!(r.final_status, Some(SessionStatus::Completed));
    let reqs = m.requests();
    assert_eq!(reqs[0].body["reasoning"]["effort"], "low", "extraction asks for low effort");
    let rejected = reqs.iter().filter(|r| r.body.get("reasoning").is_some()).count();
    assert!(rejected <= 4, "at most the first parallel wave tries it: {rejected}");
    assert_eq!(reqs.len() - rejected, 5, "every batch succeeds without it");
    assert_eq!(r.calls, 5, "rejected requests are not billed");
}

#[tokio::test]
async fn invalid_and_injected_output_is_discarded() {
    let db = seed(2);
    let sid = session(&db, &config(Provider::Openai, &[Task::Labels]));
    // The "model" tries to label articles outside the batch and returns junk.
    let m = mock(Arc::new(|_: &Recorded, n: usize| {
        let payload = if n == 0 {
            json!({"articles": [{"id": 999_999, "labels": ["Injected"]}]})
        } else {
            json!({"unexpected": true})
        };
        ok(envelope(Provider::Openai, &payload, 500, 50))
    }))
    .await;
    let r = runner(&db, Provider::Openai, &m.base, Control::default()).run(sid, YES).await.unwrap();
    assert_eq!(r.final_status, Some(SessionStatus::Completed));
    assert_eq!(m.count(), 2, "one retry after unusable output");
    assert_eq!(r.calls, 2, "both calls are billed");
    let s = db.lock().unwrap();
    assert!(s.labels().unwrap().iter().all(|l| l.name != "Injected"));
    let n: i64 = s.conn().query_row("SELECT count(*) FROM article_labels", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 0);
}

#[tokio::test]
async fn refusals_are_reported_not_fatal() {
    let db = seed(2);
    let sid = session(&db, &config(Provider::Anthropic, &[Task::Labels]));
    let m = mock(Arc::new(|_: &Recorded, _| {
        ok(json!({"content": [], "stop_reason": "refusal", "stop_details": {"category": "cyber"},
                  "usage": {"input_tokens": 100, "output_tokens": 0}}))
    }))
    .await;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let r =
        runner(&db, Provider::Anthropic, &m.base, Control::default()).with_progress(tx).run(sid, YES).await.unwrap();
    assert_eq!(r.final_status, Some(SessionStatus::Completed));
    let mut notes = Vec::new();
    while let Ok(p) = rx.try_recv() {
        if let Progress::Note(n) = p {
            notes.push(n);
        }
    }
    assert!(notes.iter().any(|n| n.contains("declined")), "{notes:?}");
}

#[tokio::test]
async fn transient_errors_retry_and_auth_errors_fail_fast() {
    let db = seed(2);
    let sid = session(&db, &config(Provider::Anthropic, &[Task::Labels]));
    let good = good_model(Provider::Anthropic);
    let m = mock(Arc::new(move |r: &Recorded, n: usize| {
        if n < 2 {
            MockReply { status: 529, body: json!({"error": {"message": "overloaded"}}), delay: Duration::ZERO }
        } else {
            good(r, n)
        }
    }))
    .await;
    let r = runner(&db, Provider::Anthropic, &m.base, Control::default()).run(sid, YES).await.unwrap();
    assert_eq!(r.final_status, Some(SessionStatus::Completed));
    assert_eq!(m.count(), 3);

    let sid = session(&db, &config(Provider::Anthropic, &[Task::Entities]));
    let m = mock(Arc::new(|_: &Recorded, _| MockReply {
        status: 401,
        body: json!({"error": {"message": "invalid x-api-key"}}),
        delay: Duration::ZERO,
    }))
    .await;
    let r = runner(&db, Provider::Anthropic, &m.base, Control::default()).run(sid, YES).await.unwrap();
    assert_eq!(r.final_status, Some(SessionStatus::Failed));
    assert_eq!(m.count(), 1);
    let rec = db.lock().unwrap().session(sid).unwrap();
    assert_eq!(rec.error.as_deref(), Some("The provider rejected the API key."));
    assert!(ledger_rows(&db).iter().all(|(op, _)| !op.contains("entities")), "failed auth is not charged");
}

#[tokio::test]
async fn preconditions_are_enforced() {
    let db = seed(2);
    let sid = session(&db, &config(Provider::Anthropic, &[Task::Labels]));
    let m = mock(Arc::new(good_model(Provider::Anthropic))).await;
    let no = Approval { consent_to_send: false };
    assert!(matches!(
        runner(&db, Provider::Anthropic, &m.base, Control::default()).run(sid, no).await,
        Err(RunError::NoConsent)
    ));
    assert!(matches!(
        runner(&db, Provider::Openai, &m.base, Control::default()).run(sid, YES).await,
        Err(RunError::ProviderMismatch { .. })
    ));
    // A draft session (no estimate, no approval step) cannot run.
    let draft = db
        .lock()
        .unwrap()
        .create_session(&serde_json::to_value(config(Provider::Anthropic, &[])).unwrap(), &[])
        .unwrap();
    assert!(matches!(
        runner(&db, Provider::Anthropic, &m.base, Control::default()).run(draft, YES).await,
        Err(RunError::NotRunnable(SessionStatus::Draft))
    ));
    assert_eq!(m.count(), 0);
}

#[tokio::test]
async fn provider_token_counting() {
    for provider in COUNTING {
        let m = mock(Arc::new(move |r: &Recorded, _| {
            ok(match provider {
                Provider::Gemini => {
                    assert!(r.path.ends_with(":countTokens"));
                    json!({"totalTokens": 321})
                }
                Provider::Anthropic => {
                    assert_eq!(r.path, "/v1/messages/count_tokens");
                    json!({"input_tokens": 321})
                }
                Provider::Openai => {
                    assert_eq!(r.path, "/v1/responses/input_tokens");
                    json!({"input_tokens": 321, "object": "response.input_tokens"})
                }
                Provider::Mistral | Provider::OpenaiCompatible => unreachable!(),
            })
        }))
        .await;
        let client =
            Client::new(Endpoint { provider, base_url: m.base.clone(), auth: Auth::ApiKey(API_KEY.into()) }, fast())
                .unwrap();
        let req = juttusihti_ai::Request {
            model: model_for(provider).into(),
            system: "s".into(),
            user: "u".into(),
            schema_name: "x".into(),
            schema: json!({"type": "object"}),
            max_output_tokens: 10,
            reasoning_effort: None,
            web_search: None,
            schema_in_prompt: false,
        };
        assert_eq!(client.count_tokens(&req).await.unwrap(), 321, "{provider:?}");
    }
}

// ---- ChatGPT plan ---------------------------------------------------------------------

const PLAN_SCOPES: &str = "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";

fn servers(m: &Mock) -> Servers {
    Servers { auth_base: m.base.clone(), api_base: format!("{}/v1", m.base) }
}

type Saved = Arc<Mutex<Vec<Option<String>>>>;

fn persist(saved: &Saved) -> juttusihti_ai::chatgpt::Persist {
    let saved = saved.clone();
    Arc::new(move |t: Option<&str>| {
        saved.lock().unwrap().push(t.map(str::to_string));
        Ok(())
    })
}

fn form_of(raw: &str) -> std::collections::HashMap<String, String> {
    url::form_urlencoded::parse(raw.as_bytes()).into_owned().collect()
}

fn sse_completed(response: &Value) -> Value {
    Value::String(format!(
        "event: response.created\ndata: {}\n\nevent: response.completed\ndata: {}\n\n",
        json!({"type": "response.created", "response": {"status": "in_progress"}}),
        json!({"type": "response.completed", "response": response})
    ))
}

/// Token endpoint that rotates refresh tokens r1 → r2 and rejects reuse.
fn refresh_reply(r: &Recorded) -> MockReply {
    let f = form_of(&r.raw);
    match f.get("refresh_token").map(String::as_str) {
        Some("r1") => ok(json!({"access_token": "plan-access", "refresh_token": "r2", "expires_in": 3600,
                                "scope": PLAN_SCOPES, "token_type": "Bearer"})),
        _ => MockReply { status: 400, body: json!({"error": "invalid_grant"}), delay: Duration::ZERO },
    }
}

#[tokio::test]
async fn chatgpt_plan_run_streams_and_has_no_api_cost() {
    let db = seed(3);
    let mut cfg = config(Provider::Openai, &[Task::Labels, Task::Entities, Task::Related, Task::Summary]);
    cfg.billing = Billing::ChatGptPlan;
    cfg.model = "gpt-plan-only".into(); // not in the price catalog: still a known zero
    let sid = session(&db, &cfg);
    let good = good_model(Provider::Openai);
    let m = mock(Arc::new(move |r: &Recorded, n| {
        if r.path == "/api/accounts/oauth/token" {
            return refresh_reply(r);
        }
        ok(sse_completed(&good(r, n).body))
    }))
    .await;
    let saved: Saved = Default::default();
    let session = Session::resume(servers(&m), "oaiapp_test".into(), "r1".into(), persist(&saved)).unwrap();
    let client = Client::new(Endpoint::chatgpt(Arc::new(session)), fast()).unwrap();
    let summary = Runner::new(db.clone(), client, Catalog::builtin(), Control::default()).run(sid, YES).await.unwrap();
    assert_eq!(summary.final_status, Some(SessionStatus::Completed));
    assert_eq!(summary.cost, Some(0), "charged to the plan, not unknown");
    assert!(summary.usage.total() > 0, "tokens are still counted");
    assert_eq!(*saved.lock().unwrap(), vec![Some("r2".to_string())], "rotated refresh token is persisted");

    let reqs = m.requests();
    let token: Vec<_> = reqs.iter().filter(|r| r.path == "/api/accounts/oauth/token").collect();
    assert_eq!(token.len(), 1, "one refresh serves the whole run");
    let f = form_of(&token[0].raw);
    assert_eq!(f["grant_type"], "refresh_token");
    assert_eq!(f["client_id"], "oaiapp_test");
    assert_eq!(f["resource"], "https://api.openai.com/v1");
    assert!(!f.contains_key("scope"), "omitting scope keeps the grant");
    let api: Vec<_> = reqs.iter().filter(|r| r.path == "/v1/responses").collect();
    assert_eq!(api.len(), 3, "extraction, related, summary");
    for r in api {
        assert!(r.headers.to_ascii_lowercase().contains("authorization: bearer plan-access"));
        assert_eq!(r.body["stream"], true);
        assert_eq!(r.body["store"], false);
        assert!(r.body.get("max_output_tokens").is_none(), "rejected on a plan");
        assert!(r.body["instructions"].as_str().is_some_and(|s| !s.is_empty()));
        assert_eq!(r.body["input"].as_array().unwrap().len(), 1, "no system items in input");
    }
    assert!(ledger_rows(&db).iter().all(|(_, cost)| *cost == Some(0)));
}

#[tokio::test]
async fn chatgpt_plan_limit_pauses_without_retrying() {
    let db = seed(2);
    let mut cfg = config(Provider::Openai, &[Task::Labels]);
    cfg.billing = Billing::ChatGptPlan;
    let sid = session(&db, &cfg);
    let m = mock(Arc::new(|r: &Recorded, _| {
        if r.path == "/api/accounts/oauth/token" {
            return refresh_reply(r);
        }
        MockReply {
            status: 429,
            body: json!({"error": {"code": "subscription_sharing_usage_limit_exceeded", "message": "Weekly app limit"}}),
            delay: Duration::ZERO,
        }
    }))
    .await;
    let session =
        Session::resume(servers(&m), "oaiapp_test".into(), "r1".into(), persist(&Default::default())).unwrap();
    let client = Client::new(Endpoint::chatgpt(Arc::new(session)), fast()).unwrap();
    let summary = Runner::new(db.clone(), client, Catalog::builtin(), Control::default()).run(sid, YES).await.unwrap();
    assert_eq!(summary.final_status, Some(SessionStatus::Paused));
    let rec = db.lock().unwrap().session(sid).unwrap();
    assert!(rec.error.unwrap().contains("usage limit"));
    assert_eq!(m.requests().iter().filter(|r| r.path == "/v1/responses").count(), 1, "no retries");
}

#[tokio::test]
async fn billing_must_match_the_approved_session() {
    let db = seed(1);
    let mut cfg = config(Provider::Openai, &[Task::Labels]);
    cfg.billing = Billing::ChatGptPlan;
    let sid = session(&db, &cfg);
    let err = runner(&db, Provider::Openai, "http://127.0.0.1:9", Control::default()).run(sid, YES).await.unwrap_err();
    assert!(matches!(err, RunError::BillingMismatch { .. }), "{err:?}");
}

#[tokio::test]
async fn chatgpt_refresh_failure_signs_out_and_counting_is_unsupported() {
    let m = mock(Arc::new(|r: &Recorded, _| refresh_reply(r))).await;
    let saved: Saved = Default::default();
    let session = Arc::new(Session::resume(servers(&m), "oaiapp_test".into(), "dead".into(), persist(&saved)).unwrap());
    assert_eq!(session.access_token().await, Err(AuthError::SignedOut));
    assert_eq!(*saved.lock().unwrap(), vec![None], "unusable token is cleared");

    let client = Client::new(Endpoint::chatgpt(session), fast()).unwrap();
    let req = juttusihti_ai::Request {
        model: "m".into(),
        system: "s".into(),
        user: "u".into(),
        schema_name: "x".into(),
        schema: json!({"type": "object"}),
        max_output_tokens: 10,
        reasoning_effort: None,
        web_search: None,
        schema_in_prompt: false,
    };
    assert!(matches!(client.count_tokens(&req).await, Err(AiError::Unsupported(_))));
    assert!(matches!(client.complete(&req).await, Err(AiError::Auth(AuthError::SignedOut))));
}

/// What the fake authorization server issues next.
#[derive(Default)]
struct AuthScript {
    challenge: String,
    nonce: String,
    subject: String,
    scope: String,
}

fn id_token(claims: Value) -> String {
    use base64::Engine;
    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    format!("{}.{}.sig", b64.encode(r#"{"alg":"RS256"}"#), b64.encode(claims.to_string()))
}

#[tokio::test]
async fn chatgpt_sign_in_registers_then_returns() {
    use sha2::Digest;
    let script = Arc::new(Mutex::new(AuthScript::default()));
    let base = Arc::new(Mutex::new(String::new()));
    let (sc, b) = (script.clone(), base.clone());
    let m = mock(Arc::new(move |r: &Recorded, _| {
        let f = form_of(&r.raw);
        let s = sc.lock().unwrap();
        use base64::Engine;
        let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(sha2::Sha256::digest(f.get("code_verifier").cloned().unwrap_or_default().as_bytes()));
        if f.get("grant_type").map(String::as_str) != Some("authorization_code")
            || f.get("code").map(String::as_str) != Some("code-1")
            || challenge != s.challenge
        {
            return MockReply { status: 400, body: json!({"error": "invalid_grant"}), delay: Duration::ZERO };
        }
        let claims = json!({"iss": *b.lock().unwrap(), "aud": f["client_id"], "nonce": s.nonce,
                            "exp": jiff::Timestamp::now().as_second() + 600, "sub": s.subject, "email": "user@example.com"});
        ok(json!({"access_token": "a1", "refresh_token": "r1", "id_token": id_token(claims),
                  "expires_in": 3600, "scope": s.scope}))
    }))
    .await;
    *base.lock().unwrap() = m.base.clone();

    // Drives one browser round trip; returns the authorization URL's query.
    async fn sign_in(
        m: &Mock,
        script: &Arc<Mutex<AuthScript>>,
        reg: Registration,
        subject: &str,
        scope: &str,
    ) -> (std::collections::HashMap<String, String>, Result<juttusihti_ai::chatgpt::SignedIn, AuthError>) {
        let pending = PendingSignIn::start(servers(m), reg).await.unwrap();
        let url = url::Url::parse(pending.url()).unwrap();
        assert!(url.as_str().starts_with(&format!("{}/api/accounts/authorize?", m.base)));
        let q: std::collections::HashMap<String, String> = url.query_pairs().into_owned().collect();
        *script.lock().unwrap() = AuthScript {
            challenge: q["code_challenge"].clone(),
            nonce: q["nonce"].clone(),
            subject: subject.into(),
            scope: scope.into(),
        };
        let redirect = q["redirect_uri"].clone();
        let finish = tokio::spawn(pending.finish());
        let http = reqwest::Client::new();
        // A stray local request with the wrong state is ignored.
        let stray = http.get(format!("{redirect}?code=evil&state=wrong")).send().await.unwrap();
        assert_eq!(stray.status(), 400);
        let back = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("code", "code-1")
            .append_pair("state", &q["state"])
            .append_pair("scope", scope)
            .append_pair("client_id", q["client_id"].replace("dynamic_agent_client", "oaiapp_new").as_str())
            .finish();
        let page = http.get(format!("{redirect}?{back}")).send().await.unwrap();
        assert_eq!(page.status(), 200);
        (q, finish.await.unwrap())
    }

    // First sign-in: dynamic registration.
    let (q, result) = sign_in(&m, &script, Registration::new(), "user-1", PLAN_SCOPES).await;
    assert_eq!(q["client_id"], "dynamic_agent_client");
    assert_eq!(q["agent_name_hint"], "Juttusihti");
    assert_eq!(q["scope"], PLAN_SCOPES);
    assert_eq!(q["resource"], "https://api.openai.com/v1");
    assert_eq!(q["code_challenge_method"], "S256");
    assert!(q["redirect_uri"].starts_with("http://127.0.0.1:") && q["redirect_uri"].ends_with("/auth/callback"));
    assert!(q["ext_agent_host_id"].starts_with("urn:uuid:"));
    let signed = result.unwrap();
    assert_eq!(signed.registration.client_id.as_deref(), Some("oaiapp_new"));
    assert_eq!(signed.registration.subject.as_deref(), Some("user-1"));
    assert_eq!(signed.registration.email.as_deref(), Some("user@example.com"));
    assert_eq!(signed.refresh_token, "r1");
    let exchange = form_of(&m.requests().last().unwrap().raw);
    assert_eq!(exchange["client_id"], "oaiapp_new");
    assert_eq!(exchange["redirect_uri"], q["redirect_uri"]);
    assert!(!exchange.contains_key("client_secret"));

    // Returning sign-in reuses the issued client id and hints the account.
    let reg = signed.registration.clone();
    let (q, result) = sign_in(&m, &script, reg.clone(), "user-1", PLAN_SCOPES).await;
    assert_eq!(q["client_id"], "oaiapp_new");
    assert_eq!(q["login_hint"], "user@example.com");
    assert!(!q.contains_key("agent_name_hint"));
    assert_eq!(q["ext_agent_host_id"], reg.host_id, "host id is stable");
    assert!(result.is_ok());

    // Another account, or no plan scope, is refused.
    let (_, result) = sign_in(&m, &script, reg.clone(), "user-2", PLAN_SCOPES).await;
    assert_eq!(result.unwrap_err(), AuthError::DifferentAccount);
    let (_, result) = sign_in(&m, &script, reg, "user-1", "openid profile email offline_access").await;
    assert_eq!(result.unwrap_err(), AuthError::NotEligible);
}

// ---- clickbait check -----------------------------------------------------------------

/// Test headlines with how likely the fake classifier rates each one clickbait.
const HEADLINES: &[(&str, Option<&str>, f64)] = &[
    ("Et usko, mitä eduskunnassa tapahtui", Some("Eduskunta hyväksyi budjetin äänin 101–90."), 0.95),
    ("Eduskunta hyväksyi ensi vuoden budjetin", Some("Äänestys päättyi lukemiin 101–90."), 0.05),
    // Dramatic but factual.
    ("Maanjäristys tuhosi kaupungin keskustan", Some("Järistyksen voimakkuus oli 7,1."), 0.20),
    // Ambiguous, exactly at the threshold.
    ("Onko tämä talven kylmin päivä?", Some("Lämpötila laski Sallassa -38 asteeseen."), 0.70),
    // A quotation, just below it.
    ("Pääministeri: \"Emme nosta veroja\"", Some("Pääministeri lupasi pitää verot ennallaan."), 0.69),
    // No summary: no rewrite could be grounded, so it is never sent.
    ("Tämä yksi asia muutti kaiken", None, 0.99),
];

/// The headlines above, plus a copy of the first under another address
/// (same content, so it is rated once).
fn seed_headlines() -> Arc<Mutex<Store>> {
    let mut s = Store::open_in_memory().unwrap();
    let f =
        s.add_feed(&NewFeed { url: "https://f.example/rss".into(), title: "F".into(), ..Default::default() }).unwrap();
    let mut entries: Vec<NewArticle> = HEADLINES
        .iter()
        .enumerate()
        .map(|(i, (title, summary, _))| NewArticle {
            guid: format!("h{i}"),
            url: Some(format!("https://f.example/h{i}")),
            title: (*title).into(),
            summary: summary.map(str::to_string),
            content: None,
            author: None,
            published_at: Some(OCT1 + i as i64 * 600),
            terms: vec![],
        })
        .collect();
    entries.push(NewArticle {
        guid: "copy".into(),
        url: Some("https://other.example/copy".into()),
        published_at: Some(OCT1 + DAY),
        terms: vec![],
        ..entries[0].clone()
    });
    s.ingest(f, &entries).unwrap();
    Arc::new(Mutex::new(s))
}

fn check_config(tasks: &[Task]) -> AnalysisConfig {
    let mut c = config(Provider::Openai, tasks);
    c.clickbait = ClickbaitCheck { batch_size: 2, ..Default::default() };
    c.relevance_criteria = None;
    c
}

fn is_decision(r: &Recorded) -> bool {
    r.path.ends_with("/v1/decisions")
}

/// Rates titles from [`HEADLINES`] (answers in reverse order, so mapping
/// must go by name) and rewrites headlines from the article's own text.
fn classifier_and_rewriter(r: &Recorded, _: usize) -> MockReply {
    if is_decision(r) {
        let titles: std::collections::HashMap<i64, String> = r.body["input"][1]["content"][0]["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| (a["id"].as_i64().unwrap(), a["title"].as_str().unwrap().to_string()))
            .collect();
        let mut answers: Vec<Value> = r.body["questions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|q| {
                let name = q["name"].as_str().unwrap();
                let id: i64 = name.strip_prefix("article-").unwrap().parse().unwrap();
                let p = HEADLINES.iter().find(|h| h.0 == titles[&id]).map_or(0.0, |h| h.2);
                json!({"type": "predicate", "name": name, "probability": p})
            })
            .collect();
        answers.reverse();
        return ok(json!({"answers": answers, "model": "gpt-6-luna",
            "usage": {"input_tokens": 400, "output_tokens": 8, "total_tokens": 408}}));
    }
    let items = articles_in(&user_text(Provider::Openai, &r.body));
    let wants_headline = asks_headline(r);
    let payload = json!({"articles": items.iter().map(|a| json!({
        "id": a["id"],
        "labels": ["Politiikka"],
        "headline": if wants_headline { a["text"].as_str().unwrap_or_default().trim_end_matches('.') } else { "" },
    })).collect::<Vec<_>>()});
    ok(envelope(Provider::Openai, &payload, 1_000, 200))
}

fn asks_headline(r: &Recorded) -> bool {
    r.body["text"]["format"]["schema"]["properties"]["articles"]["items"]["properties"].get("headline").is_some()
}

fn titles_sent(r: &Recorded) -> Vec<String> {
    let mut titles: Vec<String> = articles_in(&user_text(Provider::Openai, &r.body))
        .iter()
        .map(|a| a["title"].as_str().unwrap_or_default().to_string())
        .collect();
    titles.sort();
    titles
}

fn rewritten(db: &Arc<Mutex<Store>>) -> Vec<String> {
    let s = db.lock().unwrap();
    let mut stmt = s.conn().prepare("SELECT headline FROM article_headlines ORDER BY headline").unwrap();
    stmt.query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect()
}

#[tokio::test]
async fn clickbait_check_sends_only_likely_clickbait_to_the_rewriting_model() {
    let db = seed_headlines();
    let sid = session(&db, &check_config(&[Task::Headlines]));
    let m = mock(Arc::new(classifier_and_rewriter)).await;
    let r = runner(&db, Provider::Openai, &m.base, Control::default()).run(sid, YES).await.unwrap();
    assert_eq!(r.final_status, Some(SessionStatus::Completed));

    let (checks, rewrites): (Vec<Recorded>, Vec<Recorded>) = m.requests().into_iter().partition(is_decision);
    // Five distinct contents with text, two questions per request.
    let questions: Vec<usize> = checks.iter().map(|c| c.body["questions"].as_array().unwrap().len()).collect();
    assert_eq!(questions.iter().sum::<usize>(), 5, "the copy is rated once, the one without text never");
    assert!(questions.iter().all(|n| *n <= 2), "{questions:?}");
    assert!(checks.iter().all(|c| c.headers.contains(API_KEY) && c.body["model"] == "gpt-6-luna"));

    assert_eq!(rewrites.len(), 1, "one rewriting request for all likely clickbait");
    assert_eq!(
        titles_sent(&rewrites[0]),
        [
            "Et usko, mitä eduskunnassa tapahtui",
            "Et usko, mitä eduskunnassa tapahtui",
            "Onko tämä talven kylmin päivä?"
        ],
        "factual, dramatic, quoted and summary-less headlines never reach the rewriting model"
    );
    assert_eq!(
        rewritten(&db),
        [
            "Eduskunta hyväksyi budjetin äänin 101–90",
            "Eduskunta hyväksyi budjetin äänin 101–90",
            "Lämpötila laski Sallassa -38 asteeseen"
        ]
    );
    let h = &r.headlines;
    assert_eq!((h.considered, h.classified, h.cached), (6, 5, 0));
    assert_eq!((h.clickbait, h.rewrites_avoided, h.fallbacks), (3, 3, 0));
    assert_eq!((h.check_requests, h.check_errors), (3, 0));
    let ledger = ledger_rows(&db);
    let checks: Vec<&(String, Option<i64>)> = ledger.iter().filter(|(op, _)| op == "clickbait_check").collect();
    assert_eq!(checks.len(), 3);
    // 400 uncached input tokens at $0.10 / M; output tokens are not charged.
    assert!(checks.iter().all(|(_, c)| *c == Some(40)), "{ledger:?}");
}

#[tokio::test]
async fn clickbait_results_are_cached_and_a_new_threshold_reuses_them() {
    let db = seed_headlines();
    let m = mock(Arc::new(classifier_and_rewriter)).await;
    let cfg = check_config(&[Task::Headlines]);
    runner(&db, Provider::Openai, &m.base, Control::default()).run(session(&db, &cfg), YES).await.unwrap();
    let first = m.count();

    // The same run again needs nothing at all.
    let again = runner(&db, Provider::Openai, &m.base, Control::default()).run(session(&db, &cfg), YES).await.unwrap();
    assert_eq!(again.final_status, Some(SessionStatus::Completed));
    assert_eq!(m.count(), first, "no request repeats paid work");

    // A lower threshold rewrites more, from the cached probabilities.
    let mut strict = cfg.clone();
    strict.clickbait.threshold_percent = 15;
    let r = runner(&db, Provider::Openai, &m.base, Control::default()).run(session(&db, &strict), YES).await.unwrap();
    let new: Vec<Recorded> = m.requests().split_off(first);
    assert!(new.iter().all(|r| !is_decision(r)), "probabilities are reused");
    assert_eq!(new.len(), 1);
    assert_eq!(
        titles_sent(&new[0]),
        ["Maanjäristys tuhosi kaupungin keskustan", "Pääministeri: \"Emme nosta veroja\""]
    );
    assert_eq!((r.headlines.cached, r.headlines.classified), (2, 0));
}

#[tokio::test]
async fn reuse_off_rates_headlines_again_and_resume_does_not_repeat() {
    const P: Provider = Provider::Openai;
    let db = seed_headlines();
    let mut cfg = check_config(&[Task::Headlines]);
    let m = mock(Arc::new(classifier_and_rewriter)).await;
    let first = runner(&db, P, &m.base, Control::default()).run(session(&db, &cfg), YES).await.unwrap();
    age_results(&db);

    cfg.reuse_cached = false;
    let sid = session(&db, &cfg);
    let failing = mock(Arc::new(|r: &Recorded, n: usize| {
        if is_decision(r) {
            classifier_and_rewriter(r, n)
        } else {
            MockReply { status: 400, body: json!({"error": {"message": "bad request"}}), delay: Duration::ZERO }
        }
    }))
    .await;
    let stopped = runner(&db, P, &failing.base, Control::default()).run(sid, YES).await.unwrap();
    assert_eq!(stopped.final_status, Some(SessionStatus::Failed));
    assert_eq!((stopped.headlines.cached, stopped.headlines.classified), (0, first.headlines.classified));

    let m = mock(Arc::new(classifier_and_rewriter)).await;
    let resumed = runner(&db, P, &m.base, Control::default()).run(sid, YES).await.unwrap();
    assert_eq!(resumed.final_status, Some(SessionStatus::Completed));
    let requests = m.requests();
    assert!(!requests.iter().any(is_decision), "what this run rated is not rated again");
    assert_eq!(requests.len(), 1);
    assert_eq!(titles_sent(&requests[0]).len(), 3, "the same three headlines are rewritten again");
}

#[tokio::test]
async fn non_clickbait_articles_skip_the_headline_field_when_combined_with_labels() {
    let db = seed_headlines();
    let sid = session(&db, &check_config(&[Task::Labels, Task::Headlines]));
    let m = mock(Arc::new(classifier_and_rewriter)).await;
    let r = runner(&db, Provider::Openai, &m.base, Control::default()).run(sid, YES).await.unwrap();
    assert_eq!(r.final_status, Some(SessionStatus::Completed));
    let rewrites: Vec<Recorded> = m.requests().into_iter().filter(|r| !is_decision(r)).collect();
    assert_eq!(rewrites.len(), 2, "one batch with headlines, one without");
    let (with, without): (Vec<&Recorded>, Vec<&Recorded>) = rewrites.iter().partition(|r| asks_headline(r));
    assert_eq!(titles_sent(with[0]).len(), 3);
    assert_eq!(titles_sent(without[0]).len(), 4, "labels still cover every article");
    assert_eq!(rewritten(&db).len(), 3);
    let s = db.lock().unwrap();
    let labeled: i64 =
        s.conn().query_row("SELECT count(DISTINCT article_id) FROM article_labels", [], |r| r.get(0)).unwrap();
    assert_eq!(labeled, 7);
}

#[tokio::test]
async fn a_failing_clickbait_check_falls_back_to_the_rewriting_model() {
    let db = seed_headlines();
    let mut cfg = check_config(&[Task::Headlines]);
    cfg.clickbait.batch_size = 50;
    let sid = session(&db, &cfg);
    let m = mock(Arc::new(|r: &Recorded, n| {
        if is_decision(r) {
            MockReply { status: 503, body: json!({"error": {"message": "overloaded"}}), delay: Duration::ZERO }
        } else {
            classifier_and_rewriter(r, n)
        }
    }))
    .await;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let r = runner(&db, Provider::Openai, &m.base, Control::default()).with_progress(tx).run(sid, YES).await.unwrap();
    assert_eq!(r.final_status, Some(SessionStatus::Completed), "the run is not interrupted");
    let checks = m.requests().into_iter().filter(is_decision).count();
    assert_eq!(checks, 3, "transient errors are retried with backoff, then the check gives up");
    assert_eq!((r.headlines.fallbacks, r.headlines.check_errors, r.headlines.rewrites_avoided), (6, 1, 0));
    assert_eq!(rewritten(&db).len(), 6, "every headline with text went to the rewriting model, as without the check");
    assert!(ledger_rows(&db).iter().all(|(op, _)| !op.starts_with("clickbait_check")), "errors are not charged");
    let mut notes = Vec::new();
    while let Ok(p) = rx.try_recv() {
        if let Progress::Note(n) = p {
            notes.push(n);
        }
    }
    assert!(notes.iter().any(|n| n.contains("Clickbait check failed")), "{notes:?}");
}

#[tokio::test]
async fn a_clickbait_check_timeout_is_counted_at_its_maximum_and_falls_back() {
    let db = seed_headlines();
    let mut cfg = check_config(&[Task::Headlines]);
    (cfg.clickbait.batch_size, cfg.clickbait.timeout_secs) = (50, 1);
    let sid = session(&db, &cfg);
    let m = mock(Arc::new(|r: &Recorded, n| {
        let mut reply = classifier_and_rewriter(r, n);
        if is_decision(r) {
            reply.delay = Duration::from_secs(3);
        }
        reply
    }))
    .await;
    let r = runner(&db, Provider::Openai, &m.base, Control::default()).run(sid, YES).await.unwrap();
    assert_eq!(r.final_status, Some(SessionStatus::Completed));
    assert_eq!(r.headlines.fallbacks, 6);
    assert_eq!(m.requests().into_iter().filter(is_decision).count(), 1, "an unknown outcome is not retried");
    assert!(ledger_rows(&db).iter().any(|(op, _)| op == "clickbait_check:unknown_outcome"));
}

#[tokio::test]
async fn clickbait_check_is_skipped_on_other_providers() {
    let db = seed_headlines();
    let mut cfg = check_config(&[Task::Headlines]);
    (cfg.provider, cfg.model) = (Provider::Anthropic, model_for(Provider::Anthropic).into());
    let sid = session(&db, &cfg);
    let m = mock(Arc::new(good_model(Provider::Anthropic))).await;
    let r = runner(&db, Provider::Anthropic, &m.base, Control::default()).run(sid, YES).await.unwrap();
    assert_eq!(r.final_status, Some(SessionStatus::Completed));
    assert!(m.requests().iter().all(|r| !is_decision(r)));
    assert_eq!((r.headlines.considered, r.headlines.check_requests), (0, 0));
}

// ---- an empty OpenAI API account -----------------------------------------------------

fn no_credit() -> MockReply {
    MockReply {
        status: 429,
        body: json!({"error": {"message": "You have no credits remaining. Add credits to continue using the API.",
            "type": "insufficient_quota", "code": "insufficient_quota"}}),
        delay: Duration::ZERO,
    }
}

#[tokio::test]
async fn no_credit_pauses_without_retrying_and_resumes_after_a_top_up() {
    let db = seed(3);
    let sid = session(&db, &config(Provider::Openai, &[Task::Labels]));
    let topped_up = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let paid = topped_up.clone();
    let good = good_model(Provider::Openai);
    let m =
        mock(Arc::new(move |r: &Recorded, n| if paid.load(Ordering::SeqCst) { good(r, n) } else { no_credit() })).await;
    let r = runner(&db, Provider::Openai, &m.base, Control::default()).run(sid, YES).await.unwrap();
    assert_eq!(r.final_status, Some(SessionStatus::Paused), "resumable, not failed");
    assert_eq!(m.count(), 1, "an empty account is not retried");
    assert!(r.stop_reason.as_deref().unwrap().contains("no credit left"), "{:?}", r.stop_reason);
    assert!(ledger_rows(&db).is_empty(), "a refused request is not charged");

    topped_up.store(true, Ordering::SeqCst);
    let r = runner(&db, Provider::Openai, &m.base, Control::default()).run(sid, YES).await.unwrap();
    assert_eq!(r.final_status, Some(SessionStatus::Completed));
    assert_eq!(r.stop_reason, None);
}

#[tokio::test]
async fn no_credit_on_the_clickbait_check_pauses_before_any_rewrite() {
    let db = seed_headlines();
    let mut cfg = check_config(&[Task::Headlines]);
    cfg.clickbait.batch_size = 50;
    let sid = session(&db, &cfg);
    let m = mock(Arc::new(|_: &Recorded, _| no_credit())).await;
    let r = runner(&db, Provider::Openai, &m.base, Control::default()).run(sid, YES).await.unwrap();
    assert_eq!(r.final_status, Some(SessionStatus::Paused));
    assert_eq!(m.count(), 1, "one check request; no rewrite is sent to an empty account");
    assert!(is_decision(&m.requests()[0]));
    assert!(r.stop_reason.as_deref().unwrap().contains("platform.openai.com"), "{:?}", r.stop_reason);
}

// ---- the clickbait check on API credit, everything else on the plan -------------------

fn split_config() -> AnalysisConfig {
    let mut c = check_config(&[Task::Headlines]);
    c.billing = Billing::ChatGptPlan;
    c.clickbait.on_api_credit = true;
    c
}

/// A runner paying with the plan, and with the API key for the check.
fn split_runner(db: &Arc<Mutex<Store>>, m: &Mock, saved: &Saved) -> Runner {
    let session = Session::resume(servers(m), "oaiapp_test".into(), "r1".into(), persist(saved)).unwrap();
    let plan = Client::new(Endpoint::chatgpt(Arc::new(session)), fast()).unwrap();
    let key = Endpoint { provider: Provider::Openai, base_url: m.base.clone(), auth: Auth::ApiKey(API_KEY.into()) };
    let check = Client::new(key, fast()).unwrap();
    Runner::new(db.clone(), plan, Catalog::builtin(), Control::default()).with_check_client(check)
}

/// The classifier answers with JSON, the rewriter streams on the plan.
fn split_reply(r: &Recorded, n: usize) -> MockReply {
    if r.path == "/api/accounts/oauth/token" {
        return refresh_reply(r);
    }
    let reply = classifier_and_rewriter(r, n);
    if is_decision(r) { reply } else { ok(sse_completed(&reply.body)) }
}

fn has_bearer(r: &Recorded, token: &str) -> bool {
    r.headers.to_ascii_lowercase().contains(&format!("authorization: bearer {token}"))
}

#[tokio::test]
async fn a_split_run_sends_the_check_on_the_key_and_the_rewrites_on_the_plan() {
    let db = seed_headlines();
    let sid = session(&db, &split_config());
    let m = mock(Arc::new(split_reply)).await;
    let r = split_runner(&db, &m, &Default::default()).run(sid, YES).await.unwrap();
    assert_eq!(r.final_status, Some(SessionStatus::Completed));
    assert_eq!((r.headlines.clickbait, r.headlines.rewrites_avoided), (3, 3));

    let reqs = m.requests();
    let checks: Vec<_> = reqs.iter().filter(|r| is_decision(r)).collect();
    let rewrites: Vec<_> = reqs.iter().filter(|r| r.path == "/v1/responses").collect();
    assert_eq!(checks.len(), 3);
    assert_eq!(rewrites.len(), 1, "one rewriting request for all likely clickbait");
    let key = API_KEY.to_ascii_lowercase();
    assert!(checks.iter().all(|r| has_bearer(r, &key) && !has_bearer(r, "plan-access")), "check on the key");
    assert!(rewrites.iter().all(|r| has_bearer(r, "plan-access") && !has_bearer(r, &key)), "rewrites on the plan");

    // The check is real money, the rewrites a known zero; the summary adds them up.
    let ledger = ledger_rows(&db);
    let cost_of = |op: &str| -> Vec<Option<i64>> {
        ledger.iter().filter(|(o, _)| (o == "clickbait_check") == (op == "check")).map(|(_, c)| *c).collect()
    };
    assert_eq!(cost_of("check"), [Some(40); 3], "{ledger:?}");
    assert!(cost_of("rest").iter().all(|c| *c == Some(0)), "{ledger:?}");
    assert_eq!(r.cost, Some(120));
    assert_eq!(rewritten(&db).len(), 3);
}

#[tokio::test]
async fn a_split_run_stays_within_the_cost_limit() {
    let db = seed_headlines();
    let mut cfg = split_config();
    cfg.limits.max_cost = Some(1);
    let sid = session(&db, &cfg);
    let m = mock(Arc::new(split_reply)).await;
    let r = split_runner(&db, &m, &Default::default()).run(sid, YES).await.unwrap();
    assert_eq!(r.final_status, Some(SessionStatus::Completed), "the check is skipped, the plan work goes on");
    assert!(m.requests().iter().all(|r| !is_decision(r)), "the limit stops the check before it is sent");
    assert_eq!(r.cost, Some(0));
}

#[tokio::test]
async fn no_credit_on_a_split_run_continues_on_the_plan_without_the_check() {
    let db = seed_headlines();
    let mut cfg = split_config();
    cfg.clickbait.batch_size = 50;
    let sid = session(&db, &cfg);
    let m = mock(Arc::new(|r: &Recorded, n| if is_decision(r) { no_credit() } else { split_reply(r, n) })).await;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let r = split_runner(&db, &m, &Default::default()).with_progress(tx).run(sid, YES).await.unwrap();
    assert_eq!(r.final_status, Some(SessionStatus::Completed), "the plan still pays for the rewrites");
    assert_eq!(r.stop_reason, None);
    assert_eq!(m.requests().iter().filter(|r| is_decision(r)).count(), 1, "an empty account is not retried");
    assert_eq!((r.headlines.classified, r.headlines.fallbacks, r.headlines.check_errors), (0, 6, 1));
    assert_eq!(rewritten(&db).len(), 6, "every headline goes to the rewriting model");
    let mut notes = Vec::new();
    while let Ok(p) = rx.try_recv() {
        if let Progress::Note(n) = p {
            notes.push(n);
        }
    }
    assert!(notes.iter().any(|n| n.contains("no credit left") && !n.contains("  ")), "{notes:?}");
    assert_eq!(r.cost, Some(0), "a refused check is not charged");
}

#[tokio::test]
async fn a_split_run_needs_the_key_for_its_check() {
    let db = seed_headlines();
    let sid = session(&db, &split_config());
    let m = mock(Arc::new(split_reply)).await;
    let saved: Saved = Default::default();
    let plan = |m: &Mock| {
        let session = Session::resume(servers(m), "oaiapp_test".into(), "r1".into(), persist(&saved)).unwrap();
        Client::new(Endpoint::chatgpt(Arc::new(session)), fast()).unwrap()
    };
    let without = Runner::new(db.clone(), plan(&m), Catalog::builtin(), Control::default());
    assert!(matches!(without.run(sid, YES).await.unwrap_err(), RunError::NoCheckClient));
    // The plan's own token does not count as the key.
    let wrong = Runner::new(db.clone(), plan(&m), Catalog::builtin(), Control::default()).with_check_client(plan(&m));
    assert!(matches!(wrong.run(sid, YES).await.unwrap_err(), RunError::NoCheckClient));
    assert_eq!(m.count(), 0, "nothing is sent");
    // An API key can't stand in for the plan either.
    let key = runner(&db, Provider::Openai, &m.base, Control::default());
    assert!(matches!(key.run(sid, YES).await.unwrap_err(), RunError::BillingMismatch { .. }));
}

#[tokio::test]
async fn a_paused_split_run_resumes_and_repeats_nothing() {
    let db = seed_headlines();
    let sid = session(&db, &split_config());
    let plan_back = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let back = plan_back.clone();
    let m = mock(Arc::new(move |r: &Recorded, n| {
        // The plan's limit on the rewrite pauses the run after the check.
        if r.path == "/v1/responses" && !back.load(Ordering::SeqCst) {
            return MockReply {
                status: 429,
                body: json!({"error": {"code": "subscription_sharing_usage_limit_exceeded", "message": "limit"}}),
                delay: Duration::ZERO,
            };
        }
        split_reply(r, n)
    }))
    .await;
    let saved: Saved = Default::default();
    let r = split_runner(&db, &m, &saved).run(sid, YES).await.unwrap();
    assert_eq!(r.final_status, Some(SessionStatus::Paused));
    let checks = |m: &Mock| m.requests().iter().filter(|r| is_decision(r)).count();
    let first = checks(&m);
    assert_eq!(first, 3);

    plan_back.store(true, Ordering::SeqCst);
    let r = split_runner(&db, &m, &saved).run(sid, YES).await.unwrap();
    assert_eq!(r.final_status, Some(SessionStatus::Completed));
    assert_eq!(checks(&m), first, "ratings are remembered");
    assert_eq!(rewritten(&db).len(), 3);
}

#[tokio::test]
async fn a_rate_limit_is_still_retried() {
    let db = seed(3);
    let sid = session(&db, &config(Provider::Openai, &[Task::Labels]));
    let good = good_model(Provider::Openai);
    let m = mock(Arc::new(move |r: &Recorded, n| {
        if n == 0 {
            MockReply {
                status: 429,
                body: json!({"error": {"message": "Rate limit reached", "type": "requests", "code": "rate_limit_exceeded"}}),
                delay: Duration::ZERO,
            }
        } else {
            good(r, n)
        }
    }))
    .await;
    let r = runner(&db, Provider::Openai, &m.base, Control::default()).run(sid, YES).await.unwrap();
    assert_eq!(r.final_status, Some(SessionStatus::Completed));
    assert_eq!(m.count(), 2);
}

// ---- Chat Completions (Mistral, own server) --------------------------------------------

fn chat_request() -> juttusihti_ai::Request {
    juttusihti_ai::Request {
        model: "local-model".into(),
        system: "s".into(),
        user: "u".into(),
        schema_name: "x".into(),
        schema: json!({"type": "object"}),
        max_output_tokens: 10,
        reasoning_effort: None,
        web_search: None,
        schema_in_prompt: false,
    }
}

fn chat_ok() -> MockReply {
    ok(json!({"choices": [{"message": {"content": "{\"a\":1}"}, "finish_reason": "stop"}],
              "usage": {"prompt_tokens": 5, "completion_tokens": 2}}))
}

#[tokio::test]
async fn json_schema_rejection_falls_back_once() {
    let m = mock(Arc::new(|r: &Recorded, n| {
        if n == 0 {
            assert_eq!(r.body["response_format"]["type"], "json_schema");
            MockReply {
                status: 400,
                body: json!({"error": {"message": "response_format json_schema not supported"}}),
                delay: Duration::ZERO,
            }
        } else {
            chat_ok()
        }
    }))
    .await;
    let client = Client::new(Endpoint::server(m.base.clone(), None, true), fast()).unwrap();
    client.complete(&chat_request()).await.unwrap();
    let seen = m.requests();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[1].path, "/v1/chat/completions");
    assert_eq!(seen[1].body["response_format"]["type"], "json_object");
    assert!(!seen[1].headers.to_lowercase().contains("authorization"));
    client.complete(&chat_request()).await.unwrap();
    let seen = m.requests();
    assert_eq!(seen.len(), 3);
    assert_eq!(seen[2].body["response_format"]["type"], "json_object");
}

#[tokio::test]
async fn mistral_asks_for_the_least_thinking_the_model_accepts() {
    // Mistral Large 4 always reasons and rejects "none"; Small 4 accepts it. Thinking counts
    // against the reply length, so a model left at its default ("high") runs out of room.
    let m = mock(Arc::new(|r: &Recorded, _| {
        if r.body["reasoning_effort"] == "none" {
            MockReply {
                status: 400,
                body: json!({"message": "Invalid reasoning_effort 'none' for this model. Supported: low, medium, high"}),
                delay: Duration::ZERO,
            }
        } else {
            chat_ok()
        }
    }))
    .await;
    let mistral = |base: &str| {
        Client::new(
            Endpoint { provider: Provider::Mistral, base_url: base.into(), auth: Auth::ApiKey(API_KEY.into()) },
            fast(),
        )
        .unwrap()
    };
    let client = mistral(&m.base);
    client.complete(&chat_request()).await.unwrap();
    let seen = m.requests();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[0].body["reasoning_effort"], "none");
    assert_eq!(seen[1].body["reasoning_effort"], "low");
    client.complete(&chat_request()).await.unwrap();
    assert_eq!(m.requests()[2].body["reasoning_effort"], "low", "remembered for the run");

    // Parallel requests that are all turned down together step down one level, not one each.
    let parallel = mock(Arc::new(|r: &Recorded, _| {
        if r.body["reasoning_effort"] == "none" {
            MockReply {
                status: 400,
                body: json!({"message": "reasoning_effort none is not supported for this model"}),
                delay: Duration::from_millis(50),
            }
        } else {
            chat_ok()
        }
    }))
    .await;
    let client = mistral(&parallel.base);
    let req = chat_request();
    let replies = futures_util::future::join_all((0..4).map(|_| client.complete(&req))).await;
    assert!(replies.iter().all(|r| r.is_ok()), "{replies:?}");
    let retries: Vec<_> = parallel.requests().into_iter().filter(|r| r.body["reasoning_effort"] != "none").collect();
    assert_eq!(retries.len(), 4);
    assert!(retries.iter().all(|r| r.body["reasoning_effort"] == "low"), "every retry asks for low");

    // A model that rejects both levels runs without the setting.
    let strict = mock(Arc::new(|r: &Recorded, _| {
        if r.body.get("reasoning_effort").is_some() {
            MockReply {
                status: 400,
                body: json!({"message": "reasoning_effort is not supported"}),
                delay: Duration::ZERO,
            }
        } else {
            chat_ok()
        }
    }))
    .await;
    mistral(&strict.base).complete(&chat_request()).await.unwrap();
    let seen = strict.requests();
    assert_eq!(seen.len(), 3);
    assert!(seen[2].body.get("reasoning_effort").is_none());

    // Self-hosted servers never get the field.
    let server = mock(Arc::new(|_: &Recorded, _| chat_ok())).await;
    Client::new(Endpoint::server(server.base.clone(), None, true), fast())
        .unwrap()
        .complete(&chat_request())
        .await
        .unwrap();
    assert!(server.requests()[0].body.get("reasoning_effort").is_none());
}

#[tokio::test]
async fn gemini_used_up_quota_is_reported_not_retried() {
    // What Google sends when a key's daily or billing quota is gone: no RetryInfo.
    let m = mock(Arc::new(|_: &Recorded, _| MockReply {
        status: 429,
        body: json!({"error": {"code": 429, "status": "RESOURCE_EXHAUSTED",
            "message": "You exceeded your current quota, please check your plan and billing details.",
            "details": [{"@type": "type.googleapis.com/google.rpc.Help", "links": []}]}}),
        delay: Duration::ZERO,
    }))
    .await;
    let client = Client::new(
        Endpoint { provider: Provider::Gemini, base_url: m.base.clone(), auth: Auth::ApiKey(API_KEY.into()) },
        fast(),
    )
    .unwrap();
    let req = juttusihti_ai::Request { model: "gemini-3.8-flash".into(), ..chat_request() };
    match client.complete(&req).await {
        Err(AiError::NoCredit(msg)) => {
            assert!(msg.starts_with("Google says your Gemini API key's quota is used up."), "{msg}")
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(m.count(), 1, "not retried");

    // A per-minute limit comes with RetryInfo and is still retried.
    let busy = mock(Arc::new(|_: &Recorded, n| {
        if n == 0 {
            MockReply {
                status: 429,
                body: json!({"error": {"code": 429, "status": "RESOURCE_EXHAUSTED",
                    "message": "You exceeded your current quota, please check your plan and billing details.",
                    "details": [{"@type": "type.googleapis.com/google.rpc.RetryInfo", "retryDelay": "1s"}]}}),
                delay: Duration::ZERO,
            }
        } else {
            MockReply { status: 200, body: envelope(Provider::Gemini, &json!({"a": 1}), 5, 2), delay: Duration::ZERO }
        }
    }))
    .await;
    let client = Client::new(
        Endpoint { provider: Provider::Gemini, base_url: busy.base.clone(), auth: Auth::ApiKey(API_KEY.into()) },
        fast(),
    )
    .unwrap();
    client.complete(&req).await.unwrap();
    assert_eq!(busy.count(), 2);
}

fn conversation_ok() -> MockReply {
    ok(json!({"object": "conversation.response", "outputs": [
        {"object": "entry", "type": "tool.execution", "name": "web_search",
         "info": {"result": "{\"r1\": {\"url\": \"https://news.err.ee/1\", \"title\": \"ERR\"}}"}},
        {"object": "entry", "type": "message.output", "content": "{\"a\":1}"}
    ], "usage": {"prompt_tokens": 5, "completion_tokens": 2, "connector_tokens": 100, "connectors": {"web_search": 1}}}))
}

#[tokio::test]
async fn mistral_fact_check_search_uses_conversations() {
    let mistral = |base: &str| {
        Client::new(
            Endpoint { provider: Provider::Mistral, base_url: base.into(), auth: Auth::ApiKey(API_KEY.into()) },
            fast(),
        )
        .unwrap()
    };
    let searching = juttusihti_ai::Request {
        web_search: Some(juttusihti_ai::WebSearch { max_uses: 3, low_context: true }),
        ..chat_request()
    };
    // Large 4 turns down "no thinking": the retry asks for "low", inside completion_args.
    let m = mock(Arc::new(|r: &Recorded, _| {
        if r.body["completion_args"]["reasoning_effort"] == "none" {
            MockReply {
                status: 400,
                body: json!({"message": "reasoning_effort none is not supported for this model"}),
                delay: Duration::ZERO,
            }
        } else {
            conversation_ok()
        }
    }))
    .await;
    let client = mistral(&m.base);
    let reply = client.complete(&searching).await.unwrap();
    assert_eq!(reply.web.searches, 1);
    assert_eq!(reply.web.sources[0].url, "https://news.err.ee/1");
    assert_eq!(reply.usage.input, 105);
    let seen = m.requests();
    assert_eq!(seen.len(), 2);
    assert!(seen.iter().all(|r| r.path == "/v1/conversations" && r.body["store"] == false));
    assert_eq!(seen[1].body["completion_args"]["reasoning_effort"], "low");
    assert!(seen[1].body.get("reasoning_effort").is_none());
    assert!(seen[0].headers.to_lowercase().contains(&API_KEY.to_lowercase()));

    // A json_schema rejection is reported, never retried without the search on Chat Completions.
    let strict = mock(Arc::new(|_: &Recorded, _| MockReply {
        status: 400,
        body: json!({"message": "response_format json_schema is not supported"}),
        delay: Duration::ZERO,
    }))
    .await;
    assert!(mistral(&strict.base).complete(&searching).await.is_err());
    assert!(strict.requests().iter().all(|r| r.path == "/v1/conversations"));

    // Without a search, Mistral stays on Chat Completions.
    let chat = mock(Arc::new(|_: &Recorded, _| chat_ok())).await;
    mistral(&chat.base).complete(&chat_request()).await.unwrap();
    assert_eq!(chat.requests()[0].path, "/v1/chat/completions");
}

#[tokio::test]
async fn mistral_402_is_allowance_message() {
    let m = mock(Arc::new(|_: &Recorded, _| MockReply {
        status: 402,
        body: json!({"message": "payment required"}),
        delay: Duration::ZERO,
    }))
    .await;
    let client = Client::new(
        Endpoint { provider: Provider::Mistral, base_url: m.base.clone(), auth: Auth::ApiKey(API_KEY.into()) },
        fast(),
    )
    .unwrap();
    match client.complete(&chat_request()).await {
        Err(AiError::NoCredit(msg)) => {
            assert!(msg.starts_with("Your Mistral plan's API allowance is used up."), "{msg}")
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(m.count(), 1, "not retried");
}

#[tokio::test]
async fn mistral_402_pauses_a_run_with_the_allowance_message() {
    let db = seed(3);
    let sid = session(&db, &config(Provider::Mistral, &[Task::Labels]));
    let m = mock(Arc::new(|_: &Recorded, _| MockReply {
        status: 402,
        body: json!({"message": "payment required"}),
        delay: Duration::ZERO,
    }))
    .await;
    let r = runner(&db, Provider::Mistral, &m.base, Control::default()).run(sid, YES).await.unwrap();
    assert_eq!(r.final_status, Some(SessionStatus::Paused));
    let reason = r.stop_reason.unwrap();
    assert!(reason.starts_with("Your Mistral plan's API allowance is used up."), "{reason}");
    assert!(!reason.contains("OpenAI"), "{reason}");
}

#[tokio::test]
async fn list_models_follows_pages() {
    let m = mock(Arc::new(|r, _| {
        if r.path.contains("after_id=m2") {
            ok(json!({"data": [{"id": "m3", "display_name": "Third"}], "has_more": false, "last_id": "m3"}))
        } else {
            ok(json!({"data": [{"id": "m1"}, {"id": "m2"}], "has_more": true, "last_id": "m2"}))
        }
    }))
    .await;
    let client = Client::new(
        Endpoint { provider: Provider::Anthropic, base_url: m.base.clone(), auth: Auth::ApiKey(API_KEY.into()) },
        fast(),
    )
    .unwrap();
    let models = client.list_models().await.unwrap();
    assert_eq!(models.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), ["m1", "m2", "m3"]);
    let seen = m.requests();
    assert_eq!(seen.len(), 2);
    assert!(seen[0].headers.starts_with("GET /v1/models?limit=1000 "));
    assert!(seen[0].headers.to_ascii_lowercase().contains("x-api-key: test-key-123"));
}

#[tokio::test]
async fn server_model_ids_with_colons_and_slashes_are_sent() {
    let m = mock(Arc::new(|_: &Recorded, _| chat_ok())).await;
    let client = Client::new(Endpoint::server(m.base.clone(), None, true), fast()).unwrap();
    for id in ["qwen3:14b", "meta-llama/Llama-3.1-8B-Instruct", "llama3.2:latest"] {
        let req = juttusihti_ai::Request { model: id.into(), ..chat_request() };
        client.complete(&req).await.unwrap_or_else(|e| panic!("{id}: {e}"));
    }
    let seen = m.requests();
    assert_eq!(seen.len(), 3);
    assert_eq!(seen[0].body["model"], "qwen3:14b");
    assert_eq!(seen[1].body["model"], "meta-llama/Llama-3.1-8B-Instruct");
    assert!(seen.iter().all(|r| r.path == "/v1/chat/completions"), "the id stays out of the URL");
}

#[tokio::test]
async fn gemini_still_rejects_ids_that_would_change_the_url() {
    let m = mock(Arc::new(|_: &Recorded, _| chat_ok())).await;
    let client = Client::new(
        Endpoint { provider: Provider::Gemini, base_url: m.base.clone(), auth: Auth::ApiKey(API_KEY.into()) },
        fast(),
    )
    .unwrap();
    for id in ["model:generateContent?x", "../x", "org/model"] {
        let req = juttusihti_ai::Request { model: id.into(), ..chat_request() };
        assert!(matches!(client.complete(&req).await, Err(AiError::InvalidModel)), "{id}");
        assert!(matches!(client.count_tokens(&req).await, Err(AiError::InvalidModel)), "{id}");
    }
    assert_eq!(m.count(), 0);
}

// ---- self-hosted servers --------------------------------------------------------------

#[tokio::test]
async fn server_run_notes_model_loading() {
    let db = seed(2);
    let mut cfg = config(Provider::OpenaiCompatible, &[Task::Labels]);
    cfg.billing = Billing::OwnServer;
    cfg.parallel_requests = 1;
    let sid = session(&db, &cfg);
    let m = mock(Arc::new(|r: &Recorded, _| {
        let user = r.body["messages"][1]["content"].as_str().unwrap_or_default().to_string();
        let items = articles_in(&user);
        let payload = json!({"articles": items.iter().map(|a| json!({
            "id": a["id"], "labels": ["Politiikka"], "entities": [], "relevance": null, "headline": null
        })).collect::<Vec<_>>()});
        ok(json!({
            "choices": [{"message": {"content": payload.to_string()}, "finish_reason": "stop"}],
            "usage": {"prompt_tokens": 100, "completion_tokens": 20}
        }))
    }))
    .await;
    let client = Client::new(Endpoint::server(m.base.clone(), None, true), fast()).unwrap();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let runner = Runner::new(db.clone(), client, Catalog::builtin(), Control::default()).with_progress(tx);
    runner.run(sid, YES).await.unwrap();
    drop(runner);
    let mut notes = Vec::new();
    while let Some(p) = rx.recv().await {
        if let Progress::Note(n) = p {
            notes.push(n);
        }
    }
    let loading = "Waiting for the model to load…";
    assert_eq!(notes.first().map(String::as_str), Some(loading));
    assert_eq!(notes.iter().filter(|n| *n == loading).count(), 1, "once per run");
}

fn server_run(db: &Arc<Mutex<Store>>, base: &str) -> (Runner, i64) {
    let mut cfg = config(Provider::OpenaiCompatible, &[Task::Labels]);
    cfg.billing = Billing::OwnServer;
    cfg.model = "qwen3:14b".into();
    cfg.parallel_requests = 1;
    let sid = session(db, &cfg);
    let client = Client::new(Endpoint::server(base.into(), None, true), fast()).unwrap();
    (Runner::new(db.clone(), client, Catalog::builtin(), Control::default()), sid)
}

#[tokio::test]
async fn an_unreachable_server_is_named_in_plain_words() {
    let db = seed(2);
    // A port nothing listens on: bind, note the address, close.
    let base = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://{}", l.local_addr().unwrap())
    };
    let (runner, sid) = server_run(&db, &base);
    let r = runner.run(sid, YES).await.unwrap();
    assert_eq!(r.final_status, Some(SessionStatus::Failed));
    let reason = r.stop_reason.unwrap();
    let host = base.trim_start_matches("http://");
    assert_eq!(reason, format!("Nothing answered at {host}. Is the server running and reachable from this computer?"));
}

#[tokio::test]
async fn a_server_without_the_model_says_so() {
    let db = seed(2);
    let m = mock(Arc::new(|_: &Recorded, _| MockReply {
        status: 404,
        body: json!({"error": {"message": "model \"qwen3:14b\" not found, try pulling it first"}}),
        delay: Duration::ZERO,
    }))
    .await;
    let (runner, sid) = server_run(&db, &m.base);
    let r = runner.run(sid, YES).await.unwrap();
    assert_eq!(r.final_status, Some(SessionStatus::Failed));
    assert_eq!(r.stop_reason.as_deref(), Some("The server doesn't have qwen3:14b loaded."));
}

#[test]
fn only_servers_get_plain_failure_words() {
    // Categorize, compare and simplify in the app report errors through `describe_error`.
    let down = AiError::NotSent("error sending request".into());
    let server = Client::new(Endpoint::server("http://192.168.1.50:11434".into(), None, true), fast()).unwrap();
    assert_eq!(
        server.describe_error("qwen3:14b", &down),
        "Nothing answered at 192.168.1.50:11434. Is the server running and reachable from this computer?"
    );
    let missing = AiError::Status { status: 404, message: "not found".into() };
    assert_eq!(server.describe_error("qwen3:14b", &missing), "The server doesn't have qwen3:14b loaded.");
    let mistral = Client::new(Endpoint::official(Provider::Mistral, API_KEY.into()), fast()).unwrap();
    assert_eq!(mistral.describe_error("m", &missing), missing.to_string());
}

#[tokio::test]
async fn other_providers_do_not_note_model_loading() {
    let db = seed(1);
    let cfg = config(Provider::Anthropic, &[Task::Labels]);
    let sid = session(&db, &cfg);
    let m = mock(Arc::new(good_model(Provider::Anthropic))).await;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let runner = runner(&db, Provider::Anthropic, &m.base, Control::default()).with_progress(tx);
    runner.run(sid, YES).await.unwrap();
    drop(runner);
    while let Some(p) = rx.recv().await {
        assert!(!matches!(p, Progress::Note(n) if n.contains("load")));
    }
}
