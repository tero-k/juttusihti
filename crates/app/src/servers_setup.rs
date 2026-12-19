//! AI setup's "Your own servers (OpenAI-compatible)" section: add, edit, test and
//! remove servers, and pick a model from each.

use std::collections::BTreeMap;

use iced::widget::{column, container, pick_list, row, text, text_input};
use iced::{Center, Element, Task as Cmd};
use juttusihti_ai::{AiError, Client, Endpoint, RetryPolicy, server_address};
use juttusihti_core::ai_defaults::AiDefaults;
use juttusihti_core::pricing::{Billing, Catalog, Provider};
use juttusihti_core::servers::{ModelList, Server, ServerId};

use crate::db::Db;
use crate::icons::Icon;
use crate::model_lists::{self, Listed, ModelChoice};
use crate::secrets;
use crate::style::{self, SEMIBOLD, SIZE_BODY, SPACE};

pub const SERVERS_HELP: &str = "Works with Ollama, llama.cpp server, vLLM and other servers offering an \
     OpenAI-compatible API. Enter the server's address, e.g. http://192.168.1.50:11434 or \
     http://spark.local:8000. Bigger models give better results.";

/// The Test connection result in plain words: the models found, or what went wrong.
pub fn connection_message(base_url: &str, r: Result<usize, &AiError>) -> Result<String, String> {
    match r {
        Ok(0) => Err("The server is running but has no models loaded.".into()),
        Ok(n) => Ok(format!("Connected. {n} models available.")),
        Err(e @ (AiError::NotSent(_) | AiError::Unknown(_))) => {
            Err(server_address::unreachable_message(base_url, e).unwrap_or_else(|| e.to_string()))
        }
        Err(AiError::Status { status: 401 | 403, .. }) => Err("The server wants a key (or a different one).".into()),
        Err(AiError::Status { status: 404, .. } | AiError::Malformed(_)) => {
            Err("No OpenAI-compatible API at this address. Check the port and path.".into())
        }
        Err(AiError::Status { status, message }) => Err(format!("The server answered {status}: {message}")),
        Err(e) => Err(e.to_string()),
    }
}

/// Makes `s` the default: its models are free on a home address, and one request at a
/// time suits a single local machine.
pub fn use_server(d: &mut AiDefaults, s: &Server) {
    d.provider = Provider::OpenaiCompatible;
    d.server = Some(s.id);
    d.billing = if s.home { Billing::OwnServer } else { Billing::ApiKey };
    d.parallel_requests = 1;
    d.model = None;
}

/// Applies a model chosen in server `id`'s row: it becomes the default model only when that
/// server is the default. Returns whether the defaults changed.
pub fn pick_for_default(d: &mut AiDefaults, id: ServerId, model: String) -> bool {
    if d.provider != Provider::OpenaiCompatible || d.server != Some(id) {
        return false;
    }
    d.model = Some(model);
    true
}

/// Clears a removed server from the defaults. Only when it was the default in use does
/// the provider fall back (to OpenAI here; the caller detects a better one), with a note.
pub fn forget_server(d: &mut AiDefaults, removed: &Server) -> Option<String> {
    if d.server != Some(removed.id) {
        return None;
    }
    d.server = None;
    if d.provider != Provider::OpenaiCompatible {
        return None;
    }
    let fallback = AiDefaults::default();
    d.provider = fallback.provider;
    d.billing = fallback.billing;
    d.model = None;
    d.parallel_requests = fallback.parallel_requests;
    Some(format!("{} was your default; pick another provider.", removed.name))
}

/// A server in a pick list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerChoice {
    pub id: ServerId,
    pub name: String,
}

impl std::fmt::Display for ServerChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.name)
    }
}

pub fn server_choices(servers: &[Server]) -> Vec<ServerChoice> {
    servers.iter().map(|s| ServerChoice { id: s.id, name: s.name.clone() }).collect()
}

