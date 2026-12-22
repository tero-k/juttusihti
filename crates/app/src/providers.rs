//! AI setup screen: the defaults used by the quick AI panel (provider,
//! fast or quality model, limits), Sign in with ChatGPT, API keys in the OS
//! secret store, and how to get a key from each provider.

use iced::widget::{button, column, container, pick_list, row, scrollable, text, text_input};
use iced::{Center, Element, Fill, Task as Cmd};
use juttusihti_core::ai_defaults::{AiDefaults, PayWith, Tier, recommended};
use juttusihti_core::analysis::WriteIn;
use juttusihti_core::pricing::{Billing, Catalog, Micros, Provider, format_usd, usd_to_micros};

use crate::db::Db;
use crate::icons::Icon;
use crate::model_lists::{self, Listed, ModelChoice, ModelTag};
use crate::servers_setup::{self, ServerChoice};
use crate::style::{self, SIZE_BODY, SIZE_SMALL, SPACE};
use crate::{ai_setup, plan, secrets};

const CLAUDE_CONSOLE: &str = "https://platform.claude.com/";
const CLAUDE_KEYS: &str = "https://platform.claude.com/settings/keys";
const GEMINI_KEYS: &str = "https://aistudio.google.com/apikey";
const GEMINI_TERMS: &str = "https://ai.google.dev/gemini-api/terms";
const OPENAI_KEYS: &str = "https://platform.openai.com/api-keys";
const MISTRAL_KEYS: &str = "https://console.mistral.ai/api-keys";
const MISTRAL_NOTE: &str = "A Mistral Pro or Team plan includes a monthly API allowance. When it runs out, requests \
     stop until next month unless pay-as-you-go is enabled. Costs here are shown at list price, since the app can't \
     see your remaining allowance.";
const SPLIT_NOTE: &str = "Needs both the ChatGPT sign-in and an OpenAI API key with credit, set up under \
     “Sign-in and API keys”. If the credit runs out, headlines are rewritten on the plan without the check.";
const GOOGLE_FACTCHECK_API: &str = "https://console.cloud.google.com/apis/library/factchecktools.googleapis.com";
const CHATGPT_HELP: &str =
    "https://help.openai.com/en/articles/20001542-using-your-chatgpt-plan-in-other-apps-and-sites";

#[derive(Debug, Clone)]
pub enum Msg {
    Loaded(Vec<(Provider, Result<bool, String>)>),
    Input(Provider, String),
    Save(Provider),
    Remove(Provider),
    Done(Result<String, String>),
    Open(&'static str),
    ChatGptStatus(Result<Option<String>, String>),
    SignIn,
    SignInStarted(Result<(String, plan::Pending), String>),
    SignInFinished(Result<String, String>),
    CancelSignIn,
    CopyLink,
    SignOut,
    DefaultsLoaded(Result<AiDefaults, String>),
    SetProvider(Provider),
    SetPayWith(PayWith),
    SetTier(Tier),
    SetWriteIn(WriteIn),
    MaxArticles(String),
    MaxCost(String),
    SetClickbait(bool),
    ClickbaitThreshold(String),
    DefaultsSaved(Result<(), String>),
    FactLimitLoaded(Result<Micros, String>),
    FactLimit(String),
    FactLimitSaved(Result<(), String>),
    GoogleLoaded(Result<bool, String>),
    GoogleInput(String),
    SaveGoogle,
    RemoveGoogle,
    GoogleDone(Result<String, String>),
    Servers(servers_setup::Msg),
    Models(Provider, Result<Listed, String>),
    RefreshModels,
    PickModel(ModelChoice),
    SetServer(ServerChoice),
    /// The defaults after a removed default server, with the provider detected again.
    Detected(AiDefaults),
    ShowTab(Tab),
    /// Opens a service's row on Connect, or closes it if open.
    ToggleService(Provider),
    /// Shows or hides the open service's "How do I get a key?" steps.
    ToggleSteps,
    /// From Use: shows where to connect the picked service.
    ConnectIt(Provider),
}

/// The AI setup screen's tabs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Use,
    Connect,
    Servers,
    FactCheck,
}

enum ChatGpt {
    Unknown,
    SignedOut,
    SignedIn(String),
    Starting,
    /// Waiting for the browser; the link is shown in case it did not open.
    Waiting {
        url: String,
        abort: iced::task::Handle,
    },
}

pub struct State {
    db: Db,
    defaults: Option<AiDefaults>,
    max_articles: String,
    max_cost: String,
    /// Clickbait threshold in percent, as typed.
    threshold: String,
    status: Vec<(Provider, Result<bool, String>)>,
    inputs: [String; Provider::ALL.len()],
    message: Option<Result<String, String>>,
    chatgpt: ChatGpt,
    /// Fact check limit in USD, as typed.
    fact_limit: String,
    google: Option<Result<bool, String>>,
    google_input: String,
    servers: servers_setup::State,
    /// The model list of the defaults' provider (servers keep their own).
    models: Option<(Provider, Listed)>,
    tab: Tab,
    /// The service open on Connect.
    open: Option<Provider>,
    steps_open: bool,
}

/// Whether `p` can run: a key, the ChatGPT sign-in for OpenAI, or a picked server.
fn is_connected(
    p: Provider,
    keys: &[(Provider, Result<bool, String>)],
    signed_in: bool,
    server: Option<juttusihti_core::servers::ServerId>,
) -> bool {
    let has_key = keys.iter().any(|(x, k)| *x == p && matches!(k, Ok(true)));
    match p {
        Provider::Openai => has_key || signed_in,
        Provider::OpenaiCompatible => server.is_some(),
        _ => has_key,
    }
}

/// A service's status on its Connect row.
fn service_status(p: Provider, keys: &[(Provider, Result<bool, String>)], signed_in: bool) -> String {
    if p == Provider::Openai && signed_in {
        let has_key = keys.iter().any(|(x, k)| *x == p && matches!(k, Ok(true)));
        return if has_key { "✓ Signed in with ChatGPT · ✓ API key saved" } else { "✓ Signed in with ChatGPT" }.into();
    }
    match keys.iter().find(|(x, _)| *x == p).map(|(_, k)| k) {
        Some(Ok(true)) => "✓ Key saved".into(),
        Some(Ok(false)) => "Set up".into(),
        Some(Err(e)) => e.clone(),
        None => "…".into(),
    }
}

