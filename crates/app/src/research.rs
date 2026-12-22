//! "AI analysis": three questions on one page (what to get, which articles, how), what the
//! run would send and cost, and one button to send it. The estimate is computed on this
//! computer. Only two messages start a run, both presses of a button that names the provider:
//! [`Msg::Send`] for the form and [`Msg::Start`] for an earlier run.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use iced::Task as Cmd;
use iced::widget::text_editor;
use juttusihti_ai::{Control, Progress};
use juttusihti_core::ai_defaults::{AiDefaults, PayWith};
use juttusihti_core::analysis::{AnalysisConfig, Depth, SessionSummary, Task, WriteIn};
use juttusihti_core::budget::Limits;
use juttusihti_core::estimate::Estimate;
use juttusihti_core::pricing::{Billing, Catalog, Provider};
use juttusihti_core::servers::{Server, ServerId};
use juttusihti_core::store::Store;
use juttusihti_core::{ArticleId, Feed, Folder, Label};

mod figures;
mod form;
mod limits;
mod page;
mod runs;

use self::form::{Field, Form, Problem};
pub(crate) use self::form::{local_today, sends_text};
use self::runs::{SessionDetail, read_run};
use crate::ai_run::{PLACES_STAGE, RunEvent, outcome_text, place_lookups_on, run_session, starting_cost, thousands};
use crate::ai_setup;
use crate::app::Screen;
use crate::db::Db;
use crate::model_lists::{self, Listed, ModelChoice, ModelTag};
use crate::review;

/// How long after the last change the estimate is made.
const ESTIMATE_DELAY: Duration = Duration::from_millis(300);

/// Earlier runs that can be shown.
const RUNS: u32 = 20;

/// What the page needs from the database.
#[derive(Debug, Clone)]
pub struct Lists {
    feeds: Vec<Feed>,
    folders: Vec<Folder>,
    labels: Vec<Label>,
    sessions: Vec<SessionSummary>,
    defaults: AiDefaults,
    servers: Vec<Server>,
    /// Whether looking up places on Wikidata is switched on.
    place_lookups: bool,
}

/// What a press of the button sends: the configuration, its estimate and exactly these articles.
pub(crate) type Counted = (AnalysisConfig, Estimate, Vec<ArticleId>);

/// A part of the page that opens in place.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Section {
    Question,
    Sources,
    How,
    Details,
}

/// A change of the form. Every one of them makes the estimate out of date.
#[derive(Debug, Clone)]
pub enum Edit {
    /// A quick range (the last so many days, or this month for 0), or none for other dates.
    Range(Option<u32>),
    From(String),
    To(String),
    RequireDate(bool),
    Query(String),
    Feed(i64, bool),
    Folder(i64, bool),
    Label(i64, bool),
    Provider(Provider),
    PayWith(PayWith),
    Server(ServerId),
    Model(String),
    Depth(Depth),
    Task(Task, bool),
    Topic(String),
    /// Replaces the whole question.
    Question(String),
    WriteIn(WriteIn),
    MaxArticles(String),
    MaxTokens(String),
    MaxCost(String),
    Reuse(bool),
    AcceptUnknownCost(bool),
}

#[derive(Debug, Clone)]
pub enum Msg {
    /// What this reading of the database found.
    Loaded(u64, Result<Lists, String>),
    /// Reads and counts again after a failure.
    TryAgain,
    Edit(Edit),
    /// Typing, selecting or moving in the question box.
    QuestionAction(text_editor::Action),
    Toggle(Section),
    LoadPlanModels,
    PlanModels(Result<Vec<String>, String>),
    ModelsLoaded(Provider, Option<ServerId>, Result<Listed, String>),
    RefreshModels,
    /// The form has not changed for a while since this generation of it.
    EstimateDue(u64),
    Estimated(u64, Result<Box<Counted>, String>),
    /// Whether the credentials are in place, for this generation of the check.
    Checked(u64, Result<(), String>),
    /// The press that sends what the page shows.
    Send,
    Saved(Result<i64, String>),
    Run(RunEvent),
    Pause,
    Cancel,
    NewAnalysis,
    Sessions(Result<Vec<SessionSummary>, String>),
    ShowMoreRuns,
    /// Opens an earlier run in the list, or closes it.
    OpenRun(i64),
    RunLoaded(i64, Result<Box<SessionDetail>, String>),
    /// A new token or cost limit typed for an earlier run that stopped at its own.
    RunTokens(i64, String),
    RunCost(i64, String),
    /// The press that starts or resumes a saved run, with the limits shown for it.
    Start(i64),
    /// Handled by the app: open Check AI findings for a run, on a tab.
    OpenFindings(i64, Option<review::Tab>),
    /// Handled by the app: open another screen.
    OpenScreen(Screen),
}

/// What the end of the page shows.
#[derive(Debug, Clone, PartialEq)]
pub enum SendArea {
    Running,
    Done,
    Invalid(Problem),
    /// The provider is not set up; the text says what is missing.
    NotReady(String),
    Estimating,
    /// The database could not be read, and why; it can be tried again.
    Failed(String),
    /// There is nothing to send, and why.
    Nothing(String),
    /// The price is unknown and that is not accepted yet.
    AcceptPrice {
        count: u64,
    },
    Ready {
        count: u64,
    },
}

struct ActiveRun {
    session: i64,
    config: AnalysisConfig,
    control: Control,
    stage: String,
    done: usize,
    total: usize,
    tokens: u64,
    cost: Option<u64>,
    log: Vec<String>,
}

/// How the last run on this page ended.
struct Outcome {
    session: i64,
    text: Result<String, String>,
    /// The run as it is stored now, once read.
    detail: Option<Result<SessionDetail, String>>,
}

pub struct State {
    db: Db,
    catalog: Catalog,
    lists: Option<Lists>,
    form: Form,
    open: BTreeSet<Section>,
    /// Models the signed-in ChatGPT plan offers, once loaded.
    plan_models: Option<Vec<String>>,
    /// The listed models of a provider (and server).
    listed: Option<(Provider, Option<ServerId>, Listed)>,
    models_busy: bool,
    models_error: Option<String>,
    /// Whether what the form chose can be paid and reached; none while that is checked.
    credentials: Option<Result<(), String>>,
    /// Counts the changes of provider, server, payment and model.
    checks: u64,
    /// Counts the times the lists were asked for; an answer to an older time is ignored.
    loads: u64,
    /// Whether the last of them succeeded; none until it is answered.
    read: Option<Result<(), String>>,
    /// Counts the changes of the form; an estimate of an older one is ignored.
    generation: u64,
    ready: Option<Counted>,
    /// Whether the last estimate would reach the token limit before the cost limit.
    tokens_first: bool,
    /// Why the articles could not be counted.
    count_error: Option<String>,
    /// What went wrong with the last press.
    error: Option<String>,
    /// A press being saved, to be run next.
    starting: Option<(AnalysisConfig, Estimate)>,
    run: Option<ActiveRun>,
    outcome: Option<Outcome>,
    /// The log of the last run on this page.
    last_log: Option<(i64, Vec<String>)>,
    all_runs: bool,
    /// The earlier run open in the list, and its details once read.
    opened: Option<(i64, Option<Result<SessionDetail, String>>)>,
    /// New limits typed for runs that stopped at their own, by run.
    typed_limits: BTreeMap<i64, limits::Typed>,
}

/// Reads what the page needs.
fn read_lists(s: &Store, defaults: AiDefaults) -> juttusihti_core::Result<Lists> {
    Ok(Lists {
        feeds: s.feeds()?,
        folders: s.folders()?,
        labels: s.labels()?,
        sessions: s.recent_sessions(RUNS)?,
        defaults,
        servers: s.servers()?,
        place_lookups: place_lookups_on(s),
    })
}

/// Counts what `config` would send now.
pub(crate) fn count_now(s: &Store, config: AnalysisConfig, catalog: &Catalog) -> juttusihti_core::Result<Counted> {
    let scope = s.analysis_scope(&config)?;
    let vocab = s.labels()?.len();
    let e = juttusihti_core::estimate::estimate(&config, &scope, vocab, catalog, local_today());
    Ok((config, e, scope.selected_ids))
}

/// Saves a run of exactly `articles`, those the estimate counted.
async fn save(db: Db, config: AnalysisConfig, estimate: Estimate, articles: Vec<ArticleId>) -> Result<i64, String> {
    db.call(move |s| s.save_estimated_session(&config, &articles, &estimate)).await
}

/// "1 article", "1 200 articles".
pub(crate) fn plural(n: u64, noun: &str) -> String {
    if n == 1 { format!("1 {noun}") } else { format!("{} {noun}s", thousands(n)) }
}

/// The button that sends `count` articles.
pub(crate) fn send_label(config: &AnalysisConfig, count: u64) -> String {
    format!("Send {} to {}", plural(count, "article"), config.sent_to())
}

/// Whether an article may count as done without having results: under the clickbait check, one
/// without text gets no new headline.
fn some_lack_text(config: &AnalysisConfig, e: &Estimate) -> bool {
    config.clickbait_check().is_some() && e.stats.with_description < e.stats.selected
}

/// Why a run over what was counted would send nothing, if so.
pub(crate) fn nothing_to_send(config: &AnalysisConfig, e: &Estimate) -> Option<String> {
    let s = &e.stats;
    if e.to_send > 0 {
        return None;
    }
    let lack_text = some_lack_text(config, e);
    Some(match s.selected {
        0 => "No articles match. Try other dates or sources.".into(),
        _ if s.cached == 0 && s.pairs_reused == 0 => "No articles look related enough to compare.".into(),
        1 if lack_text => "The 1 article already has these results, or has no text to make a headline from.".into(),
        n if lack_text => {
            format!("All {} already have these results, or have no text to make a headline from.", plural(n, "article"))
        }
        1 => "The 1 article already has these results.".into(),
        n => format!("All {} already have these results.", plural(n, "article")),
    })
}

