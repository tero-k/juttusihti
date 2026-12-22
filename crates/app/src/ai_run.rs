//! Runs an approved AI analysis session: its credentials, its progress and the place lookup
//! after it. AI analysis and the ✨ panel both run through here.

use std::io::ErrorKind;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use juttusihti_ai::{Approval, Control, Progress, RunSummary};
use juttusihti_core::SessionStatus;
use juttusihti_core::analysis::{AnalysisConfig, Task};
use juttusihti_core::budget::Limits;
use juttusihti_core::estimate::Estimate;
use juttusihti_core::places::KEY_PLACE_LOOKUPS;
use juttusihti_core::pricing::{Billing, Catalog, Micros, Provider, format_usd};
use juttusihti_core::servers::{Server, ServerId};
use juttusihti_core::store::Store;

use crate::research::local_today;
use crate::run_lock::{self, RunLock};

#[derive(Debug, Clone)]
pub enum RunEvent {
    Progress(Progress),
    Finished(Result<RunSummary, String>),
}

/// Shown when another window, or another part of this one, is running the session.
const RUNS_ELSEWHERE: &str = "This run is already going in another window.";

/// Takes the lock that shows the run is going. A lock that cannot be made does not stop the run.
fn lock_run(shared: &Mutex<Store>, session: i64) -> Result<Option<RunLock>, String> {
    // Taking the lock can wait a moment, so the database is let go first.
    let path = {
        let store = shared.lock().map_err(|_| "database lock poisoned".to_string())?;
        store.conn().path().map(PathBuf::from)
    };
    match run_lock::hold(path.as_deref(), session) {
        Ok(lock) => Ok(lock),
        Err(e) if e.kind() == ErrorKind::WouldBlock => Err(RUNS_ELSEWHERE.into()),
        Err(e) => {
            tracing::warn!(session, error = %e, "could not lock the run; running without a lock");
            Ok(None)
        }
    }
}

/// Why a run may not start or go on under `limits`, if its model has no known price: nothing could
/// stop it without a token limit, and a cost limit it was sent with would no longer hold.
pub fn unpriced_problem(catalog: &Catalog, config: &AnalysisConfig, limits: &Limits) -> Option<String> {
    let model = &config.model;
    if limits.allow_unpriced() || catalog.knows_cost(config.provider, model, config.billing, local_today()) {
        return None;
    }
    Some(if limits.max_cost.is_some() && !limits.allow_unknown_cost {
        format!(
            "The app does not know the price of {model}, so this run cannot keep to its cost limit and cannot go on. \
             You can send a new run instead."
        )
    } else {
        format!("No price is known for the model {model}, so this run needs a token limit.")
    })
}

/// Shown when the run is no longer what the user saw when they pressed the button.
const CHANGED_ELSEWHERE: &str = "This run has changed since it was shown here, so nothing was sent.";

/// Saves the limits the run was approved with. The run's lock is held, so no other window runs it.
fn approve_limits(shared: &Mutex<Store>, id: i64, shown: &Limits, new: &Limits) -> Result<(), String> {
    let store = shared.lock().map_err(|_| "database lock poisoned".to_string())?;
    match store.approve_limits(id, shown, new) {
        Ok(true) => Ok(()),
        Ok(false) => Err(CHANGED_ELSEWHERE.into()),
        Err(e) => Err(format!("The limits could not be saved, so nothing was sent: {e}")),
    }
}

/// Runs an approved session with the stored credentials for its billing
/// (and the OpenAI API key for a clickbait check paid with API credit),
/// streaming progress. The caller has already obtained the user's consent, for `config` with
/// `limits`; those are saved with the run first if they are new.
pub fn run_session(
    shared: std::sync::Arc<std::sync::Mutex<juttusihti_core::store::Store>>,
    catalog: Catalog,
    id: i64,
    config: &AnalysisConfig,
    limits: Limits,
    control: Control,
) -> impl iced::futures::Stream<Item = RunEvent> + use<> {
    let clients = clients(config, shared.clone());
    run_with(shared, catalog, id, config, limits, control, clients)
}

/// The run's client, and one for a clickbait check paid with API credit.
type Clients = (juttusihti_ai::Client, Option<juttusihti_ai::Client>);