/// Dollars typed by the user (`$` and decimal comma allowed) as micro-USD;
/// `None` unless above zero.
fn parse_limit(input: &str) -> Option<Micros> {
    let t = input.trim().trim_start_matches('$').replace(',', ".");
    t.parse::<f64>().ok().and_then(|x| usd_to_micros(x).ok()).filter(|m| *m > 0)
}

async fn load_limit(db: &Db) -> Result<Micros, String> {
    db.call(|s| s.fact_check_limit()).await
}

async fn save_limit(db: &Db, m: Micros) -> Result<(), String> {
    db.call(move |s| s.set_fact_check_limit(m)).await
}

/// Providers the AI setup and AI analysis screens offer.
pub(crate) const OFFERED: [Provider; 5] = Provider::ALL;

fn idx(p: Provider) -> usize {
    Provider::ALL.iter().position(|x| *x == p).unwrap_or(0)
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    tokio::task::spawn_blocking(f).await.expect("secret store task panicked")
}

impl State {
    pub fn new(db: Db) -> Self {
        Self {
            defaults: None,
            max_articles: String::new(),
            max_cost: String::new(),
            threshold: String::new(),
            status: Vec::new(),
            inputs: Default::default(),
            message: None,
            chatgpt: ChatGpt::Unknown,
            fact_limit: String::new(),
            google: None,
            google_input: String::new(),
            servers: servers_setup::State::new(db.clone()),
            models: None,
            tab: Tab::Use,
            open: None,
            steps_open: false,
            db,
        }
    }

    /// Opening the screen: starts on Use with nothing open, and loads its data.
    pub fn open(&mut self) -> Cmd<Msg> {
        self.tab = Tab::Use;
        self.open = None;
        self.steps_open = false;
        self.load()
    }

    /// Loads (or after a change, refreshes) the screen's data; the tab stays as it is.
    fn load(&self) -> Cmd<Msg> {
        let db = self.db.clone();
        let limit_db = self.db.clone();
        Cmd::batch([
            Cmd::perform(async move { load_limit(&limit_db).await }, Msg::FactLimitLoaded),
            Cmd::perform(blocking(|| secrets::google_factcheck_key().map(|k| k.is_some())), Msg::GoogleLoaded),
            Cmd::perform(async move { ai_setup::defaults(&db).await }, Msg::DefaultsLoaded),
            Cmd::perform(blocking(secrets::status), Msg::Loaded),
            Cmd::perform(plan::status(), Msg::ChatGptStatus),
            self.servers.load().map(Msg::Servers),
        ])
    }

    /// Lists the models of the defaults' provider: a saved list under a day old unless
    /// `force`, the plan's models on a ChatGPT plan, or the chosen server's list.
    fn fetch_models(&self, force: bool) -> Cmd<Msg> {
        let Some(d) = &self.defaults else { return Cmd::none() };
        let provider = d.provider;
        if provider == Provider::OpenaiCompatible {
            return match d.server {
                Some(id) => self.servers.fetch(id, force).map(Msg::Servers),
                None => Cmd::none(),
            };
        }
        if d.billing() == Billing::ChatGptPlan {
            return Cmd::perform(plan::models(), move |r| Msg::Models(provider, Ok(plan_listed(r))));
        }
        let db = self.db.clone();
        Cmd::perform(async move { model_lists::models_for(&db, provider, None, force).await }, move |r| {
            Msg::Models(provider, r)
        })
    }

    /// Changes the defaults, saves them and lists the models they now need.
    fn change_and_list(&mut self, f: impl FnOnce(&mut AiDefaults)) -> Cmd<Msg> {
        let save = self.change(f);
        Cmd::batch([save, self.fetch_models(false)])
    }

    fn on_servers(&mut self, msg: servers_setup::Msg) -> Cmd<Msg> {
        let (cmd, event) = self.servers.update(msg);
        let cmd = cmd.map(Msg::Servers);
        let follow = match event {
            None => Cmd::none(),
            Some(servers_setup::Event::Use(s, model)) => self.change_and_list(|d| {
                servers_setup::use_server(d, &s);
                d.model = model;
            }),
            Some(servers_setup::Event::Picked(id, model)) => {
                let changed = self.defaults.as_mut().is_some_and(|d| servers_setup::pick_for_default(d, id, model));
                // Saves the defaults just changed.
                if changed { self.change(|_| {}) } else { Cmd::none() }
            }
            Some(servers_setup::Event::Saved(s)) => {
                if self
                    .defaults
                    .as_ref()
                    .is_some_and(|d| d.provider == Provider::OpenaiCompatible && d.server == Some(s.id))
                {
                    self.change(|d| d.billing = if s.home { Billing::OwnServer } else { Billing::ApiKey })
                } else {
                    Cmd::none()
                }
            }
            Some(servers_setup::Event::Removed(s)) => {
                let Some(mut d) = self.defaults.clone() else { return cmd };
                let remembered = d.server == Some(s.id);
                match servers_setup::forget_server(&mut d, &s) {
                    Some(note) => {
                        self.servers.set_message(Ok(format!("Removed {}. {note}", s.name)));
                        Cmd::perform(ai_setup::detect(d), Msg::Detected)
                    }
                    // A server chosen earlier but not in use: forget it quietly.
                    None if remembered => self.change(|x| x.server = None),
                    None => Cmd::none(),
                }
            }
        };
        Cmd::batch([cmd, follow])
    }

    /// Changes the defaults and saves them.
    fn change(&mut self, f: impl FnOnce(&mut AiDefaults)) -> Cmd<Msg> {
        let Some(d) = self.defaults.as_mut() else { return Cmd::none() };
        f(d);
        let (db, d) = (self.db.clone(), d.clone());
        Cmd::perform(async move { ai_setup::save(&db, d).await }, Msg::DefaultsSaved)
    }

