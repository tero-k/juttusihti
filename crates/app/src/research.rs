//! "Custom analysis" screen: scope selection, local preview, cost estimate and
//! saving a session for approval. Nothing here contacts an AI provider.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use iced::widget::{Space, button, column, container, pick_list, row, rule, scrollable, text, text_input};
use iced::{Center, Element, Fill, Length, Task as Cmd};
use jiff::{ToSpan, ZonedDateTime, civil::Date, tz::TimeZone};
use juttusihti_ai::{Approval, Control, Progress, RunSummary};
use juttusihti_core::ai_defaults::PayWith;
use juttusihti_core::analysis::{AnalysisConfig, Depth, SessionSummary, Task};
use juttusihti_core::budget::Limits;
use juttusihti_core::estimate::{Estimate, Scenario};
use juttusihti_core::places::KEY_PLACE_LOOKUPS;
use juttusihti_core::pricing::{Billing, Catalog, Micros, Provider, format_usd, usd_to_micros};
use juttusihti_core::search::SearchQuery;
use juttusihti_core::servers::{Server, ServerId, ServerRef};
use juttusihti_core::store::Store;
use juttusihti_core::{Feed, Folder, Label, SessionStatus};

use crate::db::Db;
use crate::format;
use crate::model_lists::{self, Listed, ModelChoice, ModelTag};
use crate::servers_setup::{ServerChoice, server_choices};
use crate::style::{self, SEMIBOLD, SIZE_BODY, SIZE_SMALL, SPACE};

#[derive(Debug, Clone)]
pub struct Lists {
    feeds: Vec<Feed>,
    folders: Vec<Folder>,
    labels: Vec<Label>,
    sessions: Vec<SessionSummary>,
    defaults: Option<juttusihti_core::ai_defaults::AiDefaults>,
    servers: Vec<Server>,
}

#[derive(Debug, Clone)]
pub enum Msg {
    Loaded(Result<Lists, String>),
    From(String),
    To(String),
    QuickRange(u32),
    Query(String),
    ToggleFeed(i64, bool),
    ToggleFolder(i64, bool),
    ToggleLabel(i64, bool),
    RequireDate(bool),
    Provider(Provider),
    PayWith(PayWith),
    LoadPlanModels,
    PlanModels(Result<Vec<String>, String>),
    Server(ServerChoice),
    ModelsLoaded(Provider, Option<ServerId>, Result<Listed, String>),
    RefreshModels,
    ModelPicked(String),
    Model(String),
    Depth(Depth),
    ToggleTask(Task, bool),
    Criteria(String),
    MaxArticles(String),
    MaxTokens(String),
    MaxCost(String),
    ReuseCache(bool),
    AcceptUnknownCost(bool),
    Preview,
    Previewed(Result<Box<(AnalysisConfig, Estimate)>, String>),
    Save,
    Saved(Result<i64, String>),
    SelectSession(i64),
    SessionLoaded(Result<Box<SessionDetail>, String>),
    Consent(bool),
    StartRun,
    Run(RunEvent),
    PauseRun,
    CancelRun,
    /// Handled by the app: open the Review screen for a session.
    ReviewSession(i64),
}

/// A saved session as shown in the run panel.
#[derive(Debug, Clone)]
pub struct SessionDetail {
    id: i64,
    status: SessionStatus,
    error: Option<String>,
    config: AnalysisConfig,
    estimate: Option<Estimate>,
    spent: juttusihti_core::budget::Totals,
    /// Whether looking up places on Wikidata is switched on.
    place_lookups: bool,
}

#[derive(Debug, Clone)]
pub enum RunEvent {
    Progress(Progress),
    Finished(Result<RunSummary, String>),
}

struct ActiveRun {
    session: i64,
    control: Control,
    log: Vec<String>,
    tokens: u64,
    cost: Option<u64>,
    billing: Billing,
}

pub struct State {
    db: Db,
    catalog: Catalog,
    lists: Option<Lists>,
    from: String,
    to: String,
    query: String,
    feeds: BTreeSet<i64>,
    folders: BTreeSet<i64>,
    labels: BTreeSet<i64>,
    require_date: bool,
    provider: Provider,
    pay_with: PayWith,
    /// Models the signed-in ChatGPT plan offers, once loaded.
    plan_models: Option<Vec<String>>,
    /// The self-hosted server, when the provider is `OpenaiCompatible`.
    server: Option<ServerId>,
    /// The listed models of a provider (and server).
    listed: Option<(Provider, Option<ServerId>, Listed)>,
    model: String,
    depth: Depth,
    tasks: BTreeSet<Task>,
    criteria: String,
    max_articles: String,
    max_tokens: String,
    max_cost: String,
    reuse_cache: bool,
    accept_unknown_cost: bool,
    busy: bool,
    error: Option<String>,
    preview: Option<(AnalysisConfig, Estimate)>,
    saved: Option<i64>,
    session: Option<SessionDetail>,
    consent: bool,
    run: Option<ActiveRun>,
    last_log: Vec<String>,
    /// The AI defaults fill the form once, on the first load.
    defaults_applied: bool,
}

const DATE_FORMATS: &[&str] = &["%-d.%-m.%Y", "%d.%m.%Y", "%Y-%m-%d"];

fn parse_date(s: &str) -> Option<Date> {
    DATE_FORMATS.iter().find_map(|f| Date::strptime(f, s.trim()).ok())
}

fn show_date(d: Date) -> String {
    d.strftime("%-d.%-m.%Y").to_string()
}

/// Local midnight of `day` as UTC seconds. On a DST gap the first valid
/// instant is used.
fn local_midnight(day: Date) -> Option<i64> {
    day.to_zoned_datetime(TimeZone::system()).ok().map(|d| d.timestamp().as_second())
}

/// Today's date in local time.
fn local_today() -> Date {
    ZonedDateTime::now().date()
}

impl State {
    pub fn new(db: Db) -> Self {
        let today = local_today();
        let catalog = Catalog::builtin();
        let provider = Provider::Anthropic;
        let model = catalog.models(provider).into_iter().find(|m| m.contains("haiku")).unwrap_or_default();
        Self {
            db,
            catalog,
            lists: None,
            from: show_date(today - 29.days()),
            to: show_date(today),
            query: String::new(),
            feeds: BTreeSet::new(),
            folders: BTreeSet::new(),
            labels: BTreeSet::new(),
            require_date: false,
            provider,
            pay_with: PayWith::ApiKey,
            plan_models: None,
            server: None,
            listed: None,
            model,
            depth: Depth::HeadlinesAndDescriptions,
            tasks: [Task::Labels, Task::Related].into_iter().collect(),
            criteria: String::new(),
            max_articles: "500".into(),
            max_tokens: "2000000".into(),
            max_cost: "1.00".into(),
            reuse_cache: true,
            accept_unknown_cost: false,
            busy: false,
            error: None,
            preview: None,
            saved: None,
            session: None,
            consent: false,
            run: None,
            last_log: Vec::new(),
            defaults_applied: false,
        }
    }

