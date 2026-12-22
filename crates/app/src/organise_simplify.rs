//! "Simplify with AI" in the Organise screen: the consent panel (what is sent, the estimate and
//! the per-run limit) and the before-and-after preview of the AI's proposal, edited as a draft.
//! Nothing is sent before the panel's Send, and nothing changes the categories before Apply.

use std::collections::{BTreeSet, HashMap};

use iced::widget::{Space, button, checkbox, column, container, row, scrollable, text, text_input};
use iced::{Center, Element, Fill};
use juttusihti_ai::simplify;
use juttusihti_core::ai_defaults::AiDefaults;
use juttusihti_core::budget::Limits;
use juttusihti_core::categories::{CategoryId, GroupId};
use juttusihti_core::category_compare::COMPARE_KIND;
use juttusihti_core::category_simplify::{DraftTarget, GroupPreview, SimplifyDraft, SimplifyInput};
use juttusihti_core::pricing::{Billing, Catalog, Micros, Price, Provider, Usage};
use juttusihti_core::servers::ServerId;
use juttusihti_core::store::Store;

use crate::ai_run::{cost_text, thousands};
use crate::db::Db;
use crate::icons::{Icon, icon};
use crate::organise::Msg;
use crate::organise_compare::{limit_line, over_limit, run_limits, unknown_note};
use crate::style::{self, SIZE_BODY, SIZE_SMALL, SPACE};
use crate::{ai_run, ai_setup};

/// Why Simplify cannot start while a comparison is pending or running.
pub const FINISH_COMPARE: &str = "Finish or cancel the comparison first.";
/// Why Compare cannot start while a Simplify draft is pending or running.
pub const FINISH_SIMPLIFY: &str = "Finish or cancel Simplify first.";
/// Shown instead of an empty preview when the AI merged nothing.
pub const NOTHING_TO_MERGE: &str = "The AI found nothing to merge. Nothing was saved.";

// ---- consent -------------------------------------------------------------

/// What a Simplify run would send and cost, worked out when the panel opens.
#[derive(Debug, Clone)]
pub struct SimplifyPlan {
    pub provider: Provider,
    /// The self-hosted server, when the provider is one.
    pub server: Option<ServerId>,
    pub billing: Billing,
    pub model: String,
    /// Exactly what is sent.
    pub input: SimplifyInput,
    /// Worst-case tokens (input and output) and their cost.
    pub tokens: u64,
    pub cost: Option<Micros>,
    pub price: Option<Price>,
    pub limits: Limits,
    pub ready: Result<(), String>,
}

impl SimplifyPlan {
    pub fn build(d: &AiDefaults, input: SimplifyInput, price: Option<Price>, ready: Result<(), String>) -> Self {
        let (worst_in, worst_out) = simplify::estimate_tokens(&input);
        let worst = Usage { input: worst_in, output: worst_out, ..Default::default() };
        let cost = price.as_ref().and_then(|p| p.cost(&worst, false));
        Self {
            provider: d.provider,
            server: d.server,
            billing: d.billing(),
            model: d.model().unwrap_or_default(),
            input,
            tokens: worst.total(),
            cost,
            price,
            limits: run_limits(d),
            ready,
        }
    }

    fn categories(&self) -> usize {
        self.input.groups.iter().map(|g| g.categories.len()).sum()
    }

    /// Why Send is disabled, if it is.
    pub fn blocker(&self) -> Option<String> {
        if self.categories() == 0 {
            return Some("No categories to simplify.".into());
        }
        if let Err(e) = &self.ready {
            return Some(e.clone());
        }
        over_limit(&self.limits, self.tokens, self.cost, &self.model)
    }

    /// What is sent, and to whom.
    pub fn sends_line(&self) -> String {
        let categories = match self.categories() {
            1 => "1 category".to_string(),
            n => format!("{n} categories"),
        };
        let groups = match self.input.groups.len() {
            1 => "1 group".to_string(),
            n => format!("{n} groups"),
        };
        format!(
            "Sends your group names and limits, and the names of {categories} in {groups} with up to 5 publisher \
             terms, the article count and whether each is hidden, to {}. Not article text.",
            self.provider
        )
    }

