//! Quick AI: analyze the article list being viewed with one click. The
//! provider, model and limits come from the AI defaults; the estimate is
//! computed locally while the panel is open; the send button names the
//! provider and is the user's consent for that run.

use std::collections::BTreeSet;

use iced::widget::{button, checkbox, column, container, row, text, tooltip};
use iced::{Center, Element, Fill, Task as Cmd};
use juttusihti_ai::{Control, Progress};
use juttusihti_core::ai_defaults::{AiDefaults, task_hint};
use juttusihti_core::analysis::{AnalysisConfig, Task};
use juttusihti_core::estimate::{Estimate, unknown_price_note};
use juttusihti_core::pricing::{Billing, Catalog, Provider};
use juttusihti_core::search::SearchQuery;

use crate::ai_run::{RunEvent, cost_text, outcome_text, places_note, run_session, thousands};
use crate::ai_setup;
use crate::db::Db;
use crate::icons::{Icon, icon};
use crate::research::{Counted, count_now, local_today, nothing_to_send, plural, send_label, sends_text};
use crate::style::{self, SIZE_BODY, SIZE_SMALL, SPACE};

/// Tasks offered in the panel; relevance needs a topic and lives on the AI
/// analysis page.
const QUICK_TASKS: [Task; 5] = [Task::Headlines, Task::Labels, Task::Related, Task::Entities, Task::Summary];

/// The defaults in effect and whether their credentials are set up.
/// The defaults, whether their credentials are set up, and the chosen server's name.
type Setup = Box<(AiDefaults, Result<(), String>, Option<String>, bool)>;

#[derive(Debug, Clone)]
pub enum Msg {
    /// What this opening of the panel found.
    Loaded(u64, Result<Setup, String>),
    ToggleTask(Task, bool),
    Estimated(u64, Result<Box<Counted>, String>),
    Start,
    Saved(Result<i64, String>),
    Run(RunEvent),
    Pause,
    Cancel,
    Close,
    /// Handled by the app: open the AI setup screen.
    OpenSetup,
    /// Handled by the app: open Check AI findings for a session.
    Review(i64),
}

struct Running {
    session: i64,
    control: Control,
    stage: String,
    done: usize,
    total: usize,
    tokens: u64,
    cost: Option<u64>,
    billing: Billing,
}

pub struct State {
    db: Db,
    catalog: Catalog,
    pub open: bool,
    scope: SearchQuery,
    scope_label: String,
    defaults: Option<AiDefaults>,
    ready: Option<Result<(), String>>,
    server_name: Option<String>,
    /// Whether place lookups on Wikidata are switched on.
    place_lookups: bool,
    tasks: BTreeSet<Task>,
    /// Counts the times the panel was opened; the defaults read for an older one are ignored.
    loads: u64,
    generation: u64,
    /// What a press of the button sends; none while it is being counted.
    estimate: Option<Counted>,
    /// A press being saved, to be run next.
    starting: Option<(AnalysisConfig, Estimate)>,
    run: Option<Running>,
    /// Outcome of the last run (or an error), and its session.
    result: Option<(Result<String, String>, Option<i64>)>,
    /// A run finished while the popover was closed and the app has not shown its result yet.
    finished_unseen: bool,
}

impl State {
    pub fn new(db: Db) -> Self {
        Self {
            db,
            catalog: Catalog::builtin(),
            open: false,
            scope: SearchQuery::default(),
            scope_label: String::new(),
            defaults: None,
            ready: None,
            server_name: None,
            place_lookups: false,
            tasks: BTreeSet::new(),
            loads: 0,
            generation: 0,
            estimate: None,
            starting: None,
            run: None,
            result: None,
            finished_unseen: false,
        }
    }

    /// "done/total" of the stage being run, once that stage knows how many requests it makes.
    pub fn badge(&self) -> Option<String> {
        self.run.as_ref().filter(|r| r.total > 0).map(|r| format!("{}/{}", r.done, r.total))
    }

    /// The result line and session of a run that finished while the popover was closed, once.
    pub fn take_finished(&mut self) -> Option<(String, Option<i64>, bool)> {
        if !std::mem::take(&mut self.finished_unseen) {
            return None;
        }
        self.result.as_ref().map(|(r, session)| match r {
            Ok(line) => (line.clone(), *session, false),
            Err(e) => (e.clone(), *session, true),
        })
    }