    fn load_session(&self, id: i64) -> Cmd<Msg> {
        let db = self.db.clone();
        Cmd::perform(
            async move {
                db.call(move |s| -> juttusihti_core::Result<Box<SessionDetail>> {
                    let rec = s.session(id)?;
                    let config: AnalysisConfig = serde_json::from_value(rec.config)?;
                    let estimate = rec.estimate.map(serde_json::from_value).transpose()?;
                    Ok(Box::new(SessionDetail {
                        id,
                        status: rec.status,
                        error: rec.error,
                        config,
                        estimate,
                        spent: s.session_usage(id)?,
                        place_lookups: place_lookups_on(s),
                    }))
                })
                .await
            },
            Msg::SessionLoaded,
        )
    }

    fn start_run(&mut self) -> Cmd<Msg> {
        let Some(detail) = &self.session else { return Cmd::none() };
        if !self.consent || self.run.is_some() {
            return Cmd::none();
        }
        let (id, billing) = (detail.id, detail.config.billing);
        let control = Control::default();
        self.run = Some(ActiveRun {
            session: id,
            control: control.clone(),
            log: Vec::new(),
            tokens: 0,
            cost: starting_cost(detail.estimate.as_ref()),
            billing,
        });
        Cmd::run(run_session(self.db.shared(), self.catalog.clone(), id, &detail.config, control), Msg::Run)
    }

    pub fn load(&self) -> Cmd<Msg> {
        let db = self.db.clone();
        Cmd::perform(
            async move {
                let defaults = crate::ai_setup::defaults(&db).await.ok();
                db.call(move |s| -> juttusihti_core::Result<Lists> {
                    Ok(Lists {
                        feeds: s.feeds()?,
                        folders: s.folders()?,
                        labels: s.labels()?,
                        sessions: s.recent_sessions(20)?,
                        defaults,
                        servers: s.servers()?,
                    })
                })
                .await
            },
            Msg::Loaded,
        )
    }

    /// The server whose models are listed: the chosen one for a self-hosted provider.
    fn list_server(&self) -> Option<ServerId> {
        if self.provider == Provider::OpenaiCompatible { self.server } else { None }
    }

    fn servers(&self) -> &[Server] {
        self.lists.as_ref().map_or(&[], |l| &l.servers)
    }

    /// The chosen server, if it still exists.
    fn chosen_server(&self) -> Option<&Server> {
        self.servers().iter().find(|s| Some(s.id) == self.server)
    }

    /// Lists the models of the provider (or server) unless a ChatGPT plan's are shown; a
    /// saved list under a day old is used unless `force`.
    fn fetch_models(&self, force: bool) -> Cmd<Msg> {
        let (provider, server) = (self.provider, self.list_server());
        if self.on_plan() || (provider == Provider::OpenaiCompatible && server.is_none()) {
            return Cmd::none();
        }
        let db = self.db.clone();
        Cmd::perform(async move { model_lists::models_for(&db, provider, server, force).await }, move |r| {
            Msg::ModelsLoaded(provider, server, r)
        })
    }

    fn on_plan(&self) -> bool {
        self.provider == Provider::Openai && self.pay_with != PayWith::ApiKey
    }

    /// The models to pick from: the plan's, the listed ones, or the known ones until listed.
    fn model_choices(&self) -> Vec<ModelChoice> {
        if let (Some(m), true) = (&self.plan_models, self.on_plan()) {
            return m.iter().map(|id| ModelChoice { id: id.clone(), tag: ModelTag::Priced }).collect();
        }
        match &self.listed {
            Some((p, s, l)) if *p == self.provider && *s == self.list_server() => l.choices.clone(),
            _ => {
                let billing = match self.chosen_server() {
                    Some(s) if self.provider == Provider::OpenaiCompatible && s.home => Billing::OwnServer,
                    _ => Billing::ApiKey,
                };
                model_lists::order(self.provider, billing, Vec::new(), &self.catalog, local_today())
            }
        }
    }

    /// Validates the form into a configuration.
    fn config(&self) -> Result<AnalysisConfig, String> {
        let from = parse_date(&self.from).ok_or("Start date is not a valid date (use d.m.yyyy).")?;
        let to = parse_date(&self.to).ok_or("End date is not a valid date (use d.m.yyyy).")?;
        if to < from {
            return Err("The end date is before the start date.".into());
        }
        // Inclusive end date in the UI, exclusive bound internally.
        let from_ts = local_midnight(from).ok_or("Start date cannot be represented in local time.")?;
        let to_ts = local_midnight(to + 1.day()).ok_or("End date cannot be represented in local time.")?;
        if self.model.trim().is_empty() {
            return Err("Choose or enter a model.".into());
        }
        let parse_u = |s: &str, what: &str| -> Result<Option<u64>, String> {
            let t = s.trim().replace([' ', '\u{a0}'], "");
            if t.is_empty() {
                Ok(None)
            } else {
                t.parse().map(Some).map_err(|_| format!("{what} must be a whole number."))
            }
        };
        let max_articles = parse_u(&self.max_articles, "Maximum articles")?.unwrap_or(500);
        if max_articles == 0 || max_articles > 100_000 {
            return Err("Maximum articles must be between 1 and 100 000.".into());
        }
        let max_cost = {
            let t = self.max_cost.trim().trim_start_matches('$').replace(',', ".");
            if t.is_empty() {
                None
            } else {
                let v: f64 = t.parse().map_err(|_| "Maximum cost must be a number of dollars.")?;
                Some(usd_to_micros(v).map_err(|e| e.to_string())?)
            }
        };
        let tz = iana_hint();
        // The clickbait check and parallelism follow the AI defaults.
        let defaults = self.lists.as_ref().and_then(|l| l.defaults.clone()).unwrap_or_default();
        let mut clickbait = defaults.clickbait;
        let mut billing = Billing::ApiKey;
        if self.provider == Provider::Openai {
            self.pay_with.apply(&mut billing, &mut clickbait);
        }
        let mut server = None;
        let mut parallel_requests = defaults.parallel_requests;
        if self.provider == Provider::OpenaiCompatible {
            let s = self.chosen_server().ok_or("Pick a server, or add one under AI setup.")?;
            billing = if s.home { Billing::OwnServer } else { Billing::ApiKey };
            server = Some(ServerRef { id: s.id, name: s.name.clone() });
            // One request at a time suits a single machine, unless the defaults say otherwise.
            if defaults.provider != Provider::OpenaiCompatible {
                parallel_requests = 1;
            }
        }
        Ok(AnalysisConfig {
            scope: SearchQuery {
                text: self.query.trim().to_string(),
                feed_ids: self.feeds.iter().copied().collect(),
                folder_ids: self.folders.iter().copied().collect(),
                label_ids: self.labels.iter().copied().collect(),
                from: Some(from_ts),
                to: Some(to_ts),
                require_published_date: self.require_date,
                ..Default::default()
            },
            range_label: format!("{} – {}{tz}", show_date(from), show_date(to)),
            provider: self.provider,
            server,
            billing,
            model: self.model.trim().to_string(),
            depth: self.depth,
            tasks: self.tasks.clone(),
            limits: Limits {
                max_tokens: parse_u(&self.max_tokens, "Maximum tokens")?,
                max_cost,
                max_calls: None,
                allow_unknown_cost: self.accept_unknown_cost,
            },
            max_articles: max_articles as u32,
            reuse_cached: self.reuse_cache,
            use_batch: false,
            relevance_criteria: (self.tasks.contains(&Task::Relevance) && !self.criteria.trim().is_empty())
                .then(|| self.criteria.trim().to_string()),
            clickbait,
            parallel_requests,
        })
    }