    pub fn estimate_line(&self) -> String {
        format!("Estimate: at most {} tokens, {}", thousands(self.tokens), cost_text(Some(self.billing), self.cost))
    }

    pub fn limit_line(&self) -> String {
        limit_line(self.billing, self.cost, &self.limits)
    }
}

/// The consent panel's state.
#[derive(Debug)]
pub enum SimplifyPanel {
    Planning,
    Ready(Box<SimplifyPlan>),
    /// Sent; waiting for the answer.
    Running(Box<SimplifyPlan>),
    Failed(String),
}

/// Works out what a run for these groups would send and cost. Sends nothing.
pub async fn plan(db: Db, catalog: Catalog, groups: Vec<Option<GroupId>>) -> Result<Box<SimplifyPlan>, String> {
    let mut d = ai_setup::defaults(&db).await?;
    // The clickbait check plays no part here, so its key is not needed.
    d.clickbait.enabled = false;
    let ready = ai_setup::readiness(&db, &d).await;
    let input = db.call(move |s| s.simplify_input(&groups)).await?;
    let price =
        catalog.price_for(d.provider, &d.model().unwrap_or_default(), d.billing(), jiff::ZonedDateTime::now().date());
    Ok(Box::new(SimplifyPlan::build(&d, input, price, ready)))
}

/// Saves a run's draft as the pending one: not when it merges nothing, and not when another
/// draft became pending meanwhile (only one is open at a time).
pub(crate) fn keep(s: &Store, draft: &SimplifyDraft, provider: Provider, model: &str) -> Result<i64, String> {
    if !draft.groups.iter().flat_map(|g| &g.targets).any(|t| t.ticked) {
        return Err(NOTHING_TO_MERGE.into());
    }
    match s.pending_draft_kind().map_err(|e| e.to_string())? {
        Some(COMPARE_KIND) => Err(FINISH_COMPARE.into()),
        Some(_) => Err(FINISH_SIMPLIFY.into()),
        None => s.save_simplify_draft(draft, provider, model).map_err(|e| e.to_string()),
    }
}

/// Sends the consented request and saves the validated answer as the pending draft.
pub async fn run(db: Db, plan: SimplifyPlan) -> Result<(i64, SimplifyDraft), String> {
    let model = ai_run::model_to_send(&plan.model)?;
    let client = ai_run::client(plan.provider, plan.billing, plan.server, &db.shared()).await?;
    let draft = simplify::propose(&client, &model, &plan.input, plan.price.as_ref(), plan.limits, db.shared())
        .await
        .map_err(|e| client.describe_error(&model, &e))?;
    let (saved, provider, model) = (draft.clone(), plan.provider, plan.model.clone());
    let id = db.call(move |s| keep(s, &saved, provider, &model)).await?;
    Ok((id, draft))
}

/// The panel under the header: estimating, consent, progress or the error.
pub fn view_panel(panel: &SimplifyPanel) -> Element<'_, Msg> {
    let close = || style::quiet_button(None, "Close", style::quiet, Some(Msg::CloseSimplify));
    let content: Element<'_, Msg> = match panel {
        SimplifyPanel::Planning => style::note("Estimating…").into(),
        SimplifyPanel::Running(p) => style::note(format!("Asking {} to simplify your categories…", p.provider)).into(),
        SimplifyPanel::Failed(e) => row![text(e).size(SIZE_SMALL).style(style::danger).width(Fill), close()]
            .spacing(SPACE[1])
            .align_y(Center)
            .into(),
        SimplifyPanel::Ready(p) => {
            let small = |line: String| text(line).size(SIZE_SMALL).style(style::body);
            let plan = if p.billing == Billing::ChatGptPlan { " on your ChatGPT plan" } else { "" };
            let mut col = column![
                style::heading("Simplify with AI"),
                style::note(format!("{} · {}{plan}", p.provider, p.model)),
                small(p.sends_line()),
                small(p.estimate_line()),
                style::note(p.limit_line()),
            ]
            .spacing(SPACE[1]);
            if let Some(note) = unknown_note(p.billing, p.cost, &p.model, &p.limits) {
                col = col.push(small(note));
            }
            let blocker = p.blocker();
            if let Some(why) = &blocker {
                col = col.push(text(why.clone()).size(SIZE_SMALL).style(style::danger));
            }
            col.push(
                row![
                    style::main_button("Send", blocker.is_none().then_some(Msg::SendSimplify)),
                    style::quiet_button(None, "Cancel", style::quiet, Some(Msg::CloseSimplify)),
                ]
                .spacing(SPACE[1])
                .align_y(Center),
            )
            .into()
        }
    };
    container(content).padding(SPACE[3]).width(Fill).style(style::card).into()
}

