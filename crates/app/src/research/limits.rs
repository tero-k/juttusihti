//! A run that stopped at its own limits: new limits for it, which are saved by the press that
//! resumes it and by nothing else.

use iced::widget::{column, row, text, text_input};
use iced::{Center, Element};
use juttusihti_core::budget::{Limits, Totals, WorstCase};
use juttusihti_core::pricing::Micros;

use super::form::{Field, Problem, limit_usd, local_today, parse_cost_limit, parse_token_limit};
use super::runs::SessionDetail;
use super::{Msg, State};
use crate::ai_run::{thousands, unpriced_problem};
use crate::style::{self, SIZE_BODY, SIZE_SMALL, SPACE};

/// Beside the token box of a run whose model has no known price. It has no cost box, as a cost
/// limit there would stop nothing.
pub(super) const UNPRICED: &str = "The price of this model is not known, so only the token limit can stop the run.";

/// What was typed into a run's limits; none for a box that still shows the saved one.
#[derive(Debug, Clone, Default)]
pub struct Typed {
    pub tokens: Option<String>,
    pub cost: Option<String>,
}

impl Typed {
    /// `saved` with what was typed instead, checked as in step 3. A run without a known price
    /// also keeps a token limit; `next` is the request it could not send.
    fn limits(&self, saved: Limits, next: WorstCase) -> Result<Limits, Problem> {
        let max_tokens = self.tokens.as_deref().map_or(Ok(saved.max_tokens), parse_token_limit)?;
        if next.cost.is_none() && max_tokens.is_none() {
            return Err(Problem { field: Field::Tokens, text: "Enter a token limit.".into() });
        }
        let max_cost = self.cost.as_deref().map_or(Ok(saved.max_cost), parse_cost_limit)?;
        Ok(Limits { max_tokens, max_cost, ..saved })
    }

    /// What the two boxes show; empty for no limit.
    fn shown(&self, saved: &Limits) -> (String, String) {
        let tokens = self.tokens.clone().unwrap_or_else(|| saved.max_tokens.map(|t| t.to_string()).unwrap_or_default());
        let dollars = |c| limit_usd(c).trim_start_matches('$').to_string();
        let cost = self.cost.clone().unwrap_or_else(|| saved.max_cost.map(dollars).unwrap_or_default());
        (tokens, cost)
    }
}

impl SessionDetail {
    /// The request its limits have no room for, if that is what keeps it from going on. Known
    /// from what the run stored: the request it could not send, its limits and what it has used.
    /// Whether the price is known counts as it is now, `priced`, not as it was then; without one,
    /// a run that has no token limit is waiting for one, whatever it would send.
    pub fn stopped_at_limit(&self, priced: bool) -> Option<WorstCase> {
        let refused = self.estimate.as_ref().and_then(|e| e.refused);
        let next = match (refused, priced) {
            (Some(r), true) => WorstCase { cost: r.cost.or(Some(0)), ..r },
            (r, false) => WorstCase { tokens: r.map_or(1, |r| r.tokens), cost: None },
            (None, true) => return None,
        };
        (self.can_start() && !self.config.limits.leave_room(&self.spent, next)).then_some(next)
    }
}

/// The least that would let `next` be sent, for the limits that do not: "10 000 tokens and
/// $0.05". Rounded up.
fn at_least(limits: &Limits, used: &Totals, next: WorstCase) -> String {
    let tokens = used.tokens + next.tokens;
    let tokens = limits
        .max_tokens
        .filter(|max| tokens > *max)
        .map(|_| format!("{} tokens", thousands(tokens.next_multiple_of(1_000))));
    let cost = next.cost.map(|c| used.cost + c);
    let cost = match (limits.max_cost, cost) {
        (Some(max), Some(c)) if c > max => Some(limit_usd(c.next_multiple_of(10_000))),
        _ => None,
    };
    [tokens, cost].into_iter().flatten().collect::<Vec<_>>().join(" and ")
}

fn used_cost(used: &Totals) -> String {
    let cost: Micros = used.cost;
    if used.cost_unknown { "cost unknown".into() } else { format!("{} used", limit_usd(cost)) }
}

