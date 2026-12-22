//! The figures of a run: the estimate in full, and how far a run is.

use iced::widget::{column, container, row, text};
use iced::{Center, Element, Fill};
use juttusihti_core::analysis::AnalysisConfig;
use juttusihti_core::estimate::{Estimate, Scenario};

use super::form::limit_usd;
use super::{ActiveRun, Msg, plural};
use crate::ai_run::{cost_text, paid_with, thousands};
use crate::style::{self, SEMIBOLD, SIZE_BODY, SIZE_SMALL, SPACE};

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

/// The limits that hold for the run. The form gives a cost limit only to a model with a known price.
pub(super) fn limits_text(config: &AnalysisConfig, e: &Estimate) -> String {
    let limits = &config.limits;
    if let (false, Some(tokens), None) = (e.price_known, limits.max_tokens, limits.max_cost) {
        return format!(
            "Limit: {} tokens. Juttusihti checks it before each request; it is not a provider billing cap.",
            thousands(tokens)
        );
    }
    format!(
        "Limits: {}, {}. Juttusihti checks them before each request; they are not provider billing caps.",
        limits.max_tokens.map_or_else(|| "no token limit".into(), |t| format!("{} tokens", thousands(t))),
        limits.max_cost.map_or_else(|| "no cost limit".into(), limit_usd)
    )
}

/// The estimate in full.
pub(super) fn view_details<'a>(config: &AnalysisConfig, e: &Estimate) -> Element<'a, Msg> {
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
    let notes = column![
        style::note(format!(
            "Worst case if every call uses its full output limit: {} tokens",
            thousands(e.worst_case_tokens)
        )),
        style::note(limits_text(config, e)),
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
