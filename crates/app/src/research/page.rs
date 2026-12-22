//! The Custom analysis page: its three questions, what a run would send, and the run itself.

use iced::widget::{Column, button, column, container, pick_list, row, scrollable, text, text_editor, text_input};
use iced::{Center, Element, Fill};
use juttusihti_core::ai_defaults::{PayWith, Tier, recommended};
use juttusihti_core::analysis::{AnalysisConfig, Depth, Task};
use juttusihti_core::estimate::{Estimate, Scenario};
use juttusihti_core::pricing::{Billing, Micros, Provider};

use super::form::{EXAMPLES, Field, Problem, first_line, iana_hint, limit_usd, sends_text};
use super::runs::{links, task_name};
use super::{
    ActiveRun, Edit, Msg, Outcome, Section, SendArea, State, estimate_notes, plural, reused_notes, send_label,
};
use crate::ai_run::{cost_text, paid_with, places_note, thousands};
use crate::app::Screen;
use crate::icons::{Icon, icon};
use crate::model_lists::ModelChoice;
use crate::servers_setup::{ServerChoice, server_choices};
use crate::style::{self, SEMIBOLD, SIZE_BODY, SIZE_SMALL, SPACE};

/// The widest the page's column gets.
const PAGE_WIDTH: f32 = 760.0;
/// Room for a task's name, so that the descriptions line up.
const NAME_WIDTH: f32 = 180.0;
/// How far a choice's own fields stand in from it.
const INDENT: f32 = SPACE[4];
/// The tallest a list of sources gets before it scrolls.
const SOURCES_HEIGHT: f32 = 200.0;
/// The question box: three lines and its padding.
const QUESTION_HEIGHT: f32 = 3.0 * 1.3 * SIZE_BODY + 2.0 * SPACE[1];

/// The results in the order the page offers them.
pub(super) const TASKS: [Task; 6] =
    [Task::Summary, Task::Related, Task::Entities, Task::Relevance, Task::Labels, Task::Headlines];

/// What a task gives and where it appears.
fn task_about(t: Task) -> &'static str {
    match t {
        Task::Summary => "An overview of the main events, with the articles behind each point",
        Task::Related => "Joins articles about the same event, on the Timeline and Relationship map",
        Task::Entities => "Finds who and what is mentioned, for the Map and Relationship map",
        Task::Relevance => "You name a topic; AI marks which articles fit it",
        Task::Labels => "Suggests labels, which you can accept on Labels or on the article",
        Task::Headlines => "Rewrites clickbait headlines; the original stays visible",
    }
}