/// What a run takes from earlier ones.
fn reused_notes(config: &AnalysisConfig, e: &Estimate) -> Vec<String> {
    let mut notes = Vec::new();
    match e.stats.cached {
        0 => {}
        1 if some_lack_text(config, e) => notes.push(
            "1 article already has results, which are reused and stay under the earlier run, or has no text to \
             make a headline from."
                .into(),
        ),
        n if some_lack_text(config, e) => notes.push(format!(
            "{} already have results, which are reused and stay under the earlier run, or have no text to make a \
             headline from.",
            plural(n, "article")
        )),
        1 => notes.push("1 article already has results; those are reused and stay under the earlier run.".into()),
        n => notes.push(format!(
            "{} already have results; those are reused and stay under the earlier run.",
            plural(n, "article")
        )),
    }
    match e.stats.pairs_reused {
        0 => {}
        1 => notes.push("1 pair was already compared.".into()),
        n => notes.push(format!("{} were already compared.", plural(n, "pair"))),
    }
    notes
}

/// The unknown-price note, when an API-key run goes ahead under a token
/// limit, and the estimate's warnings (minus the plain unknown-price warning
/// that the note replaces). The note shows only when the run accepts an unknown
/// cost (quick runs do under a token limit; AI analysis when the box is ticked):
/// otherwise the guard refuses the run, so the warning stays. It is about the run's own model, so
/// there is none if that is `priced` and only the clickbait check is not.
fn estimate_notes<'a>(config: &AnalysisConfig, e: &'a Estimate, priced: bool) -> (Option<String>, Vec<&'a String>) {
    let note = crate::organise_compare::unknown_note(config.billing, e.expected().cost, &config.model, &config.limits)
        .filter(|_| !priced && config.limits.allow_unknown_cost);
    let warnings = e.warnings.iter().filter(|w| !(note.is_some() && w.starts_with("No price is known"))).collect();
    (note, warnings)
}

/// [`Cmd::perform`] for this page. Only a window runs Iced's tasks, so the tests keep the work
/// and do it themselves.
fn perform<A: 'static>(
    work: impl Future<Output = A> + Send + 'static,
    done: impl FnOnce(A) -> Msg + Send + 'static,
) -> Cmd<Msg> {
    let work = async move { done(work.await) };
    #[cfg(test)]
    let work = tests::keep(work);
    Cmd::perform(work, |msg| msg)
}

fn toggle(set: &mut BTreeSet<i64>, id: i64, on: bool) {
    if on {
        set.insert(id);
    } else {
        set.remove(&id);
    }
}

impl State {
    pub fn new(db: Db) -> Self {
        Self {
            db,
            catalog: Catalog::builtin(),
            lists: None,
            form: Form::new(local_today()),
            open: BTreeSet::new(),
            plan_models: None,
            listed: None,
            models_busy: false,
            models_error: None,
            credentials: None,
            checks: 0,
            loads: 0,
            read: None,
            generation: 0,
            ready: None,
            tokens_first: false,
            count_error: None,
            error: None,
            starting: None,
            run: None,
            outcome: None,
            last_log: None,
            all_runs: false,
            opened: None,
            typed_limits: BTreeMap::new(),
        }
    }

    /// Reads everything again each time the page is shown. Nothing can be sent until that has
    /// arrived and been counted.
    pub fn load(&mut self) -> Cmd<Msg> {
        self.outdated();
        self.recheck();
        self.loads += 1;
        self.read = None;
        let (db, loads) = (self.db.clone(), self.loads);
        let lists = perform(
            async move {
                let defaults = ai_setup::defaults(&db).await?;
                db.call(move |s| read_lists(s, defaults)).await
            },
            move |r| Msg::Loaded(loads, r),
        );
        // Another part of the app may have resumed a run shown here.
        let shown: BTreeSet<i64> =
            self.opened.iter().map(|(id, _)| *id).chain(self.outcome.iter().map(|o| o.session)).collect();
        Cmd::batch(shown.into_iter().map(|id| self.load_run(id)).chain([lists]))
    }

    fn loaded(&mut self, lists: Lists) -> Cmd<Msg> {
        self.form.apply_defaults(&lists.defaults);
        self.form.keep_existing(&lists.feeds, &lists.folders, &lists.labels);
        self.form.refresh_range(local_today());
        self.lists = Some(lists);
        if self.chosen_server().is_none() {
            let first = self.servers().first().map(|s| s.id);
            // The model stays, but on another server its price was not accepted.
            if self.form.provider == Provider::OpenaiCompatible && self.form.server != first {
                self.form.set_model(self.form.model.clone());
            }
            self.form.server = first;
        }
        self.recheck();
        self.outdated();
        let models = if self.is_open(Section::How) { self.fetch_models(false) } else { Cmd::none() };
        Cmd::batch([self.estimate(), models])
    }

    fn load_run(&self, id: i64) -> Cmd<Msg> {
        let db = self.db.clone();
        perform(async move { db.call(move |s| read_run(s, id).map(Box::new)).await }, move |r| Msg::RunLoaded(id, r))
    }

    fn load_sessions(&self) -> Cmd<Msg> {
        let db = self.db.clone();
        perform(async move { db.call(|s| s.recent_sessions(RUNS)).await }, Msg::Sessions)
    }

    fn is_open(&self, section: Section) -> bool {
        self.open.contains(&section)
    }

    /// Who does the work, for the introduction: this app does none of it. A server of the user's
    /// own is not said to be elsewhere, as it may run on this computer.
    fn done_by(&self) -> String {
        if self.lists.is_none() {
            // What AI setup chose is not read yet.
            return "The AI work is done by your AI provider, not on this computer.".into();
        }
        if self.form.provider != Provider::OpenaiCompatible {
            return format!("The AI work is done by {}, not on this computer.", self.form.provider.label());
        }
        match self.chosen_server() {
            Some(s) => format!("The AI work is done by your server {}, not by this app.", s.name),
            None => "The AI work is done by your own server, not by this app.".into(),
        }
    }

    /// The server whose models are listed: the chosen one for a self-hosted provider.
    fn list_server(&self) -> Option<ServerId> {
        if self.form.provider == Provider::OpenaiCompatible { self.form.server } else { None }
    }

    fn servers(&self) -> &[Server] {
        self.lists.as_ref().map_or(&[], |l| &l.servers)
    }

    /// The chosen server, if it still exists.
    fn chosen_server(&self) -> Option<&Server> {
        self.form.chosen_server(self.servers())
    }

    /// Lists the models of the provider (or server) unless a ChatGPT plan's are shown; a
    /// saved list under a day old is used unless `force`.
    fn fetch_models(&self, force: bool) -> Cmd<Msg> {
        let (provider, server) = (self.form.provider, self.list_server());
        if self.form.on_plan() || (provider == Provider::OpenaiCompatible && server.is_none()) {
            return Cmd::none();
        }
        let db = self.db.clone();
        perform(async move { model_lists::models_for(&db, provider, server, force).await }, move |r| {
            Msg::ModelsLoaded(provider, server, r)
        })
    }

    /// The models to pick from: the plan's, the listed ones, or the known ones until listed.
    fn model_choices(&self) -> Vec<ModelChoice> {
        if let (Some(m), true) = (&self.plan_models, self.form.on_plan()) {
            return m.iter().map(|id| ModelChoice { id: id.clone(), tag: ModelTag::Priced }).collect();
        }
        match &self.listed {
            Some((p, s, l)) if *p == self.form.provider && *s == self.list_server() => l.choices.clone(),
            _ => {
                let billing = match self.chosen_server() {
                    Some(s) if self.form.provider == Provider::OpenaiCompatible && s.home => Billing::OwnServer,
                    _ => Billing::ApiKey,
                };
                model_lists::order(self.form.provider, billing, Vec::new(), &self.catalog, local_today())
            }
        }
    }

    fn defaults(&self) -> AiDefaults {
        self.lists.as_ref().map(|l| l.defaults.clone()).unwrap_or_default()
    }

    /// Validates the form into a configuration.
    fn config(&self) -> Result<AnalysisConfig, Problem> {
        self.form.config(&self.defaults(), self.servers(), self.priced())
    }

    /// What was counted no longer matches the form.
    fn outdated(&mut self) {
        self.ready = None;
        self.count_error = None;
        self.generation += 1;
    }

    /// The credentials are to be checked again, with the next estimate.
    fn recheck(&mut self) {
        self.credentials = None;
        self.checks += 1;
    }

    /// The form has changed: the estimate follows shortly after the last change.
    fn changed(&mut self) -> Cmd<Msg> {
        self.outdated();
        self.error = None;
        let generation = self.generation;
        perform(async { tokio::time::sleep(ESTIMATE_DELAY).await }, move |()| Msg::EstimateDue(generation))
    }

    /// Counts what the form would send, if it can run, and checks its credentials unless that
    /// is done. Nothing leaves the computer. Waits for the lists, whose arrival asks again.
    fn estimate(&self) -> Cmd<Msg> {
        if self.read != Some(Ok(())) {
            return Cmd::none();
        }
        let count = match self.config() {
            Ok(config) => {
                let (db, catalog, generation) = (self.db.clone(), self.catalog.clone(), self.generation);
                perform(async move { db.call(move |s| count_now(s, config, &catalog).map(Box::new)).await }, move |r| {
                    Msg::Estimated(generation, r)
                })
            }
            Err(_) => Cmd::none(),
        };
        let check = if self.credentials.is_none() {
            let (db, asked, checks) = (self.db.clone(), self.form.as_defaults(&self.defaults()), self.checks);
            perform(async move { ai_setup::readiness(&db, &asked).await }, move |r| Msg::Checked(checks, r))
        } else {
            Cmd::none()
        };
        Cmd::batch([count, check])
    }