/// What the defaults need to follow.
#[derive(Debug, Clone)]
pub enum Event {
    /// Make the server the default, with this model if one was picked.
    Use(Server, Option<String>),
    /// A model was chosen in a server's row: it becomes the default model only when that
    /// server is the default ([`pick_for_default`]); otherwise the row is just for browsing.
    Picked(ServerId, String),
    Saved(Server),
    Removed(Server),
}

/// A connection test that reached the server: whether it is at a home address, and the
/// models it lists.
#[derive(Debug, Clone)]
pub struct Probe {
    home: bool,
    models: Vec<String>,
}

#[derive(Debug, Clone)]
pub enum Msg {
    Loaded(Result<Vec<Server>, String>),
    Models(ServerId, Result<Listed, String>),
    Refresh(ServerId),
    Pick(ServerId, ModelChoice),
    UseAsDefault(ServerId),
    /// 0 tests the form.
    Test(ServerId),
    Tested(ServerId, Result<Probe, String>),
    Add,
    Edit(ServerId),
    HasKey(Result<bool, String>),
    Name(String),
    Address(String),
    Key(String),
    Save,
    Saved(Result<Server, String>),
    Cancel,
    RemoveKey,
    KeyRemoved(Result<(), String>),
    ListSaved(Result<(), String>),
    Remove(ServerId),
    Removed(Result<Server, String>),
}

#[derive(Default)]
struct Form {
    /// 0 for a new server.
    id: ServerId,
    name: String,
    address: String,
    key: String,
    has_key: bool,
    busy: bool,
    result: Option<Result<String, String>>,
}

pub struct State {
    db: Db,
    servers: Vec<Server>,
    models: BTreeMap<ServerId, Listed>,
    tests: BTreeMap<ServerId, Result<String, String>>,
    /// The model last chosen in a non-default server's row, shown there while browsing.
    browsed: BTreeMap<ServerId, String>,
    form: Option<Form>,
    message: Option<Result<String, String>>,
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    tokio::task::spawn_blocking(f).await.expect("secret store task panicked")
}

/// Checks the address and asks the server for its models.
async fn probe(address: String, key: Option<String>) -> Result<Probe, String> {
    let base_url = server_address::normalize(&address).map_err(|e| e.to_string())?;
    let reach = server_address::check(&base_url).await.map_err(|e| e.to_string())?;
    let endpoint = Endpoint::server(base_url.clone(), key, reach.home);
    let client =
        Client::new(endpoint, RetryPolicy::for_provider(Provider::OpenaiCompatible)).map_err(|e| e.to_string())?;
    let r = client.list_models().await;
    connection_message(&base_url, r.as_ref().map(Vec::len))?;
    let models = r.map(|m| m.into_iter().map(|m| m.id).collect()).unwrap_or_default();
    Ok(Probe { home: reach.home, models })
}

async fn save(db: Db, id: ServerId, name: String, address: String, key: String) -> Result<Server, String> {
    let name = name.trim().to_string();
    if name.is_empty() {
        return Err("Give the server a name, e.g. Spark.".into());
    }
    let base_url = server_address::normalize(&address).map_err(|e| e.to_string())?;
    let reach = server_address::check(&base_url).await.map_err(|e| e.to_string())?;
    let list_key = model_lists::cache_key(Provider::OpenaiCompatible, Some(id));
    let server = db
        .call(move |s| -> juttusihti_core::Result<Server> {
            // A new address may be a different machine: its cached model list is no longer right.
            let moved = id != 0 && s.servers()?.iter().any(|old| old.id == id && old.base_url != base_url);
            if moved {
                s.remove_model_list(&list_key)?;
            }
            s.save_server(Server { id, name, base_url, home: reach.home })
        })
        .await?;
    if !key.trim().is_empty() {
        let id = server.id;
        blocking(move || secrets::set_server_key(id, &key)).await?;
    }
    Ok(server)
}

async fn remove(db: Db, server: Server) -> Result<Server, String> {
    let id = server.id;
    // The record first, so a failure never leaves a server without its key.
    remove_record(&db, id).await?;
    blocking(move || secrets::delete_server_key(id)).await?;
    Ok(server)
}

