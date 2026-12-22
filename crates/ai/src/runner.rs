//! Executes an approved analysis session.
//!
//! Order of operations for every provider call:
//! 1. check pause/cancel,
//! 2. reserve the call's worst case with the budget guard (refusal pauses
//!    the session with the reason),
//! 3. send; on cancel while in flight, stop waiting and charge the worst
//!    case because the provider may still bill an accepted request,
//! 4. settle the budget and append the usage ledger with actual usage,
//! 5. validate output and persist suggestions with provenance,
//! 6. cache per-article results so a resume never repeats paid work.
//!
//! Headline rewriting has two stages when the configuration allows it
//! ([`AnalysisConfig::clickbait_check`]): the Decisions API first rates each
//! headline's clickbait probability in large batches, and only headlines at
//! or above the threshold are sent to the rewriting model. A failed check
//! never drops an article: its headline goes to the rewriting model as it
//! would without the check.
//!
//! Source articles are never modified.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};

use juttusihti_core::analysis::{
    AnalysisConfig, ArticleRecord, ClickbaitCheck, PROMPT_VERSION, Reuse, Scope, Task, cache_key as article_cache_key,
    clickbait_key, pair_key,
};
use juttusihti_core::budget::{Guard, Refusal, Reservation, WorstCase};
use juttusihti_core::normalize::sha256_hex;
use juttusihti_core::pricing::{Billing, Catalog, Micros, Price, Usage};
use juttusihti_core::research::{NewLocation, NewSuggestion};
use juttusihti_core::store::Store;
use juttusihti_core::{EntityKind, Origin, SessionStatus};
use tokio::sync::{Notify, mpsc};

use crate::prompts::{self, Answer, ArticleOrigin, PartialAnswer, PartialSummary, Summary};
use crate::{AiError, Client, Outcome, Reply, Request, decisions};

const EXTRACT_BATCH: usize = 20;
const PAIR_BATCH: usize = 10;
const SUMMARY_CHUNK: usize = 40;
/// Output limits of a summary or an answer: for one group of articles, and
/// for the whole (a single group or the merge).
const GROUP_OUTPUT: u32 = 3_524;
const WHOLE_OUTPUT: u32 = 10_024;
/// Retries of a batch whose output failed validation or was truncated.
const OUTPUT_RETRIES: u32 = 1;
/// Output tokens reserved per clickbait question (they are not charged).
const CHECK_OUTPUT_PER_QUESTION: u64 = 64;
const CHECK_OPERATION: &str = "clickbait_check";
/// Reasoning effort for per-article extraction and pair checks: simple,
/// well-specified tasks that need little thinking. Summaries keep the
/// model's default.
const LIGHT_EFFORT: &str = "low";

/// Pause/cancel switch shared with the UI.
#[derive(Clone, Default)]
pub struct Control(Arc<(AtomicU8, Notify)>);

const RUNNING: u8 = 0;
const PAUSE: u8 = 1;
const CANCEL: u8 = 2;

impl Control {
    pub fn pause(&self) {
        let _ = self.0.0.compare_exchange(RUNNING, PAUSE, Ordering::SeqCst, Ordering::SeqCst);
    }
    pub fn cancel(&self) {
        self.0.0.store(CANCEL, Ordering::SeqCst);
        self.0.1.notify_waiters();
    }
    pub fn reset(&self) {
        self.0.0.store(RUNNING, Ordering::SeqCst);
    }
    /// Whether pause or cancel has been asked for.
    pub fn is_stopping(&self) -> bool {
        self.state() != RUNNING
    }
    pub fn is_cancelled(&self) -> bool {
        self.state() == CANCEL
    }
    fn state(&self) -> u8 {
        self.0.0.load(Ordering::SeqCst)
    }
    pub(crate) async fn cancelled(&self) {
        loop {
            let notified = self.0.1.notified();
            if self.state() == CANCEL {
                return;
            }
            notified.await;
        }
    }
}

