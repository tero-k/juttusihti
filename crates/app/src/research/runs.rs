//! Earlier runs: the list below the form, a run's details, and starting or resuming it.

use iced::widget::{button, column, container, row, text};
use iced::{Center, Element, Fill};
use juttusihti_core::SessionStatus;
use juttusihti_core::analysis::{AnalysisConfig, SessionSummary, Task};
use juttusihti_core::budget::Totals;
use juttusihti_core::estimate::Estimate;
use juttusihti_core::review::ReviewCounts;
use juttusihti_core::store::Store;

use super::figures::view_progress;
use super::form::{first_line, sends_text};
use super::{Msg, State, plural};
use crate::ai_run::{cost_text, paid_with, place_lookups_on, places_note, thousands};
use crate::app::Screen;
use crate::format;
use crate::icons::{Icon, icon};
use crate::review::{self, Tab};
use crate::style::{self, SIZE_BODY, SIZE_SMALL, SPACE};

/// Runs shown before "Show more".
const NEWEST: usize = 5;
/// Lines of the log shown, the latest first.
const LOG_LINES: usize = 12;

/// A saved run.
#[derive(Debug, Clone)]
pub struct SessionDetail {
    pub id: i64,
    pub status: SessionStatus,
    pub error: Option<String>,
    pub config: AnalysisConfig,
    pub estimate: Option<Estimate>,
    pub spent: Totals,
    /// What the run has produced.
    pub counts: ReviewCounts,
    /// Whether looking up places on Wikidata is switched on.
    pub place_lookups: bool,
}

pub fn read_run(s: &Store, id: i64) -> juttusihti_core::Result<SessionDetail> {
    let rec = s.session(id)?;
    Ok(SessionDetail {
        id,
        status: rec.status,
        error: rec.error,
        config: serde_json::from_value(rec.config)?,
        estimate: rec.estimate.map(serde_json::from_value).transpose()?,
        spent: s.session_usage(id)?,
        counts: review::counts(s, id)?,
        place_lookups: place_lookups_on(s),
    })
}

/// A task as the page names it.
pub fn task_name(t: Task) -> &'static str {
    match t {
        Task::Summary => "A written summary",
        Task::Related => "Linked stories",
        Task::Entities => "People and places",
        Task::Relevance => "Articles on a topic",
        Task::Labels => "Label suggestions",
        Task::Headlines => "Clearer headlines",
    }
}

fn task_names(asked: impl Fn(Task) -> bool) -> String {
    super::page::TASKS.into_iter().filter(|t| asked(*t)).map(task_name).collect::<Vec<_>>().join(", ")
}

fn status_text(s: SessionStatus) -> &'static str {
    match s {
        SessionStatus::Completed => "Done",
        SessionStatus::Paused => "Paused",
        SessionStatus::Cancelled => "Stopped",
        SessionStatus::Failed => "Failed",
        SessionStatus::Running => "Running",
        SessionStatus::Draft | SessionStatus::Estimated | SessionStatus::AwaitingApproval => "Not started",
    }
}

/// "22.12.2026 14:05 · Done · 212 articles · gpt-6-luna".
fn row_text(s: &SessionSummary, status: SessionStatus) -> String {
    format!(
        "{} · {} · {} · {}",
        format::full_date(s.created_at),
        status_text(status),
        plural(s.articles, "article"),
        s.model
    )
}

/// What a run was for: its question, else the results asked for.
fn asked_for(s: &SessionSummary) -> String {
    match &s.question {
        Some(q) => first_line(q),
        None => task_names(|t| s.tasks.contains(&t)),
    }
}

/// The language chosen for the summary and the answer; none if the run has neither, or is from
/// before there was a choice.
fn language_text(config: &AnalysisConfig) -> Option<String> {
    let writes = config.tasks.contains(&Task::Summary) || config.question().is_some();
    config.write_in.filter(|_| writes).map(|w| format!("Result language: {}", w.label()))
}