/// Removes the server's record and its cached model list.
async fn remove_record(db: &Db, id: ServerId) -> Result<(), String> {
    let key = model_lists::cache_key(Provider::OpenaiCompatible, Some(id));
    db.call(move |s| -> juttusihti_core::Result<()> {
        s.remove_server(id)?;
        s.remove_model_list(&key)
    })
    .await
}

impl State {
    pub fn new(db: Db) -> Self {
        Self {
            db,
            servers: Vec::new(),
            models: BTreeMap::new(),
            tests: BTreeMap::new(),
            browsed: BTreeMap::new(),
            form: None,
            message: None,
        }
    }

    pub fn load(&self) -> Cmd<Msg> {
        let db = self.db.clone();
        Cmd::perform(async move { db.call(|s| s.servers()).await }, Msg::Loaded)
    }

    pub fn set_message(&mut self, m: Result<String, String>) {
        self.message = Some(m);
    }

    pub fn servers(&self) -> &[Server] {
        &self.servers
    }

    /// The models of a server, once listed.
    pub fn choices(&self, id: ServerId) -> &[ModelChoice] {
        self.models.get(&id).map_or(&[], |l| &l.choices)
    }

    /// Why a server's list may be out of date.
    pub fn list_note(&self, id: ServerId) -> Option<&str> {
        self.models.get(&id).and_then(|l| l.note.as_deref())
    }

    pub fn fetch(&self, id: ServerId, force: bool) -> Cmd<Msg> {
        let db = self.db.clone();
        Cmd::perform(
            async move { model_lists::models_for(&db, Provider::OpenaiCompatible, Some(id), force).await },
            move |r| Msg::Models(id, r),
        )
    }

    fn server(&self, id: ServerId) -> Option<&Server> {
        self.servers.iter().find(|s| s.id == id)
    }