    fn edit(&mut self, edit: Edit) -> Cmd<Msg> {
        let f = &mut self.form;
        let reached = (f.provider, f.server, f.pay_with);
        let model = f.model.clone();
        match edit {
            Edit::Range(Some(days)) => f.set_range(days, local_today()),
            Edit::Range(None) => f.other_dates = true,
            Edit::From(s) => f.from = s,
            Edit::To(s) => f.to = s,
            Edit::RequireDate(on) => f.require_date = on,
            Edit::Query(s) => f.query = s,
            Edit::Feed(id, on) => toggle(&mut f.feeds, id, on),
            Edit::Folder(id, on) => toggle(&mut f.folders, id, on),
            Edit::Label(id, on) => toggle(&mut f.labels, id, on),
            Edit::Provider(p) => f.set_provider(p),
            Edit::PayWith(p) => f.pay_with = p,
            Edit::Server(id) if f.server == Some(id) => {}
            Edit::Server(id) => f.set_server(id),
            Edit::Model(m) => f.set_model(m),
            Edit::Depth(d) => f.depth = d,
            Edit::Task(t, true) => drop(f.tasks.insert(t)),
            Edit::Task(t, false) => drop(f.tasks.remove(&t)),
            Edit::Topic(s) => f.criteria = s,
            Edit::Question(s) => f.question = text_editor::Content::with_text(&s),
            Edit::WriteIn(w) => f.write_in = w,
            Edit::MaxArticles(s) => f.max_articles = s,
            Edit::MaxTokens(s) => f.max_tokens = s,
            Edit::MaxCost(s) => f.max_cost = s,
            Edit::Reuse(on) => f.reuse_cache = on,
            Edit::AcceptUnknownCost(on) => f.accept_unknown_cost = on,
        }
        let moved = reached != (f.provider, f.server, f.pay_with);
        if moved || model != f.model {
            self.recheck();
        }
        let models = if moved {
            self.models_error = None;
            self.fetch_models(false)
        } else {
            Cmd::none()
        };
        Cmd::batch([self.changed(), models])
    }

    /// Whether a run is going or about to.
    fn busy(&self) -> bool {
        self.run.is_some() || self.starting.is_some()
    }

    pub fn send_area(&self) -> SendArea {
        if self.busy() {
            return SendArea::Running;
        }
        if self.outcome.is_some() {
            return SendArea::Done;
        }
        if let Some(Err(e)) = &self.read {
            return SendArea::Failed(format!("Your sources and AI setup could not be read: {e}"));
        }
        if self.form.provider == Provider::OpenaiCompatible && self.lists.is_some() && self.servers().is_empty() {
            return SendArea::NotReady("Add a server under AI setup first.".into());
        }
        if let Err(problem) = self.config() {
            return SendArea::Invalid(problem);
        }
        if let Some(Err(why)) = &self.credentials {
            return SendArea::NotReady(why.clone());
        }
        if let Some(e) = &self.count_error {
            return SendArea::Failed(format!("The articles could not be counted: {e}"));
        }
        let (Some((config, e, _)), Some(Ok(()))) = (&self.ready, &self.credentials) else {
            return SendArea::Estimating;
        };
        if let Some(why) = nothing_to_send(config, e) {
            return SendArea::Nothing(why);
        }
        let count = e.to_send;
        if self.asks_about_price(config) && !config.limits.allow_unknown_cost {
            return SendArea::AcceptPrice { count };
        }
        SendArea::Ready { count }
    }

    /// What the page waits for before the button works, while [`SendArea::Estimating`].
    fn waiting_for(&self) -> String {
        match &self.ready {
            _ if self.read.is_none() => "Reading your sources and AI setup…".into(),
            None => "Counting the articles on this computer.".into(),
            // The system's secret store may be asking the user to unlock it.
            Some((config, ..)) => format!("Checking your sign-in for {}…", config.sent_to()),
        }
    }

    /// The problem that keeps the form from running, when its field is out of sight.
    fn hidden_problem(&self) -> Option<Problem> {
        let problem = self.config().err()?;
        let hidden = match problem.field {
            Field::Model | Field::Articles | Field::Tokens | Field::Cost => !self.is_open(Section::How),
            Field::Question => !self.is_open(Section::Question),
            // Said again by the button, far below the choices.
            Field::Results => true,
            Field::Topic | Field::Dates | Field::Query => false,
        };
        hidden.then_some(problem)
    }

    /// Whether the price of the chosen model is known.
    fn priced(&self) -> bool {
        self.form.priced(&self.catalog, self.servers())
    }

    /// Whether the user must accept an unknown price: the model's own, or that of the clickbait
    /// check, which another model may do. Asked of the price list, not of the estimate, so that the
    /// box to tick stays while the articles are counted.
    fn asks_about_price(&self, config: &AnalysisConfig) -> bool {
        let knows = |model| self.catalog.knows_cost(Provider::Openai, model, Billing::ApiKey, local_today());
        !self.priced() || config.clickbait_check().is_some_and(|c| !knows(&c.model))
    }

    /// Runs a saved session. Called only for a press of a button.
    fn start(&mut self, id: i64, mut config: AnalysisConfig, limits: Limits, estimate: Option<&Estimate>) -> Cmd<Msg> {
        let control = Control::default();
        let stream = run_session(self.db.shared(), self.catalog.clone(), id, &config, limits, control.clone());
        config.limits = limits;
        self.outcome = None;
        self.error = None;
        self.run = Some(ActiveRun {
            session: id,
            config,
            control,
            stage: "Starting".into(),
            done: 0,
            total: 0,
            tokens: 0,
            cost: starting_cost(estimate),
            log: Vec::new(),
        });
        Cmd::batch([Cmd::run(stream, Msg::Run), self.load_sessions()])
    }

    pub fn update(&mut self, msg: Msg) -> Cmd<Msg> {
        match msg {
            Msg::Loaded(loads, r) if loads == self.loads => match r {
                Ok(lists) => {
                    self.read = Some(Ok(()));
                    return self.loaded(lists);
                }
                Err(e) => self.read = Some(Err(e)),
            },
            Msg::Loaded(..) => {}
            Msg::TryAgain => return self.load(),
            Msg::Edit(edit) => return self.edit(edit),
            Msg::QuestionAction(action) => {
                let typed = action.is_edit();
                self.form.question.perform(action);
                if typed {
                    return self.changed();
                }
            }
            Msg::Toggle(section) => {
                if self.open.remove(&section) {
                    return Cmd::none();
                }
                self.open.insert(section);
                if section == Section::How {
                    return self.fetch_models(false);
                }
            }
            Msg::LoadPlanModels => {
                self.models_busy = true;
                self.models_error = None;
                return perform(crate::plan::models(), Msg::PlanModels);
            }
            Msg::PlanModels(r) => {
                self.models_busy = false;
                match r {
                    Ok(models) if models.is_empty() => {
                        self.models_error = Some("Your ChatGPT plan offered no models for Juttusihti.".into())
                    }
                    Ok(models) => {
                        let first = models[0].clone();
                        let known = models.contains(&self.form.model);
                        self.plan_models = Some(models);
                        if !known && self.form.on_plan() {
                            return self.edit(Edit::Model(first));
                        }
                    }
                    Err(e) => self.models_error = Some(e),
                }
            }
            Msg::ModelsLoaded(p, server, r) if p == self.form.provider && server == self.list_server() => match r {
                Ok(l) => {
                    self.models_error = None;
                    self.listed = Some((p, server, l));
                }
                Err(e) => self.models_error = Some(e),
            },
            Msg::ModelsLoaded(..) => {}
            Msg::RefreshModels => {
                self.models_error = None;
                return self.fetch_models(true);
            }
            Msg::EstimateDue(g) if g == self.generation => return self.estimate(),
            Msg::Estimated(g, r) if g == self.generation => match r {
                Ok(counted) => {
                    self.tokens_first = counted.1.reaches_token_limit_first(&counted.0.limits);
                    self.ready = Some(*counted);
                }
                Err(e) => self.count_error = Some(e),
            },
            Msg::EstimateDue(_) | Msg::Estimated(..) => {}
            Msg::Checked(checks, r) => {
                if checks == self.checks {
                    self.credentials = Some(r);
                }
            }
            Msg::Send => {
                if !matches!(self.send_area(), SendArea::Ready { .. }) {
                    return Cmd::none();
                }
                let Some((config, estimate, articles)) = self.ready.take() else { return Cmd::none() };
                self.outdated();
                self.error = None;
                self.starting = Some((config.clone(), estimate.clone()));
                return perform(save(self.db.clone(), config, estimate, articles), Msg::Saved);
            }
            Msg::Saved(r) => {
                let Some((config, estimate)) = self.starting.take() else { return Cmd::none() };
                match r {
                    Ok(id) => {
                        let limits = config.limits;
                        return self.start(id, config, limits, Some(&estimate));
                    }
                    Err(e) => {
                        self.outdated();
                        self.error = Some(e);
                        return self.estimate();
                    }
                }
            }
            Msg::RunTokens(id, s) => self.typed_limits.entry(id).or_default().tokens = Some(s),
            Msg::RunCost(id, s) => self.typed_limits.entry(id).or_default().cost = Some(s),
            Msg::Start(id) => {
                let Some(d) = self.detail(id).filter(|d| d.can_start() && !self.busy()) else { return Cmd::none() };
                let Some(limits) = self.limits_to_start(d) else { return Cmd::none() };
                let (config, estimate) = (d.config.clone(), d.estimate.clone());
                return self.start(id, config, limits, estimate.as_ref());
            }
            Msg::Pause => {
                if let Some(r) = &self.run {
                    r.control.pause();
                }
            }
            Msg::Cancel => {
                if let Some(r) = &self.run {
                    r.control.cancel();
                }
            }
            Msg::Run(RunEvent::Progress(p)) => {
                if let Some(r) = self.run.as_mut() {
                    r.progress(p);
                }
            }
            Msg::Run(RunEvent::Finished(result)) => {
                let Some(run) = self.run.take() else { return Cmd::none() };
                if result.is_ok() {
                    self.typed_limits.remove(&run.session);
                }
                // Its Resume button stands beside the text, so the text need not say where it is.
                let text = result.map(|s| outcome_text(&s, Some(run.config.billing), ""));
                let mut log = run.log;
                log.push(match &text {
                    Ok(line) => line.clone(),
                    Err(e) => format!("Stopped: {e}"),
                });
                self.last_log = Some((run.session, log));
                self.outcome = Some(Outcome { session: run.session, text, detail: None });
                // Its details are from before the run; until they are read again it cannot be started.
                if let Some((_, detail)) = self.opened.as_mut().filter(|(id, _)| *id == run.session) {
                    *detail = None;
                }
                // Articles now have results: read and count again.
                return self.load();
            }
            Msg::NewAnalysis => self.outcome = None,
            Msg::Sessions(Ok(sessions)) => {
                if let Some(l) = self.lists.as_mut() {
                    l.sessions = sessions;
                }
            }
            Msg::Sessions(Err(e)) => self.error = Some(e),
            Msg::ShowMoreRuns => self.all_runs = true,
            Msg::OpenRun(id) => {
                if self.opened.as_ref().is_some_and(|(open, _)| *open == id) {
                    self.opened = None;
                } else {
                    self.opened = Some((id, None));
                    return self.load_run(id);
                }
            }
            Msg::RunLoaded(id, r) => {
                if let Some(o) = self.outcome.as_mut().filter(|o| o.session == id) {
                    o.detail = Some(r.as_ref().map(|d| (**d).clone()).map_err(Clone::clone));
                }
                if let Some((_, detail)) = self.opened.as_mut().filter(|(open, _)| *open == id) {
                    *detail = Some(r.map(|d| *d));
                }
            }
            Msg::OpenFindings(..) | Msg::OpenScreen(_) => {}
        }
        Cmd::none()
    }

