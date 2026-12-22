//! The AI analysis form without its widgets: what the user chose, whether it can run, and
//! the one-line texts that sum it up.

use std::collections::BTreeSet;

use iced::widget::text_editor;
use jiff::{ToSpan, ZonedDateTime, civil::Date, tz::TimeZone};
use juttusihti_core::ai_defaults::{AiDefaults, PayWith, Tier, recommended};
use juttusihti_core::analysis::{AnalysisConfig, Depth, Task, WriteIn};
use juttusihti_core::budget::Limits;
use juttusihti_core::pricing::{Billing, Catalog, Micros, Provider, format_usd, usd_to_micros};
use juttusihti_core::search::{SearchQuery, parse_query};
use juttusihti_core::servers::{Server, ServerId, ServerRef};
use juttusihti_core::{Feed, Folder, Label};

use crate::ai_run::thousands;

/// The longest question, in characters.
pub const QUESTION_MAX: usize = 500;

/// Questions to start from, shown under the question box.
pub const EXAMPLES: [&str; 4] = [
    "What are the main arguments for and against the new energy tax?",
    "How do Yle and Helsingin Sanomat differ in how they cover Russia?",
    "What changed in this story, week by week?",
    "Which companies announced layoffs, and how many?",
];

/// Cost and token limits when the AI defaults have none.
const MAX_COST: &str = "1.00";
const MAX_TOKENS: &str = "2000000";

/// Where on the form a problem is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Results,
    Topic,
    Question,
    Dates,
    Query,
    Model,
    Articles,
    Tokens,
    Cost,
}

/// Why the form cannot run, for showing next to its field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub field: Field,
    pub text: String,
}

/// What to do about a search that `parse_query` refused, from what it said.
fn search_problem(error: &str) -> &'static str {
    let says = |part: &str| error.contains(part);
    if says("unterminated quote") {
        "Close the quotation mark in the search, or remove it."
    } else if says("closing parenthesis") || says("missing ')'") {
        "Close the bracket in the search, or remove it."
    } else if says("excluded") {
        "Add a word to look for. A search cannot only leave words out."
    } else if says("inside OR") {
        "Next to OR, use words to look for, not words to leave out."
    } else if says("too long") || says("too many terms") {
        "The search is too long. Use fewer words."
    } else {
        "The search cannot be read. Check its quotation marks, brackets and capitalised words such as OR."
    }
}

impl Problem {
    fn new(field: Field, text: impl Into<String>) -> Self {
        Self { field, text: text.into() }
    }
}

pub struct Form {
    pub from: String,
    pub to: String,
    /// The date boxes are shown instead of a quick range.
    pub other_dates: bool,
    /// The quick range last chosen: the last so many days, or this month for 0.
    range: u32,
    pub query: String,
    pub feeds: BTreeSet<i64>,
    pub folders: BTreeSet<i64>,
    pub labels: BTreeSet<i64>,
    /// Counts only while the date boxes, where it is ticked, are shown.
    pub require_date: bool,
    pub provider: Provider,
    pub pay_with: PayWith,
    /// The self-hosted server, when the provider is `OpenaiCompatible`.
    pub server: Option<ServerId>,
    /// Changed through [`Form::set_model`].
    pub model: String,
    pub depth: Depth,
    pub tasks: BTreeSet<Task>,
    /// The topic for [`Task::Relevance`].
    pub criteria: String,
    pub question: text_editor::Content,
    /// The language of the summary and the answer.
    pub write_in: WriteIn,
    pub max_articles: String,
    pub max_tokens: String,
    pub max_cost: String,
    pub reuse_cache: bool,
    pub accept_unknown_cost: bool,
    /// The AI defaults last filled in, without their tasks.
    applied: Option<AiDefaults>,
}

impl Form {
    pub fn new(today: Date) -> Self {
        let provider = Provider::Anthropic;
        Self {
            from: show_date(range_start(30, today)),
            to: show_date(today),
            other_dates: false,
            range: 30,
            query: String::new(),
            feeds: BTreeSet::new(),
            folders: BTreeSet::new(),
            labels: BTreeSet::new(),
            require_date: false,
            provider,
            pay_with: PayWith::ApiKey,
            server: None,
            model: fast_model(provider),
            depth: Depth::HeadlinesAndDescriptions,
            tasks: [Task::Labels, Task::Related].into_iter().collect(),
            criteria: String::new(),
            question: text_editor::Content::new(),
            write_in: WriteIn::default(),
            max_articles: "500".into(),
            max_tokens: MAX_TOKENS.into(),
            max_cost: MAX_COST.into(),
            reuse_cache: true,
            accept_unknown_cost: false,
            applied: None,
        }
    }