    fn invalidate(&mut self) {
        self.preview = None;
        self.saved = None;
    }

    pub fn update(&mut self, msg: Msg) -> Cmd<Msg> {
        match msg {
            Msg::Loaded(Ok(lists)) => {
                if !self.defaults_applied
                    && let Some(d) = &lists.defaults
                {
                    self.defaults_applied = true;
                    self.provider = d.provider;
                    self.pay_with = d.pay_with();
                    self.server = d.server;
                    self.model = d.model().unwrap_or_default();
                    self.tasks = d.tasks.clone();
                    if let Some(c) = d.max_cost {
                        self.max_cost = format_usd(c).trim_start_matches('$').to_string();
                    }
                    if let Some(t) = d.max_tokens {
                        self.max_tokens = t.to_string();
                    }
                }
                self.lists = Some(lists);
                if self.chosen_server().is_none() {
                    self.server = self.servers().first().map(|s| s.id);
                }
                return self.fetch_models(false);
            }
            Msg::Loaded(Err(e)) => self.error = Some(e),
            Msg::Server(c) => {
                if self.server != Some(c.id) {
                    self.server = Some(c.id);
                    self.model.clear();
                    self.invalidate();
                }
                return self.fetch_models(false);
            }
            Msg::ModelsLoaded(p, server, r) => match r {
                Ok(l) if p == self.provider && server == self.list_server() => {
                    self.listed = Some((p, server, l));
                }
                Ok(_) => {}
                Err(e) => self.error = Some(e),
            },
            Msg::RefreshModels => return self.fetch_models(true),
            Msg::From(s) => {
                self.from = s;
                self.invalidate();
            }
            Msg::To(s) => {
                self.to = s;
                self.invalidate();
            }
            Msg::QuickRange(days) => {
                let today = local_today();
                self.from = show_date(range_start(days, today));
                self.to = show_date(today);
                self.invalidate();
            }
            Msg::Query(s) => {
                self.query = s;
                self.invalidate();
            }
            Msg::ToggleFeed(id, on) => {
                toggle(&mut self.feeds, id, on);
                self.invalidate();
            }
            Msg::ToggleFolder(id, on) => {
                toggle(&mut self.folders, id, on);
                self.invalidate();
            }
            Msg::ToggleLabel(id, on) => {
                toggle(&mut self.labels, id, on);
                self.invalidate();
            }
            Msg::RequireDate(on) => {
                self.require_date = on;
                self.invalidate();
            }
            Msg::Provider(p) => {
                self.provider = p;
                if p != Provider::Openai {
                    self.pay_with = PayWith::ApiKey;
                }
                self.model = juttusihti_core::ai_defaults::recommended(p, juttusihti_core::ai_defaults::Tier::Fast)
                    .map(|r| r.model.to_string())
                    .unwrap_or_default();
                self.invalidate();
                return self.fetch_models(false);
            }
            Msg::PayWith(p) => {
                self.pay_with = p;
                self.invalidate();
                return self.fetch_models(false);
            }
            Msg::LoadPlanModels => {
                self.busy = true;
                self.error = None;
                return Cmd::perform(crate::plan::models(), Msg::PlanModels);
            }
            Msg::PlanModels(r) => {
                self.busy = false;
                match r {
                    Ok(models) if models.is_empty() => {
                        self.error = Some("Your ChatGPT plan offered no models for Juttusihti.".into())
                    }
                    Ok(models) => {
                        if !models.contains(&self.model) {
                            self.model = models[0].clone();
                            self.invalidate();
                        }
                        self.plan_models = Some(models);
                    }
                    Err(e) => self.error = Some(e),
                }
            }
            Msg::ModelPicked(m) | Msg::Model(m) => {
                self.model = m;
                self.invalidate();
            }
            Msg::Depth(d) => {
                self.depth = d;
                self.invalidate();
            }
            Msg::ToggleTask(t, on) => {
                if on {
                    self.tasks.insert(t);
                } else {
                    self.tasks.remove(&t);
                }
                self.invalidate();
            }
            Msg::Criteria(s) => {
                self.criteria = s;
                self.invalidate();
            }
            Msg::MaxArticles(s) => {
                self.max_articles = s;
                self.invalidate();
            }
            Msg::MaxTokens(s) => {
                self.max_tokens = s;
                self.invalidate();
            }
            Msg::MaxCost(s) => {
                self.max_cost = s;
                self.invalidate();
            }
            Msg::ReuseCache(on) => {
                self.reuse_cache = on;
                self.invalidate();
            }
            Msg::AcceptUnknownCost(on) => {
                self.accept_unknown_cost = on;
                self.invalidate();
            }
            Msg::Preview => {
                let config = match self.config() {
                    Ok(c) => c,
                    Err(e) => {
                        self.error = Some(e);
                        return Cmd::none();
                    }
                };
                self.error = None;
                self.busy = true;
                let db = self.db.clone();
                let catalog = self.catalog.clone();
                return Cmd::perform(
                    async move {
                        db.call(move |s| -> juttusihti_core::Result<Box<(AnalysisConfig, Estimate)>> {
                            let scope = s.analysis_scope(&config)?;
                            let vocab = s.labels()?.len();
                            let e =
                                juttusihti_core::estimate::estimate(&config, &scope, vocab, &catalog, local_today());
                            Ok(Box::new((config, e)))
                        })
                        .await
                    },
                    Msg::Previewed,
                );
            }
            Msg::Previewed(result) => {
                self.busy = false;
                match result {
                    Ok(p) => self.preview = Some(*p),
                    Err(e) => self.error = Some(e),
                }
            }
            Msg::Save => {
                let Some((config, estimate)) = self.preview.clone() else { return Cmd::none() };
                self.busy = true;
                let db = self.db.clone();
                return Cmd::perform(
                    async move {
                        db.call(move |s| {
                            // Rebuild the scope so the snapshot matches the data at save time.
                            let scope = s.analysis_scope(&config)?;
                            s.save_estimated_session(&config, &scope, &estimate)
                        })
                        .await
                    },
                    Msg::Saved,
                );
            }
            Msg::SelectSession(id) => {
                self.consent = false;
                return self.load_session(id);
            }
            Msg::SessionLoaded(Ok(d)) => {
                if self.session.as_ref().is_none_or(|s| s.id != d.id) {
                    self.consent = false;
                }
                self.session = Some(*d);
            }
            Msg::SessionLoaded(Err(e)) => self.error = Some(e),
            Msg::Consent(on) => self.consent = on,
            Msg::StartRun => return self.start_run(),
            Msg::PauseRun => {
                if let Some(r) = &self.run {
                    r.control.pause();
                }
            }
            Msg::CancelRun => {
                if let Some(r) = &self.run {
                    r.control.cancel();
                }
            }
            Msg::ReviewSession(_) => {}
            Msg::Run(RunEvent::Progress(p)) => {
                if let Some(r) = self.run.as_mut() {
                    match p {
                        Progress::Stage { name, requests } if name == PLACES_STAGE => {
                            r.log.push(format!("{name}: {requests} places"))
                        }
                        Progress::Stage { name, requests } if name == PLACES_STAGE => {
                            r.log.push(format!("{name}: {requests} places"))
                        }
                        Progress::Stage { name, requests } => r.log.push(format!("{name}: {requests} requests")),
                        Progress::Call { stage, tokens, cost, .. } if stage == PLACES_STAGE => {
                            // Counts reach the log as periodic notes, not a line per place.
                            r.tokens = tokens;
                            r.cost = cost;
                        }
                        Progress::Call { stage, done, total, tokens, cost } => {
                            r.tokens = tokens;
                            r.cost = cost;
                            r.log.push(format!("{stage}: {done}/{total} done"));
                        }
                        Progress::Note(n) => r.log.push(n),
                    }
                    if r.log.len() > 200 {
                        r.log.drain(..r.log.len() - 200);
                    }
                }
            }
            Msg::Run(RunEvent::Finished(result)) => {
                let session = self.run.as_ref().map(|r| r.session);
                if let Some(r) = self.run.as_mut() {
                    match &result {
                        Ok(s) => r.log.push(format!(
                            "Finished: {} · {} calls · {} tokens · {}",
                            s.final_status.map(|st| st.as_str()).unwrap_or("?"),
                            s.calls,
                            thousands(s.usage.total()),
                            cost_text(Some(r.billing), s.cost)
                        )),
                        Err(e) => r.log.push(format!("Stopped: {e}")),
                    }
                }
                let finished_log = self.run.take().map(|r| r.log).unwrap_or_default();
                self.last_log = finished_log;
                let mut cmds = vec![self.load()];
                if let Some(id) = session {
                    cmds.push(self.load_session(id));
                }
                return Cmd::batch(cmds);
            }
            Msg::Saved(result) => {
                self.busy = false;
                match result {
                    Ok(id) => {
                        self.saved = Some(id);
                        return self.load();
                    }
                    Err(e) => self.error = Some(e),
                }
            }
        }
        Cmd::none()
    }