/// The clients for a run, from the stored credentials.
fn clients(
    config: &AnalysisConfig,
    shared: Arc<Mutex<Store>>,
) -> impl Future<Output = Result<Clients, String>> + use<> {
    let (provider, billing, server) = (config.provider, config.billing, config.server.as_ref().map(|s| s.id));
    let check_on_api_credit = config.check_on_api_credit();
    async move {
        let client = client(provider, billing, server, &shared).await?;
        if !check_on_api_credit {
            return Ok((client, None));
        }
        let endpoint = api_key_endpoint(Provider::Openai).await?;
        let policy = juttusihti_ai::RetryPolicy::for_provider(endpoint.provider);
        let check = juttusihti_ai::Client::new(endpoint, policy).map_err(|e| e.to_string())?;
        Ok((client, Some(check)))
    }
}

/// [`run_session`] with the given clients, which are made once the run is locked.
fn run_with<C: Future<Output = Result<Clients, String>>>(
    shared: Arc<Mutex<Store>>,
    catalog: Catalog,
    id: i64,
    config: &AnalysisConfig,
    limits: Limits,
    control: Control,
    clients: C,
) -> impl iced::futures::Stream<Item = RunEvent> + use<C> {
    let ready = match unpriced_problem(&catalog, config, &limits) {
        Some(why) => Err(why),
        None => model_to_send(&config.model).map(|_| ()),
    };
    let entities = config.tasks.contains(&Task::Entities);
    let shown = config.limits;
    iced::stream::channel(64, async move |mut out: iced::futures::channel::mpsc::Sender<RunEvent>| {
        use iced::futures::SinkExt;
        let lock = match ready.and_then(|()| lock_run(&shared, id)) {
            Ok(lock) => lock,
            Err(e) => {
                let _ = out.send(RunEvent::Finished(Err(e))).await;
                return;
            }
        };
        let clients = match clients.await {
            // After all that can keep a run from starting here. The runner's own checks come later: if
            // one fails, the limits stay as approved, nothing is sent and the run can be resumed.
            Ok(c) => approve_limits(&shared, id, &shown, &limits).map(|()| c),
            Err(e) => Err(e),
        };
        let (client, check_client) = match clients {
            Ok(c) => c,
            Err(e) => {
                drop(lock);
                let _ = out.send(RunEvent::Finished(Err(e))).await;
                return;
            }
        };
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut runner = juttusihti_ai::Runner::new(shared.clone(), client, catalog, control.clone()).with_progress(tx);
        if let Some(c) = check_client {
            runner = runner.with_check_client(c);
        }
        // The lock goes with the runner, which keeps going if this stream is dropped.
        let handle = tokio::spawn(async move { (runner.run(id, Approval { consent_to_send: true }).await, lock) });
        let mut spent = (0, None);
        while let Some(p) = rx.recv().await {
            if let Progress::Call { tokens, cost, .. } = &p {
                spent = (*tokens, *cost);
            }
            let _ = out.send(RunEvent::Progress(p)).await;
        }
        let (result, lock) = match handle.await {
            Ok((result, lock)) => (result.map_err(|e| e.to_string()), lock),
            Err(e) => (Err(format!("analysis task failed: {e}")), None),
        };
        let completed = matches!(&result, Ok(r) if r.final_status == Some(SessionStatus::Completed));
        if completed && entities {
            lookup_places_after_run(&shared, &control, spent, &mut out).await;
        }
        // Released first, so that the run can be resumed as soon as it is shown as finished.
        drop(lock);
        let _ = out.send(RunEvent::Finished(result)).await;
    })
}

/// Whether the user has switched place lookups on.
pub(crate) fn place_lookups_on(store: &Store) -> bool {
    store.setting(KEY_PLACE_LOOKUPS).ok().flatten().as_deref() == Some("1")
}

/// What to tell the user before a run about places going to Wikidata; nothing when lookups are off.
pub(crate) fn places_note(lookups_on: bool) -> Option<&'static str> {
    lookups_on.then_some(
        "Place names found are then looked up on Wikidata to put them on the map; only the names, a language code and the IDs of the items found are sent.",
    )
}

/// Stage name of the place lookup after a run; its "requests" count is places.
pub(crate) const PLACES_STAGE: &str = "Looking up places on Wikidata";