    pub fn update(&mut self, msg: Msg) -> Cmd<Msg> {
        match msg {
            Msg::ShowTab(t) => self.tab = t,
            Msg::ToggleService(p) => {
                self.open = if self.open == Some(p) { None } else { Some(p) };
                self.steps_open = false;
            }
            Msg::ToggleSteps => self.steps_open = !self.steps_open,
            Msg::ConnectIt(Provider::OpenaiCompatible) => self.tab = Tab::Servers,
            Msg::ConnectIt(p) => {
                self.tab = Tab::Connect;
                self.open = Some(p);
                self.steps_open = false;
            }
            Msg::DefaultsLoaded(Ok(d)) => {
                self.max_articles = d.max_articles.to_string();
                self.max_cost = d.max_cost.map(format_usd).unwrap_or_default().trim_start_matches('$').to_string();
                self.threshold = d.clickbait.threshold_percent.to_string();
                self.defaults = Some(d);
                return self.fetch_models(false);
            }
            Msg::Detected(d) => return self.change_and_list(|x| *x = d),
            Msg::Servers(m) => return self.on_servers(m),
            Msg::Models(p, Ok(l)) => {
                if self.defaults.as_ref().is_some_and(|d| d.provider == p) {
                    self.models = Some((p, l));
                }
            }
            Msg::Models(_, Err(e)) => self.message = Some(Err(e)),
            Msg::RefreshModels => return self.fetch_models(true),
            Msg::PickModel(c) => {
                return self.change(|d| match c.tag {
                    ModelTag::RecommendedFast => {
                        d.tier = Tier::Fast;
                        d.model = None;
                    }
                    ModelTag::RecommendedQuality => {
                        d.tier = Tier::Quality;
                        d.model = None;
                    }
                    _ => d.model = Some(c.id),
                });
            }
            Msg::SetServer(c) => {
                let Some(s) = self.servers.servers().iter().find(|s| s.id == c.id).cloned() else {
                    return Cmd::none();
                };
                return self.change_and_list(|d| servers_setup::use_server(d, &s));
            }
            Msg::DefaultsLoaded(Err(e)) | Msg::DefaultsSaved(Err(e)) => self.message = Some(Err(e)),
            Msg::DefaultsSaved(Ok(())) => {}
            Msg::FactLimitLoaded(Ok(m)) => self.fact_limit = format!("{:.2}", m as f64 / 1_000_000.0),
            Msg::FactLimitLoaded(Err(e)) | Msg::FactLimitSaved(Err(e)) => self.message = Some(Err(e)),
            Msg::FactLimitSaved(Ok(())) => {}
            Msg::FactLimit(v) => {
                self.fact_limit = v;
                if let Some(m) = parse_limit(&self.fact_limit) {
                    let db = self.db.clone();
                    return Cmd::perform(async move { save_limit(&db, m).await }, Msg::FactLimitSaved);
                }
            }
            Msg::GoogleLoaded(r) => self.google = Some(r),
            Msg::GoogleInput(s) => self.google_input = s,
            Msg::SaveGoogle => {
                let key = std::mem::take(&mut self.google_input);
                return Cmd::perform(
                    blocking(move || {
                        secrets::set_google_factcheck_key(&key).map(|_| "Saved the Google Fact Check key.".to_string())
                    }),
                    Msg::GoogleDone,
                );
            }
            Msg::RemoveGoogle => {
                return Cmd::perform(
                    blocking(|| {
                        secrets::delete_google_factcheck_key().map(|_| "Removed the Google Fact Check key.".to_string())
                    }),
                    Msg::GoogleDone,
                );
            }
            Msg::GoogleDone(r) => {
                self.message = Some(r);
                return Cmd::perform(
                    blocking(|| secrets::google_factcheck_key().map(|k| k.is_some())),
                    Msg::GoogleLoaded,
                );
            }
            Msg::SetProvider(p) => {
                let servers = self.servers.servers().to_vec();
                let signed_in = matches!(self.chatgpt, ChatGpt::SignedIn(_));
                return self.change_and_list(|d| switch_provider(d, p, &servers, signed_in));
            }
            Msg::SetPayWith(p) => return self.change_and_list(|d| p.apply(&mut d.billing, &mut d.clickbait)),
            Msg::SetTier(t) => {
                return self.change(|d| {
                    d.tier = t;
                    d.model = None;
                });
            }
            Msg::SetWriteIn(w) => return self.change(|d| d.write_in = w),
            Msg::MaxArticles(v) => {
                self.max_articles = v;
                if let Ok(n) = self.max_articles.trim().parse::<u32>()
                    && (1..=1_000).contains(&n)
                {
                    return self.change(|d| d.max_articles = n);
                }
            }
            Msg::MaxCost(v) => {
                self.max_cost = v;
                let t = self.max_cost.trim().trim_start_matches('$').replace(',', ".");
                let parsed = if t.is_empty() {
                    Some(None)
                } else {
                    t.parse::<f64>().ok().and_then(|x| usd_to_micros(x).ok()).map(Some)
                };
                if let Some(c) = parsed {
                    return self.change(|d| d.max_cost = c);
                }
            }
            Msg::SetClickbait(on) => return self.change(|d| d.clickbait.enabled = on),
            Msg::ClickbaitThreshold(v) => {
                self.threshold = v;
                if let Ok(n) = self.threshold.trim().trim_end_matches('%').trim().parse::<u8>()
                    && (1..=100).contains(&n)
                {
                    return self.change(|d| d.clickbait.threshold_percent = n);
                }
            }
            Msg::Loaded(s) => self.status = s,
            Msg::Input(p, s) => self.inputs[idx(p)] = s,
            Msg::Save(p) => {
                let key = std::mem::take(&mut self.inputs[idx(p)]);
                return Cmd::perform(
                    blocking(move || secrets::set(p, &key).map(|_| format!("Saved the {p} key."))),
                    Msg::Done,
                );
            }
            Msg::Remove(p) => {
                return Cmd::perform(
                    blocking(move || secrets::delete(p).map(|_| format!("Removed the {p} key."))),
                    Msg::Done,
                );
            }
            Msg::Done(r) => {
                self.message = Some(r);
                return self.load();
            }
            Msg::Open(url) => {
                if let Err(e) = open::that_detached(url) {
                    self.message = Some(Err(format!("Could not open the browser: {e}. The address is {url}")));
                }
            }
            Msg::ChatGptStatus(r) => {
                if !matches!(self.chatgpt, ChatGpt::Starting | ChatGpt::Waiting { .. }) {
                    self.chatgpt = match r {
                        Ok(Some(email)) => ChatGpt::SignedIn(email),
                        Ok(None) => ChatGpt::SignedOut,
                        Err(e) => {
                            self.message = Some(Err(e));
                            ChatGpt::SignedOut
                        }
                    };
                }
            }
            Msg::SignIn => {
                self.message = None;
                self.chatgpt = ChatGpt::Starting;
                return Cmd::perform(plan::start_sign_in(), Msg::SignInStarted);
            }
            Msg::SignInStarted(Ok((url, pending))) => {
                if let Err(e) = open::that_detached(&url) {
                    self.message = Some(Err(format!("Could not open the browser ({e}). Copy the link below instead.")));
                }
                let (task, abort) = Cmd::perform(plan::finish_sign_in(pending), Msg::SignInFinished).abortable();
                self.chatgpt = ChatGpt::Waiting { url, abort };
                return task;
            }
            Msg::SignInStarted(Err(e)) | Msg::SignInFinished(Err(e)) => {
                self.chatgpt = ChatGpt::SignedOut;
                self.message = Some(Err(format!("ChatGPT sign-in failed: {e}")));
                return Cmd::perform(plan::status(), Msg::ChatGptStatus);
            }
            Msg::SignInFinished(Ok(email)) => {
                self.message = Some(Ok(format!("Signed in with ChatGPT as {email}.")));
                self.chatgpt = ChatGpt::SignedIn(email);
            }
            Msg::CancelSignIn => {
                if let ChatGpt::Waiting { abort, .. } = &self.chatgpt {
                    abort.abort();
                }
                self.chatgpt = ChatGpt::Unknown;
                return Cmd::perform(plan::status(), Msg::ChatGptStatus);
            }
            Msg::CopyLink => {
                if let ChatGpt::Waiting { url, .. } = &self.chatgpt {
                    return iced::clipboard::write(url.clone());
                }
            }
            Msg::SignOut => {
                return Cmd::perform(
                    async { plan::sign_out().await.map(|_| "Signed out of ChatGPT.".to_string()) },
                    Msg::Done,
                );
            }
        }
        Cmd::none()
    }