    /// The quick range ("7 days", "30 days" or "This month") the dates match, if any.
    fn current_range(&self) -> Option<u32> {
        let today = local_today();
        [7, 30, 0]
            .into_iter()
            .find(|&days| self.from == show_date(range_start(days, today)) && self.to == show_date(today))
    }

    pub fn view(&self) -> Element<'_, Msg> {
        let ranges = [(Some(7), "7 days"), (Some(30), "30 days"), (Some(0), "This month")];
        let dates = column![
            row![
                style::heading("Time range"),
                style::help(format!(
                    "Both dates are inclusive, in local time{}. Articles without a publication date use their \
                     fetch time unless excluded.",
                    iana_hint()
                )),
            ]
            .spacing(SPACE[1])
            .align_y(Center),
            row![
                input("From d.m.yyyy", &self.from, Msg::From).width(140),
                text("–").size(SIZE_BODY),
                input("To d.m.yyyy", &self.to, Msg::To).width(140),
                style::segmented(ranges, self.current_range(), |d| Msg::QuickRange(d.unwrap_or(0))),
            ]
            .spacing(SPACE[1])
            .align_y(Center)
            .wrap()
            .vertical_spacing(SPACE[1]),
            style::check(self.require_date, "Only articles with a publication date").on_toggle(Msg::RequireDate),
        ]
        .spacing(SPACE[1]);

        let mut sources = column![style::heading("Sources (none selected = all)")].spacing(SPACE[1]);
        if let Some(lists) = &self.lists {
            let mut picks = column![].spacing(SPACE[0]);
            for f in &lists.folders {
                picks = picks.push(
                    style::check(self.folders.contains(&f.id), format!("Folder: {}", f.name))
                        .on_toggle(move |on| Msg::ToggleFolder(f.id, on)),
                );
            }
            for f in &lists.feeds {
                let id = f.id;
                picks = picks.push(
                    style::check(self.feeds.contains(&id), f.title.clone())
                        .on_toggle(move |on| Msg::ToggleFeed(id, on)),
                );
            }
            if !lists.labels.is_empty() {
                picks = picks.push(style::note("Only articles with confirmed labels:"));
                for l in &lists.labels {
                    let id = l.id;
                    picks = picks.push(
                        style::check(self.labels.contains(&id), l.name.clone())
                            .on_toggle(move |on| Msg::ToggleLabel(id, on)),
                    );
                }
            }
            sources = sources.push(container(scrollable(picks).height(Length::Shrink)).max_height(180));
        }
        sources = sources.push(
            text_input("Optional search query (same syntax as the search box)", &self.query)
                .style(style::text_input)
                .on_input(Msg::Query)
                .size(SIZE_BODY)
                .padding(SPACE[1]),
        );