    /// Validates the form into a configuration. A model that is not `priced` runs under a token
    /// limit, and has no cost limit, which could not hold.
    pub fn config(&self, defaults: &AiDefaults, servers: &[Server], priced: bool) -> Result<AnalysisConfig, Problem> {
        let question = self.question.text().trim().to_string();
        if self.tasks.is_empty() && question.is_empty() {
            return Err(Problem::new(Field::Results, "Choose at least one result, or ask a question."));
        }
        let topic = self.tasks.contains(&Task::Relevance).then(|| self.criteria.trim().to_string());
        if topic.as_deref() == Some("") {
            return Err(Problem::new(Field::Topic, "Name the topic to look for."));
        }
        let length = question.chars().count();
        if length > QUESTION_MAX {
            let text = format!("Keep the question to {QUESTION_MAX} characters (now {length}).");
            return Err(Problem::new(Field::Question, text));
        }
        let dates = |text: &str| Problem::new(Field::Dates, text);
        let from = parse_date(&self.from).ok_or_else(|| dates("Start date is not a valid date (use d.m.yyyy)."))?;
        let to = parse_date(&self.to).ok_or_else(|| dates("End date is not a valid date (use d.m.yyyy)."))?;
        if to < from {
            return Err(dates("The end date is before the start date."));
        }
        // Inclusive end date in the UI, exclusive bound internally.
        let from_ts = local_midnight(from).ok_or_else(|| dates("Start date cannot be represented in local time."))?;
        let to_ts = to
            .tomorrow()
            .ok()
            .and_then(local_midnight)
            .ok_or_else(|| dates("End date cannot be represented in local time."))?;
        if let Err(e) = parse_query(&self.query) {
            return Err(Problem::new(Field::Query, search_problem(&e.to_string())));
        }
        if self.model.trim().is_empty() {
            return Err(Problem::new(Field::Model, "Choose or enter a model."));
        }
        let max_articles = whole_number(&self.max_articles, Field::Articles, "Maximum articles")?.unwrap_or(500);
        if max_articles == 0 || max_articles > 100_000 {
            return Err(Problem::new(Field::Articles, "Maximum articles must be between 1 and 100 000."));
        }
        let max_cost = if priced { parse_cost_limit(&self.max_cost)? } else { None };
        let max_tokens = parse_token_limit(&self.max_tokens)?;
        if !priced && max_tokens.is_none() {
            return Err(Problem::new(Field::Tokens, "The price of this model is not known. Enter a token limit."));
        }
        // The clickbait check and parallelism follow the AI defaults.
        let mut clickbait = defaults.clickbait.clone();
        let mut billing = Billing::ApiKey;
        if self.provider == Provider::Openai {
            self.pay_with.apply(&mut billing, &mut clickbait);
        }
        let mut server = None;
        let mut parallel_requests = defaults.parallel_requests;
        if self.provider == Provider::OpenaiCompatible {
            let s = self
                .chosen_server(servers)
                .ok_or_else(|| Problem::new(Field::Model, "Pick a server, or add one under AI setup."))?;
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
                require_published_date: self.require_date && self.other_dates,
                ..Default::default()
            },
            range_label: format!("{} – {}{}", show_date(from), show_date(to), iana_hint()),
            provider: self.provider,
            server,
            billing,
            model: self.model.trim().to_string(),
            depth: self.depth,
            tasks: self.tasks.clone(),
            limits: Limits { max_tokens, max_cost, max_calls: None, allow_unknown_cost: self.accept_unknown_cost },
            max_articles: max_articles as u32,
            reuse_cached: self.reuse_cache,
            use_batch: false,
            relevance_criteria: topic,
            clickbait,
            parallel_requests,
            question: (!question.is_empty()).then_some(question),
            write_in: Some(self.write_in),
        })
    }

    /// Whether the run writes a summary or an answer, so that its language can be chosen.
    pub fn writes_text(&self) -> bool {
        self.tasks.contains(&Task::Summary) || !self.question.text().trim().is_empty()
    }

    /// Fills step 3 from the AI defaults the first time and whenever they have changed; true if
    /// it did. The language is taken the first time and when the default language itself has
    /// changed. Their tasks are taken only the first time: the ✨ panel saves its own there on
    /// every run. Maximum articles is not taken, as theirs is meant for ✨.
    pub fn apply_defaults(&mut self, d: &AiDefaults) -> bool {
        let new = AiDefaults { tasks: BTreeSet::new(), ..d.clone() };
        if self.applied.as_ref() == Some(&new) {
            return false;
        }
        if self.applied.is_none() {
            self.tasks = d.tasks.clone();
        }
        if self.applied.as_ref().is_none_or(|applied| applied.write_in != d.write_in) {
            self.write_in = d.write_in;
        }
        self.provider = d.provider;
        self.pay_with = d.pay_with();
        self.server = d.server;
        self.set_model(d.model().unwrap_or_default());
        self.max_cost =
            d.max_cost.map_or_else(|| MAX_COST.into(), |c| limit_usd(c).trim_start_matches('$').to_string());
        self.max_tokens = d.max_tokens.map_or_else(|| MAX_TOKENS.into(), |t| t.to_string());
        self.applied = Some(new);
        true
    }

    /// Every change of the model goes through here: unknown pricing was accepted for the old one.
    pub fn set_model(&mut self, model: String) {
        self.model = model;
        self.accept_unknown_cost = false;
    }

    /// Changes the provider, starting from its recommended fast model.
    pub fn set_provider(&mut self, provider: Provider) {
        self.provider = provider;
        if provider != Provider::Openai {
            self.pay_with = PayWith::ApiKey;
        }
        self.set_model(fast_model(provider));
    }

    /// Changes the self-hosted server; its model is still to be picked.
    pub fn set_server(&mut self, server: ServerId) {
        self.server = Some(server);
        self.set_model(String::new());
    }

    /// The chosen server, if it still exists.
    pub fn chosen_server<'a>(&self, servers: &'a [Server]) -> Option<&'a Server> {
        servers.iter().find(|s| Some(s.id) == self.server)
    }

    /// Whether `catalog` knows what the chosen model costs, as the run would be paid. True until
    /// there is a model.
    pub fn priced(&self, catalog: &Catalog, servers: &[Server]) -> bool {
        let model = self.model.trim();
        let billing = match self.chosen_server(servers) {
            _ if self.on_plan() => Billing::ChatGptPlan,
            Some(s) if self.provider == Provider::OpenaiCompatible && s.home => Billing::OwnServer,
            _ => Billing::ApiKey,
        };
        model.is_empty() || catalog.knows_cost(self.provider, model, billing, local_today())
    }

    /// Whether the run is paid with a ChatGPT plan.
    pub fn on_plan(&self) -> bool {
        self.provider == Provider::Openai && self.pay_with != PayWith::ApiKey
    }

    /// Sets the dates to a quick range ending `today`: the last `days` days, or this month for 0.
    pub fn set_range(&mut self, days: u32, today: Date) {
        self.other_dates = false;
        self.range = days;
        self.from = show_date(range_start(days, today));
        self.to = show_date(today);
    }

    /// The quick range in use; none while other dates are typed.
    pub fn current_range(&self) -> Option<u32> {
        (!self.other_dates).then_some(self.range)
    }

    /// Moves a quick range chosen on an earlier day to end `today`.
    pub fn refresh_range(&mut self, today: Date) {
        if let Some(days) = self.current_range() {
            self.set_range(days, today);
        }
    }

    /// Drops chosen feeds, folders and labels that no longer exist.
    pub fn keep_existing(&mut self, feeds: &[Feed], folders: &[Folder], labels: &[Label]) {
        self.feeds.retain(|id| feeds.iter().any(|f| f.id == *id));
        self.folders.retain(|id| folders.iter().any(|f| f.id == *id));
        self.labels.retain(|id| labels.iter().any(|l| l.id == *id));
    }

    /// "All sources", "Yle.fi | Tuoreimmat" or "3 sources · 2 labels".
    pub fn sources_text(&self, feeds: &[Feed], folders: &[Folder]) -> String {
        let mut names = folders
            .iter()
            .filter(|f| self.folders.contains(&f.id))
            .map(|f| &f.name)
            .chain(feeds.iter().filter(|f| self.feeds.contains(&f.id)).map(|f| &f.title));
        let sources = match self.folders.len() + self.feeds.len() {
            0 => "All sources".to_string(),
            1 => names.next().cloned().unwrap_or_else(|| "1 source".into()),
            n => format!("{n} sources"),
        };
        match self.labels.len() {
            0 => sources,
            1 => format!("{sources} · 1 label"),
            n => format!("{sources} · {n} labels"),
        }
    }

    /// "OpenAI · gpt-6-luna · headlines and descriptions · at most $1.00" (`server_name` is the
    /// chosen server's name, if the provider is a server that still exists). With `tokens_first`
    /// the token limit stands in the cost limit's place, as the run would reach it first; if the
    /// model is not `priced` it always does, as no other limit holds.
    pub fn how_text(&self, server_name: Option<&str>, tokens_first: bool, priced: bool) -> String {
        let provider = server_name.unwrap_or(self.provider.label());
        let model = match self.model.trim() {
            "" => "—",
            m => m,
        };
        let plan = if self.on_plan() { " on your ChatGPT plan" } else { "" };
        let content = match self.depth {
            Depth::Headlines => "headlines",
            Depth::HeadlinesAndDescriptions => "headlines and descriptions",
            Depth::FullText => "headlines and archived text",
        };
        let tokens = parse_token_limit(&self.max_tokens).ok().flatten().filter(|_| tokens_first || !priced);
        let limit = match (tokens, parse_cost_limit(&self.max_cost)) {
            (Some(t), _) => format!("at most {} tokens", thousands(t)),
            (None, _) if !priced => "no token limit".into(),
            (None, Ok(Some(c))) => format!("at most {}", limit_usd(c)),
            (None, Ok(None)) => "no cost limit".into(),
            // Shown as typed; the problem itself stands at the field.
            (None, Err(_)) => format!("at most {}", self.max_cost.trim()),
        };
        format!("{provider} · {model}{plan} · {content} · {limit}")
    }

    /// `d` with the provider, model and way to pay chosen here, for `ai_setup::readiness`.
    pub fn as_defaults(&self, d: &AiDefaults) -> AiDefaults {
        let model = self.model.trim();
        let mut d = AiDefaults {
            provider: self.provider,
            server: self.server,
            model: (!model.is_empty()).then(|| model.to_string()),
            ..d.clone()
        };
        self.pay_with.apply(&mut d.billing, &mut d.clickbait);
        d
    }
}