impl State {
    pub fn view(&self) -> Element<'_, Msg> {
        let problem = self.config().err();
        let problem = problem.as_ref();
        let intro = column![
            style::title("Custom analysis"),
            text("Have AI go through many articles at once and pull out what you need.").size(SIZE_BODY),
            row![
                style::note("For just the list you are reading, use"),
                icon(Icon::Sparkles).size(SIZE_SMALL).style(style::muted),
                style::note("above the article list."),
            ]
            .spacing(SPACE[0])
            .align_y(Center),
        ]
        .spacing(SPACE[0]);
        let page = column![
            intro,
            self.view_results(problem),
            self.view_articles(problem),
            self.view_how(problem),
            self.view_send(),
            self.view_runs(),
        ]
        .spacing(SPACE[4])
        .padding(SPACE[4])
        .max_width(PAGE_WIDTH);
        // The container keeps the scroll area from stretching the column.
        let page = container(page).width(Fill);
        scrollable(page).width(Fill).height(Fill).into()
    }

    // ---- 1: what to get ---------------------------------------------------

    fn view_results<'a>(&'a self, problem: Option<&Problem>) -> Element<'a, Msg> {
        let mut col = column![style::heading("1  What do you want to get?")].spacing(SPACE[1]);
        for t in TASKS {
            let on = self.form.tasks.contains(&t);
            col = col.push(
                row![
                    style::check(on, task_name(t)).width(NAME_WIDTH).on_toggle(move |on| edit(Edit::Task(t, on))),
                    style::note(task_about(t)),
                ]
                .spacing(SPACE[1])
                .align_y(Center)
                .wrap(),
            );
            if t == Task::Relevance && on {
                let topic = input("Topic, for example: energy prices in the Nordics", &self.form.criteria, Edit::Topic);
                let field = column![topic].push(at_field(problem, &[Field::Topic])).spacing(SPACE[0]);
                col = col.push(container(field).padding(iced::padding::left(INDENT)));
            }
        }
        col.push(at_field(problem, &[Field::Results])).push(self.view_question(problem)).into()
    }

    /// The user's own question: one row, or its box with examples.
    fn view_question<'a>(&'a self, problem: Option<&Problem>) -> Element<'a, Msg> {
        let open = self.is_open(Section::Question);
        let asked = self.form.question.text();
        let has_text = !asked.trim().is_empty();
        let about = if has_text && !open { first_line(&asked) } else { "AI answers from the chosen articles".into() };
        let chevron = if open { Icon::ChevronDown } else { Icon::ChevronRight };
        let head = button(
            row![icon(chevron).size(SIZE_BODY), text("Ask your own question").size(SIZE_BODY), style::note(about)]
                .spacing(SPACE[1])
                .align_y(Center),
        )
        .padding([SPACE[0], 0.0])
        .style(style::row)
        .on_press(Msg::Toggle(Section::Question));
        let clear = || {
            has_text
                .then(|| style::quiet_button(None, "Clear", style::quiet, Some(edit(Edit::Question(String::new())))))
        };
        if !open {
            return row![head].push(clear()).spacing(SPACE[1]).align_y(Center).into();
        }
        let editor = text_editor(&self.form.question)
            .placeholder("What do you want to know?")
            .on_action(Msg::QuestionAction)
            .size(SIZE_BODY)
            .padding(SPACE[1])
            .height(QUESTION_HEIGHT)
            .style(style::text_area);
        let mut examples = column![style::note("For example:")];
        for example in EXAMPLES {
            examples = examples.push(
                button(text(example).size(SIZE_SMALL))
                    .padding([SPACE[0], SPACE[1]])
                    .style(style::row)
                    .on_press(edit(Edit::Question(example.into()))),
            );
        }
        let body = column![row![editor].push(clear()).spacing(SPACE[1])]
            .push(at_field(problem, &[Field::Question]))
            .push(examples)
            .push(style::note(
                "Answers use only the articles chosen in step 2. For detailed questions, include full article text \
                 in step 3.",
            ))
            .spacing(SPACE[1]);
        column![head, container(body).padding(iced::padding::left(INDENT))].spacing(SPACE[0]).into()
    }

    // ---- 2: which articles ------------------------------------------------

    fn view_articles<'a>(&'a self, problem: Option<&Problem>) -> Element<'a, Msg> {
        let ranges = [(Some(7), "7 days"), (Some(30), "30 days"), (Some(0), "This month"), (None, "Other dates")];
        let mut col = column![
            style::heading("2  Which articles?"),
            style::segmented(ranges, self.form.current_range(), |r| edit(Edit::Range(r))),
        ]
        .spacing(SPACE[2]);
        if self.form.other_dates {
            let dates = row![
                input("From d.m.yyyy", &self.form.from, Edit::From).width(130),
                text("–").size(SIZE_BODY),
                input("To d.m.yyyy", &self.form.to, Edit::To).width(130),
                style::help(format!(
                    "Both dates are inclusive, in local time{}. Articles without a publication date use their \
                     fetch time unless excluded.",
                    iana_hint()
                )),
            ]
            .spacing(SPACE[1])
            .align_y(Center);
            let dated = style::check(self.form.require_date, "Only articles with a publication date")
                .on_toggle(|on| edit(Edit::RequireDate(on)));
            col = col.push(column![dates].push(at_field(problem, &[Field::Dates])).push(dated).spacing(SPACE[1]));
        }
        let chosen = match &self.lists {
            Some(l) => self.form.sources_text(&l.feeds, &l.folders),
            None => "All sources".into(),
        };
        col = col.push(self.changeable(chosen, Section::Sources));
        if self.is_open(Section::Sources) {
            col = col.push(self.view_sources());
        }
        col.push(
            row![
                text("Only articles containing").size(SIZE_BODY),
                input("Any words", &self.form.query, Edit::Query),
                style::help(
                    "The same search as above the article list: words, \"phrases\", OR, -exclude, prefix*, title:word. \
                     Leave it empty for every article."
                ),
            ]
            .spacing(SPACE[1])
            .align_y(Center),
        )
        .into()
    }

    /// The folders and feeds, and the labels, side by side.
    fn view_sources(&self) -> Element<'_, Msg> {
        let Some(lists) = &self.lists else { return style::note("Loading…").into() };
        let f = &self.form;
        let mut sources = column![].spacing(SPACE[0]);
        for x in &lists.folders {
            sources = sources.push(
                style::check(f.folders.contains(&x.id), format!("{} (folder)", x.name))
                    .on_toggle(move |on| edit(Edit::Folder(x.id, on))),
            );
        }
        for x in &lists.feeds {
            sources = sources.push(
                style::check(f.feeds.contains(&x.id), x.title.as_str()).on_toggle(move |on| edit(Edit::Feed(x.id, on))),
            );
        }
        let mut labels = column![].spacing(SPACE[0]);
        for x in &lists.labels {
            labels = labels.push(
                style::check(f.labels.contains(&x.id), x.name.as_str())
                    .on_toggle(move |on| edit(Edit::Label(x.id, on))),
            );
        }
        if lists.labels.is_empty() {
            labels = labels.push(style::note("No labels yet."));
        }
        row![
            source_list("Folders and feeds (none ticked = all)", sources),
            source_list("Only articles with these confirmed labels", labels)
        ]
        .spacing(SPACE[2])
        .into()
    }

    // ---- 3: how -----------------------------------------------------------

    fn view_how<'a>(&'a self, problem: Option<&Problem>) -> Element<'a, Msg> {
        let server_name = match self.form.provider {
            Provider::OpenaiCompatible => self.chosen_server().map(|s| s.name.as_str()),
            _ => None,
        };
        let mut col =
            column![style::heading("3  How?"), self.changeable(self.form.how_text(server_name), Section::How),]
                .spacing(SPACE[2]);
        if self.is_open(Section::How) {
            let groups =
                column![self.view_model(problem), self.view_content(), self.view_limits(problem)].spacing(SPACE[3]);
            col = col.push(container(groups).padding(SPACE[2]).width(Fill).style(style::card));
        }
        col.into()
    }

    fn view_model<'a>(&'a self, problem: Option<&Problem>) -> Element<'a, Msg> {
        let f = &self.form;
        let on_plan = f.on_plan();
        let own_server = f.provider == Provider::OpenaiCompatible;
        let mut provider = row![
            pick_list(&crate::providers::OFFERED[..], Some(f.provider), |p| edit(Edit::Provider(p)))
                .style(style::pick_list)
                .menu_style(style::menu)
                .text_size(SIZE_BODY)
        ]
        .spacing(SPACE[1])
        .align_y(Center);
        if own_server {
            let servers = server_choices(self.servers());
            let selected = servers.iter().find(|c| Some(c.id) == f.server).cloned();
            provider = provider.push(
                pick_list(servers, selected, |c: ServerChoice| edit(Edit::Server(c.id)))
                    .style(style::pick_list)
                    .menu_style(style::menu)
                    .placeholder("Pick a server")
                    .text_size(SIZE_BODY),
            );
        }
        let mut col = column![style::note("AI provider and model"), provider].spacing(SPACE[1]);
        if f.provider == Provider::Openai {
            let pay_with = Some(f.pay_with);
            let pay = |label: &'static str, value| style::choice(label, value, pay_with, |p| edit(Edit::PayWith(p)));
            col = col.push(
                column![
                    pay("API key (billed per token)", PayWith::ApiKey),
                    pay("My ChatGPT plan", PayWith::ChatGptPlan),
                    pay("ChatGPT plan, with API credit for the clickbait check", PayWith::Split),
                ]
                .spacing(SPACE[0]),
            );
        }
        let models = self.model_choices();
        let selected = models.iter().find(|m| m.id == f.model).cloned();
        let list = if on_plan {
            style::quiet_button(
                None,
                if self.models_busy { "Loading…" } else { "Load my plan's models" },
                style::quiet,
                (!self.models_busy).then_some(Msg::LoadPlanModels),
            )
        } else {
            style::quiet_button(Some(Icon::Refresh), "Refresh", style::quiet, Some(Msg::RefreshModels))
        };
        col = col.push(
            row![
                pick_list(models, selected, |c: ModelChoice| edit(Edit::Model(c.id)))
                    .style(style::pick_list)
                    .menu_style(style::menu)
                    .placeholder(if on_plan { "Plan models" } else { "Listed models" })
                    .text_size(SIZE_BODY),
                input("or any model id", &f.model, Edit::Model).width(200),
                list,
            ]
            .spacing(SPACE[1])
            .align_y(Center)
            .wrap()
            .vertical_spacing(SPACE[1]),
        );
        col = col.push(at_field(problem, &[Field::Model]));
        if let Some(e) = &self.models_error {
            col = col.push(danger(e.clone()));
        }
        if on_plan {
            col = col.push(style::note("Loading asks OpenAI which models your plan offers. No articles are sent."));
        } else if let Some((p, s, l)) = &self.listed
            && *p == f.provider
            && *s == self.list_server()
            && let Some(n) = &l.note
        {
            col = col.push(style::note(n.as_str()));
        }
        if let (Some(fast), Some(quality)) =
            (recommended(f.provider, Tier::Fast), recommended(f.provider, Tier::Quality))
        {
            col = col.push(style::note(format!("Recommended: {} (fast), {} (quality)", fast.model, quality.model)));
        }
        col.into()
    }

    fn view_content(&self) -> Element<'_, Msg> {
        let mut col = column![style::note("What is sent of each article")].spacing(SPACE[0]);
        for d in Depth::ALL {
            let hint = match d {
                Depth::Headlines => "lowest token usage",
                Depth::HeadlinesAndDescriptions => "recommended",
                Depth::FullText => "highest usage; only locally archived text",
            };
            let label = format!("{} — {hint}", d.label());
            col = col.push(style::choice(label, d, Some(self.form.depth), |d| edit(Edit::Depth(d))));
        }
        col.into()
    }

    fn view_limits<'a>(&'a self, problem: Option<&Problem>) -> Element<'a, Msg> {
        let f = &self.form;
        let limit = |label: &'static str, field: iced::widget::TextInput<'a, Msg>| {
            column![style::note(label), field.width(130)].spacing(SPACE[0])
        };
        column![
            row![
                limit("Maximum articles", input("500", &f.max_articles, Edit::MaxArticles)),
                limit("Maximum tokens", input("No limit", &f.max_tokens, Edit::MaxTokens)),
                limit("Maximum cost (USD)", input("No limit", &f.max_cost, Edit::MaxCost)),
            ]
            .spacing(SPACE[3])
        ]
        .push(at_field(problem, &[Field::Articles, Field::Tokens, Field::Cost]))
        .push(
            row![
                style::check(f.reuse_cache, "Reuse earlier results").on_toggle(|on| edit(Edit::Reuse(on))),
                style::help(
                    "An article that already has a result from the same model is not sent again. Turn this off to \
                     get everything anew."
                ),
            ]
            .spacing(SPACE[1])
            .align_y(Center),
        )
        .spacing(SPACE[1])
        .into()
    }

    // ---- sending ----------------------------------------------------------

    fn view_send(&self) -> Element<'_, Msg> {
        let mut col = column![].spacing(SPACE[1]);
        if let Some(e) = &self.error {
            col = col.push(danger(e.clone()));
        }
        match self.send_area() {
            SendArea::Running => match &self.run {
                Some(r) => col.push(view_progress(r)),
                None => col.push(text("Starting…").size(SIZE_BODY)),
            },
            SendArea::Done => match &self.outcome {
                Some(o) => col.push(self.view_outcome(o)),
                None => col,
            },
            SendArea::NotReady(why) => col
                .push(text(why).size(SIZE_BODY))
                .push(style::main_button("Open AI setup", Some(Msg::OpenScreen(Screen::Providers)))),
            SendArea::Nothing(why) => col.push(text(why).size(SIZE_BODY)),
            SendArea::Invalid(_) => {
                // A problem in sight stands at its field, which may be scrolled away.
                col = match self.hidden_problem() {
                    Some(p) => col.push(danger(p.text)),
                    None => col.push(style::note("Put right what is marked in red above first.")),
                };
                col.push(style::main_button("Send", None))
            }
            SendArea::Estimating => {
                col = col.push(style::note("Counting the articles on this computer. Nothing is sent yet."));
                self.view_button(col, "Estimating…".into(), None)
            }
            SendArea::AcceptPrice { count } => self.view_counted(col, count, false),
            SendArea::Ready { count } => self.view_counted(col, count, true),
        }
        .into()
    }

    /// What was counted, and the button that sends it.
    fn view_counted<'a>(&'a self, mut col: Column<'a, Msg>, count: u64, can_send: bool) -> Column<'a, Msg> {
        let Some((config, e, _)) = &self.ready else { return col };
        let open = self.is_open(Section::Details);
        let cost = about_cost(config.billing, e.expected().cost);
        col = col.push(
            row![
                text(format!("{} · {cost} · nothing sent yet", plural(count, "article"))).size(SIZE_BODY),
                style::quiet_button(
                    Some(if open { Icon::ChevronDown } else { Icon::ChevronRight }),
                    "Details",
                    style::quiet,
                    Some(Msg::Toggle(Section::Details)),
                ),
            ]
            .spacing(SPACE[2])
            .align_y(Center),
        );
        if open {
            col = col.push(view_details(config, e));
        }
        for note in reused_notes(e) {
            col = col.push(style::note(note));
        }
        let (note, warnings) = estimate_notes(config, e);
        for w in warnings {
            col = col.push(style::note(format!("⚠ {w}")));
        }
        if let Some(note) = note {
            col = col.push(style::note(note));
        }
        self.view_button(col, send_label(config, count), can_send.then_some(Msg::Send))
    }

    /// The button with what must be accepted above it and what it sends below it.
    fn view_button<'a>(&'a self, mut col: Column<'a, Msg>, label: String, press: Option<Msg>) -> Column<'a, Msg> {
        let Ok(config) = self.config() else { return col };
        if self.unpriced(&config) {
            col = col.push(
                style::check(self.form.accept_unknown_cost, "I accept running with unknown pricing")
                    .on_toggle(|on| edit(Edit::AcceptUnknownCost(on))),
            );
        }
        let lookups = self.lists.as_ref().is_some_and(|l| l.place_lookups);
        let mut col = col.push(style::main_button(label, press)).push(style::note(sends_text(&config)));
        if let Some(note) = places_note(lookups && config.tasks.contains(&Task::Entities)) {
            col = col.push(style::note(note));
        }
        col
    }

    /// How the run ended, and where its results are.
    fn view_outcome<'a>(&'a self, o: &'a Outcome) -> Element<'a, Msg> {
        let mut col = column![match &o.text {
            Ok(line) => text(line).size(SIZE_BODY),
            Err(e) => text(e).size(SIZE_BODY).style(style::danger),
        }]
        .spacing(SPACE[2]);
        let mut next = row![].spacing(SPACE[1]);
        if let Some(d) = &o.detail {
            for (label, msg) in links(d.id, &d.config, d.counts) {
                next = next.push(style::quiet_button(None, label, style::quiet, Some(msg)));
            }
            if d.can_start() {
                col = col.push(d.view_start(true));
            }
        }
        next = next.push(style::quiet_button(None, "New analysis", style::quiet, Some(Msg::NewAnalysis)));
        col.push(next.wrap().vertical_spacing(SPACE[1])).into()
    }

    /// One line that sums up a part of the form, with the button that opens the part below it.
    fn changeable<'a>(&self, line: String, section: Section) -> Element<'a, Msg> {
        let label = if self.is_open(section) { "Close" } else { "Change" };
        row![text(line).size(SIZE_BODY), style::quiet_button(None, label, style::quiet, Some(Msg::Toggle(section))),]
            .spacing(SPACE[2])
            .align_y(Center)
            .wrap()
            .vertical_spacing(SPACE[0])
            .into()
    }
}