    fn key_row(&self, p: Provider, placeholder: &'static str) -> Element<'_, Msg> {
        let has_key = matches!(self.status.iter().find(|(x, _)| *x == p), Some((_, Ok(true))));
        let state = match self.status.iter().find(|(x, _)| *x == p).map(|(_, s)| s) {
            Some(Ok(true)) => "Key stored".to_string(),
            Some(Ok(false)) => "No key".to_string(),
            Some(Err(e)) => e.clone(),
            None => "…".to_string(),
        };
        column![
            style::note(state),
            row![
                text_input(placeholder, &self.inputs[idx(p)])
                    .style(style::text_input)
                    .secure(true)
                    .on_input(move |s| Msg::Input(p, s))
                    .on_submit(Msg::Save(p))
                    .size(SIZE_BODY)
                    .padding(SPACE[1]),
                style::quiet_button(
                    None,
                    "Save",
                    style::quiet,
                    (!self.inputs[idx(p)].trim().is_empty()).then_some(Msg::Save(p))
                ),
                style::quiet_button(None, "Remove", style::quiet_danger, has_key.then_some(Msg::Remove(p))),
            ]
            .spacing(SPACE[1])
            .align_y(Center),
        ]
        .spacing(SPACE[1])
        .into()
    }

    fn view_fact_check(&self) -> Element<'_, Msg> {
        let has_key = matches!(self.google, Some(Ok(true)));
        let state = match &self.google {
            Some(Ok(true)) => "Key stored".to_string(),
            Some(Ok(false)) => "No key".to_string(),
            Some(Err(e)) => e.clone(),
            None => "…".to_string(),
        };
        let mut col = column![style::note("Fact checks use your provider's quality model and its web search."),]
            .spacing(SPACE[2]);
        if let Some(note) = self.defaults.as_ref().and_then(|d| no_web_search(d.provider)) {
            col = col.push(style::note(note));
        }
        col = col.push(
            row![
                text("Limit per fact check (USD)").size(SIZE_BODY),
                small_input("1.00", &self.fact_limit, Msg::FactLimit),
            ]
            .spacing(SPACE[1])
            .align_y(Center),
        );
        if parse_limit(&self.fact_limit).is_none() && !self.fact_limit.is_empty() {
            col = col.push(style::note("Enter an amount above 0."));
        }
        col = col.push(style::note(FACT_LIMIT_NOTE));
        col.push(style::heading("Google Fact Check Tools API key (optional)"))
            .push(style::note(
                "Free from Google Cloud. Adds published fact checks (Faktabaari, AFP and others) and makes checks \
                 more accurate.",
            ))
            .push(link("Open Google Cloud", GOOGLE_FACTCHECK_API))
            .push(style::note(state))
            .push(
                row![
                    text_input("Paste API key", &self.google_input)
                        .style(style::text_input)
                        .secure(true)
                        .on_input(Msg::GoogleInput)
                        .on_submit(Msg::SaveGoogle)
                        .size(SIZE_BODY)
                        .padding(SPACE[1]),
                    style::quiet_button(
                        None,
                        "Save",
                        style::quiet,
                        (!self.google_input.trim().is_empty()).then_some(Msg::SaveGoogle)
                    ),
                    style::quiet_button(None, "Remove", style::quiet_danger, has_key.then_some(Msg::RemoveGoogle)),
                ]
                .spacing(SPACE[1])
                .align_y(Center),
            )
            .into()
    }