/// What a run sends, for the line under a button that starts it.
pub fn sends_text(config: &AnalysisConfig) -> String {
    let content = match config.depth {
        Depth::Headlines => "the headline",
        Depth::HeadlinesAndDescriptions => "the headline and description",
        Depth::FullText => "the headline and archived text",
    };
    let mut text = format!("Sends {content} of each article to {}.", config.sent_to());
    text.push_str(&own_words_text(config));
    if config.check_on_api_credit() {
        text.push_str(" Uses your ChatGPT plan, and API credit for the clickbait check.");
    } else if config.billing == Billing::ChatGptPlan {
        text.push_str(" Uses your ChatGPT plan.");
    }
    text
}

/// The part of [`sends_text`] about what the user wrote: the question, the topic and the labels.
fn own_words_text(config: &AnalysisConfig) -> String {
    let asks = config.question().is_some();
    let topic = config.tasks.contains(&Task::Relevance) && config.relevance_criteria.is_some();
    let labels = config.tasks.contains(&Task::Labels);
    let parts: Vec<&str> = [(asks, "your question"), (topic, "your topic"), (labels, "the names of your labels")]
        .into_iter()
        .filter_map(|(sent, what)| sent.then_some(what))
        .collect();
    let (list, verb) = match parts[..] {
        [] => return String::new(),
        [one] => (one.to_string(), if labels { "go" } else { "goes" }),
        [ref first @ .., last] => (format!("{} and {last}", first.join(", ")), "go"),
    };
    // Every part starts with a plain "y" or "t".
    let list = format!("{}{}", list[..1].to_uppercase(), &list[1..]);
    let origins = if asks { ", with each article's source and date" } else { "" };
    format!(" {list} {verb} too{origins}.")
}