    pub fn update(&mut self, msg: Msg) -> (Cmd<Msg>, Option<Event>) {
        let cmd = match msg {
            Msg::Loaded(Ok(list)) => {
                self.servers = list;
                self.models.retain(|id, _| self.servers.iter().any(|s| s.id == *id));
                Cmd::batch(self.servers.iter().map(|s| self.fetch(s.id, false)).collect::<Vec<_>>())
            }
            Msg::Loaded(Err(e)) => {
                self.message = Some(Err(e));
                Cmd::none()
            }
            Msg::Models(id, Ok(l)) => {
                self.models.insert(id, l);
                Cmd::none()
            }
            Msg::Models(id, Err(e)) => {
                self.tests.insert(id, Err(e));
                Cmd::none()
            }
            Msg::Refresh(id) => self.fetch(id, true),
            Msg::Pick(id, choice) => {
                if self.server(id).is_none() {
                    return (Cmd::none(), None);
                }
                self.browsed.insert(id, choice.id.clone());
                return (Cmd::none(), Some(Event::Picked(id, choice.id)));
            }
            Msg::UseAsDefault(id) => return (Cmd::none(), self.server(id).map(|s| Event::Use(s.clone(), None))),
            Msg::Test(0) => {
                let Some(f) = self.form.as_mut() else { return (Cmd::none(), None) };
                f.busy = true;
                f.result = None;
                let (address, typed, id) = (f.address.clone(), f.key.trim().to_string(), f.id);
                Cmd::perform(
                    async move {
                        // A key typed in the form wins; otherwise the one stored for the server.
                        let key = match (typed.is_empty(), id) {
                            (false, _) => Some(typed),
                            (true, 0) => None,
                            (true, id) => blocking(move || secrets::get_server_key(id)).await?,
                        };
                        probe(address, key).await
                    },
                    |r| Msg::Tested(0, r),
                )
            }
            Msg::Test(id) => {
                let Some(address) = self.server(id).map(|s| s.base_url.clone()) else { return (Cmd::none(), None) };
                self.tests.remove(&id);
                Cmd::perform(
                    async move {
                        let key = blocking(move || secrets::get_server_key(id)).await?;
                        probe(address, key).await
                    },
                    move |r| Msg::Tested(id, r),
                )
            }
            Msg::Tested(0, r) => {
                if let Some(f) = self.form.as_mut() {
                    f.busy = false;
                    f.result = Some(r.map(|p| connected(&p)));
                }
                Cmd::none()
            }
            Msg::Tested(id, r) => {
                let save = match &r {
                    Ok(p) => {
                        let billing = if p.home { Billing::OwnServer } else { Billing::ApiKey };
                        let today = jiff::ZonedDateTime::now().date();
                        let choices = model_lists::order(
                            Provider::OpenaiCompatible,
                            billing,
                            p.models.clone(),
                            &Catalog::builtin(),
                            today,
                        );
                        self.models.insert(id, Listed { choices, note: None });
                        let (db, key) = (self.db.clone(), model_lists::cache_key(Provider::OpenaiCompatible, Some(id)));
                        let list = ModelList { fetched_at: jiff::Timestamp::now(), models: p.models.clone() };
                        Cmd::perform(
                            async move { db.call(move |s| s.set_model_list(&key, &list)).await },
                            Msg::ListSaved,
                        )
                    }
                    Err(_) => Cmd::none(),
                };
                self.tests.insert(id, r.map(|p| connected(&p)));
                save
            }
            Msg::Add => {
                self.form = Some(Form::default());
                Cmd::none()
            }
            Msg::Edit(id) => {
                let Some(s) = self.server(id) else { return (Cmd::none(), None) };
                self.form = Some(Form { id, name: s.name.clone(), address: s.base_url.clone(), ..Default::default() });
                Cmd::perform(blocking(move || secrets::get_server_key(id).map(|k| k.is_some())), Msg::HasKey)
            }
            Msg::HasKey(r) => {
                if let Some(f) = self.form.as_mut() {
                    match r {
                        Ok(has) => f.has_key = has,
                        Err(e) => f.result = Some(Err(e)),
                    }
                }
                Cmd::none()
            }
            Msg::Name(v) => self.edit(|f| f.name = v),
            Msg::Address(v) => self.edit(|f| f.address = v),
            Msg::Key(v) => self.edit(|f| f.key = v),
            Msg::Save => {
                let Some(f) = self.form.as_mut() else { return (Cmd::none(), None) };
                f.busy = true;
                f.result = None;
                let args = (self.db.clone(), f.id, f.name.clone(), f.address.clone(), std::mem::take(&mut f.key));
                Cmd::perform(save(args.0, args.1, args.2, args.3, args.4), Msg::Saved)
            }
            Msg::Saved(Ok(s)) => {
                self.form = None;
                self.message = Some(Ok(format!("Saved {}.", s.name)));
                let fetch = self.fetch(s.id, true);
                return (Cmd::batch([self.load(), fetch]), Some(Event::Saved(s)));
            }
            Msg::Saved(Err(e)) => self.edit(|f| {
                f.busy = false;
                f.result = Some(Err(e));
            }),
            Msg::Cancel => {
                self.form = None;
                Cmd::none()
            }
            Msg::RemoveKey => {
                let Some(f) = self.form.as_mut() else { return (Cmd::none(), None) };
                let id = f.id;
                Cmd::perform(blocking(move || secrets::delete_server_key(id)), Msg::KeyRemoved)
            }
            Msg::KeyRemoved(r) => {
                match r {
                    Ok(()) => {
                        if let Some(f) = self.form.as_mut() {
                            f.has_key = false;
                        }
                    }
                    Err(e) => self.message = Some(Err(e)),
                }
                Cmd::none()
            }
            Msg::ListSaved(r) => {
                if let Err(e) = r {
                    self.message = Some(Err(e));
                }
                Cmd::none()
            }
            Msg::Remove(id) => {
                let Some(s) = self.server(id).cloned() else { return (Cmd::none(), None) };
                Cmd::perform(remove(self.db.clone(), s), Msg::Removed)
            }
            Msg::Removed(Ok(s)) => {
                self.message = Some(Ok(format!("Removed {}.", s.name)));
                self.models.remove(&s.id);
                self.tests.remove(&s.id);
                self.browsed.remove(&s.id);
                if self.form.as_ref().is_some_and(|f| f.id == s.id) {
                    self.form = None;
                }
                return (self.load(), Some(Event::Removed(s)));
            }
            Msg::Removed(Err(e)) => {
                self.message = Some(Err(e));
                Cmd::none()
            }
        };
        (cmd, None)
    }