/// A run that is going: how far it is, and how to stop it.
pub(super) fn view_progress(r: &ActiveRun) -> Element<'_, Msg> {
    let step = if r.total > 0 { format!("{}: {}/{}", r.stage, r.done, r.total) } else { format!("{}…", r.stage) };
    let used = format!("{} tokens · {}", thousands(r.tokens), cost_text(Some(r.config.billing), r.cost));
    let (stopping, cancelled) = (r.control.is_stopping(), r.control.is_cancelled());
    let mut buttons = row![
        style::quiet_button(None, "Pause", style::quiet, (!stopping).then_some(Msg::Pause)),
        style::quiet_button(None, "Cancel", style::quiet, (!cancelled).then_some(Msg::Cancel)),
    ]
    .spacing(SPACE[1])
    .align_y(Center);
    if stopping {
        buttons = buttons.push(style::note(if cancelled { "Stopping…" } else { "Pausing after this request…" }));
    }
    column![
        text(step).size(SIZE_BODY).font(SEMIBOLD),
        text(used).size(SIZE_SMALL).style(style::body),
        buttons,
        style::note(
            "Cancelling stops new requests at once. A request already accepted by the provider may still be charged."
        ),
    ]
    .spacing(SPACE[1])
    .into()
}

/// The estimate in full.
fn view_details<'a>(config: &AnalysisConfig, e: &Estimate) -> Element<'a, Msg> {
    let s = &e.stats;
    let cell = |s: String| text(s).size(SIZE_SMALL).style(style::body);
    let stat = |label: &'static str, value: String| {
        row![style::note(label).width(200), text(value).size(SIZE_SMALL).font(SEMIBOLD)]
    };
    let counts = column![
        stat("Articles matched", thousands(s.matched)),
        stat("Included (max limit)", thousands(s.selected)),
        stat("Distinct after dedup", format!("{} ({} duplicates found locally)", s.distinct, s.local_duplicates)),
        stat("Reusing earlier results", thousands(s.cached)),
        stat("Articles requiring AI", thousands(e.to_send)),
        stat("Story pairs to compare", thousands(e.candidate_pairs)),
        stat("Planned requests", thousands(e.requests)),
    ]
    .spacing(SPACE[0]);

    let mut stages = column![style::note("By stage (expected)")].spacing(SPACE[0]);
    for st in &e.stages {
        stages = stages.push(cell(format!(
            "{}: {}, {} in / {} out tokens",
            st.stage.label(),
            plural(st.requests, "request"),
            thousands(st.expected_input),
            thousands(st.expected_output)
        )));
    }

    let mut costs = column![style::note("Tokens and cost")].spacing(SPACE[0]);
    for (sc, name) in [
        (Scenario::Optimistic, "Optimistic"),
        (Scenario::Expected, "Expected"),
        (Scenario::Conservative, "Conservative"),
    ] {
        let t = &e.scenarios[&sc];
        costs = costs.push(
            row![
                cell(name.into()).width(110),
                cell(format!("{} in", thousands(t.usage.prompt_tokens()))).width(120),
                cell(format!("{} out", thousands(t.usage.output))).width(110),
                text(cost_text(Some(config.billing), t.cost)).size(SIZE_SMALL).font(SEMIBOLD),
            ]
            .spacing(SPACE[1]),
        );
    }
    let limits = &config.limits;
    let notes = column![
        style::note(format!(
            "Worst case if every call uses its full output limit: {} tokens",
            thousands(e.worst_case_tokens)
        )),
        style::note(format!(
            "Limits: {}, {}. Juttusihti checks them before each request; they are not provider billing caps.",
            limits.max_tokens.map_or_else(|| "no token limit".into(), |t| format!("{} tokens", thousands(t))),
            limits.max_cost.map_or_else(|| "no cost limit".into(), limit_usd)
        )),
        style::note(match &e.price_source {
            Some(src) => {
                format!("Prices: {src}. Estimates are not invoices; token counts are local approximations.")
            }
            None => "No price on record for this model.".into(),
        }),
    ]
    .spacing(SPACE[0]);
    let run = format!("{} · {} · {} · {}", config.range_label, config.sent_to(), config.model, paid_with(config));
    container(column![style::note(run), counts, stages, costs, notes].spacing(SPACE[2]))
        .padding(SPACE[2])
        .width(Fill)
        .style(style::card)
        .into()
}