    /// A saved run whose details are on the page.
    fn detail(&self, id: i64) -> Option<&SessionDetail> {
        let opened = self.opened.iter().filter_map(|(_, d)| d.as_ref()?.as_ref().ok());
        let done = self.outcome.iter().filter_map(|o| o.detail.as_ref()?.as_ref().ok());
        opened.chain(done).find(|d| d.id == id)
    }
}

impl ActiveRun {
    fn progress(&mut self, p: Progress) {
        match p {
            Progress::Stage { name, requests } => {
                (self.stage, self.done, self.total) = (name.to_string(), 0, requests);
                let what = if name == PLACES_STAGE { "places" } else { "requests" };
                self.log.push(format!("{name}: {requests} {what}"));
            }
            Progress::Call { stage, done, total, tokens, cost } => {
                (self.done, self.total, self.tokens, self.cost) = (done, total, tokens, cost);
                // Places reach the log as periodic notes, not a line per place.
                if stage != PLACES_STAGE {
                    self.log.push(format!("{stage}: {done}/{total} done"));
                }
            }
            Progress::Note(n) => self.log.push(n),
        }
        if self.log.len() > 200 {
            self.log.drain(..self.log.len() - 200);
        }
    }
}

#[cfg(test)]
mod tests {
    use juttusihti_core::ai_defaults::{AiDefaults, PayWith};
    use juttusihti_core::estimate::Scenario;
    use juttusihti_core::pricing::Provider;
    use juttusihti_core::search::SearchQuery;
    use juttusihti_core::store::Store;
    use juttusihti_core::{NewArticle, NewFeed, NewTerm, SessionStatus};

    use super::form::Field;
    use super::*;

    type Work = std::pin::Pin<Box<dyn Future<Output = Msg> + Send>>;