/// The first line of a question, for showing it in one row.
pub fn first_line(question: &str) -> String {
    const SHOWN: usize = 80;
    let line = question.trim().lines().next().unwrap_or_default();
    if line.chars().count() <= SHOWN {
        return line.to_string();
    }
    let cut: String = line.chars().take(SHOWN).collect();
    format!("{}…", cut.trim_end())
}

/// A cost limit: two decimals when it is whole cents, else as costs are shown.
pub fn limit_usd(limit: Micros) -> String {
    if limit.is_multiple_of(10_000) { format!("${:.2}", limit as f64 / 1_000_000.0) } else { format_usd(limit) }
}

/// The provider's recommended fast model; empty for a self-hosted server, whose model is picked.
fn fast_model(provider: Provider) -> String {
    recommended(provider, Tier::Fast).map(|r| r.model.to_string()).unwrap_or_default()
}

/// The token limit typed in a box; none when it is empty.
pub fn parse_token_limit(s: &str) -> Result<Option<u64>, Problem> {
    whole_number(s, Field::Tokens, "Maximum tokens")
}

/// The cost limit typed in a box; none when it is empty.
pub fn parse_cost_limit(s: &str) -> Result<Option<Micros>, Problem> {
    let t = s.trim().trim_start_matches('$').replace(',', ".");
    if t.is_empty() {
        return Ok(None);
    }
    let dollars: f64 = t.parse().map_err(|_| Problem::new(Field::Cost, "Maximum cost must be a number of dollars."))?;
    usd_to_micros(dollars).map(Some).map_err(|e| Problem::new(Field::Cost, e.to_string()))
}