    /// Pretends a run of `session` has started, for tests outside this module.
    #[cfg(test)]
    pub fn start_test_run(&mut self, session: i64) {
        self.run = Some(Running {
            session,
            control: Control::default(),
            stage: "Labels".into(),
            done: 0,
            total: 0,
            tokens: 0,
            cost: Some(0),
            billing: Billing::ApiKey,
        });
    }

    /// Whether a run is going or about to.
    pub fn is_running(&self) -> bool {
        self.run.is_some() || self.starting.is_some()
    }

    /// Whether the panel is about `scope` already.
    pub fn targets(&self, scope: &SearchQuery) -> bool {
        self.scope == *scope
    }

    /// Opens the panel for the list being viewed (or retargets it), with
    /// fresh defaults and estimate. Nothing can be sent until those are in:
    /// AI setup may have changed since the panel was last open.
    pub fn open(&mut self, scope: SearchQuery, label: String) -> Cmd<Msg> {
        self.open = true;
        if !self.is_running() {
            if self.scope != scope || self.scope_label != label {
                self.scope = scope;
                self.scope_label = label;
                self.result = None;
            }
            self.outdated();
        }
        self.defaults = None;
        self.ready = None;
        self.loads += 1;
        let (db, loads) = (self.db.clone(), self.loads);
        Cmd::perform(
            async move {
                let d = ai_setup::defaults(&db).await?;
                let ready = ai_setup::readiness(&db, &d).await;
                let servers = db.call(|s| s.servers()).await?;
                let name = ai_setup::server_ref(d.server, &servers).map(|s| s.name);
                let places = db.call(|s| -> Result<bool, String> { Ok(crate::ai_run::place_lookups_on(s)) }).await?;
                Ok(Box::new((d, ready, name, places)))
            },
            move |r| Msg::Loaded(loads, r),
        )
    }

    /// What was counted no longer matches the panel.
    fn outdated(&mut self) {
        self.estimate = None;
        self.generation += 1;
    }

    fn estimate(&mut self) -> Cmd<Msg> {
        self.outdated();
        let Some(d) = &self.defaults else { return Cmd::none() };
        let generation = self.generation;
        let config = match d.quick_config(self.scope.clone(), &self.scope_label, &self.tasks) {
            Ok(c) => c,
            Err(e) => {
                self.result = Some((Err(e), None));
                return Cmd::none();
            }
        };
        let (db, catalog, server) = (self.db.clone(), self.catalog.clone(), d.server);
        Cmd::perform(
            async move {
                db.call(move |s| -> juttusihti_core::Result<_> {
                    let mut config = config;
                    if config.provider == Provider::OpenaiCompatible {
                        config.server = ai_setup::server_ref(server, &s.servers()?);
                    }
                    count_now(s, config, &catalog).map(Box::new)
                })
                .await
            },
            move |r| Msg::Estimated(generation, r),
        )
    }

    /// How many articles a press would send, or why none.
    fn to_send(&self) -> Result<u64, String> {
        let Some((config, e, _)) = &self.estimate else { return Err("Estimating…".into()) };
        match nothing_to_send(config, e) {
            None => Ok(e.to_send),
            Some(_) if e.stats.selected == 0 => Err("No articles in this list.".into()),
            Some(why) => Err(why),
        }
    }

    /// Whether the button works: what was counted can be sent, and no run is going.
    fn can_send(&self) -> bool {
        let priced = |(config, e, _): &Counted| e.price_known || config.limits.allow_unpriced();
        !self.is_running()
            && !self.tasks.is_empty()
            && matches!(self.ready, Some(Ok(())))
            && self.to_send().is_ok()
            && self.estimate.as_ref().is_some_and(priced)
    }

