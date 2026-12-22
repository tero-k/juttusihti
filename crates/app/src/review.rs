//! Check AI findings: an optional look at the names, linked stories and
//! clickbait an analysis run noted, to put right what is wrong.

use std::collections::HashSet;

use iced::widget::{Column, Space, button, column, container, pick_list, row, scrollable, text};
use iced::{Center, Element, Fill, Task as Cmd};
use juttusihti_ai::prompts::{Answer, Answered, KeyPoint, Summary};
use juttusihti_ai::usable;
use juttusihti_core::analysis::SessionSummary;
use juttusihti_core::review::{
    MentionRow, NameRow, RelationshipRow, RelevanceRow, ReviewCounts, ReviewKind, ReviewTarget, ReviewUndo,
};
use juttusihti_core::store::Store;
use juttusihti_core::{ArticleId, EntityKind, RelationshipKind, Status};
use serde_json::Value;

use crate::app::Screen;
use crate::db::Db;
use crate::icons::{Icon, icon};
use crate::style::{self, SIZE_BODY, SIZE_SMALL, SPACE};

/// Rows shown per list; counts and the "Mark all" buttons cover everything.
const LIMIT: u32 = 300;

/// Width of the explanation at the top before it wraps.
const TEXT_WIDTH: f32 = 820.0;

const INTRO: &str = "Optional. When you run an analysis, the AI notes who and what your articles mention, which \
    stories belong together, and which look like clickbait or repeats. The app uses these notes either way. Look \
    here when something seems wrong.";
const ABOUT_CLICKBAIT: &str = "Mark clickbait, a repeat, or an off-topic or thin article Correct and the reading list \
    can leave it out with \u{201c}Hide dismissed\u{201d}. Wrong takes the judgement out of the reports. Articles are \
    never deleted.";
const ABOUT_TOPIC: &str = "The articles that fit the topic you named: first the relevant ones, then the possibly \
    relevant. Correct here hides nothing from the reading list. Wrong takes the judgement out of the reports.";
const ABOUT_NAMES: &str = "People, organisations, places and topics the AI found. Reports count them, and the \
    relationship map's search finds them. Wrong removes the name from those articles, there and in the reports. Pins \
    on the Map are not affected.";
const ABOUT_LINKS: &str = "Articles the AI thinks belong together. The timeline and the relationship map show them \
    as stories. Wrong separates them; Correct turns the dashed line solid.";
const ABOUT_SUMMARY: &str = "Written by the AI from the articles in this run. Nothing to decide; check the cited \
    articles before relying on a point.";
const ABOUT_ANSWER: &str = "Written by the AI from the articles in this run. Check the cited articles before \
    relying on a point.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Clickbait,
    /// Only for a run that looked for articles on a topic.
    Topic,
    Names,
    Links,
    /// Only for a run that asked a question.
    Answer,
    Summary,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionChoice(pub i64, pub String);

impl std::fmt::Display for SessionChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.1)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KindChoice(pub RelationshipKind);

impl KindChoice {
    pub const ALL: [KindChoice; 6] = [
        KindChoice(RelationshipKind::Duplicate),
        KindChoice(RelationshipKind::SameEvent),
        KindChoice(RelationshipKind::FollowUp),
        KindChoice(RelationshipKind::Related),
        KindChoice(RelationshipKind::Citation),
        KindChoice(RelationshipKind::ConflictingClaim),
    ];
}

impl std::fmt::Display for KindChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(kind_label(self.0))
    }
}

pub fn kind_label(k: RelationshipKind) -> &'static str {
    match k {
        RelationshipKind::Duplicate => "Duplicate",
        RelationshipKind::SameEvent => "Same event",
        RelationshipKind::FollowUp => "Follow-up",
        RelationshipKind::Related => "Related",
        RelationshipKind::Citation => "Citation",
        RelationshipKind::ConflictingClaim => "Conflicting claim",
    }
}

#[derive(Debug, Clone, Default)]
pub struct Data {
    counts: ReviewCounts,
    names: Vec<NameRow>,
    relationships: Vec<RelationshipRow>,
    flagged: Vec<RelevanceRow>,
    on_topic: Vec<RelevanceRow>,
    summary: Option<SummaryView>,
    answer: Option<AnswerView>,
}

#[derive(Debug, Clone)]
pub struct SummaryView {
    text: String,
    points: Vec<Point>,
    open_questions: Vec<String>,
}

/// The answer to the run's question.
#[derive(Debug, Clone)]
pub struct AnswerView {
    question: String,
    answered: Answered,
    text: String,
    points: Vec<Point>,
    open_points: Vec<String>,
    /// Articles the answer could be written from, of those asked about.
    used: u64,
    total: u64,
}

/// A key point and the articles it cites, with their titles.
type Point = (String, Vec<(ArticleId, String)>);

/// What a load was for: the run, and whether checked items were asked for too.
type LoadKey = (i64, bool);

#[derive(Debug, Clone)]
pub enum Msg {
    SessionsLoaded(Result<Vec<SessionSummary>, String>),
    Select(SessionChoice),
    Tab(Tab),
    ShowAll(bool),
    Loaded(LoadKey, Result<Box<Data>, String>),
    Decide(ReviewTarget, Status),
    Retype(i64, KindChoice),
    /// A decision in this run was saved: what to say about it and how to take it back.
    Decided(i64, Result<(String, ReviewUndo), String>),
    Undo,
    /// How many items the undo restored.
    Undone(Result<usize, String>),
    /// Open or close a name's articles.
    Expand(i64),
    /// Handled by the app: labels, categories and places are checked there.
    OpenScreen(Screen),
    /// Handled by the app: show the article in the reader.
    OpenArticle(ArticleId),
}