/// The number typed in a box, spaces allowed; none when it is empty.
fn whole_number(s: &str, field: Field, what: &str) -> Result<Option<u64>, Problem> {
    let t = s.trim().replace([' ', '\u{a0}'], "");
    if t.is_empty() {
        return Ok(None);
    }
    t.parse().map(Some).map_err(|_| Problem::new(field, format!("{what} must be a whole number.")))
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
pub fn local_today() -> Date {
    ZonedDateTime::now().date()
}

/// First day of a quick range ending `today`: the last `days` days, or this month for 0.
fn range_start(days: u32, today: Date) -> Date {
    if days == 0 { today.first_of_month() } else { today - (i64::from(days) - 1).days() }
}

/// " (UTC+03:00)" style hint for the current local offset.
pub fn iana_hint() -> String {
    format!(" (UTC{})", ZonedDateTime::now().strftime("%:z"))
}

#[cfg(test)]
mod tests {
    use juttusihti_core::pricing::Billing;

    use super::*;

    fn today() -> Date {
        jiff::civil::date(2026, 12, 22)
    }

    fn form() -> Form {
        Form::new(today())
    }

    fn server(id: ServerId, name: &str) -> Server {
        Server { id, name: name.into(), base_url: "http://192.168.1.50:11434".into(), home: true }
    }

    fn config(f: &Form) -> Result<AnalysisConfig, Problem> {
        f.config(&AiDefaults::default(), &[server(1, "Spark")], true)
    }

    fn asking(question: &str) -> Form {
        Form { tasks: BTreeSet::new(), question: text_editor::Content::with_text(question), ..form() }
    }

    #[test]
    fn problems_name_their_field() {
        let relevance: BTreeSet<Task> = [Task::Relevance].into_iter().collect();
        let long = "ä".repeat(512);
        let cases = [
            (
                Form { tasks: BTreeSet::new(), ..form() },
                Field::Results,
                "Choose at least one result, or ask a question.",
            ),
            (Form { tasks: relevance, criteria: "  ".into(), ..form() }, Field::Topic, "Name the topic to look for."),
            (asking(&long), Field::Question, "Keep the question to 500 characters (now 512)."),
            (
                Form { from: "31.2.2026".into(), ..form() },
                Field::Dates,
                "Start date is not a valid date (use d.m.yyyy).",
            ),
            (Form { to: "soon".into(), ..form() }, Field::Dates, "End date is not a valid date (use d.m.yyyy)."),
            (Form { to: "1.1.2020".into(), ..form() }, Field::Dates, "The end date is before the start date."),
            // The day after it, where the range ends, does not exist.
            (Form { to: "31.12.9999".into(), ..form() }, Field::Dates, "End date cannot be represented in local time."),
            (
                Form { query: "\"energy".into(), ..form() },
                Field::Query,
                "Close the quotation mark in the search, or remove it.",
            ),
            (
                Form { query: "-sport".into(), ..form() },
                Field::Query,
                "Add a word to look for. A search cannot only leave words out.",
            ),
            (
                Form { query: "-sport -\"ice hockey\"".into(), ..form() },
                Field::Query,
                "Add a word to look for. A search cannot only leave words out.",
            ),
            (
                Form { query: "sport OR -energy".into(), ..form() },
                Field::Query,
                "Next to OR, use words to look for, not words to leave out.",
            ),
            (
                Form { query: "(energy OR oil".into(), ..form() },
                Field::Query,
                "Close the bracket in the search, or remove it.",
            ),
            (
                Form { query: "energy)".into(), ..form() },
                Field::Query,
                "The search cannot be read. Check its quotation marks, brackets and capitalised words such as OR.",
            ),
            (Form { model: " ".into(), ..form() }, Field::Model, "Choose or enter a model."),
            (
                Form { provider: Provider::OpenaiCompatible, ..form() },
                Field::Model,
                "Pick a server, or add one under AI setup.",
            ),
            (Form { max_articles: "x".into(), ..form() }, Field::Articles, "Maximum articles must be a whole number."),
            (
                Form { max_articles: "0".into(), ..form() },
                Field::Articles,
                "Maximum articles must be between 1 and 100 000.",
            ),
            (Form { max_tokens: "1.5".into(), ..form() }, Field::Tokens, "Maximum tokens must be a whole number."),
            (Form { max_cost: "abc".into(), ..form() }, Field::Cost, "Maximum cost must be a number of dollars."),
        ];
        for (f, field, text) in cases {
            assert_eq!(config(&f).unwrap_err(), Problem { field, text: text.into() });
        }
        assert_eq!(config(&Form { max_cost: "-1".into(), ..form() }).unwrap_err().field, Field::Cost);
        // The first problem on the page comes first.
        let all_wrong = Form { from: String::new(), model: String::new(), ..asking("") };
        assert_eq!(config(&all_wrong).unwrap_err().field, Field::Results);
    }

    #[test]
    fn an_empty_or_working_search_is_no_problem() {
        for query in ["", "  ", "energy", "\"energy prices\" OR oil*", "energy -sport", "title:oil (gas OR coal)"] {
            assert_eq!(config(&Form { query: query.into(), ..form() }).unwrap().scope.text, query.trim());
        }
        let long = Form { query: "energy ".repeat(2_000), ..form() };
        let problem = Problem { field: Field::Query, text: "The search is too long. Use fewer words.".into() };
        assert_eq!(config(&long).unwrap_err(), problem);
    }

    #[test]
    fn a_question_alone_is_enough() {
        let c = config(&asking("  What changed?\n")).unwrap();
        assert!(c.tasks.is_empty());
        assert_eq!(c.question(), Some("What changed?"));
        assert_eq!(config(&form()).unwrap().question, None);
        assert_eq!(config(&asking(" \n ")).unwrap_err().field, Field::Results);
        assert!(config(&asking(&format!(" {}\n", "ä".repeat(500)))).is_ok());
        assert_eq!(config(&asking(&"ä".repeat(501))).unwrap_err().field, Field::Question);
    }

    #[test]
    fn defaults_fill_step_three_again_only_when_they_change() {
        let mut f = form();
        let d = AiDefaults::default();
        assert!(f.apply_defaults(&d));
        assert_eq!((f.provider, f.model.as_str(), f.max_cost.as_str()), (Provider::Openai, "gpt-6-luna", "0.25"));
        assert_eq!(f.tasks, d.tasks);
        assert_eq!((f.max_articles.as_str(), f.max_tokens.as_str()), ("500", "500000"));

        f.max_cost = "3".into();
        assert!(!f.apply_defaults(&d));
        // The ✨ panel saves the tasks it ran with.
        let quick = AiDefaults { tasks: [Task::Summary].into_iter().collect(), ..d.clone() };
        assert!(!f.apply_defaults(&quick));
        assert_eq!(f.max_cost, "3");

        f.tasks = [Task::Entities].into_iter().collect();
        f.accept_unknown_cost = true;
        let changed = AiDefaults { provider: Provider::Mistral, max_cost: None, max_tokens: None, ..quick };
        assert!(f.apply_defaults(&changed));
        assert_eq!((f.provider, f.model.as_str()), (Provider::Mistral, "mistral-small-2603"));
        assert_eq!((f.max_cost.as_str(), f.max_tokens.as_str()), ("1.00", "2000000"));
        assert_eq!(f.tasks, [Task::Entities].into_iter().collect());
        assert!(!f.accept_unknown_cost);
    }

    #[test]
    fn the_language_can_be_chosen_when_something_is_written() {
        let with = |tasks: &[Task], question: &str| Form { tasks: tasks.iter().copied().collect(), ..asking(question) };
        assert!(!with(&[Task::Labels, Task::Headlines], "").writes_text());
        assert!(!with(&[Task::Labels], " \n ").writes_text(), "a blank question asks nothing");
        assert!(with(&[Task::Summary], "").writes_text());
        assert!(with(&[], "Why?").writes_text());
    }

    #[test]
    fn the_language_starts_from_ai_setup_and_goes_with_the_run() {
        let mut f = Form { write_in: WriteIn::English, ..asking("Miksi?") };
        assert_eq!(config(&f).unwrap().write_in, Some(WriteIn::English));
        let d = AiDefaults::default();
        assert!(f.apply_defaults(&d));
        assert_eq!(config(&f).unwrap().write_in, Some(WriteIn::Articles));
        f.write_in = WriteIn::English;
        assert!(!f.apply_defaults(&d));
        assert!(f.apply_defaults(&AiDefaults { max_cost: Some(500_000), ..d.clone() }));
        assert_eq!(f.max_cost, "0.50");
        assert_eq!(f.write_in, WriteIn::English, "only a new default language replaces the one chosen here");
        f.write_in = WriteIn::Articles;
        let english = AiDefaults { write_in: WriteIn::English, ..d.clone() };
        assert!(f.apply_defaults(&english));
        assert_eq!(config(&f).unwrap().write_in, Some(WriteIn::English));
        assert!(f.apply_defaults(&d));
        assert_eq!(config(&f).unwrap().write_in, Some(WriteIn::Articles));
    }

    #[test]
    fn a_new_model_needs_unknown_pricing_accepted_again() {
        let changes: [fn(&mut Form); 3] =
            [|f| f.set_model("other".into()), |f| f.set_provider(Provider::Gemini), |f| f.set_server(2)];
        for change in changes {
            let mut f = Form { accept_unknown_cost: true, ..form() };
            assert!(config(&f).unwrap().limits.allow_unknown_cost);
            change(&mut f);
            assert!(!f.accept_unknown_cost);
        }
    }

    #[test]
    fn one_line_texts() {
        let folder = |id, name: &str| Folder { id, name: name.into() };
        let feed = |id, title: &str| Feed {
            id,
            url: String::new(),
            title: title.into(),
            site_url: None,
            folder_id: None,
            etag: None,
            last_modified: None,
            last_fetched_at: None,
            last_error: None,
            default_category_id: None,
            category_group_id: None,
        };
        let feeds = [feed(1, "Yle.fi | Tuoreimmat"), feed(2, "HS")];
        let folders = [folder(1, "News")];
        let sources = |feeds_on: &[i64], folders_on: &[i64], labels: &[i64]| {
            let set = |ids: &[i64]| ids.iter().copied().collect();
            Form { feeds: set(feeds_on), folders: set(folders_on), labels: set(labels), ..form() }
                .sources_text(&feeds, &folders)
        };
        assert_eq!(sources(&[], &[], &[]), "All sources");
        assert_eq!(sources(&[1], &[], &[]), "Yle.fi | Tuoreimmat");
        assert_eq!(sources(&[], &[1], &[]), "News");
        assert_eq!(sources(&[1, 2], &[1], &[]), "3 sources");
        assert_eq!(sources(&[], &[], &[7]), "All sources · 1 label");
        assert_eq!(sources(&[1, 2], &[1], &[7, 8]), "3 sources · 2 labels");

        let openai = || Form { provider: Provider::Openai, model: "gpt-6-luna".into(), ..form() };
        assert_eq!(
            openai().how_text(None, false, true),
            "OpenAI · gpt-6-luna · headlines and descriptions · at most $1.00"
        );
        let plan = Form { pay_with: PayWith::ChatGptPlan, max_cost: " ".into(), depth: Depth::Headlines, ..openai() };
        assert_eq!(
            plan.how_text(None, false, true),
            "OpenAI · gpt-6-luna on your ChatGPT plan · headlines · no cost limit"
        );
        let own = Form {
            provider: Provider::OpenaiCompatible,
            server: Some(1),
            model: "qwen3:14b".into(),
            depth: Depth::FullText,
            max_cost: "2,5".into(),
            ..form()
        };
        assert_eq!(
            own.how_text(Some("Spark"), false, true),
            "Spark · qwen3:14b · headlines and archived text · at most $2.50"
        );

        let sends = |f: &Form| sends_text(&config(f).unwrap());
        assert_eq!(
            sends(&openai()),
            "Sends the headline and description of each article to OpenAI. The names of your labels go too."
        );
        assert_eq!(
            sends(&own),
            "Sends the headline and archived text of each article to Spark. The names of your labels go too."
        );
        assert_eq!(
            sends(&plan),
            "Sends the headline of each article to OpenAI. The names of your labels go too. Uses your ChatGPT plan."
        );
        let split = Form {
            pay_with: PayWith::Split,
            tasks: [Task::Headlines].into_iter().collect(),
            question: text_editor::Content::with_text("Why?"),
            ..openai()
        };
        assert_eq!(
            sends(&split),
            "Sends the headline and description of each article to OpenAI. Your question goes too, with each \
             article's source and date. Uses your ChatGPT plan, and API credit for the clickbait check."
        );
    }

    #[test]
    fn everything_of_yours_that_is_sent_is_named() {
        let sends = |tasks: &[Task], question: &str| {
            let f = Form {
                provider: Provider::Openai,
                tasks: tasks.iter().copied().collect(),
                criteria: "energy".into(),
                ..asking(question)
            };
            let text = sends_text(&config(&f).unwrap());
            text.strip_prefix("Sends the headline and description of each article to OpenAI.").unwrap().to_string()
        };
        let (labels, topic) = (Task::Labels, Task::Relevance);
        assert_eq!(sends(&[Task::Summary, Task::Related, Task::Entities, Task::Headlines], ""), "");
        assert_eq!(sends(&[labels], ""), " The names of your labels go too.");
        assert_eq!(sends(&[topic], ""), " Your topic goes too.");
        assert_eq!(sends(&[labels, topic], ""), " Your topic and the names of your labels go too.");
        assert_eq!(sends(&[], "Why?"), " Your question goes too, with each article's source and date.");
        assert_eq!(
            sends(&[topic], "Why?"),
            " Your question and your topic go too, with each article's source and date."
        );
        assert_eq!(
            sends(&[labels, topic], "Why?"),
            " Your question, your topic and the names of your labels go too, with each article's source and date."
        );
        // A run saved without a topic has none to send.
        let mut saved = config(&Form { criteria: "energy".into(), tasks: [topic].into(), ..form() }).unwrap();
        saved.relevance_criteria = None;
        assert!(!sends_text(&saved).contains("topic"));
    }

    #[test]
    fn whole_cents_show_two_decimals() {
        let texts = [0, 10_000, 250_000, 1_000_000, 12_500, 2_505_000].map(limit_usd);
        assert_eq!(texts, ["$0.00", "$0.01", "$0.25", "$1.00", "$0.0125", "$2.50"]);
        let quarter = Form { max_cost: "0.25".into(), ..form() };
        assert!(quarter.how_text(None, false, true).ends_with(" · at most $0.25"));
        // The token limit instead, when it would stop the run first and there is one.
        assert!(quarter.how_text(None, true, true).ends_with(" · at most 2\u{202f}000\u{202f}000 tokens"));
        let unlimited = Form { max_tokens: String::new(), max_cost: "0.25".into(), ..Form::new(local_today()) };
        assert!(unlimited.how_text(None, true, true).ends_with(" · at most $0.25"));
    }

    #[test]
    fn a_question_shows_as_one_line() {
        assert_eq!(first_line(" Why?\nAnd how? "), "Why?");
        assert_eq!(first_line(&"ä".repeat(80)), "ä".repeat(80));
        assert_eq!(first_line(&"ä".repeat(81)), format!("{}…", "ä".repeat(80)));
    }

    #[test]
    fn a_quick_range_follows_the_day() {
        let mut f = form();
        assert_eq!(f.current_range(), Some(30));
        f.set_range(7, today());
        f.refresh_range(today().tomorrow().unwrap());
        assert_eq!((f.from.as_str(), f.to.as_str()), ("17.12.2026", "23.12.2026"));
        f.other_dates = true;
        f.require_date = true;
        f.refresh_range(today());
        assert_eq!((f.current_range(), f.to.as_str()), (None, "23.12.2026"));
        assert!(config(&f).unwrap().scope.require_published_date);
        // Its box is out of sight with a quick range, so it does not count.
        f.set_range(30, today());
        assert!(!config(&f).unwrap().scope.require_published_date);
    }

    #[test]
    fn the_topic_is_sent_only_when_ticked() {
        let mut f = Form { criteria: " energy ".into(), ..form() };
        assert_eq!(config(&f).unwrap().relevance_criteria, None);
        f.tasks.insert(Task::Relevance);
        assert_eq!(config(&f).unwrap().relevance_criteria.as_deref(), Some("energy"));
    }

    #[test]
    fn config_uses_the_chosen_server() {
        let f = Form { provider: Provider::OpenaiCompatible, server: Some(1), model: "qwen3:14b".into(), ..form() };
        let c = config(&f).unwrap();
        assert_eq!(c.server, Some(ServerRef { id: 1, name: "Spark".into() }));
        assert_eq!((c.billing, c.parallel_requests), (Billing::OwnServer, 1));
    }

    #[test]
    fn readiness_is_asked_for_the_choices_on_the_form() {
        let d = AiDefaults::default();
        let mut f = form();
        f.apply_defaults(&d);
        f.pay_with = PayWith::Split;
        assert!(f.as_defaults(&d).check_on_api_credit());
        f.set_provider(Provider::Gemini);
        let plan = AiDefaults { billing: Billing::ChatGptPlan, ..d };
        let asked = f.as_defaults(&plan);
        assert_eq!((asked.provider, asked.billing()), (Provider::Gemini, Billing::ApiKey));
        assert_eq!(asked.model, Some(f.model.clone()));
        f.provider = Provider::OpenaiCompatible;
        f.set_server(2);
        let asked = f.as_defaults(&plan);
        assert_eq!((asked.server, asked.model()), (Some(2), None));
    }

    #[test]
    fn parses_finnish_and_iso_dates() {
        assert_eq!(parse_date("1.10.2026"), Date::new(2026, 10, 1).ok());
        assert_eq!(parse_date("01.10.2026"), Date::new(2026, 10, 1).ok());
        assert_eq!(parse_date("2026-10-01"), Date::new(2026, 10, 1).ok());
        assert_eq!(parse_date("31.2.2026"), None);
    }

    #[test]
    fn local_midnights_are_a_day_apart_or_dst_adjusted() {
        let d = jiff::civil::date(2026, 10, 1);
        let a = local_midnight(d).unwrap();
        let b = local_midnight(d.tomorrow().unwrap()).unwrap();
        assert!((b - a - 86_400).abs() <= 3_600);
    }
}
