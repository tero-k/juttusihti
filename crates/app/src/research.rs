//! "Custom analysis" screen: scope selection, local preview, cost estimate and
//! saving a session for approval. Nothing here contacts an AI provider.

use std::collections::BTreeSet;

use iced::widget::{Space, button, column, container, pick_list, row, rule, scrollable, text, text_input};
use iced::{Center, Element, Fill, Length, Task as Cmd};
use juttusihti_ai::{Control, Progress};
use juttusihti_core::ai_defaults::PayWith;
use juttusihti_core::analysis::{AnalysisConfig, Depth, SessionSummary, Task};
use juttusihti_core::estimate::{Estimate, Scenario};
use juttusihti_core::pricing::{Billing, Catalog, Provider, format_usd};
use juttusihti_core::servers::{Server, ServerId};
use juttusihti_core::{Feed, Folder, Label, SessionStatus};

mod form;

use self::form::{Form, Problem, iana_hint, local_today};
use crate::ai_run::{
    PLACES_STAGE, RunEvent, cost_text, paid_with, place_lookups_on, places_note, run_session, starting_cost, thousands,
};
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
    form: Form,
    /// Models the signed-in ChatGPT plan offers, once loaded.
    plan_models: Option<Vec<String>>,
    /// The listed models of a provider (and server).
    listed: Option<(Provider, Option<ServerId>, Listed)>,
    busy: bool,
    error: Option<String>,
    preview: Option<(AnalysisConfig, Estimate)>,
    saved: Option<i64>,
    session: Option<SessionDetail>,
    consent: bool,
    run: Option<ActiveRun>,
    last_log: Vec<String>,
}