pub struct State {
    db: Db,
    sessions: Vec<SessionSummary>,
    session: Option<i64>,
    tab: Tab,
    /// The next load picks the tab: a run was just opened or chosen.
    pick_tab: bool,
    /// The tab to pick then, when the run was opened for one.
    asked_tab: Option<Tab>,
    show_all: bool,
    data: Data,
    /// `data` belongs to the chosen run; false until its first load arrives.
    loaded: bool,
    expanded: HashSet<i64>,
    /// The latest decision; an empty undo means it cannot be taken back.
    done: Option<(String, ReviewUndo)>,
    error: Option<String>,
}

impl State {
    pub fn new(db: Db) -> Self {
        Self {
            db,
            sessions: Vec::new(),
            session: None,
            tab: Tab::Clickbait,
            pick_tab: true,
            asked_tab: None,
            show_all: false,
            data: Data::default(),
            loaded: false,
            expanded: HashSet::new(),
            done: None,
            error: None,
        }
    }

    pub fn load(&self) -> Cmd<Msg> {
        let db = self.db.clone();
        let list = Cmd::perform(async move { db.call(|s| s.recent_sessions(50)).await }, Msg::SessionsLoaded);
        Cmd::batch([list, self.reload()])
    }

    /// Opens a session's review directly (e.g. after a run finishes), on `tab`
    /// when one is asked for and the run has it.
    pub fn open(&mut self, session: i64, tab: Option<Tab>) -> Cmd<Msg> {
        self.show_run(session);
        self.asked_tab = tab;
        self.load()
    }

    fn show_run(&mut self, session: i64) {
        self.session = Some(session);
        self.pick_tab = true;
        self.asked_tab = None;
        // The old run's rows must not be clickable under the new one.
        self.data = Data::default();
        self.loaded = false;
        self.expanded.clear();
        self.done = None;
    }

    fn reload(&self) -> Cmd<Msg> {
        let Some(id) = self.session else { return Cmd::none() };
        let (db, key) = (self.db.clone(), (id, self.show_all));
        let pending = !self.show_all;
        Cmd::perform(async move { db.call(move |s| read_data(s, id, pending).map(Box::new)).await }, move |r| {
            Msg::Loaded(key, r)
        })
    }

    /// Saves a decision; `text` is what the screen says once it is done.
    fn act(
        &self,
        text: String,
        f: impl FnOnce(&mut Store) -> juttusihti_core::Result<ReviewUndo> + Send + 'static,
    ) -> Cmd<Msg> {
        let (db, session) = (self.db.clone(), self.session.unwrap_or_default());
        Cmd::perform(async move { db.call(f).await.map(|undo| (text, undo)) }, move |r| Msg::Decided(session, r))
    }

    /// The line shown after a decision on `target`.
    fn describe(&self, target: ReviewTarget, status: Status) -> String {
        let c = self.data.counts;
        match target {
            ReviewTarget::Mention(id) => {
                let name = self.data.names.iter().find(|n| n.mentions.iter().any(|m| m.mention_id == id));
                done_text(name.map_or("Name", |n| &n.name), status, 1)
            }
            ReviewTarget::Name { entity, .. } => {
                let name = self.data.names.iter().find(|n| n.entity_id == entity);
                let articles: HashSet<ArticleId> = name
                    .into_iter()
                    .flat_map(|n| &n.mentions)
                    .filter(|m| m.status == Status::Suggested)
                    .map(|m| m.article_id)
                    .collect();
                done_text(name.map_or("Name", |n| &n.name), status, articles.len() as u64)
            }
            ReviewTarget::Relationship(_) => format!("Link marked {}.", verdict(status)),
            ReviewTarget::Relevance(_) => format!("Article marked {}.", verdict(status)),
            ReviewTarget::All { kind: ReviewKind::Entities, .. } => counted(c.entities, "name", status),
            ReviewTarget::All { kind: ReviewKind::Relationships, .. } => counted(c.relationships, "link", status),
            ReviewTarget::All { kind: ReviewKind::Flagged, .. } => counted(c.flagged, "article", status),
            ReviewTarget::All { kind: ReviewKind::OnTopic, .. } => counted(c.on_topic, "article", status),
        }
    }

    fn can_undo(&self) -> bool {
        self.done.as_ref().is_some_and(|(_, undo)| !undo.is_empty())
    }

    pub fn update(&mut self, msg: Msg) -> Cmd<Msg> {
        match msg {
            Msg::SessionsLoaded(Ok(s)) => {
                self.sessions = s;
                if self.session.is_none()
                    && let Some(first) = self.sessions.iter().find(|s| s.status.as_str() != "draft")
                {
                    let id = first.id;
                    self.show_run(id);
                    return self.reload();
                }
            }
            Msg::Loaded(key, _) if Some(key) != self.session.map(|id| (id, self.show_all)) => {}
            Msg::Decided(session, Ok(_)) if Some(session) != self.session => {}
            Msg::SessionsLoaded(Err(e)) | Msg::Loaded(_, Err(e)) | Msg::Decided(_, Err(e)) | Msg::Undone(Err(e)) => {
                self.error = Some(e)
            }
            Msg::Select(SessionChoice(id, _)) => {
                self.show_run(id);
                return self.reload();
            }
            Msg::Tab(t) => {
                self.tab = t;
                self.pick_tab = false;
            }
            Msg::ShowAll(on) => {
                self.show_all = on;
                return self.reload();
            }
            Msg::Loaded(_, Ok(d)) => {
                self.data = *d;
                self.loaded = true;
                if std::mem::take(&mut self.pick_tab) {
                    self.tab = self.asked_tab.take().unwrap_or_else(|| first_tab(self.data.counts));
                }
                if !self.tabs().iter().any(|(t, _)| *t == self.tab) {
                    self.tab = first_tab(self.data.counts);
                }
                self.error = None;
            }
            Msg::Decide(target, status) => {
                return self.act(self.describe(target, status), move |s| s.decide_review(target, status));
            }
            Msg::Retype(id, KindChoice(k)) => {
                return self.act("Link type changed.".into(), move |s| s.retype_relationship(id, k));
            }
            Msg::Decided(_, Ok(done)) => {
                // A second click on the same button changes nothing; the first one can still be undone.
                if !done.1.is_empty() {
                    self.done = Some(done);
                }
                return self.reload();
            }
            Msg::Undone(Ok(restored)) => {
                let text = if restored == 0 { "Nothing to undo: it was changed again since." } else { "Undone." };
                self.done = Some((text.into(), ReviewUndo::default()));
                return self.reload();
            }
            Msg::Undo => {
                let Some((_, undo)) = self.done.take() else { return Cmd::none() };
                let db = self.db.clone();
                return Cmd::perform(async move { db.call(move |s| s.undo_review(&undo)).await }, Msg::Undone);
            }
            Msg::Expand(id) => {
                if !self.expanded.remove(&id) {
                    self.expanded.insert(id);
                }
            }
            Msg::OpenArticle(_) | Msg::OpenScreen(_) => {}
        }
        Cmd::none()
    }