    fn edit(&mut self, f: impl FnOnce(&mut Form)) -> Cmd<Msg> {
        if let Some(form) = self.form.as_mut() {
            f(form);
        }
        Cmd::none()
    }

    /// The section; `d` marks the default server and its model.
    pub fn view<'a>(&'a self, d: Option<&'a AiDefaults>) -> Element<'a, Msg> {
        let mut col =
            column![style::title("Your own servers (OpenAI-compatible)"), style::note(SERVERS_HELP)].spacing(SPACE[2]);
        if let Some(m) = &self.message {
            col = col.push(style::message(m));
        }
        let default = d.filter(|d| d.provider == Provider::OpenaiCompatible);
        for s in &self.servers {
            let is_default = default.is_some_and(|d| d.server == Some(s.id));
            let model = match is_default {
                true => default.and_then(|d| d.model.as_deref()),
                false => self.browsed.get(&s.id).map(String::as_str),
            };
            if self.form.as_ref().is_some_and(|f| f.id == s.id) {
                continue;
            }
            col = col.push(self.view_server(s, is_default, model));
        }
        col.push(match &self.form {
            Some(f) => self.view_form(f),
            None => style::quiet_button(None, "Add server", style::quiet, Some(Msg::Add)),
        })
        .into()
    }

    fn view_server<'a>(&'a self, s: &'a Server, is_default: bool, model: Option<&str>) -> Element<'a, Msg> {
        let id = s.id;
        let choices = self.choices(id).to_vec();
        let selected = choices.iter().find(|c| Some(c.id.as_str()) == model).cloned();
        let mut col = column![
            row![
                text(&s.name).size(SIZE_BODY).font(SEMIBOLD),
                style::note(&s.base_url),
                style::note(if s.home { "home network, free" } else { "over the internet" }),
            ]
            .spacing(SPACE[1])
            .align_y(Center),
            row![
                style::quiet_button(None, "Test connection", style::quiet, Some(Msg::Test(id))),
                style::quiet_button(Some(Icon::Edit), "Edit", style::quiet, Some(Msg::Edit(id))),
                style::quiet_button(None, "Remove", style::quiet_danger, Some(Msg::Remove(id))),
                if is_default {
                    style::note("Your default").into()
                } else {
                    style::quiet_button(None, "Use as default", style::quiet, Some(Msg::UseAsDefault(id)))
                },
            ]
            .spacing(SPACE[1])
            .align_y(Center),
            row![
                pick_list(choices, selected, move |c| Msg::Pick(id, c))
                    .style(style::pick_list)
                    .menu_style(style::menu)
                    .placeholder("Pick a model to use")
                    .text_size(SIZE_BODY),
                style::quiet_button(Some(Icon::Refresh), "Refresh", style::quiet, Some(Msg::Refresh(id))),
            ]
            .spacing(SPACE[1])
            .align_y(Center),
        ]
        .spacing(SPACE[1]);
        if let Some(n) = self.list_note(id) {
            col = col.push(style::note(n));
        }
        if let Some(t) = self.tests.get(&id) {
            col = col.push(style::message(t));
        }
        container(col).padding(SPACE[2]).style(style::card).into()
    }