    fn view_defaults(&self) -> Element<'_, Msg> {
        let Some(d) = &self.defaults else { return style::note("…").into() };
        let label = |s: &'static str| text(s).size(SIZE_BODY).width(120);
        let signed_in = matches!(self.chatgpt, ChatGpt::SignedIn(_));
        let connected = is_connected(d.provider, &self.status, signed_in, d.server);
        let mut col = column![
            style::note("Used by the ✨ AI button above every article list. Set once; change any time."),
            row![
                label("Provider"),
                pick_list(&OFFERED[..], Some(d.provider), Msg::SetProvider)
                    .style(style::pick_list)
                    .menu_style(style::menu)
                    .text_size(SIZE_BODY),
                style::note(if connected { "✓ connected" } else { "not connected" }),
            ]
            .spacing(SPACE[1])
            .align_y(Center),
        ]
        .spacing(SPACE[1]);
        if !connected && d.provider != Provider::OpenaiCompatible {
            col = col.push(
                row![
                    style::note(format!("{} isn't connected yet.", d.provider)),
                    style::quiet_button(None, "Connect it", style::quiet, Some(Msg::ConnectIt(d.provider))),
                ]
                .spacing(SPACE[1])
                .align_y(Center),
            );
        }
        if d.provider == Provider::Openai {
            let pay_with = Some(d.pay_with());
            col = col.push(
                row![
                    label("Pay with"),
                    column![
                        style::choice("My ChatGPT plan", PayWith::ChatGptPlan, pay_with, Msg::SetPayWith),
                        style::choice("API key", PayWith::ApiKey, pay_with, Msg::SetPayWith),
                        style::choice(
                            "ChatGPT plan, with API credit for the clickbait check",
                            PayWith::Split,
                            pay_with,
                            Msg::SetPayWith
                        ),
                    ]
                    .spacing(SPACE[0]),
                ]
                .spacing(SPACE[1]),
            );
            if d.pay_with() == PayWith::Split {
                col = col.push(style::note(SPLIT_NOTE));
            }
        }
        if d.provider == Provider::OpenaiCompatible {
            col = col.push(self.view_server_default(d));
        } else {
            let mut tiers = column![].spacing(SPACE[0]);
            for t in Tier::ALL {
                let name = match t {
                    Tier::Fast => "Fast",
                    Tier::Quality => "Quality",
                };
                tiers = tiers.push(style::choice(name, t, Some(d.tier), Msg::SetTier));
            }
            tiers = tiers.push(style::note(recommended(d.provider, d.tier).map_or("", |r| r.note)));
            col = col.push(
                row![
                    row![
                        text("Model").size(SIZE_BODY),
                        style::help(
                            "Fast models handle headlines, labels, people & places and related stories well and \
                             use the fewest tokens. Pick Quality when you mostly want research summaries."
                        ),
                    ]
                    .spacing(SPACE[0])
                    .width(120),
                    tiers
                ]
                .spacing(SPACE[1]),
            );
            let listed = self.models.as_ref().filter(|(p, _)| *p == d.provider).map(|(_, l)| l);
            let choices = listed.map(|l| l.choices.clone()).unwrap_or_default();
            col = col.push(
                row![
                    label("Or any model"),
                    model_picker(choices, d.model().as_deref(), Msg::PickModel),
                    style::quiet_button(Some(Icon::Refresh), "Refresh", style::quiet, Some(Msg::RefreshModels)),
                ]
                .spacing(SPACE[1])
                .align_y(Center),
            );
            if let Some(n) = listed.and_then(|l| l.note.as_deref()) {
                col = col.push(style::note(n));
            }
            if d.model.is_some() {
                col = col.push(style::note(format!("Using model {}", ai_setup::model_text(d))));
            }
        }
        col = col.push(
            row![
                label("Per quick run"),
                small_input("50", &self.max_articles, Msg::MaxArticles),
                text("newest articles, at most").size(SIZE_BODY),
                small_input("0.25", &self.max_cost, Msg::MaxCost),
                text("USD").size(SIZE_BODY),
            ]
            .spacing(SPACE[1])
            .align_y(Center),
        );
        let mut languages = column![].spacing(SPACE[0]);
        for w in WriteIn::ALL {
            languages = languages.push(style::choice(w.label(), w, Some(d.write_in), Msg::SetWriteIn));
        }
        col = col.push(
            row![
                row![
                    text("Write in").size(SIZE_BODY),
                    style::help(
                        "The language of written summaries, and of answers to your own questions in AI analysis, \
                         where you can choose another without changing this. \"Same as the articles\" is the language most of the \
                         articles are in. A question that asks for an answer in a certain language gets that one."
                    ),
                ]
                .spacing(SPACE[0])
                .width(120),
                languages
            ]
            .spacing(SPACE[1]),
        );
        // The Decisions API needs an OpenAI API key; other runs rewrite in one stage.
        if d.provider == Provider::Openai && d.pay_with() != PayWith::ChatGptPlan {
            let c = &d.clickbait;
            let mut check = row![
                label("Headlines"),
                style::check(c.enabled, "Check for clickbait first").on_toggle(Msg::SetClickbait),
                style::help(
                    "Before rewriting, a fast, cheap classifier (OpenAI Decisions API) rates how likely each \
                        headline is clickbait. Only headlines at or above the threshold are sent for a rewrite; \
                        the rest stay as they are. Ratings are remembered, so changing the threshold is free."
                ),
            ]
            .spacing(SPACE[1])
            .align_y(Center);
            if c.enabled {
                check = check.push(text("rewrite from").size(SIZE_BODY));
                check = check.push(small_input("70", &self.threshold, Msg::ClickbaitThreshold));
                check = check.push(text("% likely").size(SIZE_BODY));
            }
            col = col.push(check);
        }
        col.into()
    }

    /// Server and model pickers when the defaults use a self-hosted server.
    fn view_server_default<'a>(&'a self, d: &'a AiDefaults) -> Element<'a, Msg> {
        let label = |s: &'static str| text(s).size(SIZE_BODY).width(120);
        let servers = servers_setup::server_choices(self.servers.servers());
        if servers.is_empty() {
            return row![
                style::note("No server yet."),
                style::quiet_button(None, "Add one", style::quiet, Some(Msg::ShowTab(Tab::Servers))),
            ]
            .spacing(SPACE[1])
            .align_y(Center)
            .into();
        }
        let selected = servers.iter().find(|c| Some(c.id) == d.server).cloned();
        let mut col = column![
            row![
                label("Server"),
                pick_list(servers, selected, Msg::SetServer)
                    .style(style::pick_list)
                    .menu_style(style::menu)
                    .placeholder("Pick a server")
                    .text_size(SIZE_BODY),
            ]
            .spacing(SPACE[1])
            .align_y(Center),
        ]
        .spacing(SPACE[1]);
        if let Some(id) = d.server {
            col = col.push(
                row![
                    label("Model"),
                    model_picker(self.servers.choices(id).to_vec(), d.model.as_deref(), Msg::PickModel),
                    style::quiet_button(
                        Some(Icon::Refresh),
                        "Refresh",
                        style::quiet,
                        Some(Msg::Servers(servers_setup::Msg::Refresh(id)))
                    ),
                ]
                .spacing(SPACE[1])
                .align_y(Center),
            );
            if let Some(n) = self.servers.list_note(id) {
                col = col.push(style::note(n));
            }
        }
        col.into()
    }

    fn view_chatgpt(&self) -> Element<'_, Msg> {
        let mut col = column![style::intro(
            "With a ChatGPT Plus or Pro plan you can sign in instead of using an API key.",
            "With a ChatGPT Plus or Pro plan you can sign in instead of using an API key. Analysis runs then \
             count against your plan's usage, not API credit. You can set a weekly limit for Juttusihti in \
             ChatGPT's settings.",
        )]
        .spacing(SPACE[1]);
        col = col.push(match &self.chatgpt {
            ChatGpt::Unknown => Element::from(style::note("…")),
            ChatGpt::SignedOut => {
                row![style::main_button("Sign in with ChatGPT", Some(Msg::SignIn)), style::note("Not signed in"),]
                    .spacing(SPACE[2])
                    .align_y(Center)
                    .into()
            }
            ChatGpt::Starting => style::note("Starting sign-in…").into(),
            ChatGpt::Waiting { url, .. } => column![
                text("Finish signing in in your browser. Juttusihti is waiting for it to come back.")
                    .size(SIZE_SMALL)
                    .style(style::body),
                row![
                    style::quiet_button(None, "Copy sign-in link", style::quiet, Some(Msg::CopyLink)),
                    style::quiet_button(None, "Cancel", style::quiet, Some(Msg::CancelSignIn)),
                ]
                .spacing(SPACE[1]),
                style::note(format!(
                    "If no browser opened, paste the link into one: {}…",
                    url.chars().take(60).collect::<String>()
                )),
            ]
            .spacing(SPACE[1])
            .into(),
            ChatGpt::SignedIn(email) => row![
                text(format!("Signed in as {email}")).size(SIZE_SMALL).style(style::body),
                style::quiet_button(None, "Sign out", style::quiet, Some(Msg::SignOut)),
            ]
            .spacing(SPACE[2])
            .align_y(Center)
            .into(),
        });
        col.push(link("How ChatGPT plan usage in other apps works", CHATGPT_HELP)).into()
    }

    pub fn view(&self) -> Element<'_, Msg> {
        let mut col = column![style::title("AI setup")].spacing(SPACE[3]).padding(SPACE[4]).max_width(760);
        if let Some(m) = &self.message {
            col = col.push(style::message(m));
        }
        col = col.push(style::segmented(
            [
                (Tab::Use, "Default AI and limits"),
                (Tab::Connect, "Sign-in and API keys"),
                (Tab::Servers, "Your own servers"),
                (Tab::FactCheck, "Fact check settings"),
            ],
            self.tab,
            Msg::ShowTab,
        ));
        col = col.push(match self.tab {
            Tab::Use => self.view_defaults(),
            Tab::Connect => self.view_connect(),
            Tab::Servers => self.servers.view(self.defaults.as_ref()).map(Msg::Servers),
            Tab::FactCheck => self.view_fact_check(),
        });
        scrollable(col).into()
    }

    /// Each service as one folded row with its status; the open one shows its key box.
    fn view_connect(&self) -> Element<'_, Msg> {
        let signed_in = matches!(self.chatgpt, ChatGpt::SignedIn(_));
        let mut col = column![style::intro(
            "Keys stay in your system's secret store; nothing is sent until you start a run.",
            "Credentials are kept in your operating system's secret store, not in Juttusihti's database. \
             Nothing is sent to a provider until you start an analysis and agree to send its articles.",
        )]
        .spacing(SPACE[2]);
        for p in [Provider::Openai, Provider::Anthropic, Provider::Gemini, Provider::Mistral] {
            let is_open = self.open == Some(p);
            let head = button(
                row![
                    text(format!("{} {p}", if is_open { "▾" } else { "▸" })).size(SIZE_BODY).width(Fill),
                    style::note(service_status(p, &self.status, signed_in)),
                ]
                .align_y(Center),
            )
            .width(Fill)
            .padding(SPACE[1])
            .style(style::quiet)
            .on_press(Msg::ToggleService(p));
            let mut card = column![head].spacing(SPACE[2]);
            if is_open {
                card = card.push(self.view_service(p));
            }
            col = col.push(container(card).padding(SPACE[1]).width(Fill).style(style::card));
        }
        col.into()
    }

    /// The open service's sign-in or key box, its links, and the steps to get a key.
    fn view_service(&self, p: Provider) -> Element<'_, Msg> {
        let toggle = style::quiet_button(
            None,
            if self.steps_open { "▾ How do I get a key?" } else { "▸ How do I get a key?" },
            style::quiet,
            Some(Msg::ToggleSteps),
        );
        let col = match p {
            Provider::Openai => column![
                style::heading("Sign in with ChatGPT"),
                self.view_chatgpt(),
                style::heading("Or an OpenAI API key (billed per token)"),
                self.key_row(Provider::Openai, "Paste API key (sk-…)"),
                link("Create an OpenAI API key", OPENAI_KEYS),
            ],
            Provider::Anthropic => {
                let mut c = column![
                    self.key_row(Provider::Anthropic, "Paste API key (sk-ant-…)"),
                    row![link("Open Claude Console", CLAUDE_CONSOLE), link("Open API keys page", CLAUDE_KEYS)]
                        .spacing(SPACE[1]),
                    toggle,
                ];
                if self.steps_open {
                    c = c.push(steps(&[
                        "Open the Claude Console and sign in, or create an account. A Claude Pro or Max subscription \
                         does not include API use; the API is billed separately, so add credits under Billing first.",
                        "Open the API keys page and press “Create key”. Name it “Juttusihti”, choose a workspace \
                         (keys scoped to a workspace work without extra settings) and an expiry date.",
                        "Copy the key. It starts with “sk-ant-” and is shown only once.",
                        "Paste it above and press Save.",
                    ]));
                    c = c.push(style::note(
                        "Tip: you can also set a monthly spend limit for your organization in the Console.",
                    ));
                }
                c
            }
            Provider::Gemini => {
                let mut c = column![
                    container(
                        text(
                            "Privacy: on Gemini's free tier, Google may use what you send to improve its products, \
                             and human reviewers may read it. With billing set up for the key's project (paid tier), \
                             it does not. Set up billing in AI Studio before analyzing material you do not want \
                             reviewed.",
                        )
                        .size(SIZE_SMALL)
                        .style(style::body),
                    )
                    .padding(SPACE[2])
                    .style(style::card),
                    self.key_row(Provider::Gemini, "Paste API key"),
                    row![link("Open Google AI Studio", GEMINI_KEYS), link("Gemini API terms", GEMINI_TERMS)]
                        .spacing(SPACE[1]),
                    toggle,
                ];
                if self.steps_open {
                    c = c.push(steps(&[
                        "Open Google AI Studio and sign in with your Google account.",
                        "Press “Create API key”. Pick an existing Google Cloud project or let AI Studio create one.",
                        "Copy the key, paste it above and press Save.",
                    ]));
                }
                c
            }
            Provider::Mistral => {
                let mut c = column![
                    self.key_row(Provider::Mistral, "Paste API key"),
                    link("Open Mistral API keys", MISTRAL_KEYS),
                    toggle,
                ];
                if self.steps_open {
                    c = c.push(steps(&[
                        "Open Mistral's console and sign in, or create an account.",
                        "Open the API keys page and press “Create new key”. Copy the key; it is shown only once.",
                        "Paste it above and press Save.",
                    ]));
                    c = c.push(
                        container(text(MISTRAL_NOTE).size(SIZE_SMALL).style(style::body))
                            .padding(SPACE[2])
                            .style(style::card),
                    );
                }
                c
            }
            Provider::OpenaiCompatible => column![],
        };
        col.spacing(SPACE[2]).into()
    }
}