    pub fn view(&self) -> Element<'_, Msg> {
        let choices: Vec<SessionChoice> = self
            .sessions
            .iter()
            .map(|s| {
                SessionChoice(s.id, format!("#{} · {} · {} · {}", s.id, s.status.as_str(), s.range_label, s.model))
            })
            .collect();
        let selected = choices.iter().find(|c| Some(c.0) == self.session).cloned();
        let elsewhere =
            |label: &'static str, screen| style::quiet_button(None, label, style::quiet, Some(Msg::OpenScreen(screen)));
        let header = column![
            column![
                style::title("Check AI findings"),
                style::note(INTRO).size(SIZE_BODY).width(Fill),
                row![
                    style::note("Labels, categories and map places are checked on their own screens:"),
                    elsewhere("Labels", Screen::Labels),
                    elsewhere("Categories", Screen::Organise),
                    elsewhere("Map", Screen::Map),
                ]
                .spacing(SPACE[1])
                .align_y(Center)
                .wrap(),
            ]
            .spacing(SPACE[1])
            .max_width(TEXT_WIDTH),
            row![
                pick_list(choices, selected, Msg::Select)
                    .style(style::pick_list)
                    .menu_style(style::menu)
                    .placeholder("Choose a run")
                    .text_size(SIZE_BODY),
                style::check(self.show_all, "Show checked items").on_toggle(Msg::ShowAll),
            ]
            .spacing(SPACE[2])
            .align_y(Center),
            style::segmented(self.tabs(), self.tab, Msg::Tab),
        ]
        .spacing(SPACE[3]);