    thread_local! {
        /// The work behind the tasks made on this thread, see `perform`.
        static WORK: std::cell::RefCell<Vec<Work>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    /// Keeps `work` for [`run_tasks`]. The task gets a stand-in, as only a window runs it.
    pub fn keep(work: impl Future<Output = Msg> + Send + 'static) -> impl Future<Output = Msg> + Send + 'static {
        WORK.with_borrow_mut(|w| w.push(Box::pin(work)));
        std::future::pending()
    }

    /// Does what the page asks for, and what follows from that, until nothing is left to do.
    /// Fails if work was made but not returned, as the window would never do it.
    async fn run_tasks(st: &mut State, ask: impl FnOnce(&mut State) -> Cmd<Msg>) {
        WORK.take();
        let units = ask(st).units();
        let mut left = WORK.take();
        assert_eq!(units, left.len(), "work that was not returned");
        while !left.is_empty() {
            let msg = left.remove(0).await;
            let said = format!("{msg:?}");
            let units = st.update(msg).units();
            let more = WORK.take();
            assert_eq!(units, more.len(), "work that was not returned after {said}");
            left.extend(more);
        }
    }

    /// A database whose AI defaults are a home server, which is ready without a key.
    fn db_with_server(titles: &[&str]) -> Db {
        let db = db_with(titles);
        let home = Server { id: 0, name: "Spark".into(), base_url: "http://192.168.1.50:11434".into(), home: true };
        let mut d = AiDefaults { provider: Provider::OpenaiCompatible, ..Default::default() };
        d.model = Some("qwen3:14b".into());
        let shared = db.shared();
        let store = shared.lock().unwrap();
        store.save_server(home).unwrap();
        d.server = Some(store.servers().unwrap()[0].id);
        store.set_ai_defaults(&d).unwrap();
        drop(store);
        db
    }

    /// A database with one feed of `titles`, published an hour ago.
    fn db_with(titles: &[&str]) -> Db {
        let mut store = Store::open_in_memory().unwrap();
        let feed = store
            .add_feed(&NewFeed { url: "https://a.example/feed".into(), title: "A".into(), ..Default::default() })
            .unwrap();
        ingest(&mut store, feed, titles);
        Db::new(store)
    }

    fn ingest(store: &mut Store, feed: i64, titles: &[&str]) {
        let entry = |t: &&str| NewArticle {
            guid: t.to_string(),
            url: Some(format!("https://a.example/{}", t.replace(' ', "-"))),
            title: t.to_string(),
            summary: Some(format!("{t}, described.")),
            content: None,
            author: None,
            published_at: Some(juttusihti_core::now() - 3_600),
            terms: Vec::<NewTerm>::new(),
        };
        store.ingest(feed, &titles.iter().map(entry).collect::<Vec<_>>()).unwrap();
    }

    fn lists(db: &Db) -> Lists {
        read_lists(&db.shared().lock().unwrap(), AiDefaults::default()).unwrap()
    }

    /// The page as shown, with its credentials in place and nothing counted yet.
    fn page(db: &Db) -> State {
        let mut st = State::new(db.clone());
        let _ = st.load();
        let _ = st.update(Msg::Loaded(st.loads, Ok(lists(db))));
        let _ = st.update(Msg::Checked(st.checks, Ok(())));
        st
    }

    /// What the form as it is now would send.
    fn counted(st: &State) -> Box<Counted> {
        let config = st.config().unwrap();
        Box::new(count_now(&st.db.shared().lock().unwrap(), config, &st.catalog).unwrap())
    }

    /// Delivers the estimate that is due.
    fn deliver(st: &mut State) {
        let c = counted(st);
        let _ = st.update(Msg::Checked(st.checks, Ok(())));
        let _ = st.update(Msg::Estimated(st.generation, Ok(c)));
    }

    fn ready_page(db: &Db) -> State {
        let mut st = page(db);
        deliver(&mut st);
        assert!(matches!(st.send_area(), SendArea::Ready { .. }), "{:?}", st.send_area());
        st
    }

    fn sessions(db: &Db) -> usize {
        db.shared().lock().unwrap().recent_sessions(20).unwrap().len()
    }

    #[test]
    fn outdated_estimates_are_ignored() {
        let db = db_with(&["One", "Two"]);
        let mut st = page(&db);
        let _ = st.update(Msg::Edit(Edit::Query("One".into())));
        let first = (st.generation, counted(&st));
        let _ = st.update(Msg::Edit(Edit::Query(String::new())));
        let second = (st.generation, counted(&st));
        let _ = st.update(Msg::Estimated(first.0, Ok(first.1)));
        assert_eq!(st.send_area(), SendArea::Estimating);
        let _ = st.update(Msg::Estimated(second.0, Ok(second.1)));
        assert_eq!(st.send_area(), SendArea::Ready { count: 2 });
        // A credential check that was overtaken does not count either.
        let old = st.checks;
        let _ = st.update(Msg::Edit(Edit::PayWith(PayWith::ChatGptPlan)));
        let _ = st.update(Msg::Checked(old, Ok(())));
        assert_eq!(st.credentials, None);
    }

    #[test]
    fn every_change_disables_the_button_until_counted() {
        let db = db_with(&["One", "Two"]);
        let edits = [
            Edit::Range(Some(7)),
            Edit::Range(None),
            Edit::From("1.1.2026".into()),
            Edit::To("2.1.2026".into()),
            Edit::RequireDate(true),
            Edit::Query("one".into()),
            Edit::Feed(1, true),
            Edit::Folder(1, true),
            Edit::Label(1, true),
            Edit::Provider(Provider::Gemini),
            Edit::PayWith(PayWith::ChatGptPlan),
            Edit::Server(1),
            Edit::Model("other".into()),
            Edit::Depth(Depth::Headlines),
            Edit::Task(Task::Entities, true),
            Edit::Topic("energy".into()),
            Edit::Question("Why?".into()),
            Edit::WriteIn(WriteIn::English),
            Edit::MaxArticles("10".into()),
            Edit::MaxTokens("10000".into()),
            Edit::MaxCost("2".into()),
            Edit::Reuse(false),
            Edit::AcceptUnknownCost(true),
        ];
        for edit in edits {
            let mut st = ready_page(&db);
            let generation = st.generation;
            let _ = st.update(Msg::Edit(edit.clone()));
            assert!(!matches!(st.send_area(), SendArea::Ready { .. }), "{edit:?}");
            assert!(st.ready.is_none() && st.generation > generation, "{edit:?}");
        }
        let mut st = ready_page(&db);
        let typed = text_editor::Action::Edit(text_editor::Edit::Insert('x'));
        let _ = st.update(Msg::QuestionAction(typed));
        assert_eq!(st.send_area(), SendArea::Estimating);
        // Looking around changes nothing that is sent.
        let mut st = ready_page(&db);
        for section in [Section::Question, Section::Sources, Section::How, Section::Details] {
            let _ = st.update(Msg::Toggle(section));
        }
        let _ = st.update(Msg::QuestionAction(text_editor::Action::SelectAll));
        assert_eq!(st.send_area(), SendArea::Ready { count: 2 });
    }

    #[tokio::test]
    async fn only_a_press_starts_a_run() {
        let db = db_with(&["One"]);
        let mut st = ready_page(&db);
        let (config, estimate, articles) = *counted(&st);
        let id = save(db.clone(), config, estimate, articles).await.unwrap();
        let _ = st.update(Msg::Edit(Edit::Query("One".into())));
        let _ = st.update(Msg::EstimateDue(st.generation));
        deliver(&mut st);
        let _ = st.update(Msg::OpenRun(id));
        let detail = read_run(&db.shared().lock().unwrap(), id).unwrap();
        let _ = st.update(Msg::RunLoaded(id, Ok(Box::new(detail))));
        let _ = st.load();
        let _ = st.update(Msg::Loaded(st.loads, Ok(lists(&db))));
        // An answer to a press that never was.
        let _ = st.update(Msg::Saved(Ok(id)));
        assert!(st.run.is_none() && st.starting.is_none());
        assert_eq!(sessions(&db), 1);
        let _ = st.update(Msg::Start(id));
        assert_eq!(st.run.as_ref().map(|r| r.session), Some(id));
    }

    #[tokio::test]
    async fn the_run_covers_the_articles_counted() {
        let db = db_with(&["One", "Two"]);
        let st = ready_page(&db);
        let (config, estimate, articles) = st.ready.clone().unwrap();
        ingest(&mut db.shared().lock().unwrap(), 1, &["Three"]);
        assert_eq!(counted(&st).2.len(), 3, "the new article matches too");
        let id = save(db.clone(), config, estimate, articles.clone()).await.unwrap();
        let mut saved = db.shared().lock().unwrap().session_articles(id).unwrap();
        let mut counted = articles;
        saved.sort_unstable();
        counted.sort_unstable();
        assert_eq!((saved.len(), saved), (2, counted));
    }

    #[test]
    fn the_page_says_who_does_the_work() {
        let mut st = State::new(db_with(&[]));
        assert_eq!(st.done_by(), "The AI work is done by your AI provider, not on this computer.");
        let db = db_with(&["One"]);
        st = page(&db);
        assert_eq!(st.done_by(), "The AI work is done by OpenAI, not on this computer.");
        let _ = st.update(Msg::Edit(Edit::Provider(Provider::Gemini)));
        assert_eq!(st.done_by(), format!("The AI work is done by {}, not on this computer.", Provider::Gemini.label()));
        // A server of one's own may well be this computer.
        let _ = st.update(Msg::Edit(Edit::Provider(Provider::OpenaiCompatible)));
        assert_eq!(st.done_by(), "The AI work is done by your own server, not by this app.");
        let db = db_with_server(&["One"]);
        let mut st = State::new(db.clone());
        let _ = st.load();
        let defaults = db.shared().lock().unwrap().ai_defaults().unwrap();
        let lists = read_lists(&db.shared().lock().unwrap(), defaults).unwrap();
        let _ = st.update(Msg::Loaded(st.loads, Ok(lists)));
        assert_eq!(st.done_by(), "The AI work is done by your server Spark, not by this app.");
    }

    #[test]
    fn step_three_names_the_limit_that_comes_first() {
        let db = db_with(&["One", "Two"]);
        let mut st = ready_page(&db);
        assert!(st.how_line().ends_with("at most $0.25"));
        let _ = st.update(Msg::Edit(Edit::MaxTokens("100".into())));
        deliver(&mut st);
        assert!(st.how_line().ends_with("at most 100 tokens"));
        // It does not jump back and forth while the next change is counted.
        let _ = st.update(Msg::Edit(Edit::MaxTokens("200".into())));
        assert!(st.how_line().ends_with("at most 200 tokens"));
        let _ = st.update(Msg::Edit(Edit::MaxTokens(String::new())));
        deliver(&mut st);
        assert!(st.how_line().ends_with("at most $0.25"));
    }

    #[test]
    fn a_second_press_does_nothing() {
        let db = db_with(&["One"]);
        let mut st = ready_page(&db);
        let _ = st.update(Msg::Send);
        assert_eq!(st.send_area(), SendArea::Running);
        let started = st.starting.clone();
        assert!(started.is_some() && st.ready.is_none());
        // Even a new estimate does not make a second run possible.
        let _ = st.update(Msg::Edit(Edit::Query("One".into())));
        deliver(&mut st);
        let _ = st.update(Msg::Send);
        assert_eq!(st.starting, started);
        let _ = st.update(Msg::Saved(Ok(5)));
        assert_eq!(st.run.as_ref().map(|r| r.session), Some(5));
        let _ = st.update(Msg::Saved(Ok(6)));
        let _ = st.update(Msg::Send);
        assert_eq!(st.run.as_ref().map(|r| r.session), Some(5));
        assert!(st.starting.is_none());
    }

    #[test]
    fn a_failed_save_says_why_and_counts_again() {
        let db = db_with(&["One"]);
        let mut st = ready_page(&db);
        let _ = st.update(Msg::Send);
        let _ = st.update(Msg::Saved(Err("disk full".into())));
        assert_eq!(st.send_area(), SendArea::Estimating);
        assert_eq!(st.error.as_deref(), Some("disk full"));
        deliver(&mut st);
        assert_eq!(st.send_area(), SendArea::Ready { count: 1 });
    }

    #[tokio::test]
    async fn from_showing_the_page_to_ready() {
        let db = db_with_server(&["One", "Two"]);
        let mut st = State::new(db.clone());
        run_tasks(&mut st, State::load).await;
        assert_eq!(st.send_area(), SendArea::Ready { count: 2 });
        // A change is counted by itself, and so is one made while the lists are read.
        run_tasks(&mut st, |st| st.update(Msg::Edit(Edit::Query("One".into())))).await;
        assert_eq!(st.send_area(), SendArea::Ready { count: 1 });
        run_tasks(&mut st, |st| {
            let lists = st.load();
            Cmd::batch([lists, st.update(Msg::Edit(Edit::Query(String::new())))])
        })
        .await;
        assert_eq!(st.send_area(), SendArea::Ready { count: 2 });
        assert_eq!(sessions(&db), 0, "nothing starts by itself");
    }

    #[test]
    fn nothing_is_counted_until_the_lists_arrive() {
        let db = db_with(&["One", "Two"]);
        let mut st = ready_page(&db);
        let old = st.loads;
        let _ = st.load();
        let _ = st.update(Msg::Edit(Edit::Query("One".into())));
        assert_eq!(st.update(Msg::EstimateDue(st.generation)).units(), 0);
        // Lists asked for before the page was shown again are out of date too.
        assert_eq!(st.update(Msg::Loaded(old, Ok(lists(&db)))).units(), 0);
        assert_eq!(st.update(Msg::EstimateDue(st.generation)).units(), 0);
        assert_eq!(st.send_area(), SendArea::Estimating);
        // The change is kept, and counted with what arrived.
        assert!(st.update(Msg::Loaded(st.loads, Ok(lists(&db)))).units() > 0);
        deliver(&mut st);
        assert_eq!(st.send_area(), SendArea::Ready { count: 1 });
    }

    #[test]
    fn a_failed_read_can_be_tried_again() {
        let db = db_with(&["One"]);
        let mut st = ready_page(&db);
        let _ = st.load();
        let _ = st.update(Msg::Loaded(st.loads, Err("disk error".into())));
        let failed = SendArea::Failed("Your sources and AI setup could not be read: disk error".into());
        assert_eq!(st.send_area(), failed);
        // The old lists are not used: a change does not bring the button back, another try does.
        let _ = st.update(Msg::Edit(Edit::Query("One".into())));
        assert_eq!(st.update(Msg::EstimateDue(st.generation)).units(), 0);
        assert_eq!(st.send_area(), failed);
        let _ = st.view();
        assert!(st.update(Msg::TryAgain).units() > 0);
        assert_eq!(st.send_area(), SendArea::Estimating);
        let _ = st.update(Msg::Loaded(st.loads, Ok(lists(&db))));
        deliver(&mut st);
        assert_eq!(st.send_area(), SendArea::Ready { count: 1 });

        // The same when counting fails.
        let _ = st.update(Msg::Edit(Edit::Query(String::new())));
        let _ = st.update(Msg::Estimated(st.generation, Err("disk error".into())));
        assert_eq!(st.send_area(), SendArea::Failed("The articles could not be counted: disk error".into()));
        let _ = st.view();
        let _ = st.update(Msg::TryAgain);
        let _ = st.update(Msg::Loaded(st.loads, Ok(lists(&db))));
        deliver(&mut st);
        assert_eq!(st.send_area(), SendArea::Ready { count: 1 });
    }

    #[tokio::test]
    async fn unreadable_ai_defaults_are_not_replaced_by_the_built_in_ones() {
        let db = db_with_server(&["One"]);
        let set = |value: &str| {
            let sql = format!("UPDATE settings SET value = {value} WHERE key = 'ai_defaults'");
            db.shared().lock().unwrap().conn().execute(&sql, []).unwrap();
        };
        let saved = serde_json::to_string(&db.shared().lock().unwrap().ai_defaults().unwrap()).unwrap();
        // Not text, so reading it fails; everything else can still be read.
        set("x'00'");
        let mut st = State::new(db.clone());
        run_tasks(&mut st, State::load).await;
        let area = st.send_area();
        assert!(
            matches!(&area, SendArea::Failed(e) if e.starts_with("Your sources and AI setup could not be read: ")),
            "{area:?}"
        );
        set(&format!("'{saved}'"));
        run_tasks(&mut st, |st| st.update(Msg::TryAgain)).await;
        assert_eq!(st.send_area(), SendArea::Ready { count: 1 });
        assert_eq!(st.form.model, "qwen3:14b");
    }

    /// A page that asks only for clearer headlines, with the clickbait check on.
    fn headlines_page(db: &Db) -> State {
        let mut st = page(db);
        for t in Task::ALL {
            let _ = st.update(Msg::Edit(Edit::Task(t, t == Task::Headlines)));
        }
        deliver(&mut st);
        assert!(st.ready.as_ref().unwrap().0.clickbait_check().is_some());
        st
    }

    /// Takes the description from the article with this title.
    fn without_description(db: &Db, title: &str) {
        let sql = "UPDATE articles SET summary = NULL, summary_text = NULL WHERE title = ?1";
        assert_eq!(db.shared().lock().unwrap().conn().execute(sql, [title]).unwrap(), 1);
    }

    #[test]
    fn articles_without_text_are_not_said_to_have_results() {
        let db = db_with(&["One", "Two"]);
        without_description(&db, "One");
        without_description(&db, "Two");
        let why = "All 2 articles already have these results, or have no text to make a headline from.";
        assert_eq!(headlines_page(&db).send_area(), SendArea::Nothing(why.into()));
        let db = db_with(&["One"]);
        without_description(&db, "One");
        let why = "The 1 article already has these results, or has no text to make a headline from.";
        assert_eq!(headlines_page(&db).send_area(), SendArea::Nothing(why.into()));

        // The same when the others are sent.
        let db = db_with(&["One", "Two"]);
        without_description(&db, "One");
        let st = headlines_page(&db);
        assert_eq!(st.send_area(), SendArea::Ready { count: 1 });
        let (config, e, _) = st.ready.as_ref().unwrap();
        let note = "1 article already has results, which are reused and stay under the earlier run, or has no text to \
                    make a headline from.";
        assert_eq!(reused_notes(config, e), [note]);
    }

    #[test]
    fn the_reuse_note_never_says_that_sent_articles_are_left_out() {
        let db = db_with(&["One", "Two", "Three", "Four"]);
        without_description(&db, "One");
        // "Two" and "Three" already have their headlines.
        {
            let config = headlines_page(&db).config().unwrap();
            let shared = db.shared();
            let store = shared.lock().unwrap();
            let done = |title: &str| title == "Two" || title == "Three";
            for r in store.analysis_scope(&config).unwrap().records.iter().filter(|r| done(&r.title)) {
                let (hash, task) = (&r.content_hash, Task::Headlines);
                let key = juttusihti_core::analysis::cache_key(
                    hash,
                    config.provider,
                    None,
                    &config.model,
                    task,
                    config.depth,
                    None,
                );
                store.cache_result(&key, r.id, task, &serde_json::json!({})).unwrap();
            }
        }
        let note = "3 articles already have results, which are reused and stay under the earlier run, or have no text \
                    to make a headline from.";
        let mut st = headlines_page(&db);
        assert_eq!(st.send_area(), SendArea::Ready { count: 1 });
        let notes = |st: &State| st.ready.as_ref().map(|(config, e, _)| reused_notes(config, e)).unwrap();
        assert_eq!(notes(&st), [note]);
        // A question and a written summary read every article, so none is left out.
        for edit in [Edit::Question("Why?".into()), Edit::Task(Task::Summary, true)] {
            let _ = st.update(Msg::Edit(edit));
            deliver(&mut st);
            assert_eq!(st.send_area(), SendArea::Ready { count: 4 });
            assert_eq!(notes(&st), [note]);
            let _ = st.update(Msg::Edit(Edit::Question(String::new())));
        }
    }

    #[test]
    fn the_page_says_what_it_waits_for() {
        let db = db_with(&["One"]);
        let rented = Server { id: 0, name: "Rented".into(), base_url: "https://gpu.example".into(), home: false };
        db.shared().lock().unwrap().save_server(rented).unwrap();
        let mut st = State::new(db.clone());
        let _ = st.load();
        assert_eq!(st.waiting_for(), "Reading your sources and AI setup…");
        let _ = st.update(Msg::Loaded(st.loads, Ok(lists(&db))));
        assert_eq!(st.waiting_for(), "Counting the articles on this computer.");
        let c = counted(&st);
        let _ = st.update(Msg::Estimated(st.generation, Ok(c)));
        assert_eq!(st.send_area(), SendArea::Estimating);
        assert_eq!(st.waiting_for(), "Checking your sign-in for OpenAI…");
        let _ = st.view();
        let _ = st.update(Msg::Edit(Edit::Provider(Provider::OpenaiCompatible)));
        let _ = st.update(Msg::Edit(Edit::Model("m".into())));
        let c = counted(&st);
        let _ = st.update(Msg::Estimated(st.generation, Ok(c)));
        assert_eq!(st.waiting_for(), "Checking your sign-in for Rented…");
    }

    #[test]
    fn a_search_that_cannot_be_read_is_a_problem_at_its_field() {
        let mut st = ready_page(&db_with(&["One"]));
        for query in ["\"energy", "-sport"] {
            let _ = st.update(Msg::Edit(Edit::Query(query.into())));
            let _ = st.update(Msg::EstimateDue(st.generation));
            assert!(matches!(st.send_area(), SendArea::Invalid(p) if p.field == Field::Query), "{query}");
            assert_eq!(st.hidden_problem(), None, "the search box is always in sight");
        }
    }

    #[test]
    fn a_run_whose_details_cannot_be_read_says_why() {
        let db = db_with(&["One"]);
        let mut st = ready_page(&db);
        let _ = st.update(Msg::Send);
        let _ = st.update(Msg::Saved(Ok(5)));
        let _ = st.update(Msg::Run(RunEvent::Finished(Ok(Default::default()))));
        let _ = st.update(Msg::RunLoaded(5, Err("disk error".into())));
        let detail = st.outcome.as_ref().and_then(|o| o.detail.as_ref());
        assert_eq!(detail.and_then(|d| d.as_ref().err()).map(String::as_str), Some("disk error"));
        assert!(st.detail(5).is_none());
        let _ = st.view();
    }

    #[test]
    fn a_list_of_models_clears_the_error_before_it() {
        let mut st = page(&db_with(&["One"]));
        let p = st.form.provider;
        let _ = st.update(Msg::ModelsLoaded(p, None, Err("offline".into())));
        assert_eq!(st.models_error.as_deref(), Some("offline"));
        let listed = Listed { choices: Vec::new(), note: None };
        let _ = st.update(Msg::ModelsLoaded(p, None, Ok(listed)));
        assert_eq!(st.models_error, None);
    }

    /// A page ready to send, with a saved run open that could be started too.
    async fn two_ways_to_start(db: &Db) -> (State, i64) {
        let mut st = ready_page(db);
        let (config, estimate, articles) = *counted(&st);
        let id = save(db.clone(), config, estimate, articles).await.unwrap();
        let _ = st.update(Msg::OpenRun(id));
        let detail = read_run(&db.shared().lock().unwrap(), id).unwrap();
        let _ = st.update(Msg::RunLoaded(id, Ok(Box::new(detail))));
        assert!(st.detail(id).is_some_and(|d| d.can_start()));
        (st, id)
    }

    #[tokio::test]
    async fn quick_presses_start_one_run() {
        let db = db_with(&["One"]);
        // What a press brings about: how many pieces of work.
        let press = |st: &mut State, msg| st.update(msg).units();

        let (mut st, id) = two_ways_to_start(&db).await;
        assert!(press(&mut st, Msg::Send) > 0);
        assert_eq!((press(&mut st, Msg::Start(id)), press(&mut st, Msg::Send)), (0, 0), "while saving");
        assert!(st.run.is_none());
        let _ = st.update(Msg::Saved(Ok(id + 1)));
        assert_eq!((press(&mut st, Msg::Start(id)), press(&mut st, Msg::Send)), (0, 0), "while running");
        assert_eq!(st.run.as_ref().map(|r| r.session), Some(id + 1));

        let (mut st, id) = two_ways_to_start(&db).await;
        assert!(press(&mut st, Msg::Start(id)) > 0);
        assert_eq!((press(&mut st, Msg::Start(id)), press(&mut st, Msg::Send)), (0, 0));
        assert_eq!(st.run.as_ref().map(|r| r.session), Some(id));
        assert!(st.starting.is_none());
    }

    #[test]
    fn unknown_pricing_is_asked_only_when_unknown() {
        let db = db_with(&["One"]);
        let mut st = ready_page(&db);
        let _ = st.update(Msg::Edit(Edit::Model("gpt-unpriced".into())));
        deliver(&mut st);
        assert_eq!(st.send_area(), SendArea::AcceptPrice { count: 1 });
        let _ = st.update(Msg::Send);
        assert!(st.starting.is_none());
        let _ = st.update(Msg::Edit(Edit::AcceptUnknownCost(true)));
        deliver(&mut st);
        assert_eq!(st.send_area(), SendArea::Ready { count: 1 });

        let home = Server { id: 0, name: "Spark".into(), base_url: "http://192.168.1.50:11434".into(), home: true };
        db.shared().lock().unwrap().save_server(home).unwrap();
        let mut st = page(&db);
        let _ = st.update(Msg::Edit(Edit::Provider(Provider::OpenaiCompatible)));
        let _ = st.update(Msg::Edit(Edit::Server(1)));
        let _ = st.update(Msg::Edit(Edit::Model("qwen3:14b".into())));
        deliver(&mut st);
        assert_eq!(st.send_area(), SendArea::Ready { count: 1 });
        assert_eq!(send_label(&st.config().unwrap(), 1), "Send 1 article to Spark");
    }

    #[test]
    fn a_run_without_a_known_price_needs_a_token_limit() {
        let db = db_with(&["One"]);
        let mut st = ready_page(&db);
        let _ = st.update(Msg::Edit(Edit::Model("gpt-unpriced".into())));
        let _ = st.update(Msg::Edit(Edit::MaxCost("1.00".into())));
        let _ = st.update(Msg::Edit(Edit::AcceptUnknownCost(true)));
        deliver(&mut st);
        assert_eq!(st.send_area(), SendArea::Ready { count: 1 });
        // Only the limit that holds is named: in step 3, by the button and in Details.
        let how = st.how_line();
        assert!(how.ends_with(" tokens") && !how.contains('$'), "{how}");
        let (config, e, _) = st.ready.clone().unwrap();
        let note = estimate_notes(&config, &e, false).0.unwrap();
        assert!(note.contains(" tokens") && !note.contains('$'), "{note}");
        let details = figures::limits_text(&config, &e);
        assert!(details.contains(" tokens") && !details.contains('$'), "{details}");

        let _ = st.update(Msg::Edit(Edit::MaxTokens(String::new())));
        let needs = |st: &State| match st.send_area() {
            SendArea::Invalid(p) => Some(p),
            _ => None,
        };
        let problem = needs(&st).expect("nothing would stop the run");
        assert_eq!(problem.field, Field::Tokens);
        assert_eq!(st.hidden_problem(), Some(problem), "step 3 is closed");
        assert!(!st.how_line().contains('$'), "{}", st.how_line());
        assert_eq!(st.update(Msg::Send).units(), 0);
        assert!(st.starting.is_none());
        let _ = st.update(Msg::Toggle(Section::How));
        assert_eq!(st.hidden_problem(), None, "it stands at the box");
        let _ = st.view();
        // A cost limit has no box there, so what it says cannot be a problem.
        let _ = st.update(Msg::Edit(Edit::MaxTokens("9000".into())));
        let _ = st.update(Msg::Edit(Edit::MaxCost("x".into())));
        deliver(&mut st);
        assert_eq!(st.send_area(), SendArea::Ready { count: 1 });

        // A plan and a server at home have a known price of nothing.
        let _ = st.update(Msg::Edit(Edit::PayWith(PayWith::ChatGptPlan)));
        let _ = st.update(Msg::Edit(Edit::MaxCost("1.00".into())));
        let _ = st.update(Msg::Edit(Edit::MaxTokens(String::new())));
        deliver(&mut st);
        assert_eq!(st.send_area(), SendArea::Ready { count: 1 });
        assert!(st.how_line().ends_with("at most $1.00"), "{}", st.how_line());
    }

    #[test]
    fn a_check_without_a_known_price_can_be_accepted() {
        let db = db_with(&["One"]);
        let mut st = page(&db);
        let check = AiDefaults::default().clickbait.model;
        st.catalog.entries.retain(|p| p.model != check);
        let main = st.catalog.models(Provider::Openai).remove(0);
        for edit in [Edit::Model(main.clone()), Edit::Task(Task::Headlines, true), Edit::MaxCost("1.00".into())] {
            let _ = st.update(Msg::Edit(edit));
        }
        deliver(&mut st);
        assert!(st.priced() && !st.ready.as_ref().unwrap().1.price_known);
        assert_eq!(st.send_area(), SendArea::AcceptPrice { count: 1 });
        let asks = |st: &State| st.asks_about_price(&st.config().unwrap());
        assert!(asks(&st), "there is a box to tick");
        let _ = st.update(Msg::Edit(Edit::AcceptUnknownCost(true)));
        assert!(asks(&st), "it stays while the articles are counted");
        deliver(&mut st);
        assert_eq!(st.send_area(), SendArea::Ready { count: 1 });
        // The cost limit still holds for the model itself, and nothing says otherwise.
        let (config, e, _) = st.ready.clone().unwrap();
        assert!(figures::limits_text(&config, &e).contains("$1.00"), "{}", figures::limits_text(&config, &e));
        assert!(st.how_line().ends_with("at most $1.00"), "{}", st.how_line());
        let (note, warnings) = estimate_notes(&config, &e, st.priced());
        assert_eq!(note, None);
        let about = |model: &str| warnings.iter().any(|w| w.contains(&format!(" for {model}")) && !w.contains(&check));
        assert!(warnings.iter().any(|w| w.contains(&check)) && !about(&main), "{main}: {warnings:?}");
        // Without the check there is nothing to accept.
        let _ = st.update(Msg::Edit(Edit::Task(Task::Headlines, false)));
        let _ = st.update(Msg::Edit(Edit::AcceptUnknownCost(false)));
        deliver(&mut st);
        assert!(!asks(&st));
        assert_eq!(st.send_area(), SendArea::Ready { count: 1 });
    }

    #[test]
    fn a_server_is_named_everywhere() {
        let db = db_with(&["One"]);
        let rented = Server { id: 0, name: "Rented".into(), base_url: "https://gpu.example".into(), home: false };
        db.shared().lock().unwrap().save_server(rented).unwrap();
        let mut st = page(&db);
        let _ = st.update(Msg::Edit(Edit::Provider(Provider::OpenaiCompatible)));
        let _ = st.update(Msg::Edit(Edit::Model("m".into())));
        let (config, e, _) = *counted(&st);
        assert_eq!(send_label(&config, e.to_send), "Send 1 article to Rented");
        assert!(form::sends_text(&config).contains(" of each article to Rented."));
        assert!(e.warnings.iter().any(|w| w.starts_with("No price is known for m on Rented.")), "{:?}", e.warnings);
        assert!(st.how_line().starts_with("Rented · m · "));
    }

    #[test]
    fn a_hidden_problem_is_visible() {
        let db = db_with(&["One"]);
        let mut st = page(&db);
        let _ = st.update(Msg::Edit(Edit::MaxCost("abc".into())));
        assert!(matches!(st.send_area(), SendArea::Invalid(p) if p.field == Field::Cost));
        assert_eq!(st.hidden_problem().map(|p| p.field), Some(Field::Cost));
        let _ = st.update(Msg::Toggle(Section::How));
        assert_eq!(st.hidden_problem(), None);
        // A question that is too long, folded away.
        let mut st = page(&db);
        let _ = st.update(Msg::Edit(Edit::Question("x".repeat(501))));
        assert_eq!(st.hidden_problem().map(|p| p.field), Some(Field::Question));
        let _ = st.update(Msg::Toggle(Section::Question));
        assert_eq!(st.hidden_problem(), None);
        let _ = st.update(Msg::Edit(Edit::Question(String::new())));
        for t in Task::ALL {
            let _ = st.update(Msg::Edit(Edit::Task(t, false)));
        }
        assert_eq!(st.hidden_problem().map(|p| p.field), Some(Field::Results));
    }

    #[test]
    fn nothing_to_send_says_why() {
        let db = db_with(&["One"]);
        let mut st = page(&db);
        let _ = st.update(Msg::Edit(Edit::Query("nowhere".into())));
        deliver(&mut st);
        let nothing = |why: &str| SendArea::Nothing(why.into());
        assert_eq!(st.send_area(), nothing("No articles match. Try other dates or sources."));

        let mut st = page(&db);
        for t in Task::ALL {
            let _ = st.update(Msg::Edit(Edit::Task(t, t == Task::Related)));
        }
        deliver(&mut st);
        assert_eq!(st.send_area(), nothing("No articles look related enough to compare."));
        let (_, e, _) = st.ready.as_mut().unwrap();
        (e.stats.selected, e.stats.pairs_reused) = (212, 3);
        assert_eq!(st.send_area(), nothing("All 212 articles already have these results."));

        let mut st = ready_page(&db);
        let (_, e, _) = st.ready.as_mut().unwrap();
        (e.to_send, e.stats.selected, e.stats.cached, e.stats.with_description) = (0, 212, 212, 212);
        assert_eq!(st.send_area(), nothing("All 212 articles already have these results."));
        let config = st.config().unwrap();
        assert_eq!(reused_notes(&config, &e_with(&st, 40, 12)).len(), 2);
        assert_eq!(
            reused_notes(&config, &e_with(&st, 40, 1)),
            [
                "40 articles already have results; those are reused and stay under the earlier run.",
                "1 pair was already compared."
            ]
        );
        assert!(reused_notes(&config, &e_with(&st, 0, 0)).is_empty());
    }

    fn e_with(st: &State, cached: u64, pairs_reused: u64) -> Estimate {
        let mut e = st.ready.as_ref().unwrap().1.clone();
        (e.stats.cached, e.stats.pairs_reused) = (cached, pairs_reused);
        e
    }

    #[test]
    fn an_example_replaces_the_question() {
        let mut st = page(&db_with(&["One"]));
        let _ = st.update(Msg::Edit(Edit::Question("Mine?".into())));
        let _ = st.update(Msg::Edit(Edit::Question(form::EXAMPLES[2].into())));
        assert_eq!(st.config().unwrap().question(), Some(form::EXAMPLES[2]));
        let _ = st.update(Msg::Toggle(Section::Question));
        let _ = st.update(Msg::Toggle(Section::Question));
        assert_eq!(st.config().unwrap().question(), Some(form::EXAMPLES[2]));
        let _ = st.update(Msg::Edit(Edit::Question(String::new())));
        assert_eq!(st.config().unwrap().question(), None);
    }

    #[test]
    fn what_setup_changed_drops_the_estimate() {
        let db = db_with(&["One"]);
        let mut st = ready_page(&db);
        let mut changed = lists(&db);
        changed.defaults = AiDefaults { provider: Provider::Mistral, ..Default::default() };
        let _ = st.update(Msg::Loaded(st.loads, Ok(changed)));
        assert!(st.ready.is_none() && st.credentials.is_none());
        assert_eq!(st.form.provider, Provider::Mistral);

        let mut st = ready_page(&db);
        let mut changed = lists(&db);
        changed.defaults.write_in = WriteIn::English;
        let _ = st.update(Msg::Loaded(st.loads, Ok(changed)));
        assert!(st.ready.is_none());
        deliver(&mut st);
        assert_eq!(st.ready.as_ref().unwrap().0.write_in, Some(WriteIn::English));

        let server = |id| Server { id, name: "S".into(), base_url: "http://192.168.1.50:11434".into(), home: false };
        let with = |servers| Lists { servers, ..lists(&db) };
        let mut st = page(&db);
        let _ = st.update(Msg::Loaded(st.loads, Ok(with(vec![server(1), server(2)]))));
        let _ = st.update(Msg::Edit(Edit::Provider(Provider::OpenaiCompatible)));
        let _ = st.update(Msg::Edit(Edit::Server(1)));
        let _ = st.update(Msg::Edit(Edit::Model("qwen3:14b".into())));
        let _ = st.update(Msg::Edit(Edit::AcceptUnknownCost(true)));
        deliver(&mut st);
        assert_eq!(st.send_area(), SendArea::Ready { count: 1 });
        // Still there: the choice and the accepted price stay.
        let _ = st.update(Msg::Loaded(st.loads, Ok(with(vec![server(1), server(2)]))));
        assert!(st.form.accept_unknown_cost);
        deliver(&mut st);
        let _ = st.update(Msg::Loaded(st.loads, Ok(with(vec![server(2)]))));
        assert!(st.ready.is_none() && st.credentials.is_none());
        assert_eq!((st.form.server, st.form.model.as_str()), (Some(2), "qwen3:14b"));
        assert!(!st.form.accept_unknown_cost, "its price was not accepted");
        let _ = st.update(Msg::Loaded(st.loads, Ok(with(vec![]))));
        assert_eq!(st.send_area(), SendArea::NotReady("Add a server under AI setup first.".into()));
    }

    #[test]
    fn deleted_sources_are_no_longer_chosen() {
        let db = db_with(&["One"]);
        let mut st = ready_page(&db);
        for edit in [Edit::Feed(1, true), Edit::Feed(9, true), Edit::Folder(9, true), Edit::Label(9, true)] {
            let _ = st.update(Msg::Edit(edit));
        }
        deliver(&mut st);
        let _ = st.update(Msg::Loaded(st.loads, Ok(lists(&db))));
        assert!(st.ready.is_none());
        let scope = st.config().unwrap().scope;
        assert_eq!((scope.feed_ids, scope.folder_ids, scope.label_ids), (vec![1], vec![], vec![]));
    }

    #[test]
    fn a_finished_run_shows_its_result_until_a_new_analysis() {
        let db = db_with(&["One"]);
        let mut st = ready_page(&db);
        let _ = st.update(Msg::Send);
        let _ = st.update(Msg::Saved(Ok(5)));
        st.opened = Some((5, Some(Err("read before the run".into()))));
        let done = juttusihti_ai::RunSummary { final_status: Some(SessionStatus::Completed), ..Default::default() };
        let _ = st.update(Msg::Run(RunEvent::Finished(Ok(done))));
        assert_eq!(st.send_area(), SendArea::Done);
        // What was known of it is out of date: it cannot be started from there again.
        assert!(matches!(st.opened, Some((5, None))));
        let _ = st.update(Msg::Loaded(st.loads, Ok(lists(&db))));
        deliver(&mut st);
        assert_eq!(st.send_area(), SendArea::Done);
        let _ = st.update(Msg::NewAnalysis);
        assert_eq!(st.send_area(), SendArea::Ready { count: 1 });
    }

    #[test]
    fn the_page_draws_in_every_state() {
        let db = db_with(&["One"]);
        type Reach = fn(&mut State);
        let states: [(&str, Reach); 9] = [
            ("estimating", |_| {}),
            ("ready", deliver),
            ("problem", |st| drop(st.update(Msg::Edit(Edit::MaxCost("abc".into()))))),
            ("not ready", |st| drop(st.update(Msg::Checked(st.checks, Err("Add a key.".into()))))),
            ("nothing", |st| {
                let _ = st.update(Msg::Edit(Edit::Query("nowhere".into())));
                deliver(st);
            }),
            ("price", |st| {
                let _ = st.update(Msg::Edit(Edit::Model("gpt-unpriced".into())));
                deliver(st);
            }),
            ("starting", |st| {
                deliver(st);
                let _ = st.update(Msg::Send);
            }),
            ("running", |st| {
                deliver(st);
                let _ = st.update(Msg::Send);
                let _ = st.update(Msg::Saved(Ok(5)));
            }),
            ("done", |st| {
                deliver(st);
                let _ = st.update(Msg::Send);
                let _ = st.update(Msg::Saved(Ok(5)));
                let _ = st.update(Msg::Run(RunEvent::Finished(Err("no key".into()))));
            }),
        ];
        for (name, make) in states {
            for open in [false, true] {
                let mut st = page(&db);
                if open {
                    for section in [Section::Question, Section::Sources, Section::How, Section::Details] {
                        let _ = st.update(Msg::Toggle(section));
                    }
                    let _ = st.update(Msg::Edit(Edit::Range(None)));
                    let _ = st.update(Msg::Edit(Edit::Task(Task::Relevance, true)));
                    let _ = st.update(Msg::Edit(Edit::Topic("energy".into())));
                    let _ = st.update(Msg::Edit(Edit::Task(Task::Summary, true)));
                }
                make(&mut st);
                let shown = match name {
                    "estimating" => matches!(st.send_area(), SendArea::Estimating),
                    "ready" => matches!(st.send_area(), SendArea::Ready { .. }),
                    "problem" => matches!(st.send_area(), SendArea::Invalid(_)),
                    "not ready" => matches!(st.send_area(), SendArea::NotReady(_)),
                    "nothing" => matches!(st.send_area(), SendArea::Nothing(_)),
                    "price" => matches!(st.send_area(), SendArea::AcceptPrice { .. }),
                    "done" => matches!(st.send_area(), SendArea::Done),
                    _ => matches!(st.send_area(), SendArea::Running),
                };
                assert!(shown, "{name}, open {open}: {:?}", st.send_area());
                let _ = st.view();
            }
        }
        let _ = State::new(db).view();
    }

    #[test]
    fn unpriced_run_notes_depend_on_the_token_limit() {
        let store = juttusihti_core::store::Store::open_in_memory().unwrap();
        let d = juttusihti_core::ai_defaults::AiDefaults { model: Some("gpt-unpriced".into()), ..Default::default() };
        let tasks = [Task::Headlines].into_iter().collect();
        let est = |config: &AnalysisConfig| {
            let scope = store.analysis_scope(config).unwrap();
            let mut e = juttusihti_core::estimate::estimate(
                config,
                &scope,
                0,
                &Catalog::builtin(),
                "2026-12-19".parse().unwrap(),
            );
            // An empty scope costs nothing; make the cost unknown as for an unpriced model with articles.
            e.scenarios.get_mut(&Scenario::Expected).unwrap().cost = None;
            e
        };
        let mut config = d.quick_config(SearchQuery::default(), "All", &tasks).unwrap();
        let e = est(&config);
        let (note, warnings) = estimate_notes(&config, &e, false);
        assert!(note.unwrap().contains("This run is limited to 500000 tokens"));
        assert!(!warnings.iter().any(|w| w.starts_with("No price is known")));
        // No token limit: the checkbox path keeps the old warning, no "set a limit" note.
        config.limits.max_tokens = None;
        let e = est(&config);
        let (note, warnings) = estimate_notes(&config, &e, false);
        assert_eq!(note, None);
        assert!(warnings.iter().any(|w| w.contains("you must accept that before a paid run")));
        // AI analysis with a token limit but the "accept unknown pricing" box unticked: the
        // guard refuses the run, so the accept warning stays and no "limited to" note shows.
        config.limits.max_tokens = Some(500_000);
        config.limits.allow_unknown_cost = false;
        let e = est(&config);
        let (note, warnings) = estimate_notes(&config, &e, false);
        assert_eq!(note, None);
        assert!(warnings.iter().any(|w| w.contains("you must accept that before a paid run")));
        // Ticked: the token-limit note replaces the warning.
        config.limits.allow_unknown_cost = true;
        let e = est(&config);
        let (note, warnings) = estimate_notes(&config, &e, false);
        assert!(note.unwrap().contains("This run is limited to 500000 tokens"));
        assert!(!warnings.iter().any(|w| w.starts_with("No price is known")));
    }
}