/// Where a run's results are, for each thing it was asked for and has.
pub fn links(id: i64, config: &AnalysisConfig, counts: ReviewCounts) -> Vec<(&'static str, Msg)> {
    let asked = |t| config.tasks.contains(&t);
    let findings = |tab| Msg::OpenFindings(id, Some(tab));
    let all = [
        (config.question().is_some() && counts.has_answer, "Read the answer", findings(Tab::Answer)),
        (asked(Task::Summary) && counts.has_summary, "Read the summary", findings(Tab::Summary)),
        (asked(Task::Related), "Linked stories", findings(Tab::Links)),
        (asked(Task::Entities), "Open the Map", Msg::OpenScreen(Screen::Map)),
        (asked(Task::Relevance), "Articles on a topic", findings(Tab::Topic)),
        (asked(Task::Labels), "Open Labels", Msg::OpenScreen(Screen::Labels)),
        (asked(Task::Headlines), "Open the article list", Msg::OpenScreen(Screen::Reader)),
    ];
    all.into_iter().filter_map(|(show, label, msg)| show.then_some((label, msg))).collect()
}

impl SessionDetail {
    pub fn can_start(&self) -> bool {
        matches!(self.status, SessionStatus::AwaitingApproval | SessionStatus::Paused | SessionStatus::Failed)
    }

    /// Whether it has findings to check. Those of a run that is still going are not ready.
    fn has_findings(&self) -> bool {
        self.spent.calls > 0 && self.status != SessionStatus::Running
    }

    fn start_label(&self) -> String {
        let verb = if self.status == SessionStatus::AwaitingApproval { "Start" } else { "Resume" };
        format!("{verb} with {}", self.config.sent_to())
    }

    /// The button that starts or resumes the run, with what it sends beside it.
    pub fn view_start<'a>(&self, enabled: bool) -> Element<'a, Msg> {
        let mut sends = sends_text(&self.config);
        if let Some(note) = places_note(self.place_lookups && self.config.tasks.contains(&Task::Entities)) {
            sends = format!("{sends} {note}");
        }
        let press = enabled.then_some(Msg::Start(self.id));
        row![style::quiet_button(None, self.start_label(), style::quiet, press), style::note(sends).width(Fill)]
            .spacing(SPACE[2])
            .align_y(Center)
            .into()
    }
}