        let body: Element<'_, Msg> = if self.session.is_none() {
            style::note("Nothing here yet. Run an analysis and its findings appear here.").into()
        } else if !self.loaded {
            style::note("Loading…").into()
        } else {
            match self.tab {
                Tab::Clickbait => {
                    let head = (ABOUT_CLICKBAIT, ReviewKind::Flagged, self.data.counts.flagged);
                    self.view_relevance(head, &self.data.flagged)
                }
                Tab::Topic => {
                    let head = (ABOUT_TOPIC, ReviewKind::OnTopic, self.data.counts.on_topic);
                    self.view_relevance(head, &self.data.on_topic)
                }
                Tab::Names => self.view_names(),
                Tab::Links => self.view_links(),
                Tab::Answer => self.view_answer(),
                Tab::Summary => self.view_summary(),
            }
        };
        let page = scrollable(column![header, body].spacing(SPACE[4]).padding(SPACE[4])).height(Fill);
        // Below the list, so that it is in sight wherever the list is scrolled to.
        let mut bar = column![];
        if let Some((done, _)) = &self.done {
            let mut line = row![text(done).size(SIZE_SMALL).style(style::body)].spacing(SPACE[2]).align_y(Center);
            if self.can_undo() {
                line = line.push(style::quiet_button(None, "Undo", style::quiet, Some(Msg::Undo)));
            }
            bar = bar.push(line);
        }
        if let Some(e) = &self.error {
            bar = bar.push(text(e).size(SIZE_SMALL).style(style::danger));
        }
        let mut layout = column![page].height(Fill);
        if self.done.is_some() || self.error.is_some() {
            layout = layout.push(container(bar.spacing(SPACE[1])).padding([SPACE[1], SPACE[4]]));
        }
        layout.into()
    }

    /// The tabs of the chosen run with their labels.
    fn tabs(&self) -> Vec<(Tab, String)> {
        let c = self.data.counts;
        let mut tabs = vec![(Tab::Clickbait, format!("Clickbait & repeats ({})", c.flagged))];
        if c.has_topic {
            tabs.push((Tab::Topic, format!("On topic ({})", c.on_topic)));
        }
        tabs.push((Tab::Names, format!("Names ({})", c.entities)));
        tabs.push((Tab::Links, format!("Linked stories ({})", c.relationships)));
        if c.has_answer {
            tabs.push((Tab::Answer, "Answer".into()));
        }
        tabs.push((Tab::Summary, "Summary".into()));
        tabs
    }

    /// A tab's explanation, its bulk buttons and a note when the list is cut short.
    fn list_head<'a>(&self, about: &'a str, kind: ReviewKind, unchecked: u64, shown: usize) -> Column<'a, Msg> {
        let all = ReviewTarget::All { session: self.session.unwrap_or_default(), kind };
        let button = |label: &'static str, look, status| {
            style::quiet_button(None, label, look, (unchecked > 0).then_some(Msg::Decide(all, status)))
        };
        let mut head = column![
            style::note(about).width(Fill),
            row![
                style::note(format!("{unchecked} not checked")).width(Fill),
                button("Mark all correct", style::quiet, Status::Confirmed),
                button("Mark all wrong", style::quiet_danger, Status::Rejected),
            ]
            .spacing(SPACE[1])
            .align_y(Center),
        ]
        .spacing(SPACE[1]);
        if shown >= LIMIT as usize {
            head = head.push(style::note(format!("Showing the first {LIMIT}. The buttons above cover all of them.")));
        }
        if shown == 0 {
            head = head.push(style::note(if self.show_all { "Nothing here." } else { "Nothing left to check here." }));
        }
        head
    }

    fn view_names(&self) -> Element<'_, Msg> {
        let names = &self.data.names;
        let mut col = self.list_head(ABOUT_NAMES, ReviewKind::Entities, self.data.counts.entities, names.len());
        for n in names {
            col = col.push(self.view_name(n));
        }
        col.into()
    }

    /// One name with its articles folded under it.
    fn view_name<'a>(&'a self, n: &'a NameRow) -> Element<'a, Msg> {
        let open = self.expanded.contains(&n.entity_id);
        let target = ReviewTarget::Name { session: self.session.unwrap_or_default(), entity: n.entity_id };
        let title = button(
            row![
                icon(if open { Icon::ChevronDown } else { Icon::ChevronRight }).size(SIZE_SMALL),
                text(&n.name).size(SIZE_BODY),
                style::note(format!("{} · {}", entity_label(n.kind), plural(n.articles, "article"))),
            ]
            .spacing(SPACE[1])
            .align_y(Center),
        )
        .style(style::row)
        .padding(0)
        .on_press(Msg::Expand(n.entity_id));
        let decision: Element<'_, Msg> =
            if n.unchecked > 0 { decide_buttons(target) } else { style::note(name_state(n)).into() };
        let mut card =
            column![row![container(title).width(Fill), decision].spacing(SPACE[2]).align_y(Center)].spacing(SPACE[1]);
        if open {
            for m in &n.mentions {
                let about = column![
                    article_link(m.article_id, &m.article_title),
                    style::note(m.role.replace('_', " ")),
                    evidence(m.evidence.as_deref()),
                ]
                .spacing(2);
                card = card.push(
                    row![
                        Space::new().width(SPACE[2]),
                        container(about).width(Fill),
                        decision_for(ReviewTarget::Mention(m.mention_id), m.status),
                    ]
                    .spacing(SPACE[1])
                    .align_y(Center),
                );
            }
        }
        container(card).padding(SPACE[1]).width(Fill).style(style::card).into()
    }

    fn view_links(&self) -> Element<'_, Msg> {
        let rows = &self.data.relationships;
        let mut col =
            self.list_head(ABOUT_LINKS, ReviewKind::Relationships, self.data.counts.relationships, rows.len());
        for r in rows {
            let conf = r.confidence.map(|c| format!(" · model confidence {:.0}%", c * 100.0)).unwrap_or_default();
            col = col.push(item_row(
                column![
                    row![
                        pick_list(&KindChoice::ALL[..], Some(KindChoice(r.kind)), move |k| Msg::Retype(r.id, k))
                            .style(style::pick_list)
                            .menu_style(style::menu)
                            .text_size(SIZE_SMALL),
                        style::note(conf),
                    ]
                    .spacing(SPACE[1])
                    .align_y(Center),
                    article_link(r.source_id, &r.source_title),
                    article_link(r.target_id, &r.target_title),
                    evidence(r.evidence.as_deref()),
                ]
                .spacing(2)
                .into(),
                ReviewTarget::Relationship(r.id),
                r.status,
            ));
        }
        col.into()
    }

    /// The articles of one kind of judgement; `head` is for [`Self::list_head`].
    fn view_relevance<'a>(
        &self,
        (about, kind, unchecked): (&'a str, ReviewKind, u64),
        rows: &'a [RelevanceRow],
    ) -> Element<'a, Msg> {
        let mut col = self.list_head(about, kind, unchecked, rows.len());
        for r in rows {
            col = col.push(item_row(
                column![
                    text(r.class.replace('_', " ")).size(SIZE_BODY),
                    article_link(r.article_id, &r.article_title),
                    evidence(r.reason.as_deref()),
                ]
                .spacing(2)
                .into(),
                ReviewTarget::Relevance(r.id),
                r.status,
            ));
        }
        col.into()
    }

    fn view_summary(&self) -> Element<'_, Msg> {
        let Some(s) = &self.data.summary else {
            return style::note("This run has no summary.").into();
        };
        let mut col = column![
            style::note(ABOUT_SUMMARY),
            text(&s.text).size(SIZE_BODY).line_height(1.6).style(style::body),
            style::heading("Key points"),
        ]
        .spacing(SPACE[1])
        .max_width(TEXT_WIDTH);
        col = key_points(col, &s.points);
        if !s.open_questions.is_empty() {
            col = col.push(style::heading("Open questions"));
            for q in &s.open_questions {
                col = col.push(bullet(q));
            }
        }
        col.into()
    }

    fn view_answer(&self) -> Element<'_, Msg> {
        // The tab is only there when the run has an answer.
        let Some(a) = &self.data.answer else {
            return style::note("This run has no answer.").into();
        };
        let mut col =
            column![style::note(ABOUT_ANSWER), style::heading(&a.question)].spacing(SPACE[1]).max_width(TEXT_WIDTH);
        col = col.push(answered_line(a.answered).map(style::note));
        if let Some(line) = coverage(a.used, a.total) {
            col = col.push(style::note(line));
        }
        col = col.push(text(&a.text).size(SIZE_BODY).line_height(1.6).style(style::body));
        // An answer of "no" may cite nothing and leave nothing open.
        if !a.points.is_empty() {
            col = key_points(col.push(style::heading("Key points")), &a.points);
        }
        if !a.open_points.is_empty() {
            col = col.push(style::heading("What the articles leave open"));
            for p in &a.open_points {
                col = col.push(bullet(p));
            }
        }
        col.into()
    }
}

/// What a run has to look at. A stored summary or answer of another shape cannot be shown, so it
/// counts as none, as it does for the runner.
pub fn counts(s: &Store, id: i64) -> juttusihti_core::Result<ReviewCounts> {
    Ok(ReviewCounts {
        has_summary: usable::<Summary>(s.session_summary(id)?).is_some(),
        has_answer: usable::<Answer>(s.session_answer(id)?).is_some(),
        ..s.review_counts(id)?
    })
}