        let on_plan = self.on_plan();
        let models = self.model_choices();
        let selected_model = models.iter().find(|m| m.id == self.model).cloned();
        let mut picks = row![
            pick_list(&crate::providers::OFFERED[..], Some(self.provider), Msg::Provider)
                .style(style::pick_list)
                .menu_style(style::menu)
                .text_size(SIZE_BODY)
        ]
        .spacing(SPACE[1])
        .align_y(Center);
        if self.provider == Provider::OpenaiCompatible {
            let servers = server_choices(self.servers());
            let selected = servers.iter().find(|c| Some(c.id) == self.server).cloned();
            picks = picks.push(
                pick_list(servers, selected, Msg::Server)
                    .style(style::pick_list)
                    .menu_style(style::menu)
                    .placeholder("Pick a server")
                    .text_size(SIZE_BODY),
            );
        }
        let mut provider = column![
            style::heading("AI provider and model"),
            picks,
            row![
                pick_list(models, selected_model, |c: ModelChoice| Msg::ModelPicked(c.id))
                    .style(style::pick_list)
                    .menu_style(style::menu)
                    .placeholder(if on_plan { "Plan models" } else { "Listed models" })
                    .text_size(SIZE_BODY),
                text_input("or any model id", &self.model)
                    .style(style::text_input)
                    .on_input(Msg::Model)
                    .size(SIZE_BODY)
                    .padding(SPACE[1])
                    .width(220),
                style::quiet_button(
                    Some(crate::icons::Icon::Refresh),
                    "Refresh",
                    style::quiet,
                    (!on_plan).then_some(Msg::RefreshModels)
                ),
            ]
            .spacing(SPACE[1])
            .align_y(Center)
            .wrap()
            .vertical_spacing(SPACE[1]),
        ]
        .spacing(SPACE[1]);
        if self.provider == Provider::OpenaiCompatible && self.servers().is_empty() {
            provider = provider.push(style::note("Add a server under AI setup first."));
        }
        if let Some((p, s, l)) = &self.listed
            && *p == self.provider
            && *s == self.list_server()
            && !on_plan
            && let Some(n) = &l.note
        {
            provider = provider.push(style::note(n.as_str()));
        }
        {
            use juttusihti_core::ai_defaults::{Tier, recommended};
            if let (Some(fast), Some(quality)) =
                (recommended(self.provider, Tier::Fast), recommended(self.provider, Tier::Quality))
            {
                provider = provider
                    .push(style::note(format!("Recommended — fast: {} · quality: {}", fast.model, quality.model)));
            }
        }
        if self.provider == Provider::Openai {
            let pay_with = Some(self.pay_with);
            provider = provider.push(
                column![
                    style::choice("API key (billed per token)", PayWith::ApiKey, pay_with, Msg::PayWith),
                    style::choice("My ChatGPT plan", PayWith::ChatGptPlan, pay_with, Msg::PayWith),
                    style::choice(
                        "ChatGPT plan, with API credit for the clickbait check",
                        PayWith::Split,
                        pay_with,
                        Msg::PayWith
                    ),
                ]
                .spacing(SPACE[0]),
            );
        }
        if on_plan {
            provider = provider.push(
                row![
                    style::quiet_button(
                        None,
                        "Load my plan's models",
                        style::quiet,
                        (!self.busy).then_some(Msg::LoadPlanModels)
                    ),
                    style::note("Asks OpenAI which models your plan offers. No articles are sent."),
                ]
                .spacing(SPACE[1])
                .align_y(Center),
            );
        }

        let mut depth = column![style::heading("Content to analyze")].spacing(SPACE[1]);
        for d in Depth::ALL {
            let hint = match d {
                Depth::Headlines => " — lowest token usage",
                Depth::HeadlinesAndDescriptions => " — recommended",
                Depth::FullText => " — highest usage; only locally archived text",
            };
            depth = depth.push(style::choice(format!("{}{hint}", d.label()), d, Some(self.depth), Msg::Depth));
        }

        let mut tasks = column![style::heading("Analysis tasks")].spacing(SPACE[1]);
        for t in Task::ALL {
            tasks = tasks
                .push(style::check(self.tasks.contains(&t), t.label()).on_toggle(move |on| Msg::ToggleTask(t, on)));
        }
        if self.tasks.contains(&Task::Relevance) {
            tasks = tasks.push(
                text_input("Investigation topic for relevance, e.g. \"energy prices in the Nordics\"", &self.criteria)
                    .style(style::text_input)
                    .on_input(Msg::Criteria)
                    .size(SIZE_BODY)
                    .padding(SPACE[1]),
            );
        }

        let limits = column![
            style::heading("Limits"),
            row![
                labeled("Max articles", input("500", &self.max_articles, Msg::MaxArticles).width(100.0)),
                labeled("Max tokens", input("2000000", &self.max_tokens, Msg::MaxTokens).width(120.0)),
                labeled("Max cost (USD)", input("1.00", &self.max_cost, Msg::MaxCost).width(100.0)),
            ]
            .spacing(SPACE[3]),
            style::check(self.reuse_cache, "Reuse earlier compatible results").on_toggle(Msg::ReuseCache),
            style::check(self.accept_unknown_cost, "I accept running with unknown pricing")
                .on_toggle(Msg::AcceptUnknownCost),
        ]
        .spacing(SPACE[1]);

        // The main button is "Preview estimate" until a saved session can be started.
        let preview_label = if self.busy { "Working…" } else { "Preview estimate" };
        let preview_press = (!self.busy).then_some(Msg::Preview);
        let mut actions = row![if self.session_startable() {
            style::quiet_button(None, preview_label, style::quiet, preview_press)
        } else {
            style::main_button(preview_label, preview_press)
        }]
        .spacing(SPACE[1])
        .align_y(Center);
        if self.preview.is_some() {
            actions = actions.push(style::quiet_button(
                None,
                "Save session for approval",
                style::quiet,
                (!self.busy && self.saved.is_none()).then_some(Msg::Save),
            ));
        }