impl State {
    /// Whether the price of the run's model is known now.
    fn priced_now(&self, d: &SessionDetail) -> bool {
        let c = &d.config;
        self.catalog.knows_cost(c.provider, &c.model, c.billing, local_today())
    }

    fn stopped_at_limit(&self, d: &SessionDetail) -> Option<WorstCase> {
        d.stopped_at_limit(self.priced_now(d))
    }

    /// Why no new token limit would let the run go on: a cost limit it was sent with cannot hold.
    fn price_gone(&self, d: &SessionDetail) -> Option<String> {
        let max_tokens = Some(u64::MAX);
        let limits = Limits { max_tokens, ..d.config.limits };
        unpriced_problem(&self.catalog, &d.config, &limits).filter(|_| d.can_start())
    }

    /// The limits a press of the run's button starts it with: its own, or the new ones for a run
    /// that stopped at them. None while those are not valid or leave no room.
    pub(super) fn limits_to_start(&self, d: &SessionDetail) -> Option<Limits> {
        let saved = d.config.limits;
        if self.price_gone(d).is_some() {
            return None;
        }
        let Some(next) = self.stopped_at_limit(d) else { return Some(saved) };
        let new = self.typed_limits.get(&d.id).cloned().unwrap_or_default().limits(saved, next).ok()?;
        new.leave_room(&d.spent, next).then_some(new)
    }

    /// What to know before a press: what keeps the run from going on, that the new limits leave
    /// room, or that only its token limit holds.
    fn start_note(&self, d: &SessionDetail) -> Option<String> {
        if let Some(why) = self.price_gone(d) {
            return Some(why);
        }
        let Some(next) = self.stopped_at_limit(d) else {
            return (d.can_start() && !self.priced_now(d)).then(|| UNPRICED.into());
        };
        let typed = self.typed_limits.get(&d.id).cloned().unwrap_or_default();
        let least = |limits: &Limits| {
            let why = if next.cost.is_none() && d.config.limits.max_tokens.is_none() {
                "This run needs a token limit."
            } else {
                "This run stopped at its limits."
            };
            let least = match at_least(limits, &d.spent, next) {
                least if least.is_empty() => least,
                least => format!(" To resume it, allow at least {least}."),
            };
            format!("{why}{least} What it has used still counts.")
        };
        Some(match &typed.limits(d.config.limits, next) {
            Ok(l) if l.leave_room(&d.spent, next) => {
                "These limits leave room to go on. They are saved when you resume the run.".to_string()
            }
            Ok(l) => least(l),
            Err(_) => least(&d.config.limits),
        })
    }

    /// The button that starts or resumes the run, below new limits for it if it stopped at its own.
    pub(super) fn view_start<'a>(&self, d: &SessionDetail) -> Element<'a, Msg> {
        let button = d.view_start(!self.busy() && self.limits_to_start(d).is_some());
        let note = self.start_note(d).map(style::note);
        let next = self.stopped_at_limit(d).filter(|_| self.price_gone(d).is_none());
        let Some(next) = next else { return column![].push(note).push(button).spacing(SPACE[1]).into() };
        let typed = self.typed_limits.get(&d.id).cloned().unwrap_or_default();
        let new = typed.limits(d.config.limits, next);
        let (tokens, cost) = typed.shown(&d.config.limits);
        let field = |label: String, value: &str, on: fn(i64, String) -> Msg| {
            let id = d.id;
            let input = text_input("No limit", value)
                .style(style::text_input)
                .on_input(move |s| on(id, s))
                .size(SIZE_BODY)
                .padding(SPACE[1])
                .width(130);
            column![style::note(label), input].spacing(SPACE[0])
        };
        let tokens = field(format!("Maximum tokens ({} used)", thousands(d.spent.tokens)), &tokens, Msg::RunTokens);
        let cost = match next.cost {
            Some(_) => field(format!("Maximum cost, USD ({})", used_cost(&d.spent)), &cost, Msg::RunCost).into(),
            None => Element::from(style::note(UNPRICED)),
        };
        let fields = row![tokens, cost].spacing(SPACE[3]).align_y(Center);
        let problem = new.err().map(|p| text(p.text).size(SIZE_SMALL).style(style::danger));
        column![].push(note).push(fields).push(problem).push(button).spacing(SPACE[1]).into()
    }
}