    fn view_form<'a>(&'a self, f: &'a Form) -> Element<'a, Msg> {
        let field = |placeholder: &'a str, value: &'a str, on: fn(String) -> Msg| {
            text_input(placeholder, value).style(style::text_input).on_input(on).size(SIZE_BODY).padding(SPACE[1])
        };
        let key_hint = if f.has_key { "Key stored; paste a new one to replace it" } else { "Key (optional)" };
        let mut buttons = row![
            style::quiet_button(None, "Test connection", style::quiet, (!f.busy).then_some(Msg::Test(0))),
            style::main_button("Save", (!f.busy).then_some(Msg::Save)),
            style::quiet_button(None, "Cancel", style::quiet, Some(Msg::Cancel)),
        ]
        .spacing(SPACE[1])
        .align_y(Center);
        if f.has_key {
            buttons = buttons.push(style::quiet_button(None, "Remove key", style::quiet_danger, Some(Msg::RemoveKey)));
        }
        let mut col = column![
            style::heading(if f.id == 0 { "Add a server" } else { "Edit server" }),
            field("Name, e.g. Spark", &f.name, Msg::Name),
            field("Address, e.g. http://192.168.1.50:11434", &f.address, Msg::Address).on_submit(Msg::Test(0)),
            field(key_hint, &f.key, Msg::Key).secure(true),
            buttons,
        ]
        .spacing(SPACE[1]);
        if f.busy {
            col = col.push(style::note("Working…"));
        }
        if let Some(r) = &f.result {
            col = col.push(style::message(r));
        }
        container(col).padding(SPACE[2]).style(style::card).into()
    }
}

fn connected(p: &Probe) -> String {
    format!("Connected. {} models available.", p.models.len())
}

#[cfg(test)]
mod tests {
    use juttusihti_core::pricing::{Billing, Provider};

    use super::*;

    const BASE: &str = "http://192.168.1.50:11434";
    const NOTHING: &str =
        "Nothing answered at 192.168.1.50:11434. Is the server running and reachable from this computer?";

    fn status(status: u16) -> AiError {
        AiError::Status { status, message: "x".into() }
    }

    #[test]
    fn connection_errors_map_to_plain_messages() {
        assert_eq!(connection_message(BASE, Err(&AiError::NotSent("connection refused".into()))), Err(NOTHING.into()));
        assert_eq!(connection_message(BASE, Err(&AiError::Unknown("timed out".into()))), Err(NOTHING.into()));
        let key = Err("The server wants a key (or a different one).".to_string());
        assert_eq!(connection_message(BASE, Err(&status(401))), key);
        assert_eq!(connection_message(BASE, Err(&status(403))), key);
        assert_eq!(
            connection_message(BASE, Err(&status(404))),
            Err("No OpenAI-compatible API at this address. Check the port and path.".into())
        );
        assert_eq!(connection_message(BASE, Ok(0)), Err("The server is running but has no models loaded.".into()));
        assert_eq!(connection_message(BASE, Ok(3)), Ok("Connected. 3 models available.".into()));
    }

    fn server(id: u32, home: bool) -> Server {
        Server { id, name: "Spark".into(), base_url: BASE.into(), home }
    }

    #[test]
    fn choosing_a_server_sets_provider_billing_and_one_request() {
        let mut d = AiDefaults { model: Some("gpt-6-luna".into()), parallel_requests: 4, ..Default::default() };
        use_server(&mut d, &server(2, true));
        assert_eq!(
            (d.provider, d.server, d.billing, d.parallel_requests, d.model.as_deref()),
            (Provider::OpenaiCompatible, Some(2), Billing::OwnServer, 1, None)
        );
        use_server(&mut d, &server(3, false));
        assert_eq!((d.server, d.billing), (Some(3), Billing::ApiKey));
    }

    #[test]
    fn removing_default_server_clears_it() {
        let mut d = AiDefaults::default();
        use_server(&mut d, &server(2, true));
        d.model = Some("qwen3:14b".into());
        assert_eq!(forget_server(&mut d, &server(5, true)), None, "another server leaves the default alone");
        assert_eq!(d.server, Some(2));
        assert_eq!(
            forget_server(&mut d, &server(2, true)),
            Some("Spark was your default; pick another provider.".into())
        );
        assert_eq!(d.server, None);
        assert_ne!(d.provider, Provider::OpenaiCompatible);
        assert_eq!(d.model, None);
        assert_eq!(d.billing, Billing::ApiKey);
    }