/// A pick list of models; `selected` is the model in use.
fn model_picker<'a>(choices: Vec<ModelChoice>, selected: Option<&str>, on: fn(ModelChoice) -> Msg) -> Element<'a, Msg> {
    let picked = choices.iter().find(|c| Some(c.id.as_str()) == selected).cloned();
    pick_list(choices, picked, on)
        .style(style::pick_list)
        .menu_style(style::menu)
        .placeholder("Pick a listed model")
        .text_size(SIZE_BODY)
        .into()
}

/// Why fact check is off for a provider without web search.
fn no_web_search(p: Provider) -> Option<&'static str> {
    match p {
        Provider::OpenaiCompatible => Some("Web search isn't available on a self-hosted server, so fact check is off."),
        _ => None,
    }
}

/// The ChatGPT plan's models as a pick list; the known OpenAI models if they can't be listed.
fn plan_listed(r: Result<Vec<String>, String>) -> Listed {
    match r {
        Ok(ids) => Listed {
            choices: ids.into_iter().map(|id| ModelChoice { id, tag: ModelTag::Priced }).collect(),
            note: None,
        },
        Err(e) => {
            let (ids, note) = model_lists::settle(Err(e), None);
            let today = jiff::ZonedDateTime::now().date();
            Listed {
                choices: model_lists::order(Provider::Openai, Billing::ChatGptPlan, ids, &Catalog::builtin(), today),
                note,
            }
        }
    }
}