    pub fn update(&mut self, msg: Msg) -> Cmd<Msg> {
        match msg {
            Msg::Loaded(loads, _) if loads != self.loads => {}
            Msg::Loaded(_, Ok(b)) => {
                let (d, ready, server_name, places) = *b;
                self.server_name = server_name;
                self.place_lookups = places;
                if self.tasks.is_empty() {
                    self.tasks = d.tasks.clone();
                }
                self.defaults = Some(d);
                self.ready = Some(ready);
                return self.estimate();
            }
            Msg::Loaded(_, Err(e)) => self.result = Some((Err(e), None)),
            Msg::ToggleTask(t, on) => {
                if on {
                    self.tasks.insert(t);
                } else {
                    self.tasks.remove(&t);
                }
                return self.estimate();
            }
            Msg::Estimated(g, r) if g == self.generation => match r {
                Ok(b) => self.estimate = Some(*b),
                Err(e) => self.result = Some((Err(e), None)),
            },
            Msg::Estimated(..) => {}
            Msg::Start => {
                if !self.can_send() {
                    return Cmd::none();
                }
                let (Some(counted), Some(d)) = (self.estimate.clone(), self.defaults.clone()) else {
                    return Cmd::none();
                };
                self.result = None;
                self.starting = Some((counted.0.clone(), counted.1.clone()));
                // Remember the chosen tasks for next time.
                let remembered = AiDefaults { tasks: self.tasks.clone(), ..d };
                return Cmd::perform(save(self.db.clone(), remembered, counted), Msg::Saved);
            }
            Msg::Saved(Ok(id)) => {
                let Some((config, estimate)) = self.starting.take() else { return Cmd::none() };
                let control = Control::default();
                self.run = Some(Running {
                    session: id,
                    control: control.clone(),
                    stage: "Starting".into(),
                    done: 0,
                    total: 0,
                    tokens: 0,
                    cost: crate::ai_run::starting_cost(Some(&estimate)),
                    billing: config.billing,
                });
                let stream = run_session(self.db.shared(), self.catalog.clone(), id, &config, config.limits, control);
                return Cmd::run(stream, Msg::Run);
            }
            Msg::Saved(Err(e)) => {
                self.starting = None;
                self.result = Some((Err(e), None));
            }
            Msg::Run(RunEvent::Progress(p)) => {
                if let Some(r) = self.run.as_mut() {
                    match p {
                        Progress::Stage { name, requests } => {
                            r.stage = name.to_string();
                            r.done = 0;
                            r.total = requests;
                        }
                        Progress::Call { done, total, tokens, cost, .. } => {
                            (r.done, r.total, r.tokens, r.cost) = (done, total, tokens, cost);
                        }
                        Progress::Note(_) => {}
                    }
                }
            }
            Msg::Run(RunEvent::Finished(result)) => {
                let (session, billing) = self.run.take().map(|r| (r.session, r.billing)).unzip();
                self.result =
                    Some((result.map(|s| outcome_text(&s, billing, " Resume it under AI analysis.")), session));
                self.finished_unseen = !self.open;
                // Articles are now cached for these tasks: refresh the numbers.
                return self.estimate();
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
            // Closing never stops a run; the ✨ button keeps showing its progress.
            Msg::Close => self.open = false,
            Msg::OpenSetup | Msg::Review(_) => {}
        }
        Cmd::none()
    }

    /// The popover: title, tasks, model and estimate, send, then progress or the last result.
    pub fn view(&self) -> Element<'_, Msg> {
        let idle = !self.is_running();
        let header = row![
            style::title(format!("AI for: {}", self.scope_label)).width(Fill),
            quiet("Setup", Msg::OpenSetup),
            button(icon(Icon::Close)).padding(SPACE[0]).style(style::icon).on_press(Msg::Close),
        ]
        .spacing(SPACE[1])
        .align_y(Center);

        let mut tasks = column![].spacing(SPACE[1]);
        for t in QUICK_TASKS {
            let label = match t {
                Task::Headlines => "Fix clickbait headlines",
                Task::Labels => "Labels",
                Task::Related => "Related stories",
                Task::Entities => "People & places",
                _ => "Summary",
            };
            tasks = tasks.push(tooltip(
                checkbox(self.tasks.contains(&t))
                    .label(label)
                    .size(SIZE_BODY)
                    .text_size(SIZE_BODY)
                    .style(style::checkbox)
                    .on_toggle_maybe(idle.then_some(move |on| Msg::ToggleTask(t, on))),
                style::tip(task_hint(t)),
                tooltip::Position::Right,
            ));
        }

        let mut col = column![header, tasks].spacing(SPACE[2]);
        if let Some(d) = &self.defaults {
            col = col.push(small(format!("Model: {}", ai_setup::describe(d, self.server_name.as_deref()))));
        }
        col = col.push(self.view_send());

        if let Some(r) = &self.run {
            let progress = format!(
                "{}: {}/{} · {} tokens · {}",
                r.stage,
                r.done,
                r.total,
                thousands(r.tokens),
                cost_text(Some(r.billing), r.cost)
            );
            col = col.push(
                row![
                    text(progress).size(SIZE_SMALL).style(style::body).width(Fill),
                    quiet("Pause", Msg::Pause),
                    quiet("Cancel", Msg::Cancel),
                ]
                .spacing(SPACE[1])
                .align_y(Center),
            );
        }

        match &self.result {
            Some((Ok(m), session)) => {
                let mut line =
                    row![text(m).size(SIZE_SMALL).style(style::body).width(Fill)].spacing(SPACE[1]).align_y(Center);
                if let Some(id) = session {
                    line = line.push(quiet("Check AI findings", Msg::Review(*id)));
                }
                col = col.push(line);
            }
            Some((Err(e), _)) => col = col.push(text(e).size(SIZE_SMALL).style(style::danger)),
            None => {}
        }
        container(col).padding(SPACE[3]).width(WIDTH).style(style::popover).into()
    }