    #[test]
    fn removing_a_server_left_behind_keeps_the_chosen_provider() {
        let mut d = AiDefaults::default();
        use_server(&mut d, &server(2, true));
        d.provider = Provider::Anthropic;
        d.model = Some("claude-haiku-5-5".into());
        assert_eq!(forget_server(&mut d, &server(2, true)), None, "no note: the server was not in use");
        assert_eq!((d.provider, d.server, d.model.as_deref()), (Provider::Anthropic, None, Some("claude-haiku-5-5")));
    }

    #[test]
    fn a_row_picker_sets_the_model_only_for_the_default_server() {
        let mut st = State::new(Db::new(juttusihti_core::store::Store::open_in_memory().unwrap()));
        st.servers = vec![server(2, true), server(3, true)];
        let choice = |id: &str| ModelChoice { id: id.into(), tag: crate::model_lists::ModelTag::Free };
        let mut d = AiDefaults::default();
        use_server(&mut d, &server(2, true));
        d.model = Some("qwen3:14b".into());

        // Browsing another server's models changes nothing in the defaults.
        let (_, event) = st.update(Msg::Pick(3, choice("llama3.2:latest")));
        let Some(Event::Picked(id, model)) = event else { panic!("expected Picked") };
        assert!(!pick_for_default(&mut d, id, model));
        assert_eq!((d.server, d.model.as_deref()), (Some(2), Some("qwen3:14b")));
        assert_eq!(st.browsed.get(&3).map(String::as_str), Some("llama3.2:latest"));

        // On the default server's row it sets the default model.
        let (_, event) = st.update(Msg::Pick(2, choice("gemma3:27b")));
        let Some(Event::Picked(id, model)) = event else { panic!("expected Picked") };
        assert!(pick_for_default(&mut d, id, model));
        assert_eq!((d.server, d.model.as_deref()), (Some(2), Some("gemma3:27b")));
    }

    #[tokio::test]
    async fn a_new_address_drops_the_cached_model_list() {
        let db = Db::new(juttusihti_core::store::Store::open_in_memory().unwrap());
        let s = db.call(|s| s.save_server(Server { id: 0, ..server(0, true) })).await.unwrap();
        let key = model_lists::cache_key(Provider::OpenaiCompatible, Some(s.id));
        let list = ModelList { fetched_at: jiff::Timestamp::from_second(5).unwrap(), models: vec!["m".into()] };
        let cached = |db: &Db| {
            let (db, key) = (db.clone(), key.clone());
            async move { db.call(move |st| st.model_list(&key)).await.unwrap() }
        };
        let (k, l) = (key.clone(), list.clone());
        db.call(move |st| st.set_model_list(&k, &l)).await.unwrap();
        // Renaming keeps the list; no key is typed, so the secret store is not touched.
        save(db.clone(), s.id, "Box".into(), BASE.into(), String::new()).await.unwrap();
        assert_eq!(cached(&db).await, Some(list));
        save(db.clone(), s.id, "Box".into(), "http://192.168.1.60:11434".into(), String::new()).await.unwrap();
        assert_eq!(cached(&db).await, None);
    }

    #[tokio::test]
    async fn removal_deletes_the_record_and_its_cached_list() {
        let db = Db::new(juttusihti_core::store::Store::open_in_memory().unwrap());
        let s = db.call(|s| s.save_server(Server { id: 0, ..server(0, true) })).await.unwrap();
        let key = model_lists::cache_key(Provider::OpenaiCompatible, Some(s.id));
        let list = ModelList { fetched_at: jiff::Timestamp::from_second(5).unwrap(), models: vec!["m".into()] };
        let k = key.clone();
        db.call(move |st| st.set_model_list(&k, &list)).await.unwrap();
        // Only the record and list: the test must not touch the real secret store.
        remove_record(&db, s.id).await.unwrap();
        let (servers, cached) = db
            .call(move |st| -> juttusihti_core::Result<_> { Ok((st.servers()?, st.model_list(&key)?)) })
            .await
            .unwrap();
        assert!(servers.is_empty());
        assert_eq!(cached, None);
    }
}