fn steps<'a>(items: &[&'static str]) -> Element<'a, Msg> {
    let mut col = column![].spacing(SPACE[0]);
    for (i, s) in items.iter().enumerate() {
        col = col.push(
            row![
                text(format!("{}.", i + 1)).size(SIZE_SMALL).style(style::muted).width(20),
                text(*s).size(SIZE_SMALL).style(style::body)
            ]
            .spacing(SPACE[0]),
        );
    }
    col.into()
}

/// A quiet button that opens `url` in the browser.
fn link<'a>(label: &'static str, url: &'static str) -> Element<'a, Msg> {
    style::quiet_button(Some(Icon::External), label, style::quiet, Some(Msg::Open(url)))
}

/// A short number field.
fn small_input<'a>(placeholder: &'a str, value: &'a str, on: fn(String) -> Msg) -> Element<'a, Msg> {
    text_input(placeholder, value)
        .style(style::text_input)
        .on_input(on)
        .size(SIZE_BODY)
        .padding(SPACE[1])
        .width(70)
        .into()
}

/// Under the fact check limit: what the limit does when a check reaches it.
const FACT_LIMIT_NOTE: &str = concat!(
    "Each claim sets aside the most it could cost before it starts. If a check reaches the limit, ",
    "the remaining claims are marked Not checked; raise the limit to check more. ",
    "On a ChatGPT plan the plan's own usage limits apply instead.",
);