fn read_data(s: &Store, id: i64, pending: bool) -> juttusihti_core::Result<Data> {
    let summary = s.session_summary(id)?.map(|v| summary_view(s, v)).transpose()?.flatten();
    let answer = s.session_answer(id)?.map(|v| answer_view(s, v)).transpose()?.flatten();
    Ok(Data {
        counts: counts(s, id)?,
        names: s.session_names(id, pending, LIMIT)?,
        relationships: s.session_relationships(id, pending, LIMIT)?,
        flagged: s.session_flagged(id, pending, LIMIT)?,
        on_topic: s.session_on_topic(id, pending, LIMIT)?,
        summary,
        answer,
    })
}

/// None if the stored summary is damaged.
fn summary_view(s: &Store, v: Value) -> juttusihti_core::Result<Option<SummaryView>> {
    let Some(Summary { summary, key_points, open_questions }) = usable(Some(v)) else { return Ok(None) };
    Ok(Some(SummaryView { text: summary, points: resolve_points(s, key_points)?, open_questions }))
}

/// None if the stored answer is damaged.
fn answer_view(s: &Store, v: Value) -> juttusihti_core::Result<Option<AnswerView>> {
    let question = v["question"].as_str().unwrap_or_default().to_string();
    let articles = |key: &str| v[key].as_u64().unwrap_or_default();
    let (used, total) = (articles("articles_used"), articles("articles_total"));
    let Some(Answer { answered, answer, key_points, open_points }) = usable(Some(v)) else { return Ok(None) };
    let points = resolve_points(s, key_points)?;
    Ok(Some(AnswerView { question, answered, text: answer, points, open_points, used, total }))
}

/// How well the articles answer the question, when that needs saying.
fn answered_line(answered: Answered) -> Option<&'static str> {
    match answered {
        Answered::Yes => None,
        Answered::Partly => Some("Partly answered by these articles"),
        Answered::No => Some("These articles do not answer this"),
    }
}

/// The stored key points, with the titles of the articles they cite.
fn resolve_points(s: &Store, points: Vec<KeyPoint>) -> juttusihti_core::Result<Vec<Point>> {
    points.into_iter().map(|p| Ok((p.text, s.article_titles(&p.article_ids)?))).collect()
}

/// Each point with links to its articles under it.
fn key_points<'a>(mut col: Column<'a, Msg>, points: &'a [Point]) -> Column<'a, Msg> {
    for (point, sources) in points {
        let mut p = column![bullet(point)].spacing(2);
        for (id, title) in sources {
            p = p.push(row![Space::new().width(SPACE[3]), article_link(*id, title)]);
        }
        col = col.push(p);
    }
    col
}

fn bullet<'a>(line: &str) -> Element<'a, Msg> {
    text(format!("• {line}")).size(SIZE_BODY).style(style::body).into()
}

/// What to say when some articles could not be read.
fn coverage(used: u64, total: u64) -> Option<String> {
    (used < total).then(|| format!("Based on {used} of {total} articles; the rest could not be read."))
}

/// The tab a run opens on: the first with something unchecked, else what was
/// written for the reader, the answer first, else the articles on the topic.
fn first_tab(c: ReviewCounts) -> Tab {
    if c.flagged > 0 {
        Tab::Clickbait
    } else if c.entities > 0 {
        Tab::Names
    } else if c.relationships > 0 {
        Tab::Links
    } else if c.has_answer {
        Tab::Answer
    } else if c.has_summary {
        Tab::Summary
    } else if c.on_topic > 0 {
        Tab::Topic
    } else {
        Tab::Clickbait
    }
}

fn plural(n: u64, noun: &str) -> String {
    if n == 1 { format!("1 {noun}") } else { format!("{n} {noun}s") }
}

fn verdict(status: Status) -> &'static str {
    match status {
        Status::Suggested => "not checked",
        Status::Confirmed => "correct",
        Status::Rejected => "wrong",
    }
}

/// "Venäjä marked wrong in 8 articles."
fn done_text(what: &str, status: Status, articles: u64) -> String {
    format!("{what} marked {} in {}.", verdict(status), plural(articles, "article"))
}

/// "241 names marked correct."
fn counted(n: u64, noun: &str, status: Status) -> String {
    format!("{} marked {}.", plural(n, noun), verdict(status))
}

fn entity_label(k: EntityKind) -> &'static str {
    match k {
        EntityKind::Person => "person",
        EntityKind::Organization => "organisation",
        EntityKind::Place => "place",
        EntityKind::Concept => "topic",
        EntityKind::Other => "other",
    }
}

/// How a name with nothing left to check was decided.
fn name_state(n: &NameRow) -> &'static str {
    let is = |st| n.mentions.iter().all(|m: &MentionRow| m.status == st);
    if is(Status::Confirmed) {
        "Correct"
    } else if is(Status::Rejected) {
        "Wrong"
    } else {
        "Mixed"
    }
}

fn decide_buttons<'a>(target: ReviewTarget) -> Element<'a, Msg> {
    row![
        style::quiet_button(Some(Icon::Check), "Correct", style::quiet, Some(Msg::Decide(target, Status::Confirmed))),
        style::quiet_button(Some(Icon::Close), "Wrong", style::quiet, Some(Msg::Decide(target, Status::Rejected))),
    ]
    .spacing(SPACE[1])
    .into()
}

/// Both buttons for an unchecked item; the decision and the other choice for a checked one.
fn decision_for<'a>(target: ReviewTarget, status: Status) -> Element<'a, Msg> {
    let (now, other, change) = match status {
        Status::Suggested => return decide_buttons(target),
        Status::Confirmed => ("Correct", "Wrong", Status::Rejected),
        Status::Rejected => ("Wrong", "Correct", Status::Confirmed),
    };
    row![style::note(now), style::quiet_button(None, other, style::quiet, Some(Msg::Decide(target, change)))]
        .spacing(SPACE[1])
        .align_y(Center)
        .into()
}

fn item_row<'a>(content: Element<'a, Msg>, target: ReviewTarget, status: Status) -> Element<'a, Msg> {
    container(row![container(content).width(Fill), decision_for(target, status)].spacing(SPACE[2]).align_y(Center))
        .padding(SPACE[1])
        .style(style::card)
        .into()
}