/// The user's explicit approval for a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Approval {
    /// The user agreed to send the selected article content to the provider.
    pub consent_to_send: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Progress {
    Stage { name: &'static str, requests: usize },
    Call { stage: &'static str, done: usize, total: usize, tokens: u64, cost: Option<Micros> },
    Note(String),
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct RunSummary {
    pub calls: u32,
    pub usage: Usage,
    pub cost: Option<Micros>,
    pub suggestions: u32,
    pub final_status: Option<SessionStatus>,
    /// Why a run paused or failed.
    pub stop_reason: Option<String>,
    pub headlines: HeadlineStats,
    /// Wall time of the run.
    pub elapsed_ms: u64,
}

/// What the clickbait check did in a run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HeadlineStats {
    /// Headlines that needed a decision.
    pub considered: u32,
    /// Rated by the Decisions API in this run.
    pub classified: u32,
    /// Rated earlier; the cached probability was reused.
    pub cached: u32,
    /// At or above the threshold: sent to the rewriting model.
    pub clickbait: u32,
    /// Below the threshold: kept as they are, no rewrite requested.
    pub rewrites_avoided: u32,
    /// Not rated (error, refusal, budget): sent to the rewriting model, as without the check.
    pub fallbacks: u32,
    pub check_requests: u32,
    pub check_errors: u32,
    /// Wall time of the clickbait check and of the extraction (rewriting) stage.
    pub check_ms: u64,
    pub extraction_ms: u64,
}

#[derive(Debug, thiserror::Error)]
pub enum RunError {
    #[error("the run needs explicit consent to send article content to the provider")]
    NoConsent,
    #[error("session cannot run from status {0:?}")]
    NotRunnable(SessionStatus),
    #[error("{0}")]
    Store(#[from] juttusihti_core::Error),
    #[error("stored session is invalid: {0}")]
    BadSession(String),
    #[error("provider {provider:?} does not match session provider {session:?}")]
    ProviderMismatch { provider: juttusihti_core::pricing::Provider, session: juttusihti_core::pricing::Provider },
    #[error("the session is billed to {session}, but the client uses {client}")]
    BillingMismatch { client: juttusihti_core::pricing::Billing, session: juttusihti_core::pricing::Billing },
    #[error("the clickbait check is paid with API credit, but the run has no OpenAI API key for it")]
    NoCheckClient,
}

/// A sent request's budget reservation, settled when it returns.
struct InFlight {
    reservation: Reservation,
    worst_usage: Usage,
    worst_cost: Option<Micros>,
}

/// A run stopped by an empty account (OpenAI credit, Mistral allowance); it resumes after a
/// top-up. `message` is the error's own text, which names the provider.
fn no_credit(message: &str) -> Stop {
    Stop::Paused(crate::then(message, "then resume"))
}

/// The local date (YYYY-MM-DD) of a time in seconds.
fn local_date(at: i64) -> String {
    jiff::Timestamp::from_second(at)
        .map(|t| t.to_zoned_datetime(jiff::tz::TimeZone::system()).date().to_string())
        .unwrap_or_default()
}

enum Stop {
    Paused(String),
    Cancelled,
    Failed(String),
}

pub struct Runner {
    db: Arc<Mutex<Store>>,
    client: Client,
    /// Sends the clickbait check when it is paid differently from the run.
    check_client: Option<Client>,
    catalog: Catalog,
    control: Control,
    progress: Option<mpsc::UnboundedSender<Progress>>,
}

struct Ctx {
    session: i64,
    config: AnalysisConfig,
    /// The stored results this run does not repeat.
    reuse: Reuse,
    price: Option<Price>,
    /// Price of the clickbait check's model.
    check_price: Option<Price>,
    guard: Guard,
    /// The request the limits have no room for, while that is so.
    refused: Option<WorstCase>,
    summary: RunSummary,
}

impl Runner {
    pub fn new(db: Arc<Mutex<Store>>, client: Client, catalog: Catalog, control: Control) -> Self {
        Self { db, client, check_client: None, catalog, control, progress: None }
    }

    /// The API-key client for a plan run's clickbait check.
    pub fn with_check_client(mut self, client: Client) -> Self {
        self.check_client = Some(client);
        self
    }

    pub fn with_progress(mut self, tx: mpsc::UnboundedSender<Progress>) -> Self {
        self.progress = Some(tx);
        self
    }

    fn db<T>(&self, f: impl FnOnce(&mut Store) -> juttusihti_core::Result<T>) -> juttusihti_core::Result<T> {
        let mut s = self.db.lock().map_err(|_| juttusihti_core::Error::Invalid("database lock poisoned".into()))?;
        f(&mut s)
    }

    fn emit(&self, p: Progress) {
        if let Some(tx) = &self.progress {
            let _ = tx.send(p);
        }
    }

    /// Runs (or resumes) a session. Returns when it completes, pauses,
    /// fails or is cancelled; the final status is in the summary.
    pub async fn run(&self, session: i64, approval: Approval) -> Result<RunSummary, RunError> {
        if !approval.consent_to_send {
            return Err(RunError::NoConsent);
        }
        let rec = self.db(|s| s.session(session))?;
        if !matches!(rec.status, SessionStatus::AwaitingApproval | SessionStatus::Paused | SessionStatus::Failed) {
            return Err(RunError::NotRunnable(rec.status));
        }
        let config: AnalysisConfig =
            serde_json::from_value(rec.config).map_err(|e| RunError::BadSession(e.to_string()))?;
        if config.provider != self.client.provider() {
            return Err(RunError::ProviderMismatch { provider: self.client.provider(), session: config.provider });
        }
        // The estimate was approved for one way of paying; never switch it.
        if config.billing != self.client.billing() {
            return Err(RunError::BillingMismatch { client: self.client.billing(), session: config.billing });
        }
        if config.check_on_api_credit() && !self.check_client.as_ref().is_some_and(|c| c.billing() == Billing::ApiKey) {
            return Err(RunError::NoCheckClient);
        }
        let started = std::time::Instant::now();
        let today = jiff::Timestamp::now().to_zoned_datetime(jiff::tz::TimeZone::UTC).date();
        let price = self.catalog.price_for(config.provider, &config.model, config.billing, today);
        let check_price = config
            .clickbait_check()
            .and_then(|c| self.catalog.price_for(config.provider, &c.model, Billing::ApiKey, today));
        let spent = self.db(|s| s.session_usage(session))?;
        let reuse = self.db(|s| s.reuse(&config, Some(session)))?;
        // Read before the run is marked as running: if it cannot be read, nothing has begun.
        let scope = self.db(|s| s.session_scope(session, &config))?;
        let guard = Guard::new(config.limits, spent);
        self.control.reset();
        // The status last: a run marked as running that does not go on could not be resumed.
        self.db(|s| {
            s.set_refused_request(session, None)?;
            s.set_session_status(session, SessionStatus::Running, None)
        })?;

        let known_cost = price.as_ref().map(|_| 0);
        let mut ctx = Ctx {
            session,
            config,
            reuse,
            price,
            check_price,
            guard,
            refused: None,
            // An unpriced model's cost is unknown from the start, never $0.
            summary: RunSummary { cost: known_cost, ..Default::default() },
        };
        // A self-hosted server may have to load the model before its first reply.
        if ctx.config.provider == juttusihti_core::pricing::Provider::OpenaiCompatible {
            self.emit(Progress::Note("Waiting for the model to load…".into()));
        }
        let result = self.execute(&mut ctx, &scope).await;
        let (status, error) = match result {
            Ok(()) => (SessionStatus::Completed, None),
            Err(Stop::Paused(reason)) => (SessionStatus::Paused, Some(reason)),
            Err(Stop::Cancelled) => (SessionStatus::Cancelled, None),
            Err(Stop::Failed(reason)) => (SessionStatus::Failed, Some(reason)),
        };
        if let Some(e) = &error {
            self.emit(Progress::Note(e.clone()));
        }
        if let Some(refused) = ctx.refused {
            // Stored with the run, so that the app can ask for limits with room before it is resumed.
            if let Err(e) = self.db(|s| s.set_refused_request(session, Some(refused))) {
                tracing::warn!(session, error = %e, "could not note that the run reached its limits");
            }
        }
        self.db(|s| s.set_session_status(session, status, error.as_deref()))?;
        ctx.summary.final_status = Some(status);
        ctx.summary.stop_reason = error;
        ctx.summary.elapsed_ms = started.elapsed().as_millis() as u64;
        Ok(ctx.summary)
    }

    async fn execute(&self, ctx: &mut Ctx, scope: &Scope) -> Result<(), Stop> {
        // The question goes first, so a spending limit is least likely to cut it
        // off. Without a usable answer the other tasks still run.
        let unanswered = match ctx.config.question().map(str::to_string) {
            Some(question) => self.answer(ctx, scope, &question).await?,
            None => None,
        };
        let Some(why) = unanswered else { return self.run_tasks(ctx, scope).await };
        // Said when it happens; with nothing else to do, the failure itself says it at once.
        if !ctx.config.tasks.is_empty() {
            self.emit(Progress::Note(why.clone()));
        }
        // A later stop does not hide why there is no answer.
        Err(match self.run_tasks(ctx, scope).await {
            Ok(()) => Stop::Failed(why),
            Err(Stop::Paused(later)) => Stop::Paused(format!("{why} After that: {later}")),
            Err(Stop::Failed(later)) => Stop::Failed(format!("{why} After that: {later}")),
            Err(Stop::Cancelled) => Stop::Cancelled,
        })
    }

    /// Every result but the answer to the question.
    async fn run_tasks(&self, ctx: &mut Ctx, scope: &Scope) -> Result<(), Stop> {
        let tasks = ctx.config.tasks.clone();
        if tasks.iter().any(|t| t.per_article()) {
            self.extraction(ctx, scope).await?;
        }
        if tasks.contains(&Task::Related) {
            self.related(ctx, scope).await?;
        }
        if tasks.contains(&Task::Summary) {
            self.summarize(ctx, scope).await?;
        }
        Ok(())
    }

    fn check_control(&self) -> Result<(), Stop> {
        match self.control.state() {
            PAUSE => Err(Stop::Paused("paused by user".into())),
            CANCEL => Err(Stop::Cancelled),
            _ => Ok(()),
        }
    }

    /// One budgeted provider call with ledger accounting. Returns parsed
    /// JSON, or `None` when the output was unusable (refused/truncated/not
    /// JSON); usage is charged either way.
    async fn call(
        &self,
        ctx: &mut Ctx,
        operation: &'static str,
        req: &Request,
    ) -> Result<Option<serde_json::Value>, Stop> {
        let flight = self.begin(ctx, req)?;
        let result = self.send(req).await;
        self.finish(ctx, operation, flight, result)
    }

    /// Checks pause/cancel and reserves the request's worst case.
    fn begin(&self, ctx: &mut Ctx, req: &Request) -> Result<InFlight, Stop> {
        self.check_control()?;
        let prompt_estimate = juttusihti_core::estimate::approx_tokens(&req.system)
            + juttusihti_core::estimate::approx_tokens(&req.user)
            + juttusihti_core::estimate::approx_tokens(&req.schema.to_string());
        let worst_usage = Usage {
            input: prompt_estimate * 135 / 100 + 64,
            output: u64::from(req.max_output_tokens),
            ..Default::default()
        };
        let worst_cost = ctx.price.as_ref().and_then(|p| p.cost(&worst_usage, false));
        let reserved = ctx.guard.reserve(worst_usage.total(), worst_cost);
        ctx.refused = matches!(reserved, Err(Refusal::Tokens { .. } | Refusal::Cost { .. }))
            .then_some(WorstCase { tokens: worst_usage.total(), cost: worst_cost });
        let reservation = reserved.map_err(|r| match r {
            Refusal::Paused => Stop::Paused("paused".into()),
            other => Stop::Paused(format!("stopped before the next request: {other}")),
        })?;
        Ok(InFlight { reservation, worst_usage, worst_cost })
    }

    /// Sends a request; `None` if the run was cancelled while waiting.
    async fn send(&self, req: &Request) -> Option<Result<Reply, AiError>> {
        tokio::select! {
            r = self.client.complete(req) => Some(r),
            _ = self.control.cancelled() => None,
        }
    }

    /// Settles a returned (or abandoned) request in the budget and ledger.
    fn finish(
        &self,
        ctx: &mut Ctx,
        operation: &'static str,
        flight: InFlight,
        result: Option<Result<Reply, AiError>>,
    ) -> Result<Option<serde_json::Value>, Stop> {
        let InFlight { reservation, worst_usage, worst_cost } = flight;
        let Some(result) = result else {
            // Cancelled in flight: the provider may still bill the request.
            ctx.guard.settle(reservation, None);
            self.ledger(ctx, &format!("{operation}:cancelled_in_flight"), &worst_usage, 0, worst_cost);
            self.emit(Progress::Note(
                "Cancelled during a request; it may still be charged by the provider (counted at its maximum).".into(),
            ));
            return Err(Stop::Cancelled);
        };
        match result {
            Ok(reply) => {
                let cost = ctx.price.as_ref().and_then(|p| p.cost(&reply.usage, false));
                ctx.guard.settle(reservation, Some((reply.usage.total(), cost)));
                self.ledger(ctx, operation, &reply.usage, reply.reasoning_tokens, cost);
                match reply.outcome {
                    Outcome::Json(v) => Ok(Some(v)),
                    Outcome::Refused(why) => {
                        self.emit(Progress::Note(format!("The provider declined one {operation} request: {why}")));
                        Ok(None)
                    }
                    Outcome::Truncated => {
                        self.emit(Progress::Note(format!("A {operation} response hit its output limit.")));
                        Ok(None)
                    }
                    Outcome::NotJson(text) => {
                        let shown: String = text.chars().take(160).collect();
                        tracing::warn!(operation, text = %text, "model output was not JSON");
                        self.emit(Progress::Note(if shown.trim().is_empty() {
                            format!("A {operation} response was empty.")
                        } else {
                            format!("A {operation} response was not valid JSON: {shown}")
                        }));
                        Ok(None)
                    }
                }
            }
            Err(e) => {
                if e.possibly_charged() {
                    ctx.guard.settle(reservation, None);
                    self.ledger(ctx, &format!("{operation}:unknown_outcome"), &worst_usage, 0, worst_cost);
                } else {
                    ctx.guard.release(reservation);
                }
                match e {
                    // Resumable later; the plan resets on OpenAI's schedule.
                    AiError::NoCredit(m) => Err(no_credit(&m)),
                    AiError::PlanLimit(m) => Err(Stop::Paused(format!(
                        "ChatGPT plan usage limit reached ({m}). Check ChatGPT settings → Usage, then resume."
                    ))),
                    AiError::Status { status: 401 | 403, .. } if ctx.config.billing == Billing::ChatGptPlan => {
                        Err(Stop::Failed("OpenAI rejected the ChatGPT sign-in; sign in again under AI setup.".into()))
                    }
                    AiError::Status { status: 401 | 403, .. } => {
                        Err(Stop::Failed("The provider rejected the API key.".into()))
                    }
                    other => Err(Stop::Failed(self.client.describe_error(&ctx.config.model, &other))),
                }
            }
        }
    }

    fn ledger(&self, ctx: &mut Ctx, operation: &str, usage: &Usage, reasoning: u64, cost: Option<Micros>) {
        let model = ctx.config.model.clone();
        self.ledger_for(ctx, &model, operation, usage, reasoning, cost);
    }

    fn ledger_for(
        &self,
        ctx: &mut Ctx,
        model: &str,
        operation: &str,
        usage: &Usage,
        reasoning: u64,
        cost: Option<Micros>,
    ) {
        ctx.summary.calls += 1;
        ctx.summary.usage += *usage;
        ctx.summary.cost = match (ctx.summary.cost, cost) {
            (Some(a), Some(b)) => Some(a + b),
            _ => None,
        };
        let (session, provider) = (ctx.session, ctx.config.provider);
        let server = ctx.config.server.as_ref().map(|s| s.name.as_str());
        if let Err(e) =
            self.db(|s| s.record_usage(Some(session), provider, model, operation, usage, reasoning, cost, server))
        {
            tracing::error!(error = %e, "could not write usage ledger");
        }
    }

    fn suggestion(
        &self,
        ctx: &Ctx,
        kind: &str,
        payload: serde_json::Value,
        confidence: Option<f64>,
        evidence: Option<String>,
    ) -> NewSuggestion {
        NewSuggestion {
            session_id: Some(ctx.session),
            kind: kind.into(),
            payload,
            provider: serde_json::to_value(ctx.config.provider)
                .ok()
                .and_then(|v| v.as_str().map(str::to_string))
                .unwrap_or_default(),
            model: ctx.config.model.clone(),
            prompt_version: PROMPT_VERSION.into(),
            confidence,
            evidence,
        }
    }

    // ---- the user's own question ---------------------------------------------------

    /// Answers the question from every article, in groups that are then
    /// merged. Returns why there is no answer when the output was unusable.
    async fn answer(&self, ctx: &mut Ctx, scope: &Scope, question: &str) -> Result<Option<String>, Stop> {
        let session = ctx.session;
        // If a lookup fails, paid work may be there: do not ask for it again. A damaged
        // answer is asked for again, and the new one takes its place.
        let unreadable = |e| Stop::Failed(format!("could not read the saved answer: {e}"));
        let answered = self.db(|s| s.session_answer(session)).map_err(unreadable)?;
        if usable::<Answer>(answered).is_some() || scope.records.is_empty() {
            return Ok(None);
        }
        let origins = self.origins(&scope.records)?;
        let today = jiff::ZonedDateTime::now().date();
        // Every group and the merge ask for the same language.
        let (model, write_in) = (ctx.config.model.clone(), ctx.config.write_in);
        let (ids, groups) = groups(&scope.records);
        let stage = |requests| self.emit(Progress::Stage { name: "Your question", requests });
        let (answer, articles_used) = if groups.len() == 1 {
            stage(1);
            let req = prompts::answer_request(&model, question, today, &groups[0], &origins, write_in, WHOLE_OUTPUT);
            let allowed = ids[0].iter().copied().collect();
            let answer = self.call_validated(ctx, "answer", &req, |v| prompts::validate_answer(v, &allowed)).await?;
            (answer, scope.records.len())
        } else {
            // Groups answered before a stop are not asked again.
            let mut parts: Vec<Option<Answer>> =
                self.saved_parts(&ids, |s, ids| s.answer_part(session, ids)).map_err(unreadable)?;
            let missing: Vec<usize> = (0..groups.len()).filter(|&g| parts[g].is_none()).collect();
            stage(missing.len() + 1);
            let reqs: Vec<Request> = missing
                .iter()
                .map(|&g| {
                    prompts::answer_request(&model, question, today, &groups[g], &origins, write_in, GROUP_OUTPUT)
                })
                .collect();
            let allowed: Vec<HashSet<i64>> = missing.iter().map(|&g| ids[g].iter().copied().collect()).collect();
            self.run_parallel(
                ctx,
                "answer_part",
                &reqs,
                |i, v| prompts::validate_answer(v, &allowed[i]),
                |this, _, i, part| {
                    let g = missing[i];
                    let payload = serde_json::to_value(&part).unwrap_or_default();
                    if let Err(e) = this.db(|s| s.cache_answer_part(session, &ids[g], &payload)) {
                        tracing::error!(error = %e, "could not store a partial answer");
                    }
                    parts[g] = Some(part);
                },
            )
            .await?;
            let partials: Vec<PartialAnswer> = groups
                .iter()
                .zip(parts)
                .filter_map(|(g, part)| Some(PartialAnswer { articles: g.len(), answer: part? }))
                .collect();
            let used = partials.iter().map(|p| p.articles).sum();
            let answer = if partials.is_empty() {
                None
            } else {
                let req =
                    prompts::final_answer_request(&model, question, today, &partials, &origins, write_in, WHOLE_OUTPUT);
                // The merge sees only the cited articles, so it can cite no other.
                let cited = prompts::cited_articles(&partials);
                self.call_validated(ctx, "answer", &req, |v| prompts::validate_answer(v, &cited)).await?
            };
            (answer, used)
        };
        let Some(answer) = answer else {
            return Ok(Some("Your question could not be answered: the AI gave no usable answer.".into()));
        };
        let payload = serde_json::json!({
            "question": question,
            "answered": answer.answered,
            "answer": answer.answer,
            "key_points": answer.key_points,
            "open_points": answer.open_points,
            "articles_used": articles_used,
            "articles_total": scope.records.len(),
        });
        let suggestion = self.suggestion(ctx, "answer", payload, None, None);
        self.db(|s| s.record_suggestion(&suggestion))
            .map_err(|e| Stop::Failed(format!("could not store the answer: {e}")))?;
        ctx.summary.suggestions += 1;
        Ok(None)
    }

    /// The stored part of each group, if there is a usable one. A lookup that
    /// fails is an error, never a missing part.
    fn saved_parts<T: serde::de::DeserializeOwned>(
        &self,
        groups: &[Vec<i64>],
        load: impl Fn(&Store, &[i64]) -> juttusihti_core::Result<Option<serde_json::Value>>,
    ) -> juttusihti_core::Result<Vec<Option<T>>> {
        self.db(|s| groups.iter().map(|ids| Ok(usable(load(s, ids)?))).collect())
    }

    /// Each article's source name and local date.
    fn origins(&self, records: &[ArticleRecord]) -> Result<HashMap<i64, ArticleOrigin>, Stop> {
        let feeds = self.db(|s| s.feeds()).map_err(|e| Stop::Failed(format!("could not read the sources: {e}")))?;
        let titles: HashMap<i64, &str> = feeds.iter().map(|f| (f.id, f.title.as_str())).collect();
        let origin = |r: &ArticleRecord| ArticleOrigin {
            source: titles.get(&r.feed_id).copied().unwrap_or_default().to_string(),
            date: local_date(r.effective_at),
        };
        Ok(records.iter().map(|r| (r.id, origin(r))).collect())
    }

    // ---- stage 1: labels / entities / relevance ----------------------------------

    async fn extraction(&self, ctx: &mut Ctx, scope: &Scope) -> Result<(), Stop> {
        // Re-check the cache: a resumed run skips work finished earlier. Each
        // article gets only its open tasks.
        let (config, reuse) = (ctx.config.clone(), ctx.reuse);
        let mut open: Vec<(&ArticleRecord, BTreeSet<Task>)> = Vec::new();
        for r in scope.records.iter().filter(|r| scope.needs_processing.contains(&r.id)) {
            let tasks = self
                .db(|s| s.open_tasks(&config, r, reuse))
                .map_err(|e| Stop::Failed(format!("could not check which articles are done: {e}")))?;
            if !tasks.is_empty() {
                open.push((r, tasks));
            }
        }
        if let Some(check) = config.clickbait_check() {
            self.filter_clickbait(ctx, check, &mut open).await?;
        }

        // One request per batch of articles with the same open tasks.
        let mut groups: BTreeMap<BTreeSet<Task>, Vec<&ArticleRecord>> = BTreeMap::new();
        for (r, t) in open {
            groups.entry(t).or_default().push(r);
        }
        let batches: Vec<(&BTreeSet<Task>, &[&ArticleRecord])> =
            groups.iter().flat_map(|(t, recs)| recs.chunks(EXTRACT_BATCH).map(move |b| (t, b))).collect();
        self.emit(Progress::Stage { name: "Labels / entities / relevance / headlines", requests: batches.len() });
        let started = std::time::Instant::now();
        let vocabulary: Vec<String> =
            self.db(|s| s.labels()).map(|l| l.into_iter().map(|l| l.name).collect()).unwrap_or_default();
        let reqs: Vec<Request> = batches
            .iter()
            .map(|(tasks, batch)| {
                let per_article_out: u32 = tasks
                    .iter()
                    .map(|t| match t {
                        Task::Labels => 30,
                        Task::Entities => 90,
                        Task::Relevance => 25,
                        Task::Headlines => 30,
                        _ => 0,
                    })
                    .sum();
                let max_out = per_article_out * batch.len() as u32 * 5 + 1_024;
                let mut req = prompts::extraction_request(
                    &config.model,
                    tasks,
                    batch,
                    &vocabulary,
                    config.relevance_criteria.as_deref(),
                    max_out,
                );
                req.reasoning_effort = Some(LIGHT_EFFORT);
                req
            })
            .collect();
        let result = self
            .run_parallel(
                ctx,
                "extraction",
                &reqs,
                |i, v| prompts::validate_extraction(v, batches[i].1, batches[i].0),
                |this, ctx, i, items| {
                    let (tasks, batch) = batches[i];
                    for item in items {
                        if let Some(rec) = batch.iter().find(|r| r.id == item.id) {
                            this.persist_extraction(ctx, rec, &item, tasks);
                        }
                    }
                },
            )
            .await;
        ctx.summary.headlines.extraction_ms = started.elapsed().as_millis() as u64;
        if config.clickbait_check().is_some() {
            tracing::info!(stats = ?ctx.summary.headlines, "headline pipeline");
        }
        result
    }

    // ---- stage 0: clickbait check ------------------------------------------------

    /// Rates the open headlines with the Decisions API and closes the
    /// headline task of those below the threshold. Reusable probabilities
    /// are not asked for again, and articles with the same content are rated once.
    async fn filter_clickbait(
        &self,
        ctx: &mut Ctx,
        check: &ClickbaitCheck,
        open: &mut Vec<(&ArticleRecord, BTreeSet<Task>)>,
    ) -> Result<(), Stop> {
        let (depth, reuse) = (ctx.config.depth, ctx.reuse);
        let mut probability: HashMap<&str, f64> = HashMap::new();
        let mut to_rate: Vec<&ArticleRecord> = Vec::new();
        let mut considered = 0;
        for (r, _) in open.iter().filter(|(_, t)| t.contains(&Task::Headlines)) {
            considered += 1;
            let hash = r.content_hash.as_str();
            if probability.contains_key(hash) || to_rate.iter().any(|x| x.content_hash == hash) {
                continue;
            }
            let cached = self
                .db(|s| s.cached_clickbait(&clickbait_key(hash, check, depth), reuse))
                .map_err(|e| Stop::Failed(format!("could not check which headlines were rated: {e}")))?;
            match cached {
                Some(p) => {
                    probability.insert(hash, p);
                    ctx.summary.headlines.cached += 1;
                }
                None => to_rate.push(r),
            }
        }
        if considered == 0 {
            return Ok(());
        }
        let started = std::time::Instant::now();
        let rated = self.rate_headlines(ctx, check, &to_rate).await;
        ctx.summary.headlines.check_ms = started.elapsed().as_millis() as u64;
        let by_id: HashMap<i64, &ArticleRecord> = to_rate.iter().map(|r| (r.id, *r)).collect();
        for (id, p) in rated? {
            if let Some(r) = by_id.get(&id) {
                probability.insert(r.content_hash.as_str(), p);
            }
        }

        let stats = &mut ctx.summary.headlines;
        stats.considered += considered;
        for (r, tasks) in open.iter_mut().filter(|(_, t)| t.contains(&Task::Headlines)) {
            match probability.get(r.content_hash.as_str()) {
                Some(p) if !check.is_clickbait(*p) => {
                    tasks.remove(&Task::Headlines);
                    stats.rewrites_avoided += 1;
                }
                Some(_) => stats.clickbait += 1,
                None => stats.fallbacks += 1,
            }
        }
        open.retain(|(_, t)| !t.is_empty());
        let mut note = format!(
            "Clickbait check: {} of {considered} headlines look like clickbait (at least {}%); {} kept without a rewrite.",
            stats.clickbait, check.threshold_percent, stats.rewrites_avoided
        );
        if stats.fallbacks > 0 {
            note.push_str(&format!(" {} could not be rated and go to the rewriting model.", stats.fallbacks));
        }
        self.emit(Progress::Note(note));
        Ok(())
    }

    /// Sends the classification batches, a few at a time, and caches each
    /// probability. Errors end the check without stopping the run; only
    /// pause, cancel and an empty account that also pays for the rewrites
    /// stop it.
    async fn rate_headlines(
        &self,
        ctx: &mut Ctx,
        check: &ClickbaitCheck,
        records: &[&ArticleRecord],
    ) -> Result<HashMap<i64, f64>, Stop> {
        use futures_util::stream::{FuturesUnordered, StreamExt};
        let batches = decisions::batches(records, check.batch_size());
        let bodies: Vec<serde_json::Value> = batches.iter().map(|b| decisions::request(&check.model, b)).collect();
        self.emit(Progress::Stage { name: "Clickbait check", requests: bodies.len() });
        let timeout = std::time::Duration::from_secs(u64::from(check.timeout_secs.max(1)));
        let bodies = &bodies;
        let client = self.check_client.as_ref().unwrap_or(&self.client);
        let send = |i: usize| async move {
            let reply = tokio::select! {
                r = client.decide(&bodies[i], timeout) => Some(r),
                _ = self.control.cancelled() => None,
            };
            (i, reply)
        };
        let mut rated = HashMap::new();
        let mut flights: HashMap<usize, InFlight> = HashMap::new();
        let mut pending = FuturesUnordered::new();
        let mut next = 0;
        let mut done = 0;
        // Set by the first failure: the remaining batches are not sent.
        let mut broken = false;
        let mut stop = None;
        loop {
            while !broken && stop.is_none() && pending.len() < ctx.config.parallel_requests() && next < bodies.len() {
                if let Err(s) = self.check_control() {
                    stop = Some(s);
                    break;
                }
                let input = juttusihti_core::estimate::approx_tokens(&bodies[next].to_string()) * 135 / 100 + 64;
                let output = batches[next].len() as u64 * CHECK_OUTPUT_PER_QUESTION + 256;
                let worst_usage = Usage { input, output, ..Default::default() };
                let worst_cost =
                    ctx.check_price.as_ref().and_then(|p| p.cost(&Usage { output: 0, ..worst_usage }, false));
                match ctx.guard.reserve(worst_usage.total(), worst_cost) {
                    Ok(reservation) => {
                        flights.insert(next, InFlight { reservation, worst_usage, worst_cost });
                        pending.push(send(next));
                        next += 1;
                    }
                    Err(Refusal::Paused) => {
                        stop = Some(Stop::Paused("paused".into()));
                        break;
                    }
                    Err(r) if pending.is_empty() => {
                        self.emit(Progress::Note(format!("Clickbait check skipped: {r}")));
                        broken = true;
                    }
                    // Budget may free up once a request in flight settles.
                    Err(_) => break,
                }
            }
            let Some((i, reply)) = pending.next().await else { break };
            let InFlight { reservation, worst_usage, worst_cost } =
                flights.remove(&i).expect("every request in flight has a reservation");
            ctx.summary.headlines.check_requests += 1;
            let ids: Vec<i64> = batches[i].iter().map(|r| r.id).collect();
            let reply = match reply {
                None => {
                    // Cancelled in flight: the provider may still bill the request.
                    ctx.guard.settle(reservation, None);
                    let op = format!("{CHECK_OPERATION}:cancelled_in_flight");
                    self.ledger_for(ctx, &check.model, &op, &worst_usage, 0, worst_cost);
                    stop.get_or_insert(Stop::Cancelled);
                    continue;
                }
                Some(r) => r.and_then(|v| decisions::parse(&v, &ids)),
            };
            match reply {
                Ok(d) => {
                    let cost = ctx.check_price.as_ref().and_then(|p| p.cost(&Usage { output: 0, ..d.usage }, false));
                    ctx.guard.settle(reservation, Some((d.usage.total(), cost)));
                    self.ledger_for(ctx, &check.model, CHECK_OPERATION, &d.usage, d.reasoning_tokens, cost);
                    if d.refusals > 0 {
                        self.emit(Progress::Note(format!("The clickbait check declined {} headlines.", d.refusals)));
                    }
                    let depth = ctx.config.depth;
                    for r in &batches[i] {
                        let Some(&p) = d.probabilities.get(&r.id) else { continue };
                        rated.insert(r.id, p);
                        ctx.summary.headlines.classified += 1;
                        let key = clickbait_key(&r.content_hash, check, depth);
                        let payload = serde_json::json!({"probability": p, "model": check.model});
                        if let Err(e) = self.db(|s| s.cache_result(&key, r.id, Task::Headlines, &payload)) {
                            tracing::error!(article = r.id, error = %e, "could not cache a clickbait probability");
                        }
                    }
                }
                Err(e) => {
                    if e.possibly_charged() {
                        ctx.guard.settle(reservation, None);
                        let op = format!("{CHECK_OPERATION}:unknown_outcome");
                        self.ledger_for(ctx, &check.model, &op, &worst_usage, 0, worst_cost);
                    } else {
                        ctx.guard.release(reservation);
                    }
                    ctx.summary.headlines.check_errors += 1;
                    tracing::warn!(error = %e, "clickbait check failed");
                    // The rewrite would be refused too: pause, resumable after topping up.
                    if let (AiError::NoCredit(m), false) = (&e, ctx.config.check_on_api_credit()) {
                        stop.get_or_insert(no_credit(m));
                        broken = true;
                        done += 1;
                        continue;
                    }
                    // On a split run the plan still pays for the rewrites.
                    if !broken {
                        self.emit(Progress::Note(if matches!(e, AiError::NoCredit(_)) {
                            "Your OpenAI API account has no credit left, so the clickbait check stopped; headlines \
                                go to the rewriting model without it."
                                .into()
                        } else {
                            format!("Clickbait check failed ({e}); headlines go to the rewriting model without it.")
                        }));
                    }
                    broken = true;
                }
            }
            done += 1;
            self.emit_call(ctx, CHECK_OPERATION, done, bodies.len());
        }
        match stop {
            Some(s) => Err(s),
            None => Ok(rated),
        }
    }

    /// Calls and validates, retrying once when output is unusable.
    async fn call_validated<T>(
        &self,
        ctx: &mut Ctx,
        operation: &'static str,
        req: &Request,
        validate: impl Fn(&serde_json::Value) -> Result<T, String>,
    ) -> Result<Option<T>, Stop> {
        for attempt in 0..=OUTPUT_RETRIES {
            if let Some(v) = self.call(ctx, operation, req).await? {
                match validate(&v) {
                    Ok(t) => return Ok(Some(t)),
                    Err(e) => {
                        tracing::warn!(operation, attempt, error = %e, "model output failed validation");
                        self.emit(Progress::Note(format!("Discarded invalid {operation} output: {e}")));
                    }
                }
            }
        }
        Ok(None)
    }

    /// Sends independent requests, keeping up to the configured number in
    /// flight: a new one starts as soon as any returns. Valid results are
    /// handed to `accept` (and stored) as each returns, so a stop never
    /// loses paid work. Unusable output is retried up to [`OUTPUT_RETRIES`]
    /// times.
    async fn run_parallel<T>(
        &self,
        ctx: &mut Ctx,
        operation: &'static str,
        reqs: &[Request],
        validate: impl Fn(usize, &serde_json::Value) -> Result<T, String>,
        mut accept: impl FnMut(&Self, &mut Ctx, usize, T),
    ) -> Result<(), Stop> {
        use futures_util::stream::{FuturesUnordered, StreamExt};
        let send = |i: usize| async move { (i, self.send(&reqs[i]).await) };
        let mut queue: VecDeque<usize> = (0..reqs.len()).collect();
        let mut attempts = vec![0u32; reqs.len()];
        let mut flights: HashMap<usize, InFlight> = HashMap::new();
        let mut pending = FuturesUnordered::new();
        let mut done = 0;
        let mut stop = None;
        loop {
            while stop.is_none()
                && pending.len() < ctx.config.parallel_requests()
                && let Some(&i) = queue.front()
            {
                match self.begin(ctx, &reqs[i]) {
                    Ok(f) => {
                        queue.pop_front();
                        flights.insert(i, f);
                        pending.push(send(i));
                    }
                    Err(s) if pending.is_empty() => return Err(s),
                    // Budget may free up once a request in flight settles at actual usage.
                    Err(_) => break,
                }
            }
            let Some((i, reply)) = pending.next().await else { break };
            let flight = flights.remove(&i).expect("every request in flight has a reservation");
            match self.finish(ctx, operation, flight, reply) {
                Ok(Some(v)) => match validate(i, &v) {
                    Ok(t) => {
                        accept(self, ctx, i, t);
                        done += 1;
                        self.emit_call(ctx, operation, done, reqs.len());
                        continue;
                    }
                    Err(e) => {
                        tracing::warn!(operation, error = %e, "model output failed validation");
                        self.emit(Progress::Note(format!("Discarded invalid {operation} output: {e}")));
                    }
                },
                Ok(None) => {}
                Err(s) => {
                    stop.get_or_insert(s);
                    continue;
                }
            }
            attempts[i] += 1;
            if attempts[i] <= OUTPUT_RETRIES {
                queue.push_back(i);
            } else {
                done += 1;
            }
            self.emit_call(ctx, operation, done, reqs.len());
        }
        match stop {
            Some(s) => Err(s),
            None => Ok(()),
        }
    }

    fn emit_call(&self, ctx: &Ctx, stage: &'static str, done: usize, total: usize) {
        let (tokens, cost) = (ctx.summary.usage.total(), ctx.summary.cost);
        self.emit(Progress::Call { stage, done, total, tokens, cost });
    }

    fn persist_extraction(
        &self,
        ctx: &mut Ctx,
        rec: &ArticleRecord,
        item: &prompts::Extraction,
        tasks: &BTreeSet<Task>,
    ) {
        let config = ctx.config.clone();
        let payload = serde_json::json!({
            "article_id": rec.id,
            "labels": item.labels,
            "entities": item.entities.iter().map(|e| serde_json::json!({
                "name": e.name, "kind": e.kind.as_str(), "role": e.role.as_str(), "evidence": e.evidence,
                "lookup_name": e.place.as_ref().and_then(|p| p.lookup_name.as_deref()),
                "town": e.place.as_ref().and_then(|p| p.town.as_deref()),
                "country": e.place.as_ref().and_then(|p| p.country.as_deref()),
            })).collect::<Vec<_>>(),
            "language": item.language,
            "relevance": item.relevance.as_ref().map(|(c, r)| serde_json::json!({"class": c.as_str(), "reason": r})),
            "headline": item.headline,
        });
        let suggestion = self.suggestion(ctx, "extraction", payload.clone(), None, None);
        let ctx_session = ctx.session;
        let stored = self.db(|s| {
            let sid = s.record_suggestion(&suggestion)?;
            for name in &item.labels {
                // Prefer the existing vocabulary to avoid label proliferation.
                let label = match s.similar_labels(name)?.into_iter().next() {
                    Some(existing) => existing.id,
                    None => s.create_label(name)?,
                };
                s.tag_article(rec.id, label, Origin::Ai, Some(sid))?;
            }
            for e in &item.entities {
                let entity = s.resolve_entity(e.kind, &e.name)?;
                s.link_entity(rec.id, entity, e.role.as_str(), e.evidence.as_deref(), Origin::Ai, Some(sid))?;
                if e.kind == EntityKind::Place
                    && let Some(role) = e.role.location_role()
                {
                    s.add_location(
                        rec.id,
                        &NewLocation {
                            place_name: e.name.clone(),
                            country: e.place.as_ref().and_then(|p| p.country.clone()),
                            // An AI place name is not a verified coordinate.
                            coordinates: None,
                            role,
                            evidence: e.evidence.clone(),
                            confidence: None,
                            coordinate_source: None,
                            ambiguous: false,
                            lookup_name: e.place.as_ref().and_then(|p| p.lookup_name.clone()),
                            town: e.place.as_ref().and_then(|p| p.town.clone()),
                            language: item.language.clone(),
                        },
                        Origin::Ai,
                    )?;
                }
            }
            if let Some(h) = &item.headline {
                s.suggest_headline(rec.id, h, Some(ctx_session), Some(sid))?;
            }
            if let Some((class, reason)) = &item.relevance {
                s.record_relevance(rec.id, Some(ctx_session), class.as_str(), Some(reason), Origin::Ai, Some(sid))?;
            }
            for t in tasks {
                let key = article_cache_key(
                    &rec.content_hash,
                    config.provider,
                    config.server.as_ref().map(|s| s.id),
                    &config.model,
                    *t,
                    config.depth,
                    config.relevance_criteria.as_deref(),
                );
                s.cache_result(&key, rec.id, *t, &payload)?;
            }
            Ok(())
        });
        match stored {
            Ok(()) => ctx.summary.suggestions += 1,
            Err(e) => tracing::error!(article = rec.id, error = %e, "could not store extraction"),
        }
    }

    // ---- stage 2: related stories ----------------------------------------------------

    async fn related(&self, ctx: &mut Ctx, scope: &Scope) -> Result<(), Stop> {
        let find = |id: i64| scope.records.iter().find(|r| r.id == id);
        let mut pairs: Vec<(&ArticleRecord, &ArticleRecord)> = Vec::new();
        for (a, b) in scope.candidates.iter().filter_map(|c| Some((find(c.a)?, find(c.b)?))) {
            let compared = self
                .db(|s| s.pair_compared(&ctx.config, a, b, ctx.reuse))
                .map_err(|e| Stop::Failed(format!("could not check which stories were compared: {e}")))?;
            if !compared {
                pairs.push((a, b));
            }
        }
        let batches: Vec<&[(&ArticleRecord, &ArticleRecord)]> = pairs.chunks(PAIR_BATCH).collect();
        self.emit(Progress::Stage { name: "Related-story validation", requests: batches.len() });
        let reqs: Vec<Request> = batches
            .iter()
            .map(|batch| {
                let mut req = prompts::related_request(&ctx.config.model, batch, (batch.len() as u32) * 250 + 1_024);
                req.reasoning_effort = Some(LIGHT_EFFORT);
                req
            })
            .collect();
        self.run_parallel(
            ctx,
            "related",
            &reqs,
            |i, v| prompts::validate_related(v, batches[i]),
            |this, ctx, _, verdicts| {
                for v in verdicts {
                    let (Some(a), Some(b)) = (find(v.a), find(v.b)) else { continue };
                    this.persist_relationship(ctx, a, b, &v);
                }
            },
        )
        .await
    }

    fn persist_relationship(&self, ctx: &mut Ctx, a: &ArticleRecord, b: &ArticleRecord, v: &prompts::PairVerdict) {
        let suggestion = self.suggestion(
            ctx,
            "relationship",
            serde_json::json!({"a": v.a, "b": v.b, "relation": v.kind.map(|k| k.as_str()).unwrap_or("unrelated")}),
            Some(v.confidence),
            v.evidence.clone(),
        );
        let key = pair_key(a, b, &ctx.config);
        let stored = self.db(|s| {
            let sid = s.record_suggestion(&suggestion)?;
            if let Some(kind) = v.kind {
                s.relate(v.a, v.b, kind, Origin::Ai, v.evidence.as_deref(), Some(v.confidence), Some(sid))?;
            }
            s.cache_result(&key, v.a, Task::Related, &serde_json::json!({"suggestion": sid}))
        });
        match stored {
            Ok(()) => ctx.summary.suggestions += 1,
            Err(e) => tracing::error!(error = %e, "could not store relationship"),
        }
    }

    // ---- stage 3: summary -------------------------------------------------------------

    /// Summarizes every article, in groups that are then merged.
    async fn summarize(&self, ctx: &mut Ctx, scope: &Scope) -> Result<(), Stop> {
        let session = ctx.session;
        // If a lookup fails, paid work may be there: do not ask for it again. A damaged
        // summary is asked for again, and the new one takes its place.
        let unreadable = |e| Stop::Failed(format!("could not read the saved summary: {e}"));
        let key = sha256_hex(&format!("summary|session|{session}|{PROMPT_VERSION}"));
        let done = self.db(|s| Ok::<_, juttusihti_core::Error>((s.is_cached(&key)?, s.session_summary(session)?)));
        let (cached, stored) = done.map_err(unreadable)?;
        if (cached && usable::<Summary>(stored).is_some()) || scope.records.is_empty() {
            return Ok(());
        }
        // Every group and the merge ask for the same language.
        let (model, write_in) = (ctx.config.model.clone(), ctx.config.write_in);
        let allowed: HashSet<i64> = scope.records.iter().map(|r| r.id).collect();
        let (ids, groups) = groups(&scope.records);
        let stage = |requests| self.emit(Progress::Stage { name: "Research summary", requests });
        let summary = if groups.len() == 1 {
            stage(1);
            let req = prompts::summary_request(&model, &groups[0], write_in, WHOLE_OUTPUT);
            self.call_validated(ctx, "summary", &req, |v| prompts::validate_summary(v, &allowed)).await?
        } else {
            // Groups summarized before a stop are not sent again.
            let mut parts: Vec<Option<Summary>> =
                self.saved_parts(&ids, |s, ids| s.summary_part(session, ids)).map_err(unreadable)?;
            let missing: Vec<usize> = (0..groups.len()).filter(|&g| parts[g].is_none()).collect();
            stage(missing.len() + 1);
            let reqs: Vec<Request> =
                missing.iter().map(|&g| prompts::summary_request(&model, &groups[g], write_in, GROUP_OUTPUT)).collect();
            self.run_parallel(
                ctx,
                "summary_chunk",
                &reqs,
                |_, v| prompts::validate_summary(v, &allowed),
                |this, _, i, part| {
                    let g = missing[i];
                    let payload = serde_json::to_value(&part).unwrap_or_default();
                    if let Err(e) = this.db(|s| s.cache_summary_part(session, &ids[g], &payload)) {
                        tracing::error!(error = %e, "could not store a partial summary");
                    }
                    parts[g] = Some(part);
                },
            )
            .await?;
            // Ids follow the order of storing, not of time, so the groups can
            // overlap: they are merged by date, and say which dates they cover.
            let mut done: Vec<(&Vec<&ArticleRecord>, Summary)> =
                groups.iter().zip(parts).filter_map(|(g, part)| Some((g, part?))).collect();
            done.sort_by_key(|(g, _)| std::cmp::Reverse(g[0].effective_at));
            let partials: Vec<PartialSummary> = done
                .into_iter()
                .map(|(g, summary)| PartialSummary {
                    from: local_date(g[g.len() - 1].effective_at),
                    to: local_date(g[0].effective_at),
                    articles: g.len(),
                    summary,
                })
                .collect();
            if partials.is_empty() {
                None
            } else {
                let req = prompts::final_summary_request(&model, &partials, write_in, WHOLE_OUTPUT);
                self.call_validated(ctx, "summary", &req, |v| prompts::validate_summary(v, &allowed)).await?
            }
        };
        let Some(summary) = summary else {
            return Err(Stop::Failed("the summary could not be generated".into()));
        };
        let payload = serde_json::to_value(&summary).unwrap_or_default();
        let suggestion = self.suggestion(ctx, "summary", payload.clone(), None, None);
        let first = groups[0][0].id;
        let stored = self.db(|s| {
            s.record_suggestion(&suggestion)?;
            s.cache_result(&key, first, Task::Summary, &payload)
        });
        match stored {
            Ok(()) => ctx.summary.suggestions += 1,
            Err(e) => return Err(Stop::Failed(format!("could not store summary: {e}"))),
        }
        Ok(())
    }
}

/// The groups that a long summary or answer is made from, and the ids each is saved under.
///
/// By id, not by date: an article updated between a stop and the resume gets a new date, which
/// would shift every group and miss the saved parts. Highest first: a deleted article changes only
/// its own group and those of articles stored before it. Within a group the newest article comes
/// first, as a summary's request tells no dates.
fn groups(records: &[ArticleRecord]) -> (Vec<Vec<i64>>, Vec<Vec<&ArticleRecord>>) {
    let mut records: Vec<&ArticleRecord> = records.iter().collect();
    records.sort_unstable_by_key(|r| std::cmp::Reverse(r.id));
    let mut groups: Vec<Vec<&ArticleRecord>> = records.chunks(SUMMARY_CHUNK).map(<[_]>::to_vec).collect();
    let ids = groups.iter().map(|g| g.iter().map(|r| r.id).collect()).collect();
    for group in &mut groups {
        group.sort_unstable_by_key(|r| std::cmp::Reverse((r.effective_at, r.id)));
    }
    (ids, groups)
}

/// A stored result, unless it is damaged: one of another shape is as good as none.
pub fn usable<T: serde::de::DeserializeOwned>(stored: Option<serde_json::Value>) -> Option<T> {
    stored.and_then(|v| serde_json::from_value(v).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The scope and the open tasks read the same table just before, so only a
    /// direct call can meet a failure here.
    #[tokio::test]
    async fn a_failed_probability_lookup_stops_the_clickbait_check() {
        let config: AnalysisConfig = AnalysisConfig {
            clickbait: ClickbaitCheck::default(),
            ..juttusihti_core::ai_defaults::AiDefaults::default()
                .quick_config(Default::default(), "All", &BTreeSet::from([Task::Headlines]))
                .unwrap()
        };
        let store = Store::open_in_memory().unwrap();
        let reuse = store.reuse(&config, None).unwrap();
        store.conn().execute_batch("ALTER TABLE ai_result_cache RENAME TO unreadable").unwrap();
        // Nothing listens there: a request would fail and end the check without a stop.
        let endpoint = crate::Endpoint::server("http://127.0.0.1:9".into(), None, true);
        let client = Client::new(endpoint, crate::RetryPolicy { max_attempts: 1, ..Default::default() }).unwrap();
        let runner = Runner::new(Arc::new(Mutex::new(store)), client, Catalog::builtin(), Control::default());
        let mut ctx = Ctx {
            session: 1,
            guard: Guard::new(config.limits, Default::default()),
            config,
            reuse,
            price: None,
            check_price: None,
            refused: None,
            summary: RunSummary::default(),
        };
        let article = ArticleRecord {
            id: 1,
            feed_id: 1,
            effective_at: 0,
            title: "Et usko tätä".into(),
            body: "Teksti.".into(),
            truncated: false,
            content_hash: "h".into(),
            dedup_key: "1".into(),
        };
        let mut open = vec![(&article, BTreeSet::from([Task::Headlines]))];
        match runner.filter_clickbait(&mut ctx, &ClickbaitCheck::default(), &mut open).await {
            Err(Stop::Failed(why)) => assert!(why.starts_with("could not check which headlines were rated"), "{why}"),
            _ => panic!("the check went on"),
        }
        assert_eq!(ctx.summary.headlines.check_requests, 0);
    }
}