#[cfg(test)]
mod tests {
    use juttusihti_core::analysis::Task;
    use juttusihti_core::store::Store;
    use juttusihti_core::{SessionStatus, budget};

    use super::super::{Outcome, SendArea, count_now, read_run};
    use super::*;
    use crate::ai_run::RunEvent;
    use crate::db::Db;

    const NEXT: WorstCase = WorstCase { tokens: 5_000, cost: Some(30_000) };

    /// A page with a paused run open that has used 8 000 tokens and $0.10 of at most
    /// `limits`, and could not send [`NEXT`].
    fn stopped(limits: Limits, refused: Option<WorstCase>) -> (State, i64) {
        stopped_with("gpt-6-luna", limits, refused)
    }

    /// As [`stopped`], with a model of which no price is known.
    fn unpriced(limits: Limits, refused: Option<WorstCase>) -> (State, i64) {
        stopped_with("gpt-unpriced", limits, refused)
    }

    fn stopped_with(model: &str, limits: Limits, refused: Option<WorstCase>) -> (State, i64) {
        let mut store = Store::open_in_memory().unwrap();
        let feed =
            juttusihti_core::NewFeed { url: "https://a.example/f".into(), title: "A".into(), ..Default::default() };
        let feed = store.add_feed(&feed).unwrap();
        let article = juttusihti_core::NewArticle {
            guid: "1".into(),
            url: None,
            title: "One".into(),
            summary: None,
            content: None,
            author: None,
            published_at: Some(juttusihti_core::now()),
            terms: vec![],
        };
        store.ingest(feed, &[article]).unwrap();
        let mut config = juttusihti_core::ai_defaults::AiDefaults::default()
            .quick_config(Default::default(), "All", &[Task::Labels].into())
            .unwrap();
        config.limits = limits;
        config.model = model.into();
        let catalog = juttusihti_core::pricing::Catalog::builtin();
        let (config, estimate, articles) = count_now(&store, config, &catalog).unwrap();
        let id = store.save_estimated_session(&config, &articles, &estimate).unwrap();
        store.set_session_status(id, SessionStatus::Running, None).unwrap();
        store.set_session_status(id, SessionStatus::Paused, Some("in other words")).unwrap();
        store.set_refused_request(id, refused).unwrap();
        let mut d = read_run(&store, id).unwrap();
        d.spent = Totals { tokens: 8_000, cost: 100_000, cost_unknown: false, calls: 2 };
        let mut st = State::new(Db::new(store));
        let _ = st.update(Msg::OpenRun(id));
        let _ = st.update(Msg::RunLoaded(id, Ok(Box::new(d))));
        let _ = st.view();
        (st, id)
    }

    fn limits(tokens: u64, cost: Micros) -> Limits {
        Limits { max_tokens: Some(tokens), max_cost: Some(cost), ..Default::default() }
    }

    fn saved(st: &State, id: i64) -> Limits {
        read_run(&st.db.shared().lock().unwrap(), id).unwrap().config.limits
    }

    #[test]
    fn a_run_at_its_limit_waits_for_limits_with_room() {
        let (mut st, id) = stopped(limits(10_000, 1_000_000), Some(NEXT));
        let can = |st: &State| st.limits_to_start(st.detail(id).unwrap());
        assert_eq!(can(&st), None, "2 000 tokens are left and 5 000 needed");
        assert_eq!(st.update(Msg::Start(id)).units(), 0);
        assert!(st.run.is_none());
        for (typed, room) in [
            ("12 999", None),
            ("13 000", Some(limits(13_000, 1_000_000))),
            ("", Some(Limits { max_tokens: None, ..limits(0, 1_000_000) })),
            ("many", None),
            ("1", None),
        ] {
            let _ = st.update(Msg::RunTokens(id, typed.into()));
            assert_eq!(can(&st), room, "{typed}");
            let _ = st.view();
        }
        let _ = st.update(Msg::RunTokens(id, "20000".into()));
        // The other limit must leave room as well, and is checked as in step 3.
        for (typed, room) in [("0,12", false), ("0.13", true), ("$2", true), ("-1", false), ("x", false), ("", true)] {
            let _ = st.update(Msg::RunCost(id, typed.into()));
            assert_eq!(can(&st).is_some(), room, "{typed}");
        }
        let _ = st.update(Msg::RunCost(id, "0.50".into()));
        assert_eq!(saved(&st, id), limits(10_000, 1_000_000), "typing saves nothing");
        assert!(st.update(Msg::Start(id)).units() > 0);
        assert_eq!(st.run.as_ref().map(|r| r.config.limits), Some(limits(20_000, 500_000)));
        assert_eq!(st.send_area(), SendArea::Running);
        assert_eq!(st.update(Msg::Start(id)).units(), 0, "a second press");
    }