impl State {
    pub(super) fn view_runs(&self) -> Element<'_, Msg> {
        let mut col = column![style::heading("Earlier runs")].spacing(SPACE[0]);
        let sessions = self.lists.as_ref().map_or(&[][..], |l| &l.sessions);
        if sessions.is_empty() {
            return col.push(style::note("None yet. Your runs will be listed here.")).into();
        }
        let shown = if self.all_runs { sessions.len() } else { NEWEST };
        for s in sessions.iter().take(shown) {
            col = col.push(self.view_run(s));
        }
        if sessions.len() > shown {
            col = col.push(style::quiet_button(None, "Show more", style::quiet, Some(Msg::ShowMoreRuns)));
        }
        col.into()
    }

    /// One run, with its details below it when it is open.
    fn view_run<'a>(&'a self, s: &'a SessionSummary) -> Element<'a, Msg> {
        let running_here = self.run.as_ref().is_some_and(|r| r.session == s.id);
        let status = if running_here { SessionStatus::Running } else { s.status };
        let detail = self.opened.as_ref().filter(|(id, _)| *id == s.id).map(|(_, d)| d);
        let chevron = if detail.is_some() { Icon::ChevronDown } else { Icon::ChevronRight };
        let about = column![text(asked_for(s)).size(SIZE_BODY), style::note(row_text(s, status))].spacing(2);
        let head = button(row![icon(chevron).size(SIZE_BODY), about].spacing(SPACE[1]).align_y(Center))
            .width(Fill)
            .padding([SPACE[0], SPACE[1]])
            .style(if detail.is_some() { style::row_selected } else { style::row })
            .on_press(Msg::OpenRun(s.id));
        let Some(detail) = detail else { return head.into() };
        let body: Element<'_, Msg> = match detail {
            None => style::note("Loading…").into(),
            Some(Err(e)) => text(e).size(SIZE_SMALL).style(style::danger).into(),
            Some(Ok(d)) => self.view_run_details(d),
        };
        let indent = iced::Padding { left: SPACE[4] + SPACE[1], ..iced::Padding::new(SPACE[1]) };
        column![head, container(body).padding(indent)].into()
    }

    fn view_run_details<'a>(&'a self, d: &'a SessionDetail) -> Element<'a, Msg> {
        let c = &d.config;
        let mut col = column![].spacing(SPACE[1]);
        // The row above names the run by its question's first line, or by its results.
        if let Some(q) = c.question() {
            if first_line(q) != q {
                col = col.push(text(q).size(SIZE_SMALL).style(style::body));
            }
            if !c.tasks.is_empty() {
                col = col.push(style::note(format!("Also asked for: {}", task_names(|t| c.tasks.contains(&t)))));
            }
        }
        if let Some(topic) = c.relevance_criteria.as_deref().filter(|_| c.tasks.contains(&Task::Relevance)) {
            col = col.push(style::note(format!("Topic: {topic}")));
        }
        if let Some(language) = language_text(c) {
            col = col.push(style::note(language));
        }
        col = col.push(style::note(format!("Articles: {}", c.range_label))).push(style::note(format!(
            "Content sent: {} · {} · {}",
            c.depth,
            c.sent_to(),
            paid_with(c)
        )));
        if let Some(e) = &d.estimate {
            // Estimates saved before the articles sent were counted have none.
            let articles = if e.to_send > 0 { e.to_send } else { e.stats.to_process };
            col = col.push(style::note(format!(
                "Estimate: {}, {}, expected {} (conservative {})",
                plural(articles, "article"),
                plural(e.requests, "request"),
                cost_text(Some(c.billing), e.expected().cost),
                cost_text(Some(c.billing), e.conservative().cost)
            )));
        }
        if d.spent.calls > 0 {
            col = col.push(style::note(format!(
                "Used so far: {}, {} tokens, {}{}",
                plural(d.spent.calls.into(), "request"),
                thousands(d.spent.tokens),
                cost_text(Some(c.billing), Some(d.spent.cost)),
                if d.spent.cost_unknown { " + unknown" } else { "" }
            )));
        }
        let running = self.run.as_ref().filter(|r| r.session == d.id);
        if let Some(r) = running {
            col = col.push(view_progress(r));
        } else {
            if let Some(e) = &d.error {
                let look = if d.status == SessionStatus::Failed { style::danger } else { style::body };
                col = col.push(text(e).size(SIZE_SMALL).style(look));
            }
            if d.status == SessionStatus::Running {
                col = col.push(style::note("This run is still going, elsewhere in the app or in another window."));
            }
            if d.can_start() {
                col = col.push(self.view_start(d));
            }
            if d.has_findings() {
                let open = Msg::OpenFindings(d.id, None);
                col = col.push(style::quiet_button(None, "Check AI findings", style::quiet, Some(open)));
            }
        }
        let last = self.last_log.as_ref().filter(|(id, _)| *id == d.id).map(|(_, log)| log);
        for line in running.map(|r| &r.log).or(last).into_iter().flat_map(|log| log.iter().rev().take(LOG_LINES)) {
            col = col.push(text(line).size(SIZE_SMALL).style(style::faint));
        }
        col.into()
    }
}

#[cfg(test)]
mod tests {
    use juttusihti_core::analysis::WriteIn;
    use juttusihti_core::store::Store;
    use serde_json::json;

    use super::*;
    use crate::db::Db;

    fn config(tasks: &[Task], question: Option<&str>) -> AnalysisConfig {
        let mut c = juttusihti_core::ai_defaults::AiDefaults::default()
            .quick_config(Default::default(), "All", &tasks.iter().copied().collect())
            .unwrap();
        c.question = question.map(str::to_string);
        c
    }