    /// The estimate line, the send button and the note on what is sent; or why there is nothing to send.
    fn view_send(&self) -> Element<'_, Msg> {
        if let Some(Err(problem)) = &self.ready {
            return column![
                text(problem).size(SIZE_SMALL).style(style::body),
                style::main_button("Open AI setup", Some(Msg::OpenSetup)),
            ]
            .spacing(SPACE[1])
            .into();
        }
        if self.tasks.is_empty() {
            return small("Choose what the AI should do.");
        }
        let count = match self.to_send() {
            Ok(count) => count,
            Err(why) => return small(why),
        };
        let Some((config, e, _)) = &self.estimate else { return small("Estimating…") };
        let expected = e.expected();
        let cost = cost_text(Some(config.billing), expected.cost);
        // An unpriced model runs under the token limit, cost unknown. The cost is unknown too if only
        // the clickbait check has no price, but then the cost limit holds for the rest.
        let unpriced = !self.catalog.knows_cost(config.provider, &config.model, config.billing, local_today());
        let over_limit = e.warnings.iter().find(|w| w.contains("limit") || (!unpriced && w.contains("No price")));
        let mut col = column![small(format!(
            "{} of the newest {} · {} · about {} tokens · {}",
            thousands(count),
            plural(e.stats.selected, "article"),
            plural(e.requests, "request"),
            thousands(expected.usage.total()),
            cost
        ))]
        .spacing(SPACE[2]);
        if unpriced {
            col = col.push(small(unknown_price_note(&config.model, config.limits.max_tokens)));
        }
        if let Some(w) = over_limit {
            col = col.push(small(format!("⚠ {w}")));
        }
        let mut col = col
            .push(style::main_button(send_label(config, count), self.can_send().then_some(Msg::Start)))
            .push(text(sent_text(config)).size(SIZE_SMALL).style(style::faint));
        if let Some(note) = places_note(self.place_lookups && self.tasks.contains(&Task::Entities)) {
            col = col.push(text(note).size(SIZE_SMALL).style(style::faint));
        }
        col.into()
    }
}

/// Remembers the ticked tasks and saves a run of exactly the articles counted. Defaults saved
/// since `remembered` was read keep all but their tasks.
async fn save(db: Db, remembered: AiDefaults, (config, estimate, articles): Counted) -> Result<i64, String> {
    db.call(move |s| -> juttusihti_core::Result<i64> {
        // Until some are saved, `remembered` holds the provider that was found to be connected.
        let defaults = match s.setting("ai_defaults")? {
            Some(_) => AiDefaults { tasks: remembered.tasks, ..s.ai_defaults()? },
            None => remembered,
        };
        s.set_ai_defaults(&defaults)?;
        s.save_estimated_session(&config, &articles, &estimate)
    })
    .await
}

/// Popover width.
pub const WIDTH: f32 = 340.0;

/// What a press sends, below the button.
fn sent_text(config: &AnalysisConfig) -> String {
    format!("{} Results are suggestions you can undo.", sends_text(config))
}

/// A line of secondary text.
fn small<'a>(line: impl text::IntoFragment<'a>) -> Element<'a, Msg> {
    text(line).size(SIZE_SMALL).style(style::muted).into()
}

fn quiet(label: &str, msg: Msg) -> Element<'_, Msg> {
    style::quiet_button(None, label, style::quiet, Some(msg))
}