/// Looks up the places the run found, reporting progress. Does nothing when lookups are off or
/// nothing is waiting, so no stage shows then.
async fn lookup_places_after_run(
    shared: &Arc<Mutex<Store>>,
    control: &Control,
    spent: (u64, Option<Micros>),
    out: &mut iced::futures::channel::mpsc::Sender<RunEvent>,
) {
    use iced::futures::SinkExt;
    const LIMIT: u32 = 200;
    let total = match shared.lock() {
        Ok(s) if place_lookups_on(&s) => s.pending_places(LIMIT).map(|p| p.len()).unwrap_or_else(|e| {
            tracing::warn!(error = %e, "could not list places waiting for lookup");
            0
        }),
        _ => 0,
    };
    if total == 0 {
        return;
    }
    let Ok(wd) = juttusihti_ai::places::Wikidata::new() else { return };
    let _ = out.send(RunEvent::Progress(Progress::Stage { name: PLACES_STAGE, requests: total })).await;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let lookup = juttusihti_ai::places::lookup_places(shared, &wd, LIMIT, move |done, total| {
        let _ = tx.send((done, total));
    });
    tokio::pin!(lookup);
    let note = |done: usize, total: usize| {
        RunEvent::Progress(Progress::Note(format!("{PLACES_STAGE} \u{b7} {done} of {total}")))
    };
    let mut last: Option<(usize, usize)> = None;
    let mut reported = None;
    let mut watch = tokio::time::interval(std::time::Duration::from_millis(250));
    // Pause or cancel drops the lookup; that is safe because each place is saved as it is done.
    let summary = loop {
        tokio::select! {
            summary = &mut lookup => break Some(summary),
            _ = watch.tick() => {
                if control.is_stopping() {
                    break None;
                }
            }
            Some((done, total)) = rx.recv() => {
                last = Some((done, total));
                let call = Progress::Call { stage: PLACES_STAGE, done, total, tokens: spent.0, cost: spent.1 };
                let _ = out.send(RunEvent::Progress(call)).await;
                if done % 10 == 0 {
                    reported = last;
                    let _ = out.send(note(done, total)).await;
                }
            }
        }
    };
    while let Ok(l) = rx.try_recv() {
        last = Some(l);
    }
    if let Some((done, total)) = last.filter(|l| Some(*l) != reported) {
        let _ = out.send(note(done, total)).await;
    }
    let Some(summary) = summary else {
        let line = "Place lookup stopped. The rest stay unplaced and are tried next time.".to_string();
        let _ = out.send(RunEvent::Progress(Progress::Note(line))).await;
        return;
    };
    let line = format!(
        "Places: {} put on the map, {} not found on Wikidata, {} from saved places.",
        summary.placed, summary.not_found, summary.from_saved
    );
    let _ = out.send(RunEvent::Progress(Progress::Note(line))).await;
    if let Some(reason) = summary.stopped {
        let line = format!("Place lookup stopped: {reason}. The rest stay unplaced and are tried next time.");
        let _ = out.send(RunEvent::Progress(Progress::Note(line))).await;
    }
}

/// A client for a run billed with `billing`: the shared ChatGPT plan session, the provider's
/// stored API key, or the chosen self-hosted server. It has the retry policy of its provider and, for a self-hosted
/// server, the server's name for the usage ledger.
pub(crate) async fn client(
    provider: Provider,
    billing: Billing,
    server: Option<ServerId>,
    db: &Arc<Mutex<Store>>,
) -> Result<juttusihti_ai::Client, String> {
    let (endpoint, name) = resolve(provider, billing, server, db).await?;
    let policy = juttusihti_ai::RetryPolicy::for_provider(endpoint.provider);
    juttusihti_ai::Client::new(endpoint, policy).map(|c| c.with_server_name(name)).map_err(|e| e.to_string())
}

/// The running cost shown when a run starts: unknown for an unpriced model (so it never shows
/// $0.00 while a server loads the model), else zero.
pub(crate) fn starting_cost(estimate: Option<&Estimate>) -> Option<Micros> {
    match estimate {
        Some(e) if e.expected().cost.is_none() => None,
        _ => Some(0),
    }
}

/// The model of a run, which is never empty.
pub(crate) fn model_to_send(model: &str) -> Result<String, String> {
    match model.trim() {
        "" => Err(juttusihti_core::ai_defaults::NO_MODEL.into()),
        m => Ok(m.to_string()),
    }
}

async fn resolve(
    provider: Provider,
    billing: Billing,
    server: Option<ServerId>,
    db: &Arc<Mutex<Store>>,
) -> Result<(juttusihti_ai::Endpoint, Option<String>), String> {
    if provider == Provider::OpenaiCompatible {
        let db = db.clone();
        let found = tokio::task::spawn_blocking(move || -> Result<Option<Server>, String> {
            let store = db.lock().map_err(|_| "database lock poisoned".to_string())?;
            Ok(store.servers().map_err(|e| e.to_string())?.into_iter().find(|s| Some(s.id) == server))
        })
        .await
        .map_err(|e| e.to_string())??;
        let key = match found.as_ref() {
            Some(s) => {
                let id = s.id;
                tokio::task::spawn_blocking(move || crate::secrets::get_server_key(id))
                    .await
                    .map_err(|e| e.to_string())??
            }
            None => None,
        };
        let name = found.as_ref().map(|s| s.name.clone());
        return server_endpoint(found, billing, key).await.map(|e| (e, name));
    }
    match billing {
        Billing::ChatGptPlan => crate::plan::session().await.map(juttusihti_ai::Endpoint::chatgpt),
        Billing::ApiKey => api_key_endpoint(provider).await,
        Billing::OwnServer => Err("Only a self-hosted server can run as your own server.".into()),
    }
    .map(|e| (e, None))
}

