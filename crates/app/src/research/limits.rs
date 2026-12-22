//! A run that stopped at its own limits: new limits for it, which are saved by the press that
//! resumes it and by nothing else.

use iced::widget::{column, row, text, text_input};
use iced::{Center, Element};
use juttusihti_core::budget::{Limits, Totals, WorstCase};
use juttusihti_core::pricing::Micros;

use super::form::{Field, Problem, limit_usd, parse_cost_limit, parse_token_limit};
use super::runs::SessionDetail;
use super::{Msg, State};
use crate::ai_run::thousands;
use crate::style::{self, SIZE_BODY, SIZE_SMALL, SPACE};

/// Beside the token box of a run whose model has no known price. It has no cost box, as a cost
/// limit there would stop nothing.
const UNPRICED: &str = "The price of this model is not known, so only the token limit can stop the run.";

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
        if !next.can_be_limited_by(&Limits { max_tokens, ..saved }) {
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
    pub fn stopped_at_limit(&self) -> Option<WorstCase> {
        let refused = self.estimate.as_ref()?.refused?;
        (self.can_start() && !self.config.limits.leave_room(&self.spent, refused)).then_some(refused)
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
    /// The limits a press of the run's button starts it with: its own, or the new ones for a run
    /// that stopped at them. None while those are not valid or leave no room.
    pub(super) fn limits_to_start(&self, d: &SessionDetail) -> Option<Limits> {
        let saved = d.config.limits;
        let Some(next) = d.stopped_at_limit() else { return Some(saved) };
        let new = self.typed_limits.get(&d.id).cloned().unwrap_or_default().limits(saved, next).ok()?;
        new.leave_room(&d.spent, next).then_some(new)
    }

    /// The button that starts or resumes the run, below new limits for it if it stopped at its own.
    pub(super) fn view_start<'a>(&self, d: &SessionDetail) -> Element<'a, Msg> {
        let button = d.view_start(!self.busy() && self.limits_to_start(d).is_some());
        let Some(next) = d.stopped_at_limit() else { return button };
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
        let least = |limits: &Limits| {
            let least = at_least(limits, &d.spent, next);
            format!(
                "This run stopped at its limits. To resume it, allow at least {least}. What it has used still counts."
            )
        };
        let about = match &new {
            Ok(l) if l.leave_room(&d.spent, next) => {
                "These limits leave room to go on. They are saved when you resume the run.".to_string()
            }
            Ok(l) => least(l),
            Err(_) => least(&d.config.limits),
        };
        let problem = new.err().map(|p| text(p.text).size(SIZE_SMALL).style(style::danger));
        column![style::note(about), fields].push(problem).push(button).spacing(SPACE[1]).into()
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
        let (mut st, id) = stopped(saved_limits, Some(WorstCase { tokens: 5_000, cost: None }));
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
    fn other_paused_runs_resume_as_they_are() {
        // Paused by the user; and stopped at a request that fits, now that the others are done.
        for (max, refused) in [(10_000, None), (13_000, Some(NEXT))] {
            let (mut st, id) = stopped(limits(max, 1_000_000), refused);
            let d = st.detail(id).unwrap();
            assert_eq!(d.stopped_at_limit(), None);
            assert_eq!(st.limits_to_start(d), Some(d.config.limits));
            assert!(st.update(Msg::Start(id)).units() > 0);
        }
        // A run that cannot start has no use for new limits.
        let (mut st, id) = stopped(limits(10_000, 1_000_000), Some(NEXT));
        let mut d = st.detail(id).unwrap().clone();
        assert_eq!(d.stopped_at_limit(), Some(NEXT));
        d.status = SessionStatus::Running;
        assert_eq!(d.stopped_at_limit(), None);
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