#[cfg(test)]
mod tests {
    use juttusihti_ai::RunSummary;
    use juttusihti_core::analysis::WriteIn;
    use juttusihti_core::store::Store;

    use super::*;

    fn test_db() -> Db {
        Db::new(Store::open_in_memory().unwrap())
    }

    fn running(done: usize, total: usize) -> Running {
        Running {
            session: 1,
            control: Control::default(),
            stage: "Labels".into(),
            done,
            total,
            tokens: 0,
            cost: Some(0),
            billing: Billing::ApiKey,
        }
    }

    /// Ends the current run as session `session`.
    fn finish(st: &mut State, session: i64) {
        if let Some(r) = st.run.as_mut() {
            r.session = session;
        }
        let _ = st.update(Msg::Run(RunEvent::Finished(Ok(RunSummary::default()))));
    }

    #[test]
    fn closing_mid_run_keeps_the_run() {
        let mut st = State::new(test_db());
        st.open = true;
        st.run = Some(running(3, 12));
        let _ = st.update(Msg::Close);
        assert!(!st.open);
        assert!(st.is_running());
        assert_eq!(st.badge().as_deref(), Some("3/12"));
    }

    #[test]
    fn badge_has_no_count_before_the_total_is_known() {
        let mut st = State::new(test_db());
        st.run = Some(running(0, 0));
        assert_eq!(st.badge(), None);
        assert!(st.is_running());
    }

    #[test]
    fn finished_while_closed_is_reported_once() {
        let mut st = State::new(test_db());
        st.run = Some(running(12, 12));
        st.open = false;
        finish(&mut st, 7); // drives Msg::Run(RunEvent::Finished…) for session 7
        assert_eq!(st.take_finished().map(|(_, s, _)| s), Some(Some(7)));
        assert!(st.take_finished().is_none());
    }

    #[test]
    fn a_paused_run_says_where_to_resume_it() {
        let mut st = State::new(Db::new(Store::open_in_memory().unwrap()));
        st.start_test_run(7);
        let paused = juttusihti_ai::RunSummary {
            final_status: Some(juttusihti_core::SessionStatus::Paused),
            stop_reason: Some("paused".into()),
            ..Default::default()
        };
        let _ = st.update(Msg::Run(RunEvent::Finished(Ok(paused))));
        let said = st.take_finished();
        let text = st.result.as_ref().map(|(r, _)| r.clone().unwrap()).unwrap();
        assert!(text.contains(" Resume it under AI analysis. "), "{text}");
        assert!(said.is_some());
    }

    #[test]
    fn the_line_below_the_button_names_all_that_is_sent() {
        let line = |tasks: &[Task]| {
            let tasks = tasks.iter().copied().collect();
            sent_text(&AiDefaults::default().quick_config(Default::default(), "", &tasks).unwrap())
        };
        assert_eq!(
            line(&[Task::Labels]),
            "Sends the headline and description of each article to OpenAI. The names of your labels go too. Results \
             are suggestions you can undo."
        );
        assert_eq!(
            line(&[Task::Summary]),
            "Sends the headline and description of each article to OpenAI. Results are suggestions you can undo."
        );
    }

    /// A database with one feed of `titles`, each with a description.
    fn db_with(titles: &[&str]) -> Db {
        let mut store = Store::open_in_memory().unwrap();
        let feed =
            juttusihti_core::NewFeed { url: "https://a.example/feed".into(), title: "A".into(), ..Default::default() };
        let feed = store.add_feed(&feed).unwrap();
        ingest(&mut store, feed, titles);
        Db::new(store)
    }

    fn ingest(store: &mut Store, feed: i64, titles: &[&str]) {
        let entry = |t: &&str| juttusihti_core::NewArticle {
            guid: t.to_string(),
            url: None,
            title: t.to_string(),
            summary: Some(format!("{t}, described.")),
            content: None,
            author: None,
            published_at: Some(juttusihti_core::now() - 3_600),
            terms: vec![],
        };
        store.ingest(feed, &titles.iter().map(entry).collect::<Vec<_>>()).unwrap();
    }

    /// Two stories about one event, and one about something else.
    const STORIES: [&str; 3] = [
        "Hallitus esittää muutoksia työttömyysturvaan",
        "Hallituksen esitys työttömyysturvasta herättää kritiikkiä",
        "Lumisade jatkuu Lapissa",
    ];