// ---- preview -------------------------------------------------------------

/// The preview's one heading line, after the ✨ icon.
pub(crate) const HEADING: &str = "Simplify — nothing is saved until you apply";

/// A group's count before and after: "41 → 4".
pub fn count_text(p: &GroupPreview) -> String {
    format!("{} → {}", p.before, p.after)
}

/// "6 / 4: still over the limit" when the proposal leaves the group over its limit.
pub fn still_over(p: &GroupPreview) -> Option<String> {
    (p.after > p.limit).then(|| format!("{} / {}: still over the limit", p.after, p.limit))
}

/// Why a target's name waits: the category (and its group) that has it.
pub fn clash_text((name, group): &(String, String)) -> String {
    format!("Same name as your {name} in {group}")
}

fn articles_text(n: u64) -> String {
    if n == 1 { "1 article".into() } else { format!("{n} articles") }
}

/// How the preview shows a target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TargetLine {
    /// One category kept as it is, by its name.
    Stays(String),
    /// Categories merged into one (or one renamed): "← member, member, … n".
    Merge(String),
}

/// How many member names a target's line shows before "… n".
const NAMES_SHOWN: usize = 3;

/// A single category "stays" only while it is unticked under its own (or a blank) name. Typing a
/// name ticks it, so a row being retyped keeps its name field even when cleared.
pub fn describe(t: &DraftTarget, names: &HashMap<CategoryId, String>) -> TargetLine {
    let known: Vec<&str> = t.members.iter().filter_map(|m| names.get(m).map(String::as_str)).collect();
    if let [only] = t.members.as_slice() {
        let own = names.get(only).map_or("", String::as_str);
        // A blank name stands for the member's own.
        if !t.ticked && (t.name.trim().is_empty() || t.name.trim() == own) {
            return TargetLine::Stays(own.to_string());
        }
    }
    let mut line = format!("← {}", known.iter().take(NAMES_SHOWN).copied().collect::<Vec<_>>().join(", "));
    if t.members.len() > NAMES_SHOWN {
        line.push_str(&format!(", … {}", t.members.len()));
    }
    TargetLine::Merge(line)
}

#[derive(Debug, Clone)]
pub enum SimplifyMsg {
    /// Group and target index: ticked or not.
    Tick(usize, usize, bool),
    EditName(usize, usize, String),
    /// Opens or closes a target's member list.
    Open(usize, usize),
    /// Takes a member out of a target; it stays as it is.
    TakeOut(usize, usize, CategoryId),
    Apply,
    Cancel,
}

/// What a preview message asks of the screen.
#[derive(Debug, PartialEq, Eq)]
pub enum SimplifyOutcome {
    None,
    /// The draft changed: store it.
    Changed,
    Approve(Box<SimplifyDraft>),
    Discard,
}

pub struct SimplifyView {
    pub id: i64,
    pub draft: SimplifyDraft,
    /// Targets whose member list is open.
    open: BTreeSet<(usize, usize)>,
    /// Apply or Cancel was pressed: the draft takes no more edits.
    closing: bool,
    /// A save is in flight; only one runs at a time.
    saving: bool,
    /// The draft changed while a save was in flight.
    dirty: bool,
}

impl SimplifyView {
    pub fn new(id: i64, draft: SimplifyDraft) -> Self {
        Self { id, draft, open: BTreeSet::new(), closing: false, saving: false, dirty: false }
    }

    /// Whether Apply or Cancel is running.
    pub fn closing(&self) -> bool {
        self.closing
    }

    /// Apply or Cancel failed: the draft can be edited again.
    pub fn reopen(&mut self) {
        self.closing = false;
    }