    #[test]
    fn a_run_without_a_known_price_keeps_a_token_limit() {
        // As ✨ sends it: unknown pricing goes ahead only because there is a token limit.
        let saved_limits = Limits { allow_unknown_cost: true, ..limits(10_000, 250_000) };
        let (mut st, id) = unpriced(saved_limits, Some(WorstCase { tokens: 5_000, cost: None }));
        let can = |st: &State| st.limits_to_start(st.detail(id).unwrap());
        for typed in ["", "  "] {
            let _ = st.update(Msg::RunTokens(id, typed.into()));
            assert_eq!(can(&st), None, "nothing would stop the run");
            assert_eq!(st.update(Msg::Start(id)).units(), 0);
            assert!(st.run.is_none());
            let _ = st.view();
        }
        let _ = st.update(Msg::RunTokens(id, "13000".into()));
        assert_eq!(can(&st), Some(Limits { max_tokens: Some(13_000), ..saved_limits }));
        assert!(st.update(Msg::Start(id)).units() > 0);
    }

    #[test]
    fn a_run_saved_without_a_token_limit_asks_for_one() {
        let open = Limits { max_tokens: None, max_cost: Some(250_000), max_calls: None, allow_unknown_cost: true };
        // Paused by the user, or stopped at the cost limit while the price was known.
        for refused in [None, Some(NEXT)] {
            let (mut st, id) = unpriced(open, refused);
            let can = |st: &State| st.limits_to_start(st.detail(id).unwrap());
            let note = |st: &State| st.start_note(st.detail(id).unwrap()).unwrap_or_default();
            assert_eq!(can(&st), None, "{refused:?}");
            assert_eq!(st.update(Msg::Start(id)).units(), 0);
            assert!(note(&st).contains("needs a token limit"), "{}", note(&st));
            let _ = st.update(Msg::RunTokens(id, "7000".into()));
            assert_eq!(can(&st), None, "it has used 8 000");
            assert!(note(&st).contains("allow at least "), "{}", note(&st));
            let _ = st.update(Msg::RunTokens(id, "50000".into()));
            assert_eq!(can(&st), Some(Limits { max_tokens: Some(50_000), ..open }));
            assert!(st.update(Msg::Start(id)).units() > 0);
        }
    }

    #[test]
    fn a_run_whose_cost_limit_no_longer_holds_says_so() {
        // As ✨ sends it, with a cost limit too; paused by the user.
        let sent = Limits { allow_unknown_cost: true, ..limits(50_000, 250_000) };
        let (mut st, id) = unpriced(sent, None);
        let d = st.detail(id).unwrap();
        assert_eq!(st.limits_to_start(d), Some(sent));
        assert_eq!(st.start_note(d).as_deref(), Some(UNPRICED));
        let _ = st.view();
        let mut done = d.clone();
        done.status = SessionStatus::Completed;
        assert_eq!(st.start_note(&done), None);
        assert!(st.update(Msg::Start(id)).units() > 0);
        let (st, id) = stopped(sent, None);
        assert_eq!(st.start_note(st.detail(id).unwrap()), None, "its price is known");
    }