/// The expected cost for the line above the button: "about $0.04", or how else the run is paid.
fn about_cost(billing: Billing, cost: Option<Micros>) -> String {
    const CENT: Micros = 10_000;
    match (billing, cost) {
        (Billing::ApiKey, Some(c)) if c >= CENT => format!("about ${:.2}", c as f64 / 1_000_000.0),
        (Billing::ApiKey, Some(_)) => "less than $0.01".into(),
        (Billing::ChatGptPlan, Some(c)) if c > 0 => format!("about {}", cost_text(Some(billing), cost)),
        _ => cost_text(Some(billing), cost),
    }
}

/// A titled card of ticks that scrolls when it gets long.
fn source_list<'a>(title: &'static str, entries: Column<'a, Msg>) -> Element<'a, Msg> {
    let entries = scrollable(entries.width(Fill).padding(iced::padding::right(SPACE[2])));
    container(column![style::note(title), container(entries).max_height(SOURCES_HEIGHT)].spacing(SPACE[1]))
        .padding(SPACE[2])
        .width(Fill)
        .style(style::card)
        .into()
}

/// The problem, in the danger colour, if it is at one of `fields`.
fn at_field<'a>(problem: Option<&Problem>, fields: &[Field]) -> Option<Element<'a, Msg>> {
    problem.filter(|p| fields.contains(&p.field)).map(|p| danger(p.text.clone()))
}