    /// Whether Apply can run: no ticked target's name is taken.
    pub fn can_apply(&self, previews: &[GroupPreview]) -> bool {
        !self.closing
            && !self
                .draft
                .groups
                .iter()
                .zip(previews)
                .any(|(g, p)| g.targets.iter().zip(&p.targets).any(|(t, preview)| t.ticked && preview.clash.is_some()))
    }

    /// A save returned. True when the draft changed meanwhile and must be saved again (the
    /// caller sends the current draft).
    pub fn saved(&mut self) -> bool {
        self.saving = false;
        if self.dirty && !self.closing {
            self.dirty = false;
            self.saving = true;
            return true;
        }
        false
    }

    pub fn update(&mut self, msg: SimplifyMsg) -> SimplifyOutcome {
        if self.closing {
            return SimplifyOutcome::None;
        }
        match self.apply(msg) {
            SimplifyOutcome::Changed if self.saving => {
                self.dirty = true;
                SimplifyOutcome::None
            }
            SimplifyOutcome::Changed => {
                self.saving = true;
                SimplifyOutcome::Changed
            }
            o @ (SimplifyOutcome::Approve(_) | SimplifyOutcome::Discard) => {
                self.closing = true;
                o
            }
            SimplifyOutcome::None => SimplifyOutcome::None,
        }
    }

    fn target(&mut self, g: usize, t: usize) -> Option<&mut DraftTarget> {
        self.draft.groups.get_mut(g)?.targets.get_mut(t)
    }

    fn apply(&mut self, msg: SimplifyMsg) -> SimplifyOutcome {
        let changed = |c: bool| if c { SimplifyOutcome::Changed } else { SimplifyOutcome::None };
        match msg {
            SimplifyMsg::Tick(g, t, on) => {
                let Some(target) = self.target(g, t) else { return SimplifyOutcome::None };
                changed(std::mem::replace(&mut target.ticked, on) != on)
            }
            SimplifyMsg::EditName(g, t, typed) => {
                let Some(target) = self.target(g, t) else { return SimplifyOutcome::None };
                if target.name == typed {
                    return SimplifyOutcome::None;
                }
                target.name = typed;
                // A renamed category is applied unless unticked.
                if target.members.len() == 1 {
                    target.ticked = true;
                }
                SimplifyOutcome::Changed
            }
            SimplifyMsg::Open(g, t) => {
                if !self.open.remove(&(g, t)) {
                    self.open.insert((g, t));
                }
                SimplifyOutcome::None
            }
            SimplifyMsg::TakeOut(g, t, member) => {
                let before = self.draft.groups.get(g).map(|x| x.targets.len());
                self.draft.take_out(g, t, member);
                if self.draft.groups.get(g).map(|x| x.targets.len()) == before {
                    return SimplifyOutcome::None;
                }
                // The targets after it moved down one.
                self.open = std::mem::take(&mut self.open)
                    .into_iter()
                    .map(|(og, ot)| if og == g && ot > t { (og, ot + 1) } else { (og, ot) })
                    .collect();
                SimplifyOutcome::Changed
            }
            SimplifyMsg::Apply => SimplifyOutcome::Approve(Box::new(self.draft.clone())),
            SimplifyMsg::Cancel => SimplifyOutcome::Discard,
        }
    }

    // ---- view ----------------------------------------------------------