/// Switches the default provider to `p`. Leaving a self-hosted server clears the server, its
/// parallel-request setting and its billing; choosing servers picks the one chosen before, else
/// the first one.
/// Switches the default provider. Coming back to OpenAI while signed in with ChatGPT pays with the
/// plan again; other providers take an API key, which would otherwise stick.
fn switch_provider(d: &mut AiDefaults, p: Provider, servers: &[juttusihti_core::servers::Server], signed_in: bool) {
    if d.provider == Provider::OpenaiCompatible && p != d.provider {
        d.parallel_requests = AiDefaults::default().parallel_requests;
        d.server = None;
        d.billing = Billing::ApiKey;
    }
    if p == Provider::Openai && d.provider != Provider::Openai && signed_in {
        d.billing = Billing::ChatGptPlan;
    }
    d.provider = p;
    d.model = None;
    if p == Provider::OpenaiCompatible {
        match servers.iter().find(|s| Some(s.id) == d.server).or(servers.first()) {
            Some(s) => servers_setup::use_server(d, s),
            None => {
                d.server = None;
                d.parallel_requests = 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use juttusihti_core::store::Store;

    #[test]
    fn limit_note_explains_what_happens_at_the_limit() {
        assert!(FACT_LIMIT_NOTE.starts_with(
            "Each claim sets aside the most it could cost before it starts. If a check reaches the limit, the remaining"
        ));
        assert!(
            FACT_LIMIT_NOTE.ends_with(
                "raise the limit to check more. On a ChatGPT plan the plan's own usage limits apply instead."
            )
        );
    }

    #[test]
    fn limit_input_parses_dollars() {
        assert_eq!(parse_limit("1.00"), Some(1_000_000));
        assert_eq!(parse_limit(" $0,50 "), Some(500_000));
        assert_eq!(parse_limit("0"), None);
        assert_eq!(parse_limit("abc"), None);
        assert_eq!(parse_limit(""), None);
        assert_eq!(parse_limit("-1"), None);
    }

    #[test]
    fn leaving_a_server_clears_its_server_and_billing() {
        let spark = juttusihti_core::servers::Server {
            id: 3,
            name: "Spark".into(),
            base_url: "http://192.168.1.50:11434".into(),
            home: true,
        };
        let mut d = AiDefaults::default();
        switch_provider(&mut d, Provider::OpenaiCompatible, std::slice::from_ref(&spark), false);
        assert_eq!((d.server, d.billing, d.parallel_requests), (Some(3), Billing::OwnServer, 1));
        switch_provider(&mut d, Provider::Openai, &[spark], false);
        assert_eq!(d.server, None);
        assert_eq!(d.billing, Billing::ApiKey);
        assert_eq!(d.billing(), Billing::ApiKey);
        assert_eq!(d.parallel_requests, AiDefaults::default().parallel_requests);
    }

    #[test]
    fn only_servers_have_fact_check_off() {
        assert_eq!(no_web_search(Provider::Mistral), None);
        assert!(no_web_search(Provider::OpenaiCompatible).is_some());
    }

    #[test]
    fn back_to_openai_uses_the_chatgpt_plan_when_signed_in() {
        // After Mistral (API key only), OpenAI goes back to the subscription the user signed in with.
        let mut d = AiDefaults { provider: Provider::Mistral, billing: Billing::ApiKey, ..Default::default() };
        switch_provider(&mut d, Provider::Openai, &[], true);
        assert_eq!(d.billing(), Billing::ChatGptPlan);
        // Not signed in: the API key it was.
        let mut d = AiDefaults { provider: Provider::Mistral, billing: Billing::ApiKey, ..Default::default() };
        switch_provider(&mut d, Provider::Openai, &[], false);
        assert_eq!(d.billing(), Billing::ApiKey);
        // Also when leaving a home server.
        let mut d =
            AiDefaults { provider: Provider::OpenaiCompatible, billing: Billing::OwnServer, ..Default::default() };
        switch_provider(&mut d, Provider::Openai, &[], true);
        assert_eq!(d.billing(), Billing::ChatGptPlan);
        // Choosing OpenAI again keeps an API key picked on purpose.
        let mut d = AiDefaults { provider: Provider::Openai, billing: Billing::ApiKey, ..Default::default() };
        switch_provider(&mut d, Provider::Openai, &[], true);
        assert_eq!(d.billing(), Billing::ApiKey);
    }

    fn keys(v: &[(Provider, Result<bool, String>)]) -> Vec<(Provider, Result<bool, String>)> {
        v.to_vec()
    }

    #[test]
    fn openai_connected_by_plan_or_key() {
        let none = keys(&[(Provider::Openai, Ok(false))]);
        assert!(!is_connected(Provider::Openai, &none, false, None));
        assert!(is_connected(Provider::Openai, &none, true, None));
        assert!(is_connected(Provider::Openai, &keys(&[(Provider::Openai, Ok(true))]), false, None));
        assert_eq!(service_status(Provider::Openai, &none, true), "✓ Signed in with ChatGPT");
    }

    #[test]
    fn openai_shows_a_key_next_to_the_sign_in() {
        let key = keys(&[(Provider::Openai, Ok(true))]);
        assert_eq!(service_status(Provider::Openai, &key, true), "✓ Signed in with ChatGPT · ✓ API key saved");
        assert_eq!(service_status(Provider::Openai, &key, false), "✓ Key saved");
    }

    #[test]
    fn status_follows_saved_keys() {
        let k = keys(&[(Provider::Mistral, Ok(false))]);
        assert!(!is_connected(Provider::Mistral, &k, true, None));
        assert_eq!(service_status(Provider::Mistral, &k, false), "Set up");
        let k = keys(&[(Provider::Mistral, Ok(true))]);
        assert!(is_connected(Provider::Mistral, &k, false, None));
        assert_eq!(service_status(Provider::Mistral, &k, false), "✓ Key saved");
        assert_eq!(service_status(Provider::Gemini, &[], false), "…");
    }

    #[test]
    fn store_error_shows_on_the_row() {
        let k = keys(&[(Provider::Anthropic, Err("Secret store locked".into()))]);
        assert_eq!(service_status(Provider::Anthropic, &k, false), "Secret store locked");
        assert!(!is_connected(Provider::Anthropic, &k, false, None));
    }

    #[test]
    fn server_connected_when_picked() {
        assert!(!is_connected(Provider::OpenaiCompatible, &[], false, None));
        assert!(is_connected(Provider::OpenaiCompatible, &[], false, Some(3)));
    }

    #[tokio::test]
    async fn connect_it_opens_that_service() {
        let mut s = State::new(Db::new(Store::open_in_memory().unwrap()));
        assert_eq!(s.tab, Tab::Use);
        let _ = s.update(Msg::ConnectIt(Provider::Gemini));
        assert_eq!((s.tab, s.open, s.steps_open), (Tab::Connect, Some(Provider::Gemini), false));
        let _ = s.update(Msg::ToggleSteps);
        assert!(s.steps_open);
        let _ = s.update(Msg::ToggleService(Provider::Mistral));
        assert_eq!((s.open, s.steps_open), (Some(Provider::Mistral), false));
        let _ = s.update(Msg::ToggleService(Provider::Mistral));
        assert_eq!(s.open, None);
    }

    #[tokio::test]
    async fn connect_it_for_a_server_opens_own_servers() {
        let mut s = State::new(Db::new(Store::open_in_memory().unwrap()));
        let _ = s.update(Msg::ConnectIt(Provider::OpenaiCompatible));
        assert_eq!((s.tab, s.open), (Tab::Servers, None));
    }

    #[tokio::test]
    async fn saving_a_key_stays_on_connect() {
        let mut s = State::new(Db::new(Store::open_in_memory().unwrap()));
        let _ = s.update(Msg::ConnectIt(Provider::Mistral));
        let _ = s.update(Msg::Done(Ok("Key saved".into())));
        assert_eq!((s.tab, s.open), (Tab::Connect, Some(Provider::Mistral)));
    }

    #[test]
    fn split_note_points_to_connect() {
        assert!(SPLIT_NOTE.contains("under “Sign-in and API keys”"));
        assert!(!SPLIT_NOTE.contains("below"));
    }

    #[tokio::test]
    async fn reopening_starts_on_use() {
        let mut s = State::new(Db::new(Store::open_in_memory().unwrap()));
        let _ = s.update(Msg::ConnectIt(Provider::Anthropic));
        let _ = s.update(Msg::ToggleSteps);
        let _ = s.open();
        assert_eq!((s.tab, s.open, s.steps_open), (Tab::Use, None, false));
    }

    #[tokio::test]
    async fn the_language_of_summaries_and_answers_is_a_default() {
        let mut s = State::new(Db::new(Store::open_in_memory().unwrap()));
        s.defaults = Some(AiDefaults::default());
        let _ = s.update(Msg::SetWriteIn(WriteIn::English));
        assert_eq!(s.defaults, Some(AiDefaults { write_in: WriteIn::English, ..Default::default() }));
        let _ = s.view();
    }

    #[tokio::test]
    async fn every_tab_draws() {
        let mut s = State::new(Db::new(Store::open_in_memory().unwrap()));
        s.defaults = Some(AiDefaults::default());
        for t in [Tab::Use, Tab::Connect, Tab::Servers, Tab::FactCheck] {
            let _ = s.update(Msg::ShowTab(t));
            let _ = s.view();
        }
        for p in [Provider::Openai, Provider::Anthropic, Provider::Gemini, Provider::Mistral] {
            let _ = s.update(Msg::ConnectIt(p));
            let _ = s.update(Msg::ToggleSteps);
            let _ = s.view_service(p);
        }
    }

    #[tokio::test]
    async fn saved_limit_updates_the_store() {
        let db = Db::new(Store::open_in_memory().unwrap());
        assert_eq!(load_limit(&db).await.unwrap(), 1_000_000);
        save_limit(&db, parse_limit("2.50").unwrap()).await.unwrap();
        assert_eq!(load_limit(&db).await.unwrap(), 2_500_000);
    }
}