/// The endpoint of a self-hosted server. Its address is checked again here, as it may
/// have been saved on another network or resolve somewhere else now.
async fn server_endpoint(
    server: Option<Server>,
    billing: Billing,
    key: Option<String>,
) -> Result<juttusihti_ai::Endpoint, String> {
    let Some(server) = server else {
        return Err("The server chosen in AI setup no longer exists. Pick one under AI setup.".into());
    };
    let reach = juttusihti_ai::server_address::check(&server.base_url).await.map_err(|e| e.to_string())?;
    if billing == Billing::OwnServer && !reach.home {
        return Err(format!(
            "{} is no longer on your home network, so it can't run as a free server. Check its address under AI setup.",
            server.name
        ));
    }
    // Bill as the session was approved: a server saved as paid stays paid even if its address
    // now checks as home (the runner refuses a mismatch).
    Ok(juttusihti_ai::Endpoint::server(server.base_url, key, billing == Billing::OwnServer))
}

/// The endpoint for a provider's stored API key.
async fn api_key_endpoint(provider: Provider) -> Result<juttusihti_ai::Endpoint, String> {
    match tokio::task::spawn_blocking(move || crate::secrets::get(provider)).await {
        Ok(Ok(Some(k))) => Ok(juttusihti_ai::Endpoint::official(provider, k)),
        Ok(Ok(None)) => Err(format!("No API key for {provider}. Add one under AI setup.")),
        Ok(Err(e)) => Err(e),
        Err(e) => Err(e.to_string()),
    }
}

/// How a session pays, for the estimate and session headers.
pub(crate) fn paid_with(c: &AnalysisConfig) -> String {
    if c.check_on_api_credit() {
        format!("{} + API credit for the clickbait check", c.billing)
    } else {
        c.billing.to_string()
    }
}

/// Dollar cost, "$0 (your server)" on a home server, or the plan for runs charged to a
/// ChatGPT plan. A plan's own cost is a known zero, so any other cost is a clickbait check on
/// API credit.
pub fn cost_text(billing: Option<Billing>, cost: Option<Micros>) -> String {
    match (billing, cost) {
        (Some(Billing::ChatGptPlan), Some(0)) => "on your ChatGPT plan".into(),
        (Some(Billing::ChatGptPlan), Some(c)) => format!("{} API credit, the rest on your ChatGPT plan", format_usd(c)),
        (Some(Billing::ChatGptPlan), None) => "API credit unknown, the rest on your ChatGPT plan".into(),
        (Some(Billing::OwnServer), Some(0)) => "$0 (your server)".into(),
        (_, Some(c)) => format_usd(c),
        (_, None) => "cost unknown".into(),
    }
}

/// How a run ended, in one line. `resume` says where a paused run is resumed, if that is not at hand.
pub fn outcome_text(s: &RunSummary, billing: Option<Billing>, resume: &str) -> String {
    let status = s.final_status.map(|st| st.as_str()).unwrap_or("finished");
    // The reason a run stopped, as a sentence, and where to resume it.
    let why = s.stop_reason.as_deref().map(str::trim).filter(|w| !w.is_empty()).map(|w| {
        let end = if w.ends_with('.') { "" } else { "." };
        let resume = if status == "paused" { resume } else { "" };
        format!("{w}{end}{resume} So far")
    });
    let what = match (status, why) {
        ("completed", _) => "Done".to_string(),
        (_, Some(why)) => format!("Stopped ({status}). {why}"),
        (_, None) => format!("Stopped ({status})"),
    };
    let mut line = format!(
        "{what}: {} results from {} requests, {} tokens, {}.",
        s.suggestions,
        s.calls,
        thousands(s.usage.total()),
        cost_text(billing, s.cost)
    );
    let h = &s.headlines;
    if h.considered > 0 {
        line.push_str(&format!(
            " {} of {} headlines looked like clickbait; {} kept as they are.",
            h.clickbait, h.considered, h.rewrites_avoided
        ));
    }
    line
}