    pub fn view<'a>(
        &'a self,
        previews: &'a [GroupPreview],
        names: &'a HashMap<CategoryId, String>,
        message: Option<&'a Result<String, String>>,
    ) -> Element<'a, SimplifyMsg> {
        let open = !self.closing;
        let header = row![icon(Icon::Sparkles).size(SIZE_BODY).style(style::accent), style::title(HEADING)]
            .spacing(SPACE[1])
            .align_y(Center);
        let mut body = column![].spacing(SPACE[4]);
        for (gi, g) in self.draft.groups.iter().enumerate() {
            // The preview lags an edit until its save returns; counts show once they match.
            let p = previews.get(gi).filter(|p| p.targets.len() == g.targets.len());
            let mut block = column![].spacing(SPACE[0]);
            let mut heading = row![style::heading(p.map_or("", |p| p.name.as_str())), Space::new().width(Fill)]
                .spacing(SPACE[2])
                .align_y(Center);
            if let Some(p) = p {
                heading =
                    heading.push(text(count_text(p)).size(SIZE_BODY)).push(style::note(format!("(limit {})", p.limit)));
            }
            block = block.push(heading);
            if !g.reason.is_empty() {
                block = block.push(style::note(&g.reason));
            }
            if let Some(over) = p.and_then(still_over) {
                block = block.push(text(over).size(SIZE_SMALL).style(style::danger));
            }
            for (ti, t) in g.targets.iter().enumerate() {
                let preview = p.and_then(|p| p.targets.get(ti));
                block = block.push(self.view_target(gi, ti, t, preview, names, open));
            }
            body = body.push(block);
        }

        let footer = row![
            Space::new().width(Fill),
            style::quiet_button(None, "Cancel", style::quiet, open.then_some(SimplifyMsg::Cancel)),
            style::main_button("Apply", self.can_apply(previews).then_some(SimplifyMsg::Apply)),
        ]
        .spacing(SPACE[1])
        .align_y(Center);
        let mut page = column![header].spacing(SPACE[3]).max_width(900.0);
        if let Some(m) = message {
            page = page.push(style::message(m));
        }
        page = page.push(scrollable(container(body).padding(iced::padding::right(SPACE[3]))).height(Fill)).push(footer);
        container(page).padding(SPACE[4]).width(Fill).height(Fill).into()
    }

    /// One target: `[✓] Name ← member, member, … n › 32 articles`, or `Name stays`.
    fn view_target<'a>(
        &'a self,
        gi: usize,
        ti: usize,
        t: &'a DraftTarget,
        preview: Option<&juttusihti_core::category_simplify::TargetPreview>,
        names: &'a HashMap<CategoryId, String>,
        open: bool,
    ) -> Element<'a, SimplifyMsg> {
        let articles = style::note(preview.map_or_else(String::new, |p| articles_text(p.articles)));
        let mut line = row![].spacing(SPACE[1]).align_y(Center);
        match describe(t, names) {
            TargetLine::Stays(name) => {
                line = line
                    .push(Space::new().width(SIZE_BODY + 4.0))
                    .push(text(name).size(SIZE_BODY))
                    .push(style::note("stays"));
            }
            TargetLine::Merge(from) => {
                let tick = checkbox(t.ticked)
                    .size(SIZE_BODY)
                    .style(style::checkbox)
                    .on_toggle_maybe(open.then_some(move |on| SimplifyMsg::Tick(gi, ti, on)));
                let name = text_input("Name", &t.name)
                    .style(style::text_input)
                    .on_input_maybe(open.then_some(move |s| SimplifyMsg::EditName(gi, ti, s)))
                    .size(SIZE_BODY)
                    .padding(SPACE[0])
                    .width(200);
                line = line.push(tick).push(name).push(style::note(from));
                if t.members.len() > 1 {
                    let expanded = self.open.contains(&(gi, ti));
                    line = line.push(
                        button(icon(if expanded { Icon::ChevronDown } else { Icon::ChevronRight }).size(SIZE_SMALL))
                            .padding([0.0, SPACE[0]])
                            .style(style::row)
                            .on_press(SimplifyMsg::Open(gi, ti)),
                    );
                }
            }
        }
        let mut col = column![line.push(Space::new().width(Fill)).push(articles)].spacing(2.0);
        if let Some(p) = preview.and_then(|p| p.clash.as_ref()).filter(|_| t.ticked) {
            col = col.push(
                container(text(clash_text(p)).size(SIZE_SMALL).style(style::danger))
                    .padding(iced::padding::left(SIZE_BODY + 4.0 + SPACE[1])),
            );
        }
        if t.members.len() > 1 && self.open.contains(&(gi, ti)) {
            for &m in &t.members {
                let name = names.get(&m).map_or("(no longer listed)", String::as_str);
                col = col.push(
                    container(
                        row![
                            text(name).size(SIZE_SMALL).style(style::body),
                            style::quiet_button(
                                None,
                                "Take out",
                                style::quiet,
                                open.then_some(SimplifyMsg::TakeOut(gi, ti, m))
                            ),
                        ]
                        .spacing(SPACE[1])
                        .align_y(Center),
                    )
                    .padding(iced::padding::left(SPACE[4] + SPACE[2])),
                );
            }
        }
        col.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use juttusihti_core::category_simplify::{DraftGroup, SimplifyCategory, SimplifyGroup, TargetPreview};

    fn input(groups: &[usize]) -> SimplifyInput {
        SimplifyInput {
            groups: groups
                .iter()
                .enumerate()
                .map(|(g, &n)| SimplifyGroup {
                    group: Some(g as i64 + 1),
                    name: format!("G{g}"),
                    limit: 4,
                    categories: (0..n)
                        .map(|i| SimplifyCategory {
                            id: (g * 100 + i) as i64,
                            name: format!("c{i}"),
                            articles: 1,
                            terms: vec![],
                            hidden: false,
                        })
                        .collect(),
                })
                .collect(),
        }
    }

    fn plan(input: SimplifyInput) -> SimplifyPlan {
        let d = AiDefaults { billing: Billing::ChatGptPlan, ..Default::default() };
        let price = Some(Price::chatgpt_plan(&d.model().unwrap_or_default()));
        SimplifyPlan::build(&d, input, price, Ok(()))
    }

    #[test]
    fn sends_line_counts_categories_and_groups() {
        assert_eq!(
            plan(input(&[3, 2])).sends_line(),
            "Sends your group names and limits, and the names of 5 categories in 2 groups with up to 5 publisher \
             terms, the article count and whether each is hidden, to OpenAI. Not article text."
        );
        assert_eq!(
            plan(input(&[1])).sends_line(),
            "Sends your group names and limits, and the names of 1 category in 1 group with up to 5 publisher \
             terms, the article count and whether each is hidden, to OpenAI. Not article text."
        );
    }

    #[test]
    fn blocker_when_nothing_to_send_or_over_the_limit() {
        assert_eq!(plan(input(&[0])).blocker().as_deref(), Some("No categories to simplify."));
        assert_eq!(plan(input(&[3])).blocker(), None);
        let p = plan(input(&[3]));
        let tight = SimplifyPlan { limits: Limits { max_tokens: Some(10), ..p.limits }, ..p };
        assert!(tight.blocker().unwrap().contains("more than the per-run limit"));
        assert_eq!(tight.limit_line(), "Limit 10 tokens per run. Your ChatGPT plan's usage limits apply.");
        assert!(tight.estimate_line().starts_with("Estimate: at most "));
    }

    fn names() -> HashMap<CategoryId, String> {
        ["Liiga", "NHL", "Leijonat", "Cale Makar", "Formula 1"]
            .iter()
            .enumerate()
            .map(|(i, n)| (i as i64 + 1, (*n).to_string()))
            .collect()
    }

    fn target(name: &str, members: &[CategoryId], ticked: bool) -> DraftTarget {
        DraftTarget { name: name.into(), members: members.to_vec(), ticked }
    }

    #[test]
    fn target_lines() {
        let n = names();
        assert_eq!(
            describe(&target("Jääkiekko", &[1, 2, 3, 4], true), &n),
            TargetLine::Merge("← Liiga, NHL, Leijonat, … 4".into())
        );
        assert_eq!(describe(&target("Jääkiekko", &[1, 2], true), &n), TargetLine::Merge("← Liiga, NHL".into()));
        assert_eq!(describe(&target("Formula 1", &[5], false), &n), TargetLine::Stays("Formula 1".into()));
        assert_eq!(describe(&target("", &[5], false), &n), TargetLine::Stays("Formula 1".into()), "blank: its own");
        assert_eq!(describe(&target("F1", &[5], true), &n), TargetLine::Merge("← Formula 1".into()), "renamed");
    }

    #[test]
    fn group_lines() {
        let p =
            GroupPreview { group: Some(1), name: "Urheilu".into(), limit: 8, before: 41, after: 4, targets: vec![] };
        assert_eq!(count_text(&p), "41 → 4");
        assert_eq!(still_over(&p), None);
        let over = GroupPreview { limit: 4, after: 6, ..p };
        assert_eq!(still_over(&over).as_deref(), Some("6 / 4: still over the limit"));
        assert_eq!(articles_text(1), "1 article");
        assert_eq!(articles_text(32), "32 articles");
    }

    fn view() -> SimplifyView {
        let draft = SimplifyDraft {
            groups: vec![DraftGroup {
                group: Some(1),
                reason: "By sport.".into(),
                targets: vec![target("Jääkiekko", &[1, 2, 3], true), target("Formula 1", &[5], false)],
            }],
        };
        SimplifyView::new(7, draft)
    }

    #[test]
    fn edits_save_one_at_a_time() {
        let mut v = view();
        assert_eq!(v.update(SimplifyMsg::Tick(0, 0, false)), SimplifyOutcome::Changed);
        assert_eq!(v.update(SimplifyMsg::Tick(0, 0, true)), SimplifyOutcome::None, "a save is in flight");
        assert!(v.draft.groups[0].targets[0].ticked, "the edit is kept");
        assert!(v.saved(), "the second change is saved next");
        assert!(!v.saved());
        assert_eq!(v.update(SimplifyMsg::Tick(0, 0, true)), SimplifyOutcome::None, "no change");
        assert_eq!(v.update(SimplifyMsg::Tick(9, 0, true)), SimplifyOutcome::None, "unknown target");
    }

    #[test]
    fn renaming_one_category_ticks_it() {
        let mut v = view();
        assert_eq!(v.update(SimplifyMsg::EditName(0, 1, "F1".into())), SimplifyOutcome::Changed);
        assert!(v.draft.groups[0].targets[1].ticked);
    }

    #[test]
    fn the_name_field_stays_while_you_retype() {
        let mut v = view();
        v.draft.groups[0].targets[1] = target("F1", &[5], true);
        let n = names();
        assert_eq!(v.update(SimplifyMsg::EditName(0, 1, String::new())), SimplifyOutcome::Changed);
        assert!(
            matches!(describe(&v.draft.groups[0].targets[1], &n), TargetLine::Merge(_)),
            "a cleared name still offers the field"
        );
        let _ = v.view(&[], &n, None);
        v.saved();
        assert_eq!(v.update(SimplifyMsg::EditName(0, 1, "Formula 1".into())), SimplifyOutcome::Changed);
        assert!(matches!(describe(&v.draft.groups[0].targets[1], &n), TargetLine::Merge(_)), "nor its own name");
        v.saved();
        assert_eq!(v.update(SimplifyMsg::EditName(0, 1, "Formula One".into())), SimplifyOutcome::Changed);
        assert_eq!(v.draft.groups[0].targets[1], target("Formula One", &[5], true));
    }

    #[test]
    fn take_out_shifts_open_lists() {
        let mut v = view();
        v.update(SimplifyMsg::Open(0, 1));
        assert_eq!(v.update(SimplifyMsg::TakeOut(0, 0, 2)), SimplifyOutcome::Changed);
        assert!(v.open.contains(&(0, 2)), "the open list follows its target");
        let targets = &v.draft.groups[0].targets;
        assert_eq!(targets[1], target("", &[2], false));
        v.saved();
        assert_eq!(v.update(SimplifyMsg::TakeOut(0, 0, 99)), SimplifyOutcome::None, "not a member");
    }

    #[test]
    fn apply_waits_for_a_clash_and_closes() {
        let mut v = view();
        let clash = TargetPreview { articles: 3, clash: Some(("Talous".into(), "Kotimaa".into())) };
        let fine = TargetPreview { articles: 1, clash: None };
        let p = GroupPreview {
            group: Some(1),
            name: "Urheilu".into(),
            limit: 8,
            before: 4,
            after: 2,
            targets: vec![clash, fine.clone()],
        };
        assert!(!v.can_apply(std::slice::from_ref(&p)));
        let _ = v.view(std::slice::from_ref(&p), &names(), None);
        let unblocked = GroupPreview { targets: vec![fine.clone(), fine], ..p };
        assert!(v.can_apply(std::slice::from_ref(&unblocked)));
        assert!(matches!(v.update(SimplifyMsg::Apply), SimplifyOutcome::Approve(_)));
        assert!(v.closing() && !v.can_apply(&[unblocked]));
        assert_eq!(v.update(SimplifyMsg::Tick(0, 0, false)), SimplifyOutcome::None, "no edits after it");
        v.reopen();
        assert_eq!(v.update(SimplifyMsg::Cancel), SimplifyOutcome::Discard);
    }
}