    #[test]
    fn a_run_whose_price_is_gone_cannot_go_on() {
        // It was sent with a known price, so an unknown one was never accepted.
        let sent = limits(10_000, 250_000);
        for refused in [None, Some(NEXT), Some(WorstCase { cost: None, ..NEXT })] {
            let (mut st, id) = unpriced(sent, refused);
            let _ = st.update(Msg::RunTokens(id, "900000".into()));
            let d = st.detail(id).unwrap();
            assert_eq!(st.limits_to_start(d), None, "{refused:?}");
            assert_eq!(
                st.start_note(d).as_deref(),
                Some(
                    "The app does not know the price of gpt-unpriced, so this run cannot keep to its cost limit and \
                     cannot go on. You can send a new run instead."
                )
            );
            assert_eq!(st.update(Msg::Start(id)).units(), 0);
            let _ = st.view();
        }
        // The price has come back since: what it could not send had none, but the limits hold.
        let (mut st, id) = stopped(sent, Some(WorstCase { cost: None, ..NEXT }));
        let note = st.start_note(st.detail(id).unwrap()).unwrap();
        assert!(note.contains("allow at least 13\u{202f}000 tokens."), "{note}");
        let _ = st.update(Msg::RunTokens(id, "13000".into()));
        assert_eq!(st.limits_to_start(st.detail(id).unwrap()), Some(limits(13_000, 250_000)));
    }

    #[test]
    fn other_paused_runs_resume_as_they_are() {
        // Paused by the user; and stopped at a request that fits, now that the others are done.
        for (max, refused) in [(10_000, None), (13_000, Some(NEXT))] {
            let (mut st, id) = stopped(limits(max, 1_000_000), refused);
            let d = st.detail(id).unwrap();
            assert_eq!(st.stopped_at_limit(d), None);
            assert_eq!(st.limits_to_start(d), Some(d.config.limits));
            assert!(st.update(Msg::Start(id)).units() > 0);
        }
        // A run that cannot start has no use for new limits.
        let (mut st, id) = stopped(limits(10_000, 1_000_000), Some(NEXT));
        let mut d = st.detail(id).unwrap().clone();
        assert_eq!(d.stopped_at_limit(true), Some(NEXT));
        d.status = SessionStatus::Running;
        assert_eq!(d.stopped_at_limit(true), None);
        let _ = st.update(Msg::RunLoaded(id, Ok(Box::new(d))));
        assert_eq!(st.update(Msg::Start(id)).units(), 0);
    }

    #[test]
    fn typed_limits_last_until_the_run_has_gone_on() {
        let (mut st, id) = stopped(limits(10_000, 1_000_000), Some(NEXT));
        let detail = st.detail(id).unwrap().clone();
        let _ = st.update(Msg::RunTokens(id, "20000".into()));
        let _ = st.update(Msg::Start(id));
        let _ = st.update(Msg::Run(RunEvent::Finished(Err("no key".into()))));
        assert!(st.typed_limits.contains_key(&id), "it can be tried again");
        // The result shows the same fields as the list.
        let _ = st.update(Msg::RunLoaded(id, Ok(Box::new(detail))));
        assert!(matches!(&st.outcome, Some(Outcome { detail: Some(Ok(_)), .. })));
        let _ = st.view();
        let _ = st.update(Msg::Start(id));
        let _ = st.update(Msg::Run(RunEvent::Finished(Ok(Default::default()))));
        assert!(st.typed_limits.is_empty(), "the saved ones show from now on");
    }

    #[test]
    fn the_note_names_the_limits_in_the_way() {
        let used = Totals { tokens: 8_000, cost: 100_000, cost_unknown: false, calls: 2 };
        let says = |l: Limits| at_least(&l, &used, NEXT);
        assert_eq!(says(limits(10_000, 1_000_000)), "13\u{202f}000 tokens");
        assert_eq!(says(limits(20_000, 129_999)), "$0.13");
        assert_eq!(says(limits(1, 1)), "13\u{202f}000 tokens and $0.13");
        let next = WorstCase { tokens: 5_001, cost: Some(30_001) };
        assert_eq!(at_least(&limits(1, 1), &used, next), "14\u{202f}000 tokens and $0.14");
        assert_eq!(at_least(&budget::Limits::default(), &used, next), "");
        assert_eq!(used_cost(&used), "$0.10 used");
        assert_eq!(used_cost(&Totals { cost_unknown: true, ..used }), "cost unknown");
    }

    #[test]
    fn a_box_shows_the_saved_limit_until_it_is_typed_in() {
        let l = limits(10_000, 1_234_567);
        assert_eq!(Typed::default().shown(&l), ("10000".into(), "1.23".into()));
        assert_eq!(Typed::default().limits(l, NEXT).unwrap(), l, "exactly the saved one, not as it is shown");
        assert_eq!(Typed::default().shown(&Limits::default()), (String::new(), String::new()));
    }
}