        let mut form = column![
            column![
                style::title("Custom analysis"),
                style::intro(
                    "Nothing is sent until you start a run; the estimate is computed locally.",
                    "For a quick run on the list you are reading, use the ✨ AI button above the article list. \
                     AI analysis only runs when you start it. The preview below is computed locally; no data \
                     leaves this computer.",
                ),
            ]
            .spacing(SPACE[1]),
            dates,
            sources,
            provider,
            depth,
            tasks,
            limits,
            actions,
        ]
        .spacing(SPACE[4])
        .padding(SPACE[4])
        .max_width(760);
        if let Some(e) = &self.error {
            form = form.push(text(e).size(SIZE_SMALL).style(style::danger));
        }
        if let Some(id) = self.saved {
            form = form.push(
                text(format!("Saved as session #{id}, awaiting approval. Select it under Sessions to start it."))
                    .size(SIZE_SMALL)
                    .style(style::body),
            );
        }

        let right = column![self.view_estimate(), rule::horizontal(1), self.view_sessions()]
            .spacing(SPACE[4])
            .padding(SPACE[4]);
        row![
            scrollable(form).width(Length::FillPortion(3)),
            rule::vertical(1),
            scrollable(right).width(Length::FillPortion(2))
        ]
        .height(Fill)
        .into()
    }

    /// Whether the selected session shows the "Start analysis"/"Resume" button.
    fn session_startable(&self) -> bool {
        self.session.as_ref().is_some_and(|d| {
            self.run.as_ref().is_none_or(|r| r.session != d.id)
                && matches!(d.status, SessionStatus::AwaitingApproval | SessionStatus::Paused | SessionStatus::Failed)
        })
    }

    fn view_estimate(&self) -> Element<'_, Msg> {
        let Some((config, e)) = &self.preview else {
            return column![
                style::heading("Pre-analysis estimate"),
                style::note(
                    "Press “Preview estimate” to count matching articles, cached results and projected tokens and cost."
                ),
            ]
            .spacing(SPACE[1])
            .into();
        };
        let s = &e.stats;
        let stat = |label: &str, value: String| {
            row![
                text(label.to_string()).size(SIZE_SMALL).style(style::muted).width(220),
                text(value).size(SIZE_SMALL).font(SEMIBOLD)
            ]
        };
        let mut col = column![
            style::heading("Pre-analysis estimate"),
            style::note(format!(
                "{} · {} · {} · {}",
                config.range_label,
                config.provider,
                config.model,
                paid_with(config)
            )),
            stat("Articles matched", s.matched.to_string()),
            stat("Included (max limit)", s.selected.to_string()),
            stat("Distinct after dedup", format!("{} ({} duplicates found locally)", s.distinct, s.local_duplicates)),
            stat("Reusing cached results", s.cached.to_string()),
            stat("Articles requiring AI", s.to_process.to_string()),
            stat("Candidate story pairs", e.candidate_pairs.to_string()),
            stat("Planned requests", e.requests.to_string()),
        ]
        .spacing(SPACE[0]);

        col = col.push(Space::new().height(SPACE[1])).push(style::heading("By stage (expected)"));
        for st in &e.stages {
            col = col.push(style::note(format!(
                "{}: {} requests, {} in / {} out tokens",
                st.stage.label(),
                st.requests,
                thousands(st.expected_input),
                thousands(st.expected_output)
            )));
        }

        col = col.push(Space::new().height(SPACE[1])).push(style::heading("Tokens and cost"));
        for (sc, name) in [
            (Scenario::Optimistic, "Optimistic"),
            (Scenario::Expected, "Expected"),
            (Scenario::Conservative, "Conservative"),
        ] {
            let t = &e.scenarios[&sc];
            let cost = cost_text(Some(config.billing), t.cost);
            let cell = |s: String| text(s).size(SIZE_SMALL).style(style::body);
            col = col.push(
                row![
                    cell(name.into()).width(110),
                    cell(format!("{} in", thousands(t.usage.prompt_tokens()))).width(120),
                    cell(format!("{} out", thousands(t.usage.output))).width(110),
                    text(cost).size(SIZE_SMALL).font(SEMIBOLD),
                ]
                .spacing(SPACE[1]),
            );
        }
        col = col.push(style::note(format!(
            "Worst case if every call uses its full output limit: {} tokens",
            thousands(e.worst_case_tokens)
        )));
        let limits = &config.limits;
        col = col.push(style::note(format!(
            "Limits: {} tokens, {}",
            limits.max_tokens.map(thousands).unwrap_or_else(|| "no token limit".into()),
            limits.max_cost.map(format_usd).unwrap_or_else(|| "no cost limit".into())
        )));
        col = col.push(
            text(match &e.price_source {
                Some(src) => {
                    format!("Prices: {src}. Estimates are not invoices; token counts are local approximations.")
                }
                None => "No price on record for this model.".into(),
            })
            .size(SIZE_SMALL)
            .style(style::faint),
        );
        let (note, warnings) = estimate_notes(config, e);
        if let Some(note) = note {
            col = col
                .push(container(text(note).size(SIZE_SMALL).style(style::body)).padding(SPACE[1]).style(style::card));
        }
        for w in warnings {
            col = col.push(
                container(text(format!("⚠ {w}")).size(SIZE_SMALL).style(style::body))
                    .padding(SPACE[1])
                    .style(style::card),
            );
        }
        col.into()
    }

    fn view_sessions(&self) -> Element<'_, Msg> {
        let mut col = column![style::heading("Sessions")].spacing(SPACE[0]);
        match &self.lists {
            Some(l) if !l.sessions.is_empty() => {
                for s in &l.sessions {
                    let selected = self.session.as_ref().is_some_and(|d| d.id == s.id);
                    col = col.push(
                        button(
                            text(format!(
                                "#{} · {} · {} · {} · {}",
                                s.id,
                                format::full_date(s.created_at),
                                s.status.as_str(),
                                s.range_label,
                                s.model
                            ))
                            .size(SIZE_SMALL),
                        )
                        .width(Fill)
                        .padding([SPACE[0], SPACE[1]])
                        .style(if selected { style::row_selected } else { style::row })
                        .on_press(Msg::SelectSession(s.id)),
                    );
                }
            }
            _ => col = col.push(style::note("No sessions yet.")),
        }
        if let Some(d) = &self.session {
            col = col.push(Space::new().height(SPACE[1])).push(self.view_session(d));
        }
        col.into()
    }

    fn view_session<'a>(&'a self, d: &'a SessionDetail) -> Element<'a, Msg> {
        let c = &d.config;
        let mut col = column![
            style::heading(format!("Session #{} — {}", d.id, d.status.as_str())),
            style::note(format!("{} · {} · {} · {}", c.range_label, c.provider, c.model, paid_with(c))),
            style::note(format!(
                "Content sent: {}. Tasks: {}.",
                c.depth,
                c.tasks.iter().map(|t| t.label()).collect::<Vec<_>>().join(", ")
            )),
        ]
        .spacing(SPACE[1]);
        if let Some(e) = &d.estimate {
            col = col.push(style::note(format!(
                "Estimate: {} articles, {} requests, expected {} (conservative {}).",
                e.stats.to_process,
                e.requests,
                cost_text(Some(c.billing), e.expected().cost),
                cost_text(Some(c.billing), e.conservative().cost)
            )));
        }
        if d.spent.calls > 0 {
            col = col.push(style::note(format!(
                "Already used: {} calls, {} tokens, {}{}.",
                d.spent.calls,
                thousands(d.spent.tokens),
                cost_text(Some(c.billing), Some(d.spent.cost)),
                if d.spent.cost_unknown { " + unknown" } else { "" }
            )));
        }
        if let Some(e) = &d.error {
            col = col.push(text(e).size(SIZE_SMALL).style(style::danger));
        }
        let running_here = self.run.as_ref().is_some_and(|r| r.session == d.id);
        if running_here {
            let r = self.run.as_ref().expect("checked");
            col = col.push(
                text(format!("Running… {} tokens so far, {}", thousands(r.tokens), cost_text(Some(c.billing), r.cost)))
                    .size(SIZE_SMALL)
                    .font(SEMIBOLD),
            );
            col = col.push(
                row![
                    style::quiet_button(None, "Pause", style::quiet, Some(Msg::PauseRun)),
                    style::quiet_button(None, "Cancel", style::quiet, Some(Msg::CancelRun)),
                ]
                .spacing(SPACE[1]),
            );
            col = col.push(
                text("Cancelling stops new requests at once. A request already accepted by the provider may still be charged.")
                    .size(SIZE_SMALL)
                    .style(style::faint),
            );
        } else if self.session_startable() {
            col = col.push(
                style::check(
                    self.consent,
                    format!(
                        "I agree to send the content of these articles ({}) to {}{}.",
                        c.depth.label().to_lowercase(),
                        c.provider,
                        if c.check_on_api_credit() {
                            ", using my ChatGPT plan and API credit for the clickbait check"
                        } else if c.billing == Billing::ChatGptPlan {
                            ", using my ChatGPT plan"
                        } else {
                            ""
                        }
                    ),
                )
                .on_toggle(Msg::Consent),
            );
            if let Some(note) = places_note(d.place_lookups && c.tasks.contains(&Task::Entities)) {
                col = col.push(text(note).size(SIZE_SMALL).style(style::faint));
            }
            let label = if d.status == SessionStatus::AwaitingApproval { "Start analysis" } else { "Resume" };
            col = col.push(style::main_button(label, (self.consent && self.run.is_none()).then_some(Msg::StartRun)));
            col = col.push(
                text("Limits are enforced by Juttusihti before each request; they are estimates, not provider billing caps.")
                    .size(SIZE_SMALL)
                    .style(style::faint),
            );
        }
        if !running_here && d.spent.calls > 0 {
            col =
                col.push(style::quiet_button(None, "Review suggestions", style::quiet, Some(Msg::ReviewSession(d.id))));
        }
        let log = self.run.as_ref().filter(|r| r.session == d.id).map(|r| &r.log).unwrap_or(&self.last_log);
        for line in log.iter().rev().take(12) {
            col = col.push(text(line).size(SIZE_SMALL).style(style::faint));
        }
        col.into()
    }
}