pub fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push('\u{202f}');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use juttusihti_core::estimate::Scenario;
    use juttusihti_core::search::SearchQuery;

    use super::*;

    #[test]
    fn places_note_only_when_lookups_are_on() {
        assert_eq!(places_note(false), None);
        assert_eq!(
            places_note(true),
            Some(
                "Place names found are then looked up on Wikidata to put them on the map; only the names, a language code and the IDs of the items found are sent."
            )
        );
    }

    fn server(url: &str, home: bool) -> Server {
        Server { id: 1, name: "Spark".into(), base_url: url.into(), home }
    }

    #[tokio::test]
    async fn server_endpoint_checks_the_address_again() {
        let e =
            server_endpoint(Some(server("http://192.168.1.50:11434", true)), Billing::OwnServer, None).await.unwrap();
        assert_eq!(e.provider, Provider::OpenaiCompatible);
        assert_eq!(e.billing(), Billing::OwnServer);
        // Plain http to a public address is refused even if it was saved as a home address.
        let err =
            server_endpoint(Some(server("http://8.8.8.8:11434", true)), Billing::OwnServer, None).await.unwrap_err();
        assert!(err.contains("https"), "{err}");
    }

    #[tokio::test]
    async fn own_server_billing_needs_a_home_address() {
        let err = server_endpoint(Some(server("https://8.8.8.8", false)), Billing::OwnServer, None).await.unwrap_err();
        assert_eq!(
            err,
            "Spark is no longer on your home network, so it can't run as a free server. Check its address under AI setup."
        );
        // Paid as an API key, a public server is fine.
        let e =
            server_endpoint(Some(server("https://8.8.8.8", false)), Billing::ApiKey, Some("k".into())).await.unwrap();
        assert_eq!(e.billing(), Billing::ApiKey);
    }

    #[tokio::test]
    async fn a_server_saved_as_paid_stays_paid_on_a_home_address() {
        // Saved while public (billed to its key); the address now checks as home.
        let e = server_endpoint(Some(server("http://192.168.1.50:11434", false)), Billing::ApiKey, Some("k".into()))
            .await
            .unwrap();
        assert_eq!(e.billing(), Billing::ApiKey, "the endpoint bills as the approved session does");
    }

    #[tokio::test]
    async fn missing_server_is_named() {
        let err = server_endpoint(None, Billing::OwnServer, None).await.unwrap_err();
        assert_eq!(err, "The server chosen in AI setup no longer exists. Pick one under AI setup.");
    }

    #[test]
    fn no_empty_model_is_ever_sent() {
        assert_eq!(model_to_send("  "), Err(juttusihti_core::ai_defaults::NO_MODEL.to_string()));
        assert_eq!(model_to_send(" m1 "), Ok("m1".to_string()));
    }

    #[tokio::test]
    async fn a_run_going_elsewhere_is_not_started_again() {
        use iced::futures::StreamExt;
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("juttusihti.db")).unwrap();
        let mut config = juttusihti_core::ai_defaults::AiDefaults::default()
            .quick_config(SearchQuery::default(), "All", &[Task::Headlines].into_iter().collect())
            .unwrap();
        // A server that does not exist: a run that starts ends before anything is sent.
        config.provider = Provider::OpenaiCompatible;
        config.billing = Billing::OwnServer;
        config.server = None;
        let id = store.create_session(&serde_json::to_value(&config).unwrap(), &[]).unwrap();
        let shared = Arc::new(Mutex::new(store));
        let run = || async {
            let stream =
                run_session(shared.clone(), Catalog::builtin(), id, &config, config.limits, Control::default());
            let events: Vec<RunEvent> = stream.collect().await;
            match &events[..] {
                [RunEvent::Finished(Err(e))] => e.clone(),
                other => panic!("expected only an error, got {other:?}"),
            }
        };
        let lock = lock_run(&shared, id).unwrap();
        assert!(lock.is_some());
        assert_eq!(run().await, "This run is already going in another window.");
        drop(lock);
        let no_server = "The server chosen in AI setup no longer exists. Pick one under AI setup.";
        assert_eq!(run().await, no_server);
        assert_eq!(run().await, no_server, "a run that could not start releases its lock");
    }

    /// A server that says on `asked` that a request came, and answers it with a written
    /// summary once told to on `answer`. Returns its address.
    fn slow_server(
        asked: tokio::sync::oneshot::Sender<()>,
        answer: std::sync::mpsc::Receiver<()>,
    ) -> std::io::Result<String> {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        let address = format!("http://{}", listener.local_addr()?);
        std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let (mut request, mut chunk) = (Vec::new(), [0; 4096]);
            // Read whole: closing a connection with unread data would lose the reply.
            loop {
                let n = socket.read(&mut chunk).unwrap();
                request.extend_from_slice(&chunk[..n]);
                let text = String::from_utf8_lossy(&request).to_lowercase();
                let Some((head, _)) = text.split_once("\r\n\r\n") else { continue };
                let length = head.lines().find_map(|l| l.strip_prefix("content-length:")).unwrap();
                let body = request.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
                if request.len() >= body + length.trim().parse::<usize>().unwrap() {
                    break;
                }
            }
            asked.send(()).unwrap();
            answer.recv().unwrap();
            let summary = serde_json::json!({"summary": "Done.", "key_points": [], "open_questions": []});
            let reply = serde_json::json!({
                "choices": [{"message": {"content": summary.to_string()}, "finish_reason": "stop"}],
                "usage": {"prompt_tokens": 10, "completion_tokens": 10},
            })
            .to_string();
            let head = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close";
            write!(socket, "{head}\r\nContent-Length: {}\r\n\r\n{reply}", reply.len()).unwrap();
        });
        Ok(address)
    }

    #[tokio::test]
    async fn the_lock_is_held_until_the_runner_is_done() {
        use iced::futures::StreamExt;
        // Whether the app keeps listening to the run, or stops while a request is on its way.
        for dropped in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("juttusihti.db");
            let mut store = Store::open(&path).unwrap();
            let feed = juttusihti_core::NewFeed {
                url: "https://f.example/rss".into(),
                title: "F".into(),
                ..Default::default()
            };
            let feed = store.add_feed(&feed).unwrap();
            let article = juttusihti_core::NewArticle {
                guid: "1".into(),
                url: None,
                title: "Hallitus esittää muutoksia".into(),
                summary: None,
                content: None,
                author: None,
                published_at: Some(1_790_812_800),
                terms: vec![],
            };
            store.ingest(feed, &[article]).unwrap();
            let mut config = juttusihti_core::ai_defaults::AiDefaults::default()
                .quick_config(SearchQuery::default(), "All", &[Task::Summary].into_iter().collect())
                .unwrap();
            config.provider = Provider::OpenaiCompatible;
            config.billing = Billing::OwnServer;
            config.model = "local-model".into();
            let scope = store.analysis_scope(&config).unwrap();
            assert_eq!(scope.selected_ids.len(), 1);
            let today = "2026-12-19".parse().unwrap();
            let estimate = juttusihti_core::estimate::estimate(&config, &scope, 0, &Catalog::builtin(), today);
            let id = store.save_estimated_session(&config, &scope.selected_ids, &estimate).unwrap();
            let shared = Arc::new(Mutex::new(store));

            let (asked, mut is_asked) = tokio::sync::oneshot::channel();
            let (answer, may_answer) = std::sync::mpsc::channel();
            let endpoint = juttusihti_ai::Endpoint::server(slow_server(asked, may_answer).unwrap(), None, true);
            let policy = juttusihti_ai::RetryPolicy::for_provider(endpoint.provider);
            let client = juttusihti_ai::Client::new(endpoint, policy).unwrap();
            let clients = async move { Ok((client, None)) };
            let mut stream = Box::pin(run_with(
                shared.clone(),
                Catalog::builtin(),
                id,
                &config,
                config.limits,
                Control::default(),
                clients,
            ));
            loop {
                tokio::select! {
                    r = &mut is_asked => break r.unwrap(),
                    e = stream.next() => assert!(matches!(e, Some(RunEvent::Progress(_))), "{e:?}"),
                }
            }
            let is_free = || match run_lock::hold(Some(&path), id) {
                Ok(_) => true,
                Err(e) => {
                    assert_eq!(e.kind(), ErrorKind::WouldBlock);
                    false
                }
            };
            assert!(!is_free(), "held while the runner waits for a reply");
            if dropped {
                drop(stream);
                // Time for whatever the stream left behind to end, were it to end now.
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                assert!(!is_free(), "the runner goes on without the stream, and so does its lock");
                answer.send(()).unwrap();
                let done = async {
                    while !is_free() {
                        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                    }
                };
                tokio::time::timeout(std::time::Duration::from_secs(20), done).await.expect("released at the end");
            } else {
                answer.send(()).unwrap();
                let finished = loop {
                    match stream.next().await {
                        Some(RunEvent::Progress(_)) => {}
                        other => break other,
                    }
                };
                assert!(matches!(finished, Some(RunEvent::Finished(Ok(_)))), "{finished:?}");
                assert!(is_free(), "released by the time the run is shown as finished");
            }
            let session = shared.lock().unwrap().session(id).unwrap();
            assert_eq!(session.status, SessionStatus::Completed, "{:?}", session.error);
        }
    }

    #[tokio::test]
    async fn new_limits_are_saved_only_for_a_run_that_starts() {
        use iced::futures::StreamExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("juttusihti.db");
        let mut store = Store::open(&path).unwrap();
        let d = juttusihti_core::ai_defaults::AiDefaults::default();
        let config = d.quick_config(SearchQuery::default(), "All", &[Task::Labels].into_iter().collect()).unwrap();
        let estimate = juttusihti_core::estimate::estimate(
            &config,
            &store.analysis_scope(&config).unwrap(),
            0,
            &Catalog::builtin(),
            "2026-12-19".parse().unwrap(),
        );
        let id = store.save_estimated_session(&config, &[], &estimate).unwrap();
        store.set_session_status(id, SessionStatus::Running, None).unwrap();
        store.set_session_status(id, SessionStatus::Paused, None).unwrap();
        let shared = Arc::new(Mutex::new(store));
        let saved = || {
            let rec = shared.lock().unwrap().session(id).unwrap();
            let limits = serde_json::from_value::<AnalysisConfig>(rec.config).unwrap().limits;
            (limits, rec.status)
        };
        let more = Limits { max_tokens: Some(9_000_000), max_cost: None, ..config.limits };
        let before = (config.limits, SessionStatus::Paused);
        // No server listens there, and with no articles nothing is asked of it.
        let client = || {
            let endpoint = juttusihti_ai::Endpoint::server("http://127.0.0.1:9".into(), None, true);
            let policy = juttusihti_ai::RetryPolicy::for_provider(endpoint.provider);
            Ok((juttusihti_ai::Client::new(endpoint, policy).unwrap(), None))
        };
        let end = async |config: &AnalysisConfig, clients: Result<Clients, String>| {
            let clients = async move { clients };
            let run = run_with(shared.clone(), Catalog::builtin(), id, config, more, Control::default(), clients);
            match run.collect::<Vec<_>>().await.pop() {
                Some(RunEvent::Finished(r)) => r,
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(end(&config, Err("no key".into())).await.unwrap_err(), "no key");
        assert_eq!(saved(), before);
        {
            let _elsewhere = run_lock::hold(Some(&path), id).unwrap();
            assert_eq!(end(&config, client()).await.unwrap_err(), RUNS_ELSEWHERE);
            assert_eq!(saved(), before);
        }
        // The user saw other limits than the run has.
        let stale = AnalysisConfig { limits: Limits { max_tokens: Some(5), ..config.limits }, ..config.clone() };
        assert_eq!(end(&stale, client()).await.unwrap_err(), CHANGED_ELSEWHERE);
        assert_eq!(saved(), before);
        // A save that fails says why and starts nothing.
        let sql = |sql: &str| shared.lock().unwrap().conn().execute_batch(sql).unwrap();
        sql("CREATE TRIGGER full BEFORE UPDATE OF config_json ON analysis_sessions
             BEGIN SELECT RAISE(ABORT, 'disk full'); END");
        let why = end(&config, client()).await.unwrap_err();
        assert!(why.starts_with("The limits could not be saved") && why.contains("disk full"), "{why}");
        assert_eq!(saved(), before);
        sql("DROP TRIGGER full");
        // The billing of the stand-in client does not match, but by then the limits are saved.
        let _ = end(&config, client()).await;
        assert_eq!(saved().0, more);
    }

    #[tokio::test]
    async fn a_run_without_a_known_price_starts_only_under_a_token_limit() {
        use iced::futures::StreamExt;
        let mut store = Store::open_in_memory().unwrap();
        let d = juttusihti_core::ai_defaults::AiDefaults::default();
        let mut config = d.quick_config(SearchQuery::default(), "All", &[Task::Labels].into_iter().collect()).unwrap();
        let known = config.clone();
        config.model = "gpt-unpriced".into();
        let id = store.create_session(&serde_json::to_value(&config).unwrap(), &[]).unwrap();
        store.set_session_estimate(id, &serde_json::json!({})).unwrap();
        store.set_session_status(id, SessionStatus::AwaitingApproval, None).unwrap();
        let shared = Arc::new(Mutex::new(store));
        let saved = || {
            let rec = shared.lock().unwrap().session(id).unwrap();
            (serde_json::from_value::<AnalysisConfig>(rec.config).unwrap().limits, rec.status)
        };
        let before = (config.limits, SessionStatus::AwaitingApproval);
        // Whether it gets as far as asking for the clients, which here ends it.
        let end = async |config: &AnalysisConfig, limits: Limits| {
            let clients = async { Err("no key".to_string()) };
            let run = run_with(shared.clone(), Catalog::builtin(), id, config, limits, Control::default(), clients);
            match run.collect::<Vec<_>>().await.pop() {
                Some(RunEvent::Finished(Err(e))) => e,
                other => panic!("{other:?}"),
            }
        };
        let accepted = Limits { allow_unknown_cost: true, ..config.limits };
        assert_eq!(end(&config, accepted).await, "no key");
        for max_cost in [None, Some(1)] {
            let why = end(&config, Limits { max_tokens: None, max_cost, ..accepted }).await;
            assert!(why.contains("needs a token limit"), "{why}");
        }
        // Sent while its price was known, under a cost limit that could no longer hold.
        let why = end(&config, Limits { allow_unknown_cost: false, ..accepted }).await;
        assert!(why.contains("cannot keep to its cost limit"), "{why}");
        assert_eq!(saved(), before);
        assert_eq!(end(&known, Limits { max_tokens: None, ..known.limits }).await, "no key");
    }

    #[test]
    fn a_run_that_cannot_be_locked_runs_anyway() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("juttusihti.db")).unwrap();
        std::fs::create_dir(dir.path().join("juttusihti.db.run-1.lock")).unwrap();
        assert!(lock_run(&Mutex::new(store), 1).unwrap().is_none());
    }

    #[test]
    fn a_run_without_a_known_cost_starts_unknown() {
        let store = juttusihti_core::store::Store::open_in_memory().unwrap();
        let d = juttusihti_core::ai_defaults::AiDefaults::default();
        let config = d.quick_config(SearchQuery::default(), "All", &[Task::Headlines].into_iter().collect()).unwrap();
        let scope = store.analysis_scope(&config).unwrap();
        let mut e =
            juttusihti_core::estimate::estimate(&config, &scope, 0, &Catalog::builtin(), "2026-12-19".parse().unwrap());
        assert_eq!(starting_cost(Some(&e)), Some(0));
        e.scenarios.get_mut(&Scenario::Expected).unwrap().cost = None;
        assert_eq!(starting_cost(Some(&e)), None, "never $0.00 while the first call of an unpriced run runs");
        assert_eq!(starting_cost(None), Some(0));
    }

    #[test]
    fn cost_text_separates_api_credit_from_the_plan() {
        assert_eq!(cost_text(Some(Billing::ChatGptPlan), Some(0)), "on your ChatGPT plan");
        assert_eq!(
            cost_text(Some(Billing::ChatGptPlan), Some(1_200)),
            "$0.0012 API credit, the rest on your ChatGPT plan"
        );
        assert_eq!(cost_text(Some(Billing::ChatGptPlan), None), "API credit unknown, the rest on your ChatGPT plan");
        assert_eq!(cost_text(Some(Billing::ApiKey), Some(1_200)), "$0.0012");
        assert_eq!(cost_text(Some(Billing::ApiKey), None), "cost unknown");
        assert_eq!(cost_text(Some(Billing::OwnServer), Some(0)), "$0 (your server)");
    }

    #[test]
    fn the_outcome_says_how_a_run_ended() {
        let paused = RunSummary {
            final_status: Some(SessionStatus::Paused),
            stop_reason: Some("cost budget would be exceeded".into()),
            suggestions: 3,
            calls: 2,
            cost: Some(1_200),
            ..Default::default()
        };
        let end = "So far: 3 results from 2 requests, 0 tokens, $0.0012.";
        let text = |resume| outcome_text(&paused, Some(Billing::ApiKey), resume);
        assert_eq!(text(""), format!("Stopped (paused). cost budget would be exceeded. {end}"));
        assert_eq!(
            text(" Resume it under AI analysis."),
            format!("Stopped (paused). cost budget would be exceeded. Resume it under AI analysis. {end}")
        );
        let done = RunSummary { final_status: Some(SessionStatus::Completed), ..paused };
        assert!(outcome_text(&done, Some(Billing::ApiKey), " Resume.").starts_with("Done: 3 results"));
    }

    #[test]
    fn groups_thousands() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(1234567), "1\u{202f}234\u{202f}567");
    }
}