    /// The panel, open and ready, with `tasks` ticked and counted.
    fn panel(db: &Db, tasks: &[Task]) -> State {
        let mut st = State::new(db.clone());
        st.open = true;
        let d = AiDefaults { tasks: tasks.iter().copied().collect(), ..Default::default() };
        let _ = st.update(Msg::Loaded(st.loads, Ok(Box::new((d, Ok(()), None, false)))));
        deliver(&mut st);
        st
    }

    /// Counts for the ticked tasks now, as the estimate asked for last does.
    fn deliver(st: &mut State) {
        let config = st.defaults.as_ref().unwrap().quick_config(st.scope.clone(), &st.scope_label, &st.tasks).unwrap();
        let counted = count_now(&st.db.shared().lock().unwrap(), config, &st.catalog).unwrap();
        let _ = st.update(Msg::Estimated(st.generation, Ok(Box::new(counted))));
    }

    /// Stores a label result for every article.
    fn label_all(db: &Db) {
        let config = AiDefaults::default().quick_config(Default::default(), "", &[Task::Labels].into()).unwrap();
        let shared = db.shared();
        let store = shared.lock().unwrap();
        for r in store.analysis_scope(&config).unwrap().records {
            let key = juttusihti_core::analysis::cache_key(
                &r.content_hash,
                config.provider,
                None,
                &config.model,
                Task::Labels,
                config.depth,
                None,
            );
            store.cache_result(&key, r.id, Task::Labels, &serde_json::json!({})).unwrap();
        }
    }

    #[test]
    fn the_button_counts_what_is_sent() {
        let db = db_with(&STORIES);
        let count = |tasks: &[Task]| panel(&db, tasks).to_send();
        assert_eq!(count(&[Task::Summary]), Ok(3), "a summary alone reads every article");
        assert_eq!(count(&[Task::Related]), Ok(2), "only the stories to compare");
        assert_eq!(count(&[Task::Labels]), Ok(3));
        label_all(&db);
        assert_eq!(count(&[Task::Labels, Task::Summary]), Ok(3), "a summary reads the labelled ones too");
        assert_eq!(count(&[Task::Labels, Task::Related]), Ok(2));
        assert!(panel(&db, &[Task::Labels, Task::Summary]).can_send());
        let done = panel(&db, &[Task::Labels]);
        assert_eq!(done.to_send(), Err("All 3 articles already have these results.".into()));
        assert!(!done.can_send());
    }

    #[test]
    fn a_summary_is_written_in_the_language_of_ai_setup() {
        let db = db_with(&STORIES);
        for write_in in WriteIn::ALL {
            let mut st = panel(&db, &[Task::Summary]);
            let d = AiDefaults { write_in, ..st.defaults.clone().unwrap() };
            let _ = st.update(Msg::Loaded(st.loads, Ok(Box::new((d, Ok(()), None, false)))));
            deliver(&mut st);
            let _ = st.update(Msg::Start);
            assert_eq!(st.starting.as_ref().unwrap().0.write_in, Some(write_in));
        }
    }

    #[test]
    fn already_analyzed_is_said_only_of_what_is() {
        let none = |titles: &[&str], tasks: &[Task]| panel(&db_with(titles), tasks).to_send().unwrap_err();
        assert_eq!(none(&[], &[Task::Summary]), "No articles in this list.");
        assert_eq!(none(&STORIES[2..], &[Task::Related]), "No articles look related enough to compare.");
        let db = db_with(&STORIES[2..]);
        db.shared()
            .lock()
            .unwrap()
            .conn()
            .execute("UPDATE articles SET summary = NULL, summary_text = NULL", [])
            .unwrap();
        assert_eq!(
            panel(&db, &[Task::Headlines]).to_send().unwrap_err(),
            "The 1 article already has these results, or has no text to make a headline from."
        );
    }

    #[test]
    fn a_change_waits_for_its_own_estimate() {
        let db = db_with(&STORIES);
        let mut st = panel(&db, &[Task::Labels]);
        assert!(st.can_send());
        let _ = st.update(Msg::ToggleTask(Task::Summary, true));
        assert!(!st.can_send(), "the numbers shown were for the labels alone");
        assert_eq!(st.update(Msg::Start).units(), 0);
        deliver(&mut st);
        assert!(st.can_send());
        // Another list: what was counted for the old one cannot be sent.
        let _ = st.open(SearchQuery { text: "lumi".into(), ..Default::default() }, "Lumi".into());
        assert!(!st.can_send());
    }