impl State {
    pub fn new(db: Db) -> Self {
        Self {
            db,
            catalog: Catalog::builtin(),
            lists: None,
            form: Form::new(local_today()),
            plan_models: None,
            listed: None,
            busy: false,
            error: None,
            preview: None,
            saved: None,
            session: None,
            consent: false,
            run: None,
            last_log: Vec::new(),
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
        Cmd::perform(async move { model_lists::models_for(&db, provider, server, force).await }, move |r| {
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

    /// Validates the form into a configuration.
    fn config(&self) -> Result<AnalysisConfig, Problem> {
        let defaults = self.lists.as_ref().and_then(|l| l.defaults.clone()).unwrap_or_default();
        self.form.config(&defaults, self.servers())
    }

    fn invalidate(&mut self) {
        self.preview = None;
        self.saved = None;
    }

    pub fn update(&mut self, msg: Msg) -> Cmd<Msg> {
        match msg {
            Msg::Loaded(Ok(lists)) => {
                if let Some(d) = &lists.defaults
                    && self.form.apply_defaults(d)
                {
                    self.invalidate();
                }
                self.lists = Some(lists);
                if self.chosen_server().is_none() {
                    let first = self.servers().first().map(|s| s.id);
                    // The model stays, but on another server its price was not accepted.
                    if self.form.provider == Provider::OpenaiCompatible && self.form.server != first {
                        self.form.set_model(self.form.model.clone());
                        self.invalidate();
                    }
                    self.form.server = first;
                }
                return self.fetch_models(false);
            }
            Msg::Loaded(Err(e)) => self.error = Some(e),
            Msg::Server(c) => {
                if self.form.server != Some(c.id) {
                    self.form.set_server(c.id);
                    self.invalidate();
                }
                return self.fetch_models(false);
            }
            Msg::ModelsLoaded(p, server, r) => match r {
                Ok(l) if p == self.form.provider && server == self.list_server() => {
                    self.listed = Some((p, server, l));
                }
                Ok(_) => {}
                Err(e) => self.error = Some(e),
            },
            Msg::RefreshModels => return self.fetch_models(true),
            Msg::From(s) => {
                self.form.from = s;
                self.invalidate();
            }
            Msg::To(s) => {
                self.form.to = s;
                self.invalidate();
            }
            Msg::QuickRange(days) => {
                self.form.set_range(days, local_today());
                self.invalidate();
            }
            Msg::Query(s) => {
                self.form.query = s;
                self.invalidate();
            }
            Msg::ToggleFeed(id, on) => {
                toggle(&mut self.form.feeds, id, on);
                self.invalidate();
            }
            Msg::ToggleFolder(id, on) => {
                toggle(&mut self.form.folders, id, on);
                self.invalidate();
            }
            Msg::ToggleLabel(id, on) => {
                toggle(&mut self.form.labels, id, on);
                self.invalidate();
            }
            Msg::RequireDate(on) => {
                self.form.require_date = on;
                self.invalidate();
            }
            Msg::Provider(p) => {
                self.form.set_provider(p);
                self.invalidate();
                return self.fetch_models(false);
            }
            Msg::PayWith(p) => {
                self.form.pay_with = p;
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
                        if !models.contains(&self.form.model) {
                            self.form.set_model(models[0].clone());
                            self.invalidate();
                        }
                        self.plan_models = Some(models);
                    }
                    Err(e) => self.error = Some(e),
                }
            }
            Msg::ModelPicked(m) | Msg::Model(m) => {
                self.form.set_model(m);
                self.invalidate();
            }
            Msg::Depth(d) => {
                self.form.depth = d;
                self.invalidate();
            }
            Msg::ToggleTask(t, on) => {
                if on {
                    self.form.tasks.insert(t);
                } else {
                    self.form.tasks.remove(&t);
                }
                self.invalidate();
            }
            Msg::Criteria(s) => {
                self.form.criteria = s;
                self.invalidate();
            }
            Msg::MaxArticles(s) => {
                self.form.max_articles = s;
                self.invalidate();
            }
            Msg::MaxTokens(s) => {
                self.form.max_tokens = s;
                self.invalidate();
            }
            Msg::MaxCost(s) => {
                self.form.max_cost = s;
                self.invalidate();
            }
            Msg::ReuseCache(on) => {
                self.form.reuse_cache = on;
                self.invalidate();
            }
            Msg::AcceptUnknownCost(on) => {
                self.form.accept_unknown_cost = on;
                self.invalidate();
            }
            Msg::Preview => {
                let config = match self.config() {
                    Ok(c) => c,
                    Err(e) => {
                        self.error = Some(e.text);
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
                            s.save_estimated_session(&config, &scope.selected_ids, &estimate)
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
                input("From d.m.yyyy", &self.form.from, Msg::From).width(140),
                text("–").size(SIZE_BODY),
                input("To d.m.yyyy", &self.form.to, Msg::To).width(140),
                style::segmented(ranges, self.form.current_range(local_today()), |d| Msg::QuickRange(d.unwrap_or(0))),
            ]
            .spacing(SPACE[1])
            .align_y(Center)
            .wrap()
            .vertical_spacing(SPACE[1]),
            style::check(self.form.require_date, "Only articles with a publication date").on_toggle(Msg::RequireDate),
        ]
        .spacing(SPACE[1]);

        let mut sources = column![style::heading("Sources (none selected = all)")].spacing(SPACE[1]);
        if let Some(lists) = &self.lists {
            sources = sources.push(style::note(self.form.sources_text(&lists.feeds, &lists.folders)));
            let mut picks = column![].spacing(SPACE[0]);
            for f in &lists.folders {
                picks = picks.push(
                    style::check(self.form.folders.contains(&f.id), format!("Folder: {}", f.name))
                        .on_toggle(move |on| Msg::ToggleFolder(f.id, on)),
                );
            }
            for f in &lists.feeds {
                let id = f.id;
                picks = picks.push(
                    style::check(self.form.feeds.contains(&id), f.title.clone())
                        .on_toggle(move |on| Msg::ToggleFeed(id, on)),
                );
            }
            if !lists.labels.is_empty() {
                picks = picks.push(style::note("Only articles with confirmed labels:"));
                for l in &lists.labels {
                    let id = l.id;
                    picks = picks.push(
                        style::check(self.form.labels.contains(&id), l.name.clone())
                            .on_toggle(move |on| Msg::ToggleLabel(id, on)),
                    );
                }
            }
            sources = sources.push(container(scrollable(picks).height(Length::Shrink)).max_height(180));
        }
        sources = sources.push(
            text_input("Optional search query (same syntax as the search box)", &self.form.query)
                .style(style::text_input)
                .on_input(Msg::Query)
                .size(SIZE_BODY)
                .padding(SPACE[1]),
        );

        let on_plan = self.form.on_plan();
        let models = self.model_choices();
        let selected_model = models.iter().find(|m| m.id == self.form.model).cloned();
        let mut picks = row![
            pick_list(&crate::providers::OFFERED[..], Some(self.form.provider), Msg::Provider)
                .style(style::pick_list)
                .menu_style(style::menu)
                .text_size(SIZE_BODY)
        ]
        .spacing(SPACE[1])
        .align_y(Center);
        if self.form.provider == Provider::OpenaiCompatible {
            let servers = server_choices(self.servers());
            let selected = servers.iter().find(|c| Some(c.id) == self.form.server).cloned();
            picks = picks.push(
                pick_list(servers, selected, Msg::Server)
                    .style(style::pick_list)
                    .menu_style(style::menu)
                    .placeholder("Pick a server")
                    .text_size(SIZE_BODY),
            );
        }
        let server_name = match self.form.provider {
            Provider::OpenaiCompatible => self.chosen_server().map(|s| s.name.as_str()),
            _ => None,
        };
        let mut provider = column![
            style::heading("AI provider and model"),
            style::note(self.form.how_text(server_name)),
            picks,
            row![
                pick_list(models, selected_model, |c: ModelChoice| Msg::ModelPicked(c.id))
                    .style(style::pick_list)
                    .menu_style(style::menu)
                    .placeholder(if on_plan { "Plan models" } else { "Listed models" })
                    .text_size(SIZE_BODY),
                text_input("or any model id", &self.form.model)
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
        if self.form.provider == Provider::OpenaiCompatible && self.servers().is_empty() {
            provider = provider.push(style::note("Add a server under AI setup first."));
        }
        if let Some((p, s, l)) = &self.listed
            && *p == self.form.provider
            && *s == self.list_server()
            && !on_plan
            && let Some(n) = &l.note
        {
            provider = provider.push(style::note(n.as_str()));
        }
        {
            use juttusihti_core::ai_defaults::{Tier, recommended};
            if let (Some(fast), Some(quality)) =
                (recommended(self.form.provider, Tier::Fast), recommended(self.form.provider, Tier::Quality))
            {
                provider = provider
                    .push(style::note(format!("Recommended — fast: {} · quality: {}", fast.model, quality.model)));
            }
        }
        if self.form.provider == Provider::Openai {
            let pay_with = Some(self.form.pay_with);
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
            depth = depth.push(style::choice(format!("{}{hint}", d.label()), d, Some(self.form.depth), Msg::Depth));
        }

        let mut tasks = column![style::heading("Analysis tasks")].spacing(SPACE[1]);
        for t in Task::ALL {
            tasks = tasks.push(
                style::check(self.form.tasks.contains(&t), t.label()).on_toggle(move |on| Msg::ToggleTask(t, on)),
            );
        }
        if self.form.tasks.contains(&Task::Relevance) {
            tasks = tasks.push(
                text_input(
                    "Investigation topic for relevance, e.g. \"energy prices in the Nordics\"",
                    &self.form.criteria,
                )
                .style(style::text_input)
                .on_input(Msg::Criteria)
                .size(SIZE_BODY)
                .padding(SPACE[1]),
            );
        }

        let limits = column![
            style::heading("Limits"),
            row![
                labeled("Max articles", input("500", &self.form.max_articles, Msg::MaxArticles).width(100.0)),
                labeled("Max tokens", input("2000000", &self.form.max_tokens, Msg::MaxTokens).width(120.0)),
                labeled("Max cost (USD)", input("1.00", &self.form.max_cost, Msg::MaxCost).width(100.0)),
            ]
            .spacing(SPACE[3]),
            style::check(self.form.reuse_cache, "Reuse earlier compatible results").on_toggle(Msg::ReuseCache),
            style::check(self.form.accept_unknown_cost, "I accept running with unknown pricing")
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
            col = col.push(style::note(form::sends_text(c)));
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
                col.push(style::quiet_button(None, "Check AI findings", style::quiet, Some(Msg::ReviewSession(d.id))));
        }
        let log = self.run.as_ref().filter(|r| r.session == d.id).map(|r| &r.log).unwrap_or(&self.last_log);
        for line in log.iter().rev().take(12) {
            col = col.push(text(line).size(SIZE_SMALL).style(style::faint));
        }
        col.into()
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

fn labeled<'a>(label: &'a str, field: impl Into<Element<'a, Msg>>) -> Element<'a, Msg> {
    column![style::note(label), field.into()].spacing(SPACE[0]).into()
}

/// A text field in the screen's size.
fn input<'a>(placeholder: &'a str, value: &'a str, on: fn(String) -> Msg) -> iced::widget::TextInput<'a, Msg> {
    text_input(placeholder, value).style(style::text_input).on_input(on).size(SIZE_BODY).padding(SPACE[1])
}

fn toggle(set: &mut BTreeSet<i64>, id: i64, on: bool) {
    if on {
        set.insert(id);
    } else {
        set.remove(&id);
    }
}

#[cfg(test)]
mod tests {
    use juttusihti_core::search::SearchQuery;

    use super::*;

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
    fn a_removed_server_needs_unknown_pricing_accepted_again() {
        let mut st = State::new(Db::new(juttusihti_core::store::Store::open_in_memory().unwrap()));
        let server =
            |id| Server { id, name: "Spark".into(), base_url: "http://192.168.1.50:11434".into(), home: false };
        let lists = |servers| Lists {
            feeds: vec![],
            folders: vec![],
            labels: vec![],
            sessions: vec![],
            defaults: None,
            servers,
        };
        st.form.set_provider(Provider::OpenaiCompatible);
        st.form.set_server(1);
        st.form.set_model("qwen3:14b".into());
        st.form.accept_unknown_cost = true;
        let _ = st.update(Msg::Loaded(Ok(lists(vec![server(1), server(2)]))));
        assert!(st.form.accept_unknown_cost);
        let _ = st.update(Msg::Loaded(Ok(lists(vec![server(2)]))));
        assert_eq!((st.form.server, st.form.model.as_str()), (Some(2), "qwen3:14b"));
        assert!(!st.form.accept_unknown_cost);
    }

    #[test]
    fn quick_range_is_highlighted_until_the_dates_change() {
        let mut st = State::new(Db::new(juttusihti_core::store::Store::open_in_memory().unwrap()));
        let _ = st.update(Msg::QuickRange(30));
        assert_eq!(st.form.current_range(local_today()), Some(30));
        let _ = st.update(Msg::From("1.1.2020".into()));
        assert_eq!(st.form.current_range(local_today()), None);
    }
}