fn article_link<'a>(id: ArticleId, title: &str) -> Element<'a, Msg> {
    button(text(title.to_string()).size(SIZE_SMALL).style(style::muted))
        .style(style::row)
        .padding(0)
        .on_press(Msg::OpenArticle(id))
        .into()
}

fn evidence<'a>(e: Option<&str>) -> Element<'a, Msg> {
    match e {
        Some(e) => text(format!("“{e}”")).size(SIZE_SMALL).style(style::faint).into(),
        None => text("No quoted evidence").size(SIZE_SMALL).style(style::faint).into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> State {
        State::new(Db::new(Store::open_in_memory().unwrap()))
    }

    fn mention(id: i64, article: i64, status: Status) -> MentionRow {
        MentionRow {
            mention_id: id,
            article_id: article,
            article_title: format!("Juttu {article}"),
            entity_id: 1,
            entity_name: "Venäjä".into(),
            kind: EntityKind::Place,
            role: "event_location".into(),
            evidence: Some("Venäjällä".into()),
            status,
        }
    }

    /// Venäjä in articles 1 (two roles) and 2 unchecked, and in 3 already wrong.
    fn data() -> Data {
        Data {
            counts: ReviewCounts { entities: 1, relationships: 1, has_summary: true, ..Default::default() },
            names: vec![NameRow {
                entity_id: 1,
                name: "Venäjä".into(),
                kind: EntityKind::Place,
                articles: 3,
                unchecked: 3,
                mentions: vec![
                    mention(1, 1, Status::Suggested),
                    mention(2, 1, Status::Suggested),
                    mention(3, 2, Status::Suggested),
                    mention(4, 3, Status::Rejected),
                ],
            }],
            relationships: vec![RelationshipRow {
                id: 5,
                source_id: 1,
                source_title: "Juttu 1".into(),
                target_id: 2,
                target_title: "Juttu 2".into(),
                kind: RelationshipKind::SameEvent,
                evidence: None,
                confidence: Some(0.9),
                status: Status::Suggested,
            }],
            flagged: vec![RelevanceRow {
                id: 6,
                article_id: 1,
                article_title: "Juttu 1".into(),
                class: "clickbait".into(),
                reason: None,
                status: Status::Confirmed,
            }],
            on_topic: vec![],
            summary: Some(SummaryView { text: "S".into(), points: vec![], open_questions: vec![] }),
            answer: None,
        }
    }

    fn loaded() -> State {
        let mut s = state();
        let _ = s.open(1, None);
        let _ = s.update(Msg::Loaded((1, false), Ok(Box::new(data()))));
        s
    }

    fn add_article(s: &mut Store) -> ArticleId {
        let f = s
            .add_feed(&juttusihti_core::NewFeed {
                url: "https://f.example/".into(),
                title: "F".into(),
                ..Default::default()
            })
            .unwrap();
        let a = juttusihti_core::NewArticle {
            guid: "1".into(),
            url: None,
            title: "T".into(),
            summary: None,
            content: None,
            author: None,
            published_at: Some(1),
            terms: vec![],
        };
        s.ingest(f, &[a]).unwrap();
        s.conn().query_row("SELECT id FROM articles", [], |r| r.get(0)).unwrap()
    }

    /// A real, non-empty undo.
    fn undo() -> ReviewUndo {
        let mut s = Store::open_in_memory().unwrap();
        let article = add_article(&mut s);
        s.record_relevance(article, None, "clickbait", None, juttusihti_core::Origin::Ai, None).unwrap();
        let id = s.conn().query_row("SELECT id FROM article_relevance", [], |r| r.get(0)).unwrap();
        s.decide_review(ReviewTarget::Relevance(id), Status::Confirmed).unwrap()
    }

    #[test]
    fn the_first_tab_with_something_unchecked_opens() {
        // Articles that fit the topic are no mistake to look for: they come after what is.
        let c = |flagged, entities, relationships, has_summary| ReviewCounts {
            flagged,
            on_topic: 100,
            has_topic: true,
            entities,
            relationships,
            has_summary,
            ..Default::default()
        };
        assert_eq!(first_tab(c(1, 1, 1, true)), Tab::Clickbait);
        assert_eq!(first_tab(c(0, 1, 1, true)), Tab::Names);
        assert_eq!(first_tab(c(0, 0, 1, true)), Tab::Links);
        assert_eq!(first_tab(c(0, 0, 0, true)), Tab::Summary);
        assert_eq!(first_tab(c(0, 0, 0, false)), Tab::Topic);
    }

    #[test]
    fn articles_on_a_topic_have_their_own_tab() {
        assert!(!tabs(&loaded()).contains(&Tab::Topic), "the run did not ask");
        let counts = ReviewCounts { flagged: 4, on_topic: 12, has_topic: true, ..data().counts };
        let row = RelevanceRow { class: "relevant".into(), status: Status::Suggested, ..data().flagged.remove(0) };
        let found = Data { counts, on_topic: vec![row], ..data() };
        let mut s = state();
        let _ = s.open(1, Some(Tab::Topic));
        let _ = s.update(Msg::Loaded((1, false), Ok(Box::new(found))));
        assert_eq!(s.tab, Tab::Topic);
        let _ = s.view();
        let labels: Vec<String> = s.tabs().into_iter().map(|(_, l)| l).collect();
        assert_eq!(labels[..2], ["Clickbait & repeats (4)", "On topic (12)"]);
        let all = |kind| ReviewTarget::All { session: 1, kind };
        assert_eq!(s.describe(all(ReviewKind::OnTopic), Status::Rejected), "12 articles marked wrong.");
        assert_eq!(s.describe(all(ReviewKind::Flagged), Status::Confirmed), "4 articles marked correct.");
        // A run that did not ask opens on another tab.
        let _ = s.open(2, Some(Tab::Topic));
        let _ = s.update(Msg::Loaded((2, false), Ok(Box::new(data()))));
        assert_eq!(s.tab, Tab::Names);
    }

    #[test]
    fn the_answer_says_how_well_the_articles_answer() {
        assert_eq!(answered_line(Answered::Yes), None);
        assert_eq!(answered_line(Answered::Partly), Some("Partly answered by these articles"));
        assert_eq!(answered_line(Answered::No), Some("These articles do not answer this"));
    }

    #[test]
    fn the_tab_is_picked_for_a_new_run_only() {
        let mut s = loaded();
        assert_eq!(s.tab, Tab::Names);
        // The last name was just decided: the reload must not move the user away.
        let left = ReviewCounts { entities: 0, ..data().counts };
        let _ = s.update(Msg::Loaded((1, false), Ok(Box::new(Data { counts: left, ..data() }))));
        assert_eq!(s.tab, Tab::Names);
        let _ = s.update(Msg::Select(SessionChoice(2, "#2".into())));
        let _ = s.update(Msg::Loaded((2, false), Ok(Box::new(Data { counts: left, ..data() }))));
        assert_eq!(s.tab, Tab::Links);
    }

    #[test]
    fn another_runs_rows_never_show_under_the_chosen_run() {
        let mut s = loaded();
        let _ = s.update(Msg::Select(SessionChoice(2, "#2".into())));
        assert!(!s.loaded && s.data.names.is_empty(), "the old rows go at once, so nothing can be clicked");
        let _ = s.view();
        let _ = s.update(Msg::Loaded((1, false), Ok(Box::new(data()))));
        assert!(!s.loaded && s.data.names.is_empty(), "a late load of the old run is dropped");
        let _ = s.update(Msg::Decided(1, Ok(("Venäjä marked wrong in 2 articles.".into(), undo()))));
        assert!(s.done.is_none(), "so is the old run's result line");
        let _ = s.update(Msg::Loaded((2, false), Ok(Box::new(data()))));
        assert!(s.loaded && s.tab == Tab::Names);
        // The same for a load from before "Show checked items" was switched on.
        let _ = s.update(Msg::ShowAll(true));
        let _ = s.update(Msg::Loaded((2, false), Ok(Box::default())));
        assert!(!s.data.names.is_empty());
    }

    #[test]
    fn a_double_click_keeps_the_undo() {
        let mut s = loaded();
        let _ = s.update(Msg::Decided(1, Ok(("241 names marked wrong.".into(), undo()))));
        // The second click found nothing left to change.
        let _ = s.update(Msg::Decided(1, Ok(("241 names marked wrong.".into(), ReviewUndo::default()))));
        assert!(s.can_undo());
    }

    #[test]
    fn done_lines_say_what_changed() {
        assert_eq!(done_text("Venäjä", Status::Rejected, 8), "Venäjä marked wrong in 8 articles.");
        assert_eq!(done_text("Venäjä", Status::Confirmed, 1), "Venäjä marked correct in 1 article.");
        let s = loaded();
        let say = |t, st| s.describe(t, st);
        let all = |kind| ReviewTarget::All { session: 1, kind };
        assert_eq!(
            say(ReviewTarget::Name { session: 1, entity: 1 }, Status::Rejected),
            "Venäjä marked wrong in 2 articles.",
            "only articles with something unchecked change"
        );
        assert_eq!(say(ReviewTarget::Mention(1), Status::Confirmed), "Venäjä marked correct in 1 article.");
        assert_eq!(say(ReviewTarget::Relationship(5), Status::Rejected), "Link marked wrong.");
        assert_eq!(say(ReviewTarget::Relevance(6), Status::Confirmed), "Article marked correct.");
        assert_eq!(say(all(ReviewKind::Entities), Status::Confirmed), "1 name marked correct.");
        assert_eq!(counted(241, "name", Status::Confirmed), "241 names marked correct.");
    }

    #[test]
    fn undo_is_offered_for_the_latest_decision_only() {
        let mut s = loaded();
        let _ = s.update(Msg::Decided(1, Ok(("Venäjä marked wrong in 2 articles.".into(), undo()))));
        assert_eq!(s.done.as_ref().unwrap().0, "Venäjä marked wrong in 2 articles.");
        assert!(s.can_undo());
        // A failed decision changed nothing, so the previous one can still be undone.
        let _ = s.update(Msg::Decided(1, Err("boom".into())));
        assert!(s.can_undo() && s.error.as_deref() == Some("boom"));
        let _ = s.update(Msg::Undo);
        assert!(s.done.is_none());
        let _ = s.update(Msg::Undone(Ok(2)));
        assert_eq!(s.done.as_ref().unwrap().0, "Undone.");
        assert!(!s.can_undo(), "an undo cannot be undone");

        let _ = s.update(Msg::Decided(1, Ok(("x".into(), undo()))));
        let _ = s.update(Msg::Select(SessionChoice(2, "#2".into())));
        assert!(s.done.is_none(), "another run has other rows");
    }

    #[test]
    fn a_name_opens_and_closes() {
        let mut s = loaded();
        let _ = s.update(Msg::Expand(1));
        assert!(s.expanded.contains(&1));
        let _ = s.view();
        let _ = s.update(Msg::Expand(1));
        assert!(!s.expanded.contains(&1));
    }

    /// `data()` for a run that also asked a question.
    fn with_answer() -> Data {
        let d = data();
        Data {
            counts: ReviewCounts { has_answer: true, ..d.counts },
            answer: Some(AnswerView {
                question: "Miksi?".into(),
                answered: Answered::Partly,
                text: "Koska.".into(),
                points: vec![("P".into(), vec![(1, "Juttu 1".into())])],
                open_points: vec!["Milloin?".into()],
                used: 160,
                total: 200,
            }),
            ..d
        }
    }

    fn answered() -> State {
        let mut s = state();
        let _ = s.open(1, None);
        let _ = s.update(Msg::Loaded((1, false), Ok(Box::new(with_answer()))));
        s
    }

    fn tabs(s: &State) -> Vec<Tab> {
        s.tabs().into_iter().map(|(t, _)| t).collect()
    }

    #[test]
    fn answer_comes_after_unchecked_findings_and_before_summary() {
        let c = |flagged, entities, relationships, has_answer, has_summary| ReviewCounts {
            flagged,
            entities,
            relationships,
            has_answer,
            has_summary,
            ..Default::default()
        };
        assert_eq!(first_tab(c(1, 1, 1, true, true)), Tab::Clickbait);
        assert_eq!(first_tab(c(0, 1, 1, true, true)), Tab::Names);
        assert_eq!(first_tab(c(0, 0, 1, true, true)), Tab::Links);
        assert_eq!(first_tab(c(0, 0, 0, true, true)), Tab::Answer);
        assert_eq!(first_tab(c(0, 0, 0, true, false)), Tab::Answer);
        assert_eq!(first_tab(c(0, 0, 0, false, true)), Tab::Summary);
        assert_eq!(first_tab(c(0, 0, 0, false, false)), Tab::Clickbait);
    }

    #[test]
    fn a_run_opens_on_the_tab_asked_for() {
        let mut s = state();
        let _ = s.open(1, Some(Tab::Answer));
        let _ = s.update(Msg::Loaded((1, false), Ok(Box::new(with_answer()))));
        assert_eq!(s.tab, Tab::Answer, "although names are unchecked");
        // A tab chosen by hand stays when the same run is loaded again.
        let _ = s.update(Msg::Tab(Tab::Links));
        let _ = s.update(Msg::Loaded((1, false), Ok(Box::new(with_answer()))));
        assert_eq!(s.tab, Tab::Links);
        // The request was for that opening only.
        let _ = s.update(Msg::Select(SessionChoice(2, "#2".into())));
        let _ = s.update(Msg::Loaded((2, false), Ok(Box::new(with_answer()))));
        assert_eq!(s.tab, Tab::Names);
        // Asking for the answer of a run that has none shows what it would open on.
        let _ = s.open(3, Some(Tab::Answer));
        let _ = s.update(Msg::Loaded((3, false), Ok(Box::new(data()))));
        assert_eq!(s.tab, Tab::Names);
    }

    #[test]
    fn the_answer_tab_is_only_there_with_an_answer() {
        assert_eq!(tabs(&loaded()), [Tab::Clickbait, Tab::Names, Tab::Links, Tab::Summary]);
        let mut s = answered();
        assert_eq!(tabs(&s), [Tab::Clickbait, Tab::Names, Tab::Links, Tab::Answer, Tab::Summary]);
        let _ = s.update(Msg::Tab(Tab::Answer));
        let _ = s.update(Msg::Select(SessionChoice(2, "#2".into())));
        let _ = s.update(Msg::Loaded((2, false), Ok(Box::new(data()))));
        assert!(s.tab != Tab::Answer && !tabs(&s).contains(&Tab::Answer));
    }

    #[test]
    fn coverage_is_told_only_when_articles_are_missing() {
        assert_eq!(coverage(160, 200).as_deref(), Some("Based on 160 of 200 articles; the rest could not be read."));
        assert_eq!(coverage(5, 5), None);
    }

    #[test]
    fn a_stored_answer_is_read_with_its_article_titles() {
        let mut store = Store::open_in_memory().unwrap();
        let article = add_article(&mut store);
        let v = serde_json::json!({
            "question": "Miksi?", "answered": "no", "answer": "Ei kerrota.",
            "key_points": [{"text": "P", "article_ids": [article, 999]}],
            "open_points": ["Milloin?"], "articles_used": 1, "articles_total": 2,
        });
        let a = answer_view(&store, v.clone()).unwrap().unwrap();
        assert_eq!((a.question.as_str(), a.answered, a.text.as_str()), ("Miksi?", Answered::No, "Ei kerrota."));
        assert_eq!(a.points, [("P".to_string(), vec![(article, "T".to_string())])]);
        assert_eq!((a.open_points, a.used, a.total), (vec!["Milloin?".to_string()], 1, 2));
        let with = |answered: &str| {
            let mut v = v.clone();
            v["answered"] = answered.into();
            v
        };
        for (word, answered) in [("yes", Answered::Yes), ("partly", Answered::Partly)] {
            let v = with(word);
            assert_eq!(answer_view(&store, v).unwrap().unwrap().answered, answered);
        }
        assert!(answer_view(&store, with("perhaps")).unwrap().is_none());
    }

    #[test]
    fn a_result_of_another_shape_is_no_result() {
        let mut store = Store::open_in_memory().unwrap();
        let id = store.create_session(&serde_json::json!({}), &[]).unwrap();
        for kind in ["summary", "answer"] {
            let suggestion = juttusihti_core::research::NewSuggestion {
                session_id: Some(id),
                kind: kind.into(),
                payload: serde_json::json!({ "answered": "yes" }),
                provider: "openai".into(),
                model: "m".into(),
                prompt_version: "v".into(),
                confidence: None,
                evidence: None,
            };
            store.record_suggestion(&suggestion).unwrap();
        }
        let d = read_data(&store, id, true).unwrap();
        assert!(d.summary.is_none() && !d.counts.has_summary, "an empty page");
        assert!(d.answer.is_none() && !d.counts.has_answer);
    }

    #[test]
    fn a_fully_checked_name_says_how() {
        let mut n = data().names.remove(0);
        for m in &mut n.mentions {
            m.status = Status::Rejected;
        }
        assert_eq!(name_state(&n), "Wrong");
        n.mentions[0].status = Status::Confirmed;
        assert_eq!(name_state(&n), "Mixed");
        n.mentions.truncate(1);
        assert_eq!(name_state(&n), "Correct");
    }

    #[test]
    fn every_tab_draws_with_and_without_a_run() {
        for mut s in [state(), loaded(), answered()] {
            for tab in [Tab::Clickbait, Tab::Topic, Tab::Names, Tab::Links, Tab::Answer, Tab::Summary] {
                let _ = s.update(Msg::Tab(tab));
                let _ = s.view();
            }
        }
    }
}