fn danger<'a>(line: String) -> Element<'a, Msg> {
    text(line).size(SIZE_SMALL).style(style::danger).into()
}

fn edit(e: Edit) -> Msg {
    Msg::Edit(e)
}

/// A text field in the page's size.
fn input<'a>(placeholder: &'a str, value: &'a str, on: fn(String) -> Edit) -> iced::widget::TextInput<'a, Msg> {
    text_input(placeholder, value)
        .style(style::text_input)
        .on_input(move |s| edit(on(s)))
        .size(SIZE_BODY)
        .padding(SPACE[1])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cost_is_said_in_a_few_words() {
        assert_eq!(about_cost(Billing::ApiKey, Some(41_200)), "about $0.04");
        assert_eq!(about_cost(Billing::ApiKey, Some(1_230_000)), "about $1.23");
        assert_eq!(about_cost(Billing::ApiKey, Some(1_200)), "less than $0.01");
        assert_eq!(about_cost(Billing::ApiKey, None), "cost unknown");
        assert_eq!(about_cost(Billing::ChatGptPlan, Some(0)), "on your ChatGPT plan");
        assert_eq!(
            about_cost(Billing::ChatGptPlan, Some(1_200)),
            "about $0.0012 API credit, the rest on your ChatGPT plan"
        );
        assert_eq!(about_cost(Billing::OwnServer, Some(0)), "$0 (your server)");
    }
}