    #[test]
    fn links_follow_what_was_asked() {
        let labels = |c: &AnalysisConfig, counts: ReviewCounts| -> Vec<&'static str> {
            links(7, c, counts).into_iter().map(|(label, _)| label).collect()
        };
        let answered = ReviewCounts { has_answer: true, ..Default::default() };
        let question = config(&[], Some("Why?"));
        assert_eq!(labels(&question, answered), ["Read the answer"]);
        assert!(matches!(links(7, &question, answered)[0].1, Msg::OpenFindings(7, Some(Tab::Answer))));
        // The question failed: there is nothing to read.
        assert!(labels(&question, ReviewCounts::default()).is_empty());
        let map = config(&[Task::Entities], None);
        assert_eq!(labels(&map, answered), ["Open the Map"]);
        assert!(matches!(links(7, &map, answered)[0].1, Msg::OpenScreen(Screen::Map)));
        let written = ReviewCounts { has_answer: true, has_summary: true, ..Default::default() };
        assert_eq!(
            labels(&config(&Task::ALL, Some("Why?")), written),
            [
                "Read the answer",
                "Read the summary",
                "Linked stories",
                "Open the Map",
                "Articles on a topic",
                "Open Labels",
                "Open the article list"
            ]
        );
        assert!(!labels(&config(&Task::ALL, None), answered).contains(&"Read the summary"));
        let topic = links(7, &config(&[Task::Relevance], None), ReviewCounts::default());
        assert!(matches!(topic[..], [("Articles on a topic", Msg::OpenFindings(7, Some(Tab::Topic)))]));
    }

    #[test]
    fn a_result_that_cannot_be_shown_has_no_link() {
        let mut store = Store::open_in_memory().unwrap();
        let c = config(&[Task::Summary], Some("Why?"));
        let id = store.create_session(&serde_json::to_value(&c).unwrap(), &[]).unwrap();
        let labels = |summary, answer| -> Vec<&'static str> {
            for (kind, payload) in [("summary", summary), ("answer", answer)] {
                let suggestion = juttusihti_core::research::NewSuggestion {
                    session_id: Some(id),
                    kind: kind.into(),
                    payload,
                    provider: "openai".into(),
                    model: "m".into(),
                    prompt_version: "v".into(),
                    confidence: None,
                    evidence: None,
                };
                store.record_suggestion(&suggestion).unwrap();
            }
            links(id, &c, read_run(&store, id).unwrap().counts).into_iter().map(|(label, _)| label).collect()
        };
        let answer = |answered| json!({"answered": answered, "answer": "A", "key_points": [], "open_points": []});
        let summary = json!({"summary": "S", "key_points": [], "open_questions": []});
        assert_eq!(labels(json!({}), answer("perhaps")), Vec::<&str>::new());
        assert_eq!(labels(summary, answer("no")), ["Read the answer", "Read the summary"]);
        assert_eq!(labels(json!([]), json!({"answered": "yes"})), Vec::<&str>::new(), "the latest counts");
    }

    #[test]
    fn the_language_is_named_for_runs_that_write() {
        let line =
            |tasks: &[Task], question, write_in| language_text(&AnalysisConfig { write_in, ..config(tasks, question) });
        let english = Some(WriteIn::English);
        assert_eq!(line(&[Task::Summary], None, english).as_deref(), Some("Result language: English"));
        assert_eq!(
            line(&[], Some("Why?"), Some(WriteIn::Articles)).as_deref(),
            Some("Result language: Same as the articles")
        );
        assert_eq!(line(&[Task::Labels], None, english), None, "nothing is written");
        assert_eq!(line(&[Task::Summary], Some("Why?"), None), None, "a run from before the choice");
    }

    #[test]
    fn plain_status_words() {
        use SessionStatus::*;
        let words = [
            (Draft, "Not started"),
            (Estimated, "Not started"),
            (AwaitingApproval, "Not started"),
            (Running, "Running"),
            (Paused, "Paused"),
            (Cancelled, "Stopped"),
            (Failed, "Failed"),
            (Completed, "Done"),
        ];
        for (status, word) in words {
            assert_eq!(status_text(status), word);
        }
    }

    #[test]
    fn sessions_of_earlier_versions_can_be_started() {
        let mut store = Store::open_in_memory().unwrap();
        // As saved before servers, the clickbait check and questions existed.
        let mut old = serde_json::to_value(config(&[Task::Labels], None)).unwrap();
        for key in ["server", "clickbait", "question", "billing", "parallel_requests"] {
            old.as_object_mut().unwrap().remove(key);
        }
        old["provider"] = "anthropic".into();
        let id = store.create_session(&old, &[]).unwrap();
        store.set_session_status(id, SessionStatus::Estimated, None).unwrap();
        store.set_session_status(id, SessionStatus::AwaitingApproval, None).unwrap();
        let detail = read_run(&store, id).unwrap();
        assert!(detail.can_start());
        assert_eq!(detail.start_label(), "Start with Anthropic Claude");
        let sessions = store.recent_sessions(20).unwrap();
        assert_eq!(asked_for(&sessions[0]), "Label suggestions");
        assert_eq!(status_text(sessions[0].status), "Not started");

        let mut st = State::new(Db::new(store));
        let _ = st.update(Msg::OpenRun(id));
        let _ = st.update(Msg::RunLoaded(id, Ok(Box::new(detail.clone()))));
        let _ = st.view();
        let _ = st.update(Msg::Start(id));
        assert_eq!(st.run.as_ref().map(|r| r.session), Some(id));
        let _ = st.view();

        for (status, can_start, label) in [
            (SessionStatus::Paused, true, "Resume with Anthropic Claude"),
            (SessionStatus::Failed, true, "Resume with Anthropic Claude"),
            (SessionStatus::Running, false, ""),
            (SessionStatus::Completed, false, ""),
            (SessionStatus::Cancelled, false, ""),
        ] {
            let d = SessionDetail { status, ..detail.clone() };
            assert_eq!(d.can_start(), can_start);
            if can_start {
                assert_eq!(d.start_label(), label);
            }
        }
    }

    #[test]
    fn a_run_going_elsewhere_has_no_buttons() {
        let mut store = Store::open_in_memory().unwrap();
        let id = store.create_session(&serde_json::to_value(config(&[Task::Labels], None)).unwrap(), &[]).unwrap();
        let mut d = read_run(&store, id).unwrap();
        assert!(!d.has_findings(), "nothing was sent");
        d.spent.calls = 3;
        for status in [SessionStatus::Paused, SessionStatus::Failed, SessionStatus::Completed, SessionStatus::Cancelled]
        {
            assert!(SessionDetail { status, ..d.clone() }.has_findings());
        }
        let going = SessionDetail { status: SessionStatus::Running, ..d };
        assert!(!going.has_findings() && !going.can_start());
    }

    #[test]
    fn a_press_on_an_open_run_closes_it() {
        let mut st = State::new(Db::new(Store::open_in_memory().unwrap()));
        let _ = st.update(Msg::OpenRun(3));
        // The details of a run that is no longer open are ignored.
        let _ = st.update(Msg::OpenRun(4));
        let _ = st.update(Msg::RunLoaded(3, Err("gone".into())));
        assert_eq!(st.opened.as_ref().map(|(id, d)| (*id, d.is_none())), Some((4, true)));
        let _ = st.update(Msg::OpenRun(4));
        assert!(st.opened.is_none());
    }

    #[test]
    fn a_run_is_named_by_its_question_or_results() {
        let row = |tasks: &[Task], question: Option<&str>| SessionSummary {
            id: 1,
            created_at: 0,
            status: SessionStatus::Completed,
            range_label: "All".into(),
            model: "m".into(),
            tasks: tasks.to_vec(),
            question: question.map(str::to_string),
            articles: 212,
        };
        assert_eq!(asked_for(&row(&[Task::Labels, Task::Summary], None)), "A written summary, Label suggestions");
        assert_eq!(asked_for(&row(&[Task::Labels], Some("Why?\nAnd how?"))), "Why?");
        assert!(row_text(&row(&[], None), SessionStatus::Completed).ends_with(" · Done · 212 articles · m"));
    }
}