/// Runs an approved session with the stored credentials for its billing
/// (and the OpenAI API key for a clickbait check paid with API credit),
/// streaming progress. The caller has already obtained the user's consent.
pub fn run_session(
    shared: std::sync::Arc<std::sync::Mutex<juttusihti_core::store::Store>>,
    catalog: Catalog,
    id: i64,
    config: &AnalysisConfig,
    control: Control,
) -> impl iced::futures::Stream<Item = RunEvent> + use<> {
    let (provider, billing, server) = (config.provider, config.billing, config.server.as_ref().map(|s| s.id));
    let check_on_api_credit = config.check_on_api_credit();
    let model = model_to_send(&config.model);
    let entities = config.tasks.contains(&Task::Entities);
    iced::stream::channel(64, async move |mut out: iced::futures::channel::mpsc::Sender<RunEvent>| {
        use iced::futures::SinkExt;
        if let Err(e) = model {
            let _ = out.send(RunEvent::Finished(Err(e))).await;
            return;
        }
        let client = client(provider, billing, server, &shared).await;
        let check_client = match check_on_api_credit {
            true => api_key_endpoint(Provider::Openai)
                .await
                .and_then(|e| {
                    let policy = juttusihti_ai::RetryPolicy::for_provider(e.provider);
                    juttusihti_ai::Client::new(e, policy).map_err(|e| e.to_string())
                })
                .map(Some),
            false => Ok(None),
        };
        let (client, check_client) = match client.and_then(|c| check_client.map(|k| (c, k))) {
            Ok(c) => c,
            Err(e) => {
                let _ = out.send(RunEvent::Finished(Err(e))).await;
                return;
            }
        };
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut runner = juttusihti_ai::Runner::new(shared.clone(), client, catalog, control.clone()).with_progress(tx);
        if let Some(c) = check_client {
            runner = runner.with_check_client(c);
        }
        let handle = tokio::spawn(async move { runner.run(id, Approval { consent_to_send: true }).await });
        let mut spent = (0, None);
        while let Some(p) = rx.recv().await {
            if let Progress::Call { tokens, cost, .. } = &p {
                spent = (*tokens, *cost);
            }
            let _ = out.send(RunEvent::Progress(p)).await;
        }
        let result = match handle.await {
            Ok(Ok(summary)) => Ok(summary),
            Ok(Err(e)) => Err(e.to_string()),
            Err(e) => Err(format!("analysis task failed: {e}")),
        };
        let completed = matches!(&result, Ok(r) if r.final_status == Some(SessionStatus::Completed));
        if completed && entities {
            lookup_places_after_run(&shared, &control, spent, &mut out).await;
        }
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
        "Place names found are then looked up on Wikidata to put them on the map; only the names and a language code are sent.",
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
fn paid_with(c: &AnalysisConfig) -> String {
    if c.check_on_api_credit() {
        format!("{} + API credit for the clickbait check", c.billing)
    } else {
        c.billing.to_string()
    }
}

/// The unknown-price note, when an API-key run goes ahead under a token
/// limit, and the estimate's warnings (minus the plain unknown-price warning
/// that the note replaces). The note shows only when the run accepts an unknown
/// cost (quick runs do under a token limit; custom analysis when the box is ticked):
/// otherwise the guard refuses the run, so the warning stays.
fn estimate_notes<'a>(config: &AnalysisConfig, e: &'a Estimate) -> (Option<String>, Vec<&'a String>) {
    let note = crate::organise_compare::unknown_note(config.billing, e.expected().cost, &config.model, &config.limits)
        .filter(|_| config.limits.allow_unknown_cost);
    let warnings = e.warnings.iter().filter(|w| !(note.is_some() && w.starts_with("No price is known"))).collect();
    (note, warnings)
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

fn labeled<'a>(label: &'a str, field: impl Into<Element<'a, Msg>>) -> Element<'a, Msg> {
    column![style::note(label), field.into()].spacing(SPACE[0]).into()
}

/// A text field in the screen's size.
fn input<'a>(placeholder: &'a str, value: &'a str, on: fn(String) -> Msg) -> iced::widget::TextInput<'a, Msg> {
    text_input(placeholder, value).style(style::text_input).on_input(on).size(SIZE_BODY).padding(SPACE[1])
}

/// First day of a quick range ending `today`: the last `days` days, or this month for 0.
fn range_start(days: u32, today: Date) -> Date {
    if days == 0 { today.first_of_month() } else { today - (i64::from(days) - 1).days() }
}

fn toggle(set: &mut BTreeSet<i64>, id: i64, on: bool) {
    if on {
        set.insert(id);
    } else {
        set.remove(&id);
    }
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

/// " (UTC+03:00)" style hint for the current local offset.
fn iana_hint() -> String {
    format!(" (UTC{})", ZonedDateTime::now().strftime("%:z"))
}

#[cfg(test)]
mod tests {
    use juttusihti_core::servers::Server;

    use super::*;

    #[test]
    fn places_note_only_when_lookups_are_on() {
        assert_eq!(places_note(false), None);
        assert_eq!(
            places_note(true),
            Some(
                "Place names found are then looked up on Wikidata to put them on the map; only the names and a language code are sent."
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
    fn config_uses_the_chosen_server() {
        let mut st = State::new(Db::new(juttusihti_core::store::Store::open_in_memory().unwrap()));
        st.lists = Some(Lists {
            feeds: vec![],
            folders: vec![],
            labels: vec![],
            sessions: vec![],
            defaults: None,
            servers: vec![server("http://192.168.1.50:11434", true)],
        });
        st.provider = Provider::OpenaiCompatible;
        st.model = "qwen3:14b".into();
        assert_eq!(st.config().unwrap_err(), "Pick a server, or add one under AI setup.");
        st.server = Some(1);
        let c = st.config().unwrap();
        assert_eq!(c.server, Some(ServerRef { id: 1, name: "Spark".into() }));
        assert_eq!((c.billing, c.parallel_requests), (Billing::OwnServer, 1));
    }

    #[test]
    fn no_empty_model_is_ever_sent() {
        assert_eq!(model_to_send("  "), Err(juttusihti_core::ai_defaults::NO_MODEL.to_string()));
        assert_eq!(model_to_send(" m1 "), Ok("m1".to_string()));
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
        let (note, warnings) = estimate_notes(&config, &e);
        assert!(note.unwrap().contains("This run is limited to 500000 tokens"));
        assert!(!warnings.iter().any(|w| w.starts_with("No price is known")));
        // No token limit: the checkbox path keeps the old warning, no "set a limit" note.
        config.limits.max_tokens = None;
        let e = est(&config);
        let (note, warnings) = estimate_notes(&config, &e);
        assert_eq!(note, None);
        assert!(warnings.iter().any(|w| w.contains("you must accept that before a paid run")));
        // Custom analysis with a token limit but the "accept unknown pricing" box unticked: the
        // guard refuses the run, so the accept warning stays and no "limited to" note shows.
        config.limits.max_tokens = Some(500_000);
        config.limits.allow_unknown_cost = false;
        let e = est(&config);
        let (note, warnings) = estimate_notes(&config, &e);
        assert_eq!(note, None);
        assert!(warnings.iter().any(|w| w.contains("you must accept that before a paid run")));
        // Ticked: the token-limit note replaces the warning.
        config.limits.allow_unknown_cost = true;
        let e = est(&config);
        let (note, warnings) = estimate_notes(&config, &e);
        assert!(note.unwrap().contains("This run is limited to 500000 tokens"));
        assert!(!warnings.iter().any(|w| w.starts_with("No price is known")));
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
    fn parses_finnish_and_iso_dates() {
        assert_eq!(parse_date("1.10.2026"), Date::new(2026, 10, 1).ok());
        assert_eq!(parse_date("01.10.2026"), Date::new(2026, 10, 1).ok());
        assert_eq!(parse_date("2026-10-01"), Date::new(2026, 10, 1).ok());
        assert_eq!(parse_date("31.2.2026"), None);
    }

    #[test]
    fn quick_range_is_highlighted_until_the_dates_change() {
        let mut st = State::new(Db::new(juttusihti_core::store::Store::open_in_memory().unwrap()));
        let _ = st.update(Msg::QuickRange(30));
        assert_eq!(st.current_range(), Some(30));
        let _ = st.update(Msg::From("1.1.2020".into()));
        assert_eq!(st.current_range(), None);
    }

    #[test]
    fn groups_thousands() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(1234567), "1\u{202f}234\u{202f}567");
    }

    #[test]
    fn local_midnights_are_a_day_apart_or_dst_adjusted() {
        let d = jiff::civil::date(2026, 10, 1);
        let a = local_midnight(d).unwrap();
        let b = local_midnight(d.tomorrow().unwrap()).unwrap();
        assert!((b - a - 86_400).abs() <= 3_600);
    }
}