    #[test]
    fn nothing_is_sent_with_the_defaults_from_before_reopening() {
        let db = db_with(&STORIES);
        let mut st = panel(&db, &[Task::Labels]);
        let loaded = |loads, d: &AiDefaults| Msg::Loaded(loads, Ok(Box::new((d.clone(), Ok(()), None, false))));
        let old = st.defaults.clone().unwrap();
        // The same list again, after a visit to AI setup.
        let _ = st.update(Msg::Close);
        let before = st.loads;
        let _ = st.open(st.scope.clone(), st.scope_label.clone());
        assert!(!st.can_send());
        assert_eq!(st.update(Msg::Start).units(), 0);
        assert_eq!(st.update(Msg::ToggleTask(Task::Summary, true)).units(), 0, "counted once the defaults are in");
        let _ = st.view();
        // What an earlier opening read comes late.
        assert_eq!(st.update(loaded(before, &old)).units(), 0);
        assert!(st.defaults.is_none());

        let new = AiDefaults { write_in: WriteIn::English, ..old };
        assert_eq!(st.update(loaded(st.loads, &new)).units(), 1);
        deliver(&mut st);
        assert!(st.can_send());
        let _ = st.update(Msg::Start);
        assert_eq!(st.starting.as_ref().unwrap().0.write_in, Some(WriteIn::English));
    }

    #[test]
    fn reopening_during_a_run_leaves_the_run_alone() {
        let db = db_with(&STORIES);
        let mut st = panel(&db, &[Task::Labels]);
        let _ = st.update(Msg::Start);
        let _ = st.open(st.scope.clone(), st.scope_label.clone());
        assert!(st.estimate.is_some(), "still shown beside the run");
        let _ = st.view();
        assert!(st.update(Msg::Saved(Ok(5))).units() > 0);
        // It ends before the defaults are in.
        finish(&mut st, 5);
        assert!(!st.can_send() && st.estimate.is_none());
    }

    #[tokio::test]
    async fn remembering_the_tasks_changes_no_other_default() {
        let db = db_with(&STORIES);
        let st = panel(&db, &[Task::Summary]);
        let counted = || st.estimate.clone().unwrap();
        let shown = AiDefaults { provider: Provider::Mistral, tasks: st.tasks.clone(), ..Default::default() };
        // None saved yet: the provider found to be connected is kept.
        save(db.clone(), shown.clone(), counted()).await.unwrap();
        assert_eq!(db.shared().lock().unwrap().ai_defaults().unwrap(), shown);

        let setup = AiDefaults { write_in: WriteIn::English, max_cost: Some(1), ..Default::default() };
        db.shared().lock().unwrap().set_ai_defaults(&setup).unwrap();
        save(db.clone(), shown.clone(), counted()).await.unwrap();
        let kept = AiDefaults { tasks: shown.tasks, ..setup };
        assert_eq!(db.shared().lock().unwrap().ai_defaults().unwrap(), kept);
    }

    #[test]
    fn two_quick_presses_start_one_run() {
        let db = db_with(&STORIES);
        let mut st = panel(&db, &[Task::Labels]);
        assert_eq!(st.update(Msg::Start).units(), 1);
        assert_eq!(st.update(Msg::Start).units(), 0, "while the first is being saved");
        assert!(st.is_running());
        let _ = st.view();
        assert!(st.update(Msg::Saved(Ok(5))).units() > 0);
        assert_eq!(st.update(Msg::Saved(Ok(6))).units(), 0);
        assert_eq!(st.run.as_ref().map(|r| r.session), Some(5));
        finish(&mut st, 5);
        deliver(&mut st);
        // A failed save starts nothing and can be tried again.
        let _ = st.update(Msg::Start);
        let _ = st.update(Msg::Saved(Err("disk full".into())));
        assert!(st.run.is_none() && st.can_send());
    }

    #[tokio::test]
    async fn the_run_covers_the_articles_counted() {
        let db = db_with(&STORIES);
        let st = panel(&db, &[Task::Summary]);
        ingest(&mut db.shared().lock().unwrap(), 1, &["Uusi juttu"]);
        let id = save(db.clone(), AiDefaults::default(), st.estimate.clone().unwrap()).await.unwrap();
        assert_eq!(db.shared().lock().unwrap().session_articles(id).unwrap().len(), 3);
    }
}
