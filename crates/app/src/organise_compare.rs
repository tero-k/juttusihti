//! "Compare with AI" in the Organise screen: the consent panel (what is sent, the estimate and
//! the per-run limit) and the comparison of the AI's own categories with yours, row by row.
//! Nothing is sent before the panel's Send, and nothing changes the categories before Apply.

use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;

use iced::widget::{Space, button, column, container, pick_list, row, scrollable, text, text_input, tooltip};
use iced::{Center, Element, Fill, Length};
use juttusihti_ai::categorize::{self, MAX_TERMS};
use juttusihti_core::ai_defaults::AiDefaults;
use juttusihti_core::budget::Limits;
use juttusihti_core::categories::{CategoryId, Group, TermId, TermRow};
use juttusihti_core::category_compare::{AiMerge, MergeEdit};
use juttusihti_core::category_compare::{
    AiProposal, Choice, CompareDraft, CompareInput, GroupEdit, GroupRef, MAX_HEADLINES, Mine, Move, Pairing, Row, Rows,
    Stay, Target, ai_name, moves,
};
use juttusihti_core::category_compare_merge::{
    MergedView, addable, effective_merge, effective_merges, merge_name, mergeable, merged_rows,
};
use juttusihti_core::category_limits::{Detail, Fill as Room};
use juttusihti_core::estimate::unknown_price_note;
use juttusihti_core::pricing::{Billing, Catalog, Micros, Price, Provider, Usage, format_usd};
use juttusihti_core::servers::ServerId;

use crate::ai_run::{cost_text, thousands};
use crate::db::Db;
use crate::icons::{Icon, icon};
use crate::organise::{Msg, NAME_ID};
use crate::style::{self, SIZE_BODY, SIZE_SMALL, SPACE};
use crate::{ai_run, ai_setup};

// ---- consent -------------------------------------------------------------

/// What a compare run would send and cost, worked out when the panel opens.
#[derive(Debug, Clone)]
pub struct ComparePlan {
    pub provider: Provider,
    /// The self-hosted server, when the provider is one.
    pub server: Option<ServerId>,
    pub billing: Billing,
    pub model: String,
    /// Exactly what is sent.
    pub input: CompareInput,
    /// Worst-case tokens (input and output) and their cost.
    pub tokens: u64,
    pub cost: Option<Micros>,
    pub price: Option<Price>,
    pub limits: Limits,
    pub ready: Result<(), String>,
}

impl ComparePlan {
    pub fn build(d: &AiDefaults, input: CompareInput, price: Option<Price>, ready: Result<(), String>) -> Self {
        let (worst_in, worst_out) = categorize::estimate_tokens(&input);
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

    /// Why Send is disabled, if it is.
    pub fn blocker(&self) -> Option<String> {
        if self.input.terms.is_empty() {
            return Some("No publisher terms to compare yet.".into());
        }
        if let Err(e) = &self.ready {
            return Some(e.clone());
        }
        over_limit(&self.limits, self.tokens, self.cost, &self.model)
    }

    /// What is sent, and to whom.
    pub fn sends_line(&self) -> String {
        let terms = match self.input.terms.len() {
            1 => "1 publisher term with its feed name".to_string(),
            n => format!("{n} publisher terms with their feed names"),
        };
        let headlines = match self.input.headlines.len() {
            0 => String::new(),
            1 => ", 1 headline".into(),
            n => format!(", {n} headlines"),
        };
        let provider = self.provider;
        match self.input.mine.len() {
            0 => format!("Sends {terms}{headlines} and your group names and limits to {provider}."),
            1 => format!(
                "Sends {terms}{headlines}, your group names and limits, and your 1 category name with its group and terms to {provider}."
            ),
            n => format!(
                "Sends {terms}{headlines}, your group names and limits, and your {n} category names with their groups and terms to {provider}."
            ),
        }
    }

    pub fn estimate_line(&self) -> String {
        format!("Estimate: at most {} tokens, {}", thousands(self.tokens), cost_text(Some(self.billing), self.cost))
    }

    pub fn limit_line(&self) -> String {
        limit_line(self.billing, self.cost, &self.limits)
    }
}

/// The per-run limits of a category run, as the quick analysis: the user's
/// token and cost limits, and a known price.
pub(crate) fn run_limits(d: &AiDefaults) -> Limits {
    Limits {
        max_tokens: d.max_tokens,
        max_cost: d.max_cost,
        max_calls: None,
        allow_unknown_cost: d.max_tokens.is_some(),
    }
}

/// Why a run of at most `tokens` costing `cost` may not be sent under `limits`.
pub(crate) fn over_limit(limits: &Limits, tokens: u64, cost: Option<Micros>, model: &str) -> Option<String> {
    if limits.max_tokens.is_some_and(|max| tokens > max) {
        return Some(format!("This could use up to {} tokens, more than the per-run limit.", thousands(tokens)));
    }
    match (limits.max_cost, cost) {
        // No price and no token limit: nothing bounds the run.
        (_, None) if limits.max_tokens.is_none() => Some(unknown_price_note(model, None)),
        (Some(_), None) if !limits.allow_unknown_cost => {
            Some(format!("The price of {model} is unknown, so its cost cannot be limited."))
        }
        (Some(max), Some(c)) if c > max => {
            Some(format!("This could cost up to {}, more than the per-run limit.", format_usd(c)))
        }
        _ => None,
    }
}

/// The note for an unpriced API-key run that goes ahead under a token limit.
pub(crate) fn unknown_note(billing: Billing, cost: Option<Micros>, model: &str, limits: &Limits) -> Option<String> {
    (billing == Billing::ApiKey && cost.is_none() && limits.max_tokens.is_some())
        .then(|| unknown_price_note(model, limits.max_tokens))
}

/// The limits that hold for a run of at most `cost`; a cost limit cannot without a known price.
pub(crate) fn limit_line(billing: Billing, cost: Option<Micros>, limits: &Limits) -> String {
    let mut parts = Vec::new();
    if billing == Billing::ApiKey
        && cost.is_some()
        && let Some(c) = limits.max_cost
    {
        parts.push(format_usd(c));
    }
    if let Some(t) = limits.max_tokens {
        parts.push(format!("{} tokens", thousands(t)));
    }
    let limit = if parts.is_empty() {
        "No per-run limit.".to_string()
    } else {
        format!("Limit {} per run.", parts.join(" and "))
    };
    match billing {
        Billing::ChatGptPlan => format!("{limit} Your ChatGPT plan's usage limits apply."),
        Billing::ApiKey => limit,
        Billing::OwnServer => format!("{limit} No charge on your own server."),
    }
}

/// The consent panel's state.
#[derive(Debug)]
pub enum Panel {
    Planning,
    Ready(Box<ComparePlan>),
    /// Sent; waiting for the answer.
    Running(Box<ComparePlan>),
    Failed(String),
}

/// Works out what a run would send and cost. Sends nothing.
pub async fn plan(db: Db, catalog: Catalog) -> Result<Box<ComparePlan>, String> {
    let mut d = ai_setup::defaults(&db).await?;
    // The clickbait check plays no part here, so its key is not needed.
    d.clickbait.enabled = false;
    let ready = ai_setup::readiness(&db, &d).await;
    let input = db.call(|s| s.compare_input(MAX_TERMS, MAX_HEADLINES)).await?;
    let price =
        catalog.price_for(d.provider, &d.model().unwrap_or_default(), d.billing(), jiff::ZonedDateTime::now().date());
    Ok(Box::new(ComparePlan::build(&d, input, price, ready)))
}

/// Shown instead of an empty comparison when the AI proposed nothing.
pub(crate) const NO_CATEGORIES: &str = "The AI suggested no categories. Nothing was saved.";

/// The proposal, or why nothing is saved for it.
pub(crate) fn nonempty(p: AiProposal) -> Result<AiProposal, String> {
    if p.is_empty() { Err(NO_CATEGORIES.into()) } else { Ok(p) }
}

/// A run's saved draft, with your categories as they were when it was saved.
#[derive(Debug, Clone)]
pub struct Proposed {
    pub id: i64,
    pub draft: Box<CompareDraft>,
    pub mine: Vec<Mine>,
}

/// Sends the consented request and saves the validated answer as the pending draft.
pub async fn run(db: Db, plan: ComparePlan) -> Result<Proposed, String> {
    let model = ai_run::model_to_send(&plan.model)?;
    let client = ai_run::client(plan.provider, plan.billing, plan.server, &db.shared()).await?;
    let proposal = categorize::propose(&client, &model, &plan.input, plan.price.as_ref(), plan.limits, db.shared())
        .await
        .map_err(|e| client.describe_error(&model, &e))?;
    let draft = CompareDraft::from_proposal(nonempty(proposal)?);
    let (saved, provider, model) = (draft.clone(), plan.provider, plan.model.clone());
    let (id, mine) = db
        .call(move |s| {
            juttusihti_core::Result::Ok((s.save_compare_draft(&saved, provider, &model)?, s.compare_mine()?))
        })
        .await?;
    Ok(Proposed { id, draft: Box::new(draft), mine })
}

/// The panel under the header: estimating, consent, progress or the error.
pub fn view_panel(panel: &Panel) -> Element<'_, Msg> {
    let close = || style::quiet_button(None, "Close", style::quiet, Some(Msg::CloseSuggest));
    let content: Element<'_, Msg> = match panel {
        Panel::Planning => style::note("Estimating…").into(),
        Panel::Running(p) => style::note(format!("Asking {} for its categories…", p.provider)).into(),
        Panel::Failed(e) => row![text(e).size(SIZE_SMALL).style(style::danger).width(Fill), close()]
            .spacing(SPACE[1])
            .align_y(Center)
            .into(),
        Panel::Ready(p) => {
            let small = |line: String| text(line).size(SIZE_SMALL).style(style::body);
            let plan = if p.billing == Billing::ChatGptPlan { " on your ChatGPT plan" } else { "" };
            let mut col = column![
                style::heading("Compare with AI"),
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
                    style::main_button("Send", blocker.is_none().then_some(Msg::SendSuggest)),
                    style::quiet_button(None, "Cancel", style::quiet, Some(Msg::CloseSuggest)),
                ]
                .spacing(SPACE[1])
                .align_y(Center),
            )
            .into()
        }
    };
    container(content).padding(SPACE[3]).width(Fill).style(style::card).into()
}

// ---- comparison ----------------------------------------------------------

#[derive(Debug, Clone)]
pub enum CompareMsg {
    Choose(u32, Choice),
    /// Every pair takes the AI's category.
    AllAi,
    /// Every pair keeps yours.
    AllMine,
    StartRename(u32),
    EditName(String),
    SaveName,
    Escape,
    SetGroup(u32, Option<GroupRef>),
    /// Opens or closes a row's "Pair with…" menu (one is open at a time).
    PairMenu(u32),
    PairWith(u32, Pairing),
    ToggleTerms(u32),
    /// Show or hide the rows the AI filed into yours.
    ToggleJoined,
    /// Show or hide your categories the AI has no match for.
    ToggleKept,
    /// Merge (true) or Skip (false) one of the AI's merges.
    MergeChoice(u32, bool),
    EditMergeName(u32, String),
    /// One of yours joins, or leaves, one of the AI's merges.
    AddMergeMember(u32, CategoryId),
    RemoveMergeMember(u32, CategoryId),
    Apply,
    Cancel,
}

/// What a comparison message asks of the screen.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    None,
    /// The draft changed: store it.
    Changed,
    Focus,
    /// The draft changed (a name typed in the field that closed) and a new name field opened:
    /// store it and focus the field.
    ChangedAndFocus,
    /// Apply this draft: the shown one, with each row's pairing and choice fixed as shown.
    Approve(Box<CompareDraft>),
    Discard,
}

pub struct Compare {
    pub id: i64,
    pub draft: CompareDraft,
    /// Terms left for a later run (known right after a run only).
    pub more_terms: usize,
    /// The AI category whose name is being edited, with what is typed.
    editing: Option<(u32, String)>,
    /// The AI category whose "Pair with…" menu is open; only its list is built.
    pair_menu: Option<u32>,
    expanded: BTreeSet<u32>,
    /// The rows the AI filed into yours are shown (folded into one line otherwise).
    pub(crate) show_joined: bool,
    /// Your categories the AI has no match for are shown (folded into one line otherwise).
    pub(crate) show_kept: bool,
    /// Apply or Cancel was pressed: the draft takes no more edits.
    closing: bool,
    fill: Room,
    detail: Detail,
    /// A save is in flight; only one runs at a time.
    saving: bool,
    /// The draft changed while a save was in flight.
    dirty: bool,
}

/// The pairing a row shows: `With` its category, or `None` for a new one.
fn shown_pairing(r: &Rows, temp: u32) -> Option<Pairing> {
    r.rows.iter().find_map(|row| match *row {
        Row::Pair { ai, mine, .. } if ai == temp => Some(Pairing::With(mine)),
        Row::New { ai, .. } if ai == temp => Some(Pairing::None),
        _ => None,
    })
}

/// The draft with every row's pairing and choice fixed as `shown`, so Apply does what was
/// shown even if the categories changed meanwhile (pairing falls back only for one that is gone).
fn frozen(draft: &CompareDraft, shown: &Rows, mine: &[Mine]) -> CompareDraft {
    let merges = effective_merges(draft, mine);
    let mut out = draft.clone();
    for row in &shown.rows {
        let (temp, pairing, choice) = match *row {
            Row::Pair { ai, mine, choice, .. } => (ai, Pairing::With(mine), choice),
            Row::New { ai, choice } => (ai, Pairing::None, choice),
            Row::Kept { .. } => continue,
        };
        let e = out.edits.entry(temp).or_default();
        // A pairing to a merged-away category shows as its merge's kept one; keep the original,
        // so a merge that cannot run at Apply does not move the row onto the kept category.
        let redirected = match (e.pairing, pairing) {
            (Pairing::With(from), Pairing::With(to)) => {
                from != to && merges.iter().any(|m| m.kept == to && m.members.contains(&from))
            }
            _ => false,
        };
        if !redirected {
            e.pairing = pairing;
        }
        e.choice = Some(choice);
    }
    out
}

/// Whether Apply must wait: a new category would repeat a name.
fn apply_blocked(r: &Rows) -> bool {
    !r.name_taken.is_empty() || !r.name_clash.is_empty() || !r.full.is_empty() || !r.merge_name_taken.is_empty()
}

impl Compare {
    pub fn new(id: i64, draft: CompareDraft, more_terms: usize) -> Self {
        Self {
            id,
            draft,
            more_terms,
            editing: None,
            pair_menu: None,
            expanded: BTreeSet::new(),
            show_joined: false,
            show_kept: false,
            closing: false,
            saving: false,
            dirty: false,
            fill: Room::empty(Detail::Detailed),
            detail: Detail::Detailed,
        }
    }

    /// How full the groups are, which decides the rows that would overfill one.
    pub fn set_limits(&mut self, fill: Room, detail: Detail) {
        self.fill = fill;
        self.detail = detail;
    }

    /// The rows as they stand once the accepted merges ran.
    fn rows(&self, mine: &[Mine]) -> Rows {
        merged_rows(&self.draft, mine, &self.fill, self.detail).1
    }

    /// The category of yours the AI filed its category `temp` into, while the row still pairs
    /// with it (or with the category a merge keeps in its place).
    #[cfg(test)]
    pub(crate) fn joined_to(&self, temp: u32, mine: &[Mine]) -> Option<CategoryId> {
        let (v, r) = merged_rows(&self.draft, mine, &self.fill, self.detail);
        self.joined(&v, &r).remove(&temp)
    }

    /// The rows folded into the "match yours" line: those the AI filed into yours, unless a
    /// row has a problem to show (it then stays in the list, where its note is seen).
    fn folded_in(
        &self,
        joined: &HashMap<u32, CategoryId>,
        r: &Rows,
        mine: &[Mine],
        kept: &BTreeSet<CategoryId>,
    ) -> BTreeSet<u32> {
        joined.keys().copied().filter(|t| !row_notes(r, mine, kept, *t).iter().any(|n| n.1)).collect()
    }

    #[cfg(test)]
    pub(crate) fn folded(&self, mine: &[Mine]) -> BTreeSet<u32> {
        let (v, r) = merged_rows(&self.draft, mine, &self.fill, self.detail);
        let kept = v.draft.proposal.merges.iter().map(|m| m.kept).collect();
        self.folded_in(&self.joined(&v, &r), &r, mine, &kept)
    }

    #[cfg(test)]
    pub(crate) fn joined_line(&self, mine: &[Mine]) -> Option<String> {
        let r = self.rows(mine);
        let folded = self.folded(mine);
        (!folded.is_empty()).then(|| joined_text(folded.len(), added_as_new(&r, &folded)))
    }

    /// The note when nothing is added, merged or reshaped (but not when the sets match: that
    /// has its own line).
    fn nothing_in(&self, r: &Rows, folded: &BTreeSet<u32>, mine: &[Mine]) -> Option<String> {
        let decides = r.rows.iter().any(|x| match *x {
            Row::Pair { ai, .. } | Row::New { ai, .. } => !folded.contains(&ai),
            Row::Kept { .. } => false,
        });
        if decides || r.matches_yours || !self.shown_merges(mine).is_empty() || added_as_new(r, folded) > 0 {
            return None;
        }
        Some(if folded.is_empty() {
            "Nothing to add or merge.".to_string()
        } else {
            "Nothing to add or merge: the AI's categories fit into yours. Apply files their new terms into your categories."
                .to_string()
        })
    }

    #[cfg(test)]
    pub(crate) fn nothing_line(&self, mine: &[Mine]) -> Option<String> {
        self.nothing_in(&self.rows(mine), &self.folded(mine), mine)
    }

    #[cfg(test)]
    pub(crate) fn kept_line(&self, mine: &[Mine]) -> Option<String> {
        let n = self.rows(mine).rows.iter().filter(|x| matches!(x, Row::Kept { .. })).count();
        (n > 0).then(|| kept_text(n))
    }

    /// Every row the AI filed into one of yours, with the category it shows.
    fn joined(&self, v: &MergedView, r: &Rows) -> HashMap<u32, CategoryId> {
        r.rows
            .iter()
            .filter_map(|row| {
                let Row::Pair { ai, mine: shown, .. } = *row else { return None };
                let into = self.draft.proposal.categories.iter().find(|c| c.temp == ai)?.into?;
                let via_merge = v.draft.proposal.merges.iter().any(|m| m.kept == shown && m.members.contains(&into));
                (shown == into || via_merge).then_some((ai, shown))
            })
            .collect()
    }

    /// The choices of a pair row: Join or Add as new where the AI filed it into one of yours.
    #[cfg(test)]
    pub(crate) fn pair_options(&self, temp: u32, mine: &[Mine]) -> Vec<(Choice, String)> {
        let (v, r) = merged_rows(&self.draft, mine, &self.fill, self.detail);
        let joined = self.joined(&v, &r).get(&temp).and_then(|id| v.mine.iter().find(|m| m.id == *id));
        pair_options(joined.map(|m| m.name.as_str()))
    }

    /// Whether Apply or Cancel is running.
    pub fn closing(&self) -> bool {
        self.closing
    }

    /// Apply or Cancel failed: the draft can be edited again.
    pub fn reopen(&mut self) {
        self.closing = false;
    }

    /// Whether a name field is open (Esc closes it).
    pub fn editing(&self) -> bool {
        self.editing.is_some()
    }

    /// Whether a "Pair with…" menu is open (Esc closes it).
    pub fn menu_open(&self) -> bool {
        self.pair_menu.is_some()
    }

    /// A save returned. True when the draft changed meanwhile and must be
    /// saved again (the caller sends the current draft).
    pub fn saved(&mut self) -> bool {
        self.saving = false;
        if self.dirty && !self.closing {
            self.dirty = false;
            self.saving = true;
            return true;
        }
        false
    }

    pub fn update(&mut self, msg: CompareMsg, mine: &[Mine]) -> Outcome {
        if self.closing {
            return Outcome::None;
        }
        match self.apply(msg, mine) {
            Outcome::Changed if self.saving => {
                self.dirty = true;
                Outcome::None
            }
            Outcome::Changed => {
                self.saving = true;
                Outcome::Changed
            }
            Outcome::ChangedAndFocus if self.saving => {
                self.dirty = true;
                Outcome::Focus
            }
            Outcome::ChangedAndFocus => {
                self.saving = true;
                Outcome::ChangedAndFocus
            }
            o @ (Outcome::Approve(_) | Outcome::Discard) => {
                self.closing = true;
                self.editing = None;
                self.pair_menu = None;
                o
            }
            o => o,
        }
    }

    fn apply(&mut self, msg: CompareMsg, mine: &[Mine]) -> Outcome {
        let changed = |c: bool| if c { Outcome::Changed } else { Outcome::None };
        match msg {
            CompareMsg::Choose(temp, c) => {
                if !self.known(temp) {
                    return Outcome::None;
                }
                let e = self.draft.edits.entry(temp).or_default();
                changed(e.choice.replace(c) != Some(c))
            }
            CompareMsg::AllAi => changed(self.choose_pairs(Choice::Ai, mine)),
            CompareMsg::AllMine => changed(self.choose_pairs(Choice::Yours, mine)),
            CompareMsg::StartRename(temp) => {
                let saved = self.save_typed();
                self.editing = self.known(temp).then(|| (temp, ai_name(&self.draft, temp).to_string()));
                match (saved, self.editing.is_some()) {
                    (true, true) => Outcome::ChangedAndFocus,
                    (false, true) => Outcome::Focus,
                    (saved, false) => changed(saved),
                }
            }
            CompareMsg::EditName(s) => {
                if let Some((_, typed)) = &mut self.editing {
                    *typed = s;
                }
                Outcome::None
            }
            CompareMsg::SaveName => changed(self.save_typed()),
            CompareMsg::Escape => {
                self.editing = None;
                self.pair_menu = None;
                Outcome::None
            }
            CompareMsg::PairMenu(temp) => {
                let open = self.known(temp) && self.pair_menu != Some(temp);
                self.pair_menu = open.then_some(temp);
                Outcome::None
            }
            CompareMsg::SetGroup(temp, g) => {
                if !self.known(temp) {
                    return Outcome::None;
                }
                let e = self.draft.edits.entry(temp).or_default();
                changed(std::mem::replace(&mut e.group, GroupEdit::Set(g)) != GroupEdit::Set(g))
            }
            CompareMsg::PairWith(temp, p) => {
                self.pair_menu = None;
                if !self.known(temp) {
                    return Outcome::None;
                }
                // Picking what the row already shows changes nothing (and keeps its choice).
                if shown_pairing(&self.rows(mine), temp) == Some(p) {
                    return Outcome::None;
                }
                let e = self.draft.edits.entry(temp).or_default();
                if e.pairing == p {
                    return Outcome::None;
                }
                // A new pairing starts from that row kind's default choice.
                e.pairing = p;
                e.choice = None;
                Outcome::Changed
            }
            CompareMsg::ToggleJoined => {
                self.show_joined = !self.show_joined;
                Outcome::None
            }
            CompareMsg::ToggleKept => {
                self.show_kept = !self.show_kept;
                Outcome::None
            }
            CompareMsg::ToggleTerms(temp) => {
                if !self.expanded.remove(&temp) {
                    self.expanded.insert(temp);
                }
                Outcome::None
            }
            CompareMsg::MergeChoice(temp, merge) => {
                if !self.draft.proposal.merges.iter().any(|m| m.temp == temp) {
                    return Outcome::None;
                }
                let e = self.draft.merges.entry(temp).or_default();
                changed(std::mem::replace(&mut e.skip, !merge) == merge)
            }
            CompareMsg::EditMergeName(temp, typed) => {
                let Some(m) = self.draft.proposal.merges.iter().find(|m| m.temp == temp) else { return Outcome::None };
                let name = (typed != m.name).then_some(typed);
                let e: &mut MergeEdit = self.draft.merges.entry(temp).or_default();
                changed(std::mem::replace(&mut e.name, name.clone()) != name)
            }
            CompareMsg::AddMergeMember(temp, id) => {
                if !addable(&self.draft, temp, mine).contains(&id) {
                    return Outcome::None;
                }
                let mut members = self.merge_members(temp, mine);
                members.push(id);
                changed(self.set_merge_members(temp, members))
            }
            CompareMsg::RemoveMergeMember(temp, id) => {
                let mut members = self.merge_members(temp, mine);
                // A merge needs two: below that, Skip says it.
                if members.len() <= 2 || !members.contains(&id) {
                    return Outcome::None;
                }
                members.retain(|m| *m != id);
                changed(self.set_merge_members(temp, members))
            }
            CompareMsg::Apply => {
                // A name still being typed is part of what is applied.
                let saved = self.save_typed();
                let shown = self.rows(mine);
                if apply_blocked(&shown) {
                    return changed(saved);
                }
                Outcome::Approve(Box::new(frozen(&self.draft, &shown, mine)))
            }
            CompareMsg::Cancel => Outcome::Discard,
        }
    }

    fn known(&self, temp: u32) -> bool {
        self.draft.proposal.categories.iter().any(|c| c.temp == temp)
    }

    /// Sets every pair row to `choice`; true when any changed.
    fn choose_pairs(&mut self, choice: Choice, mine: &[Mine]) -> bool {
        let (v, r) = merged_rows(&self.draft, mine, &self.fill, self.detail);
        let joined = self.joined(&v, &r);
        let mut any = false;
        for row in r.rows {
            let Row::Pair { ai, choice: now, .. } = row else { continue };
            // A row the AI filed into one of yours: the AI's choice is to join it.
            let choice = if joined.contains_key(&ai) { Choice::Yours } else { choice };
            if now != choice {
                self.draft.edits.entry(ai).or_default().choice = Some(choice);
                any = true;
            }
        }
        any
    }

    /// Closes the name field and keeps what it holds; true when the draft changed.
    fn save_typed(&mut self) -> bool {
        let Some((temp, typed)) = self.editing.take() else { return false };
        let typed = typed.trim();
        if typed.is_empty() {
            return false;
        }
        let original = self.draft.proposal.categories.iter().find(|c| c.temp == temp).map(|c| c.name.as_str());
        let name = (Some(typed) != original).then(|| typed.to_string());
        let e = self.draft.edits.entry(temp).or_default();
        std::mem::replace(&mut e.name, name.clone()) != name
    }

    /// The group a row lands in: the edited one, else the AI category's own.
    fn row_group(&self, temp: u32) -> Option<GroupRef> {
        match self.draft.edits.get(&temp).map(|e| e.group).unwrap_or_default() {
            GroupEdit::Set(g) => g,
            GroupEdit::Keep => self.draft.proposal.categories.iter().find(|c| c.temp == temp).and_then(|c| c.group),
        }
    }

    /// The "Make room" lines: for each merge that can still run on `mine`, its heading
    /// ("Make room in Tiede") and its members ("A + B").
    pub(crate) fn merge_lines(&self, mine: &[Mine], groups: &[Group]) -> Vec<(String, String)> {
        self.shown_merges(mine)
            .into_iter()
            .map(|m| {
                let names: Vec<String> =
                    m.members.iter().filter_map(|id| mine.iter().find(|x| x.id == *id).map(with_terms)).collect();
                let group = mine.iter().find(|x| x.id == m.kept).and_then(|x| x.group_id);
                let group =
                    group.and_then(|g| groups.iter().find(|x| x.id == g)).map_or("Ungrouped", |g| g.name.as_str());
                (format!("Make room in {group}"), names.join(" + "))
            })
            .collect()
    }

    /// The AI's merges with your edits to their members, those that can run.
    fn shown_merges(&self, mine: &[Mine]) -> Vec<AiMerge> {
        effective_merges(&self.draft, mine).into_iter().filter(|m| mergeable(m, mine)).collect()
    }

    /// The members of merge `temp` as they stand (none for an unknown merge).
    fn merge_members(&self, temp: u32, mine: &[Mine]) -> Vec<CategoryId> {
        self.draft
            .proposal
            .merges
            .iter()
            .find(|m| m.temp == temp)
            .map_or_else(Vec::new, |m| effective_merge(&self.draft, m, mine).members)
    }

    /// Stores `members` for merge `temp`; the AI's own members store no edit. True if it changed.
    fn set_merge_members(&mut self, temp: u32, members: Vec<CategoryId>) -> bool {
        let Some(ai) = self.draft.proposal.merges.iter().find(|m| m.temp == temp) else { return false };
        let same = members.iter().collect::<BTreeSet<_>>() == ai.members.iter().collect::<BTreeSet<_>>();
        let value = (!same).then_some(members);
        let e = self.draft.merges.entry(temp).or_default();
        std::mem::replace(&mut e.members, value.clone()) != value
    }

    /// The categories that can join merge `temp`, for its "+ add" list.
    pub(crate) fn merge_adds(&self, temp: u32, mine: &[Mine]) -> Vec<MemberPick> {
        addable(&self.draft, temp, mine)
            .into_iter()
            .filter_map(|id| mine.iter().find(|m| m.id == id).map(|m| MemberPick(id, with_terms(m))))
            .collect()
    }

    /// One "Make room" line: heading, members, the name field and Merge / Skip.
    fn view_merges<'a>(
        &'a self,
        mine: &[Mine],
        groups: &[Group],
        taken: &BTreeSet<u32>,
    ) -> Option<Element<'a, CompareMsg>> {
        let open = !self.closing;
        let lines = self.merge_lines(mine, groups);
        if lines.is_empty() {
            return None;
        }
        let mut col = column![].spacing(SPACE[1]);
        for (merge, (heading, _)) in self.shown_merges(mine).into_iter().zip(lines) {
            let temp = merge.temp;
            let edit = self.draft.merges.get(&temp);
            let skip = edit.is_some_and(|e| e.skip);
            let (placeholder, value) = self.merge_field(&merge, mine);
            let name: Element<'a, CompareMsg> = if open {
                text_input(&placeholder, &value)
                    .style(style::text_input)
                    .on_input(move |s| CompareMsg::EditMergeName(temp, s))
                    .size(SIZE_BODY)
                    .padding(SPACE[0])
                    .width(220)
                    .into()
            } else {
                text(merge_name(&self.draft, &merge, mine)).size(SIZE_BODY).into()
            };
            let pick: Element<'a, CompareMsg> = if open {
                style::segmented([(true, "Merge"), (false, "Skip")], !skip, move |b| CompareMsg::MergeChoice(temp, b))
            } else {
                style::note(if skip { "Skip" } else { "Merge" }).into()
            };
            // Each member, removable while three or more are left; then "+ add".
            let removable = open && merge.members.len() > 2;
            let mut members = row![].spacing(SPACE[0]).align_y(Center);
            for (i, id) in merge.members.iter().enumerate() {
                let Some(m) = mine.iter().find(|m| m.id == *id) else { continue };
                if i > 0 {
                    members = members.push(text("+").size(SIZE_BODY).style(style::muted));
                }
                members = members.push(if removable {
                    style::quiet_button(
                        Some(Icon::Close),
                        with_terms(m),
                        style::quiet,
                        Some(CompareMsg::RemoveMergeMember(temp, *id)),
                    )
                } else {
                    text(with_terms(m)).size(SIZE_BODY).style(style::body).into()
                });
            }
            let adds = if open { self.merge_adds(temp, mine) } else { Vec::new() };
            if !adds.is_empty() {
                members = members.push(
                    pick_list(adds, None::<MemberPick>, move |p| CompareMsg::AddMergeMember(temp, p.0))
                        .placeholder("+ add")
                        .text_size(SIZE_SMALL)
                        .padding([2.0, SPACE[1]])
                        .style(style::pick_list)
                        .menu_style(style::menu),
                );
            }
            let mut line = column![
                style::note(heading),
                members.wrap(),
                row![text("→").size(SIZE_BODY), name, Space::new().width(Fill), pick].spacing(SPACE[1]).align_y(Center),
            ]
            .spacing(2.0);
            if taken.contains(&temp) && !skip {
                line = line.push(text("Same name as one of your categories").size(SIZE_SMALL).style(style::danger));
            }
            col = col.push(line);
        }
        Some(col.into())
    }

    /// The notes under a row (text, whether it is an error), for tests.
    #[cfg(test)]
    pub(crate) fn notes_for(&self, mine: &[Mine], temp: u32) -> Vec<(String, bool)> {
        let (v, r) = merged_rows(&self.draft, mine, &self.fill, self.detail);
        let kept: BTreeSet<CategoryId> = v.draft.proposal.merges.iter().map(|m| m.kept).collect();
        row_notes(&r, mine, &kept, temp)
    }

    /// A merge's name field: the placeholder (the name used when the field is blank) and the value.
    pub(crate) fn merge_field(&self, merge: &AiMerge, mine: &[Mine]) -> (String, String) {
        let edit = self.draft.merges.get(&merge.temp);
        let value = edit.and_then(|e| e.name.clone()).unwrap_or_else(|| merge.name.clone());
        (merge_name(&self.draft, merge, mine), value)
    }

    // ---- view ----------------------------------------------------------

    pub fn view<'a>(
        &'a self,
        mine: &'a [Mine],
        groups: &[Group],
        terms: &'a HashMap<TermId, TermRow>,
        message: Option<&'a Result<String, String>>,
    ) -> Element<'a, CompareMsg> {
        let (v, r) = merged_rows(&self.draft, mine, &self.fill, self.detail);
        let (to_move, stays) = moves(&v.draft, &v.mine, &r);
        let make_room = self.view_merges(mine, groups, &r.merge_name_taken);
        let groups = self.group_picks(groups).into();
        let kept: BTreeSet<CategoryId> = v.draft.proposal.merges.iter().map(|m| m.kept).collect();
        let joined = self.joined(&v, &r);
        let folded = self.folded_in(&joined, &r, mine, &kept);
        let nothing = self.nothing_in(&r, &folded, mine);
        let has_pairs = r.rows.iter().any(|x| matches!(*x, Row::Pair { ai, .. } if !folded.contains(&ai)));
        let ctx = Ctx {
            mine,
            merged: &v.mine,
            kept: &kept,
            joined: &joined,
            terms,
            rows: &r,
            to_move: &to_move,
            stays: &stays,
            groups,
        };
        let open = !self.closing;

        let mut header = column![
            row![icon(Icon::Sparkles).size(SIZE_BODY).style(style::accent), style::title(HEADING)]
                .spacing(SPACE[1])
                .align_y(Center),
        ]
        .spacing(SPACE[0]);
        if self.more_terms > 0 {
            header = header.push(style::note(more_terms_line(self.more_terms)));
        }
        let mut bulk = row![].spacing(SPACE[1]).align_y(Center);
        if has_pairs {
            bulk = bulk
                .push(style::quiet_button(None, "Use all AI", style::quiet, open.then_some(CompareMsg::AllAi)))
                .push(style::quiet_button(None, "Keep all mine", style::quiet, open.then_some(CompareMsg::AllMine)));
        }
        bulk = bulk.push(Space::new().width(Fill));
        if let Some(line) = vague_line(self.draft.proposal.vague.len()) {
            bulk = bulk.push(style::note(line));
        }

        let mut body = column![].spacing(SPACE[2]);
        if let Some(m) = make_room {
            body = body.push(m);
        }
        if r.matches_yours {
            body = body.push(text("The AI's categories match yours.").size(SIZE_BODY).style(style::success));
        }
        if let Some(line) = nothing {
            body = body.push(text(line).size(SIZE_BODY).style(style::success));
        }
        let temp_of = |line: &Row| match *line {
            Row::Pair { ai, .. } | Row::New { ai, .. } => Some(ai),
            Row::Kept { .. } => None,
        };
        let is_folded = |line: &Row| temp_of(line).is_some_and(|t| folded.contains(&t));
        let is_kept = |line: &Row| matches!(line, Row::Kept { .. });
        let decide: Vec<&Row> = r.rows.iter().filter(|l| !is_folded(l) && !is_kept(l)).collect();
        if !decide.is_empty() {
            let yours = shows_yours(mine).then(|| style::note("Yours").into());
            body = body.push(columns(yours, style::note("AI").into(), style::note("Choice").into()));
        }
        for line in decide {
            body = body.push(self.view_row(line, &ctx));
        }
        if !folded.is_empty() {
            let label = if self.show_joined { "Hide" } else { "Show" };
            body = body.push(
                row![
                    icon(Icon::Check).size(SIZE_BODY).style(style::success),
                    text(joined_text(folded.len(), added_as_new(&r, &folded))).size(SIZE_BODY),
                    style::quiet_button(None, label, style::quiet, Some(CompareMsg::ToggleJoined)),
                ]
                .spacing(SPACE[1])
                .align_y(Center),
            );
            if self.show_joined {
                for line in r.rows.iter().filter(|l| is_folded(l)) {
                    body = body.push(self.view_row(line, &ctx));
                }
            }
        }
        let kept_rows = r.rows.iter().filter(|l| is_kept(l)).count();
        if kept_rows > 0 {
            let label = if self.show_kept { "Hide" } else { "Show" };
            body = body.push(
                row![
                    text(kept_text(kept_rows)).size(SIZE_BODY).style(style::muted),
                    style::quiet_button(None, label, style::quiet, Some(CompareMsg::ToggleKept)),
                ]
                .spacing(SPACE[1])
                .align_y(Center),
            );
            if self.show_kept {
                for line in r.rows.iter().filter(|l| is_kept(l)) {
                    body = body.push(self.view_row(line, &ctx));
                }
            }
        }

        let footer = row![
            Space::new().width(Fill),
            style::quiet_button(None, "Cancel", style::quiet, open.then_some(CompareMsg::Cancel)),
            style::main_button("Apply", (open && !apply_blocked(&r)).then_some(CompareMsg::Apply)),
        ]
        .spacing(SPACE[1])
        .align_y(Center);
        let mut page = column![header, bulk].spacing(SPACE[3]).max_width(900.0);
        if let Some(m) = message {
            page = page.push(style::message(m));
        }
        page = page.push(scrollable(container(body).padding(iced::padding::right(SPACE[3]))).height(Fill)).push(footer);
        container(page).padding(SPACE[4]).width(Fill).height(Fill).into()
    }

    /// The group choices: Ungrouped, your groups, then the AI's new ones.
    fn group_picks(&self, groups: &[Group]) -> Vec<GroupPick> {
        let mut out = vec![GroupPick(None, "Ungrouped".into())];
        out.extend(groups.iter().map(|g| GroupPick(Some(GroupRef::Existing(g.id)), g.name.clone())));
        let new = self.draft.proposal.groups.iter();
        out.extend(new.map(|g| GroupPick(Some(GroupRef::New(g.temp)), format!("{} (new)", g.name))));
        out
    }

    fn view_row<'a>(&'a self, r: &Row, ctx: &Ctx<'a, '_>) -> Element<'a, CompareMsg> {
        let open = !self.closing;
        let dash = || -> Element<'a, CompareMsg> { text("—").size(SIZE_BODY).style(style::faint).into() };
        match *r {
            Row::Kept { mine } => columns(Some(yours_cell(ctx.mine_of(mine))), dash(), style::note("kept").into()),
            Row::Pair { ai, mine, shared, choice } => {
                let m = ctx.mine_of(mine);
                let joined = ctx.joined.get(&ai).and_then(|id| ctx.merged.iter().find(|m| m.id == *id));
                let pick = choice_pick(ai, choice, &pair_options(joined.map(|m| m.name.as_str())), open);
                let shared = format!("{shared} shared {}", if shared == 1 { "term" } else { "terms" });
                // An ungrouped category of yours takes the row's group.
                let ungrouped = m.is_some_and(|m| m.group_id.is_none());
                let target = if choice == Choice::Both { Target::NewFrom(ai) } else { Target::Mine(mine) };
                columns(Some(yours_cell(m)), self.ai_cell(ai, Some(shared), ungrouped, target, ctx), pick)
            }
            Row::New { ai, choice } => {
                let pick = choice_pick(ai, choice, &[(Choice::Add, "Add".into()), (Choice::Skip, "Skip".into())], open);
                // First-time setup (none of yours) shows only the AI and choice columns.
                let yours = shows_yours(ctx.mine).then(dash);
                columns(yours, self.ai_cell(ai, None, true, Target::NewFrom(ai), ctx), pick)
            }
        }
    }

    /// The AI side of a row: its name (click to edit), its terms, the pairing and, where it
    /// applies, the group.
    fn ai_cell<'a>(
        &'a self,
        temp: u32,
        shared: Option<String>,
        with_group: bool,
        target: Target,
        ctx: &Ctx<'a, '_>,
    ) -> Element<'a, CompareMsg> {
        let open = !self.closing;
        let Some(cat) = self.draft.proposal.categories.iter().find(|c| c.temp == temp) else {
            return Space::new().into();
        };
        let mut seen = BTreeSet::new();
        let unique: Vec<TermId> = cat.terms.iter().copied().filter(|t| seen.insert(*t)).collect();
        let name: Element<'_, CompareMsg> = match &self.editing {
            Some((t, typed)) if *t == temp => name_field(typed),
            _ => button(text(ai_name(&self.draft, temp)).size(SIZE_BODY))
                .padding([0.0, SPACE[0]])
                .style(style::row)
                .on_press_maybe(open.then_some(CompareMsg::StartRename(temp)))
                .into(),
        };
        let expanded = self.expanded.contains(&temp);
        let count = unique.len();
        let terms_toggle: Element<'_, CompareMsg> = if count == 0 {
            text("No terms").size(SIZE_SMALL).style(style::faint).into()
        } else {
            button(
                row![
                    text(format!("{count} {}", if count == 1 { "term" } else { "terms" }))
                        .size(SIZE_SMALL)
                        .style(style::muted),
                    icon(if expanded { Icon::ChevronDown } else { Icon::ChevronRight })
                        .size(SIZE_SMALL)
                        .style(style::muted),
                ]
                .spacing(SPACE[0])
                .align_y(Center),
            )
            .padding([0.0, SPACE[0]])
            .style(style::row)
            .on_press(CompareMsg::ToggleTerms(temp))
            .into()
        };
        let mut col = column![row![name, terms_toggle].spacing(SPACE[1]).align_y(Center)].spacing(2.0);

        let mut pairing = row![].spacing(SPACE[1]).align_y(Center);
        if let Some(s) = shared {
            pairing = pairing.push(style::note(format!("{s} ·")));
        }
        let menu_open = open && self.pair_menu == Some(temp);
        let now = shown_pairing(ctx.rows, temp);
        if open && !ctx.mine.is_empty() {
            // The button names the shown pairing; the list is built only while its menu is open.
            let label = match now {
                Some(Pairing::With(id)) => ctx.name_of(id),
                Some(Pairing::None) => NEW_PAIRING,
                _ => "Pair with…",
            };
            pairing = pairing.push(style::menu_button(label, menu_open, CompareMsg::PairMenu(temp)));
        }
        col = col.push(pairing);
        if menu_open && !ctx.mine.is_empty() {
            let entries = pair_picks(ctx.merged)
                .into_iter()
                .map(|p| style::menu_entry(p.1, Some(p.0) == now, CompareMsg::PairWith(temp, p.0)))
                .collect();
            col = col.push(style::menu_list(entries));
        }
        if with_group {
            let selected = self.row_group(temp);
            let current = ctx.groups.iter().find(|g| g.0 == selected).cloned();
            let group: Element<'_, CompareMsg> = if open {
                pick_list(Rc::clone(&ctx.groups), current, move |g| CompareMsg::SetGroup(temp, g.0))
                    .placeholder("Ungrouped")
                    .text_size(SIZE_SMALL)
                    .padding([2.0, SPACE[1]])
                    .style(style::pick_list)
                    .menu_style(style::menu)
                    .into()
            } else {
                style::note(current.map_or_else(|| "Ungrouped".to_string(), |g| g.1)).into()
            };
            col = col.push(row![style::note("→ group:"), group].spacing(SPACE[1]).align_y(Center));
        }
        for (note, error) in row_notes(ctx.rows, ctx.mine, ctx.kept, temp) {
            col = col.push(text(note).size(SIZE_SMALL).style(if error { style::danger } else { style::muted }));
        }
        if expanded {
            for t in unique {
                let (term, feed) =
                    ctx.terms.get(&t).map_or(("(no longer listed)", ""), |r| (r.name.as_str(), r.feed_title.as_str()));
                col = col.push(
                    container(
                        row![
                            text(term).size(SIZE_SMALL).style(style::body),
                            text(feed).size(SIZE_SMALL).style(style::faint),
                            Space::new().width(Fill),
                            text(ctx.fate(t, temp, target)).size(SIZE_SMALL).style(style::muted),
                        ]
                        .spacing(SPACE[1])
                        .align_y(Center),
                    )
                    .padding(iced::padding::left(SPACE[2])),
                );
            }
        }
        col.into()
    }
}

/// The notes under a row: an error that blocks Apply, or a hint (text, whether it is an error).
fn row_notes(rows: &Rows, shown: &[Mine], kept: &BTreeSet<CategoryId>, temp: u32) -> Vec<(String, bool)> {
    let mut notes = Vec::new();
    if let Some(id) = rows.name_taken.get(&temp) {
        // A merge's kept category carries the merge's new name.
        let text = if kept.contains(id) {
            "Same name as the merge above".to_string()
        } else {
            let name = shown.iter().find(|m| m.id == *id).map_or("", |m| m.name.as_str());
            format!("Same name as your {name}")
        };
        notes.push((text, true));
    } else if rows.name_clash.contains(&temp) {
        notes.push(("Same name as another new category".to_string(), true));
    } else if let Some(group) = rows.full.get(&temp) {
        notes.push((format!("{group} is full"), true));
    }
    let ai_on_merged = rows
        .rows
        .iter()
        .any(|r| matches!(*r, Row::Pair { ai, mine, choice: Choice::Ai, .. } if ai == temp && kept.contains(&mine)));
    if ai_on_merged {
        notes.push(("Keeps the name from the merge above".to_string(), false));
    }
    notes
}

/// What a row view needs besides the draft.
struct Ctx<'a, 'r> {
    /// Your categories as they are now (shown on the Yours side).
    mine: &'a [Mine],
    /// Your categories once the accepted merges ran (what can be paired with).
    merged: &'r [Mine],
    /// The categories the accepted merges keep (they take the merge's name).
    kept: &'r BTreeSet<CategoryId>,
    /// The rows the AI filed into one of yours, with the category each shows.
    joined: &'r HashMap<u32, CategoryId>,
    terms: &'a HashMap<TermId, TermRow>,
    rows: &'r Rows,
    to_move: &'r [Move],
    stays: &'r [Stay],
    /// Shared by every row's group pick-list rather than copied into each.
    groups: Rc<[GroupPick]>,
}

impl<'a> Ctx<'a, '_> {
    fn mine_of(&self, id: CategoryId) -> Option<&'a Mine> {
        self.mine.iter().find(|m| m.id == id)
    }

    fn name_of(&self, id: CategoryId) -> &'a str {
        self.mine_of(id).map_or("", |m| m.name.as_str())
    }

    /// What Apply does with one of an AI category's terms: "moves in", "from Y" or "stays in X".
    fn fate(&self, term: TermId, temp: u32, target: Target) -> String {
        if let Some(m) = self.to_move.iter().find(|m| m.term == term && m.to == target) {
            return match m.from {
                None => "moves in".into(),
                Some(c) => format!("from {}", self.name_of(c)),
            };
        }
        if let Some(s) = self.stays.iter().find(|s| s.term == term && s.ai == temp) {
            return format!("stays in {}", self.name_of(s.kept_in));
        }
        match self.mine.iter().find(|m| m.terms.contains(&term)) {
            Some(m) => format!("stays in {}", m.name),
            None => "stays unsorted".into(),
        }
    }
}

/// A "Pair with…" entry.
#[derive(Debug, Clone, PartialEq)]
pub struct PairPick(pub Pairing, pub String);

/// A "+ add" entry of a merge: one of yours and its label.
#[derive(Debug, Clone, PartialEq)]
pub struct MemberPick(pub CategoryId, pub String);

impl std::fmt::Display for MemberPick {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.1)
    }
}

/// "Name (6 terms)".
fn with_terms(m: &Mine) -> String {
    let n = m.terms.len();
    format!("{} ({n} {})", m.name, if n == 1 { "term" } else { "terms" })
}

#[cfg(test)]
thread_local! {
    /// How many "Pair with…" lists were built, so tests can tell closed rows build none.
    static PAIR_LISTS_BUILT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The "Pair with…" entries: a new category, or one of yours.
fn pair_picks(mine: &[Mine]) -> Vec<PairPick> {
    #[cfg(test)]
    PAIR_LISTS_BUILT.with(|c| c.set(c.get() + 1));
    let mut picks = vec![PairPick(Pairing::None, NEW_PAIRING.into())];
    picks.extend(mine.iter().map(|m| PairPick(Pairing::With(m.id), m.name.clone())));
    picks
}

/// The "Pair with…" entry for no pairing.
const NEW_PAIRING: &str = "None (a new category)";

impl std::fmt::Display for PairPick {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.1)
    }
}

/// A group entry; `None`: Ungrouped.
#[derive(Debug, Clone, PartialEq)]
pub struct GroupPick(pub Option<GroupRef>, pub String);

impl std::fmt::Display for GroupPick {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.1)
    }
}

/// The row's choice: a segmented control, or just the chosen word once Apply or Cancel runs.
fn choice_pick<'a>(temp: u32, choice: Choice, options: &[(Choice, String)], open: bool) -> Element<'a, CompareMsg> {
    if open {
        style::segmented(options.iter().cloned(), choice, move |c| CompareMsg::Choose(temp, c))
    } else {
        style::note(options.iter().find(|o| o.0 == choice).map_or(String::new(), |o| o.1.clone())).into()
    }
}

/// The folded rows set to Add as new.
fn added_as_new(r: &Rows, folded: &BTreeSet<u32>) -> usize {
    r.rows.iter().filter(|x| matches!(**x, Row::Pair { ai, choice: Choice::Both, .. } if folded.contains(&ai))).count()
}

/// The line your categories the AI has no match for fold into.
fn kept_text(n: usize) -> String {
    if n == 1 {
        "1 of your categories has no match in the AI's set and stays as it is.".to_string()
    } else {
        format!("{n} of your categories have no match in the AI's set and stay as they are.")
    }
}

/// The line the rows the AI filed into yours fold into.
fn joined_text(n: usize, added: usize) -> String {
    let mut out = if n == 1 {
        "1 of the AI's categories matches yours. Its new terms go into yours.".to_string()
    } else {
        format!("{n} of the AI's categories match yours. Their new terms go into yours.")
    };
    match added {
        0 => {}
        1 => out.push_str(" 1 is added as new."),
        k => out.push_str(&format!(" {k} are added as new.")),
    }
    out
}

/// A pair row's choices; `joined`: the name of yours the AI filed it into.
fn pair_options(joined: Option<&str>) -> Vec<(Choice, String)> {
    match joined {
        Some(name) => vec![(Choice::Yours, format!("Join {name}")), (Choice::Both, "Add as new".into())],
        None => vec![(Choice::Yours, "Yours".into()), (Choice::Ai, "AI".into()), (Choice::Both, "Both".into())],
    }
}

/// The view's one heading line, after the ✨ icon.
pub(crate) const HEADING: &str = "AI suggestions — nothing is saved until you apply";

/// Whether the Yours column shows: not in first-time setup, when you have no categories.
fn shows_yours(mine: &[Mine]) -> bool {
    !mine.is_empty()
}

/// The columns of a comparison line; `yours: None` leaves out the Yours column.
fn columns<'a>(
    yours: Option<Element<'a, CompareMsg>>,
    ai: Element<'a, CompareMsg>,
    choice: Element<'a, CompareMsg>,
) -> Element<'a, CompareMsg> {
    let mut line = row![].spacing(SPACE[2]);
    if let Some(yours) = yours {
        line = line.push(container(yours).width(Length::FillPortion(3)));
    }
    line.push(container(ai).width(Length::FillPortion(4))).push(container(choice).width(Length::FillPortion(3))).into()
}

/// Your side of a row: the name (faint, with the crossed eye, when hidden) and its term count.
fn yours_cell(m: Option<&Mine>) -> Element<'_, CompareMsg> {
    let Some(m) = m else { return Space::new().into() };
    let name = text(&m.name).size(SIZE_BODY).style(if m.hidden { style::faint } else { style::body });
    let mut line = row![name].spacing(SPACE[1]).align_y(Center);
    if m.hidden {
        line = line.push(tooltip(
            icon(Icon::EyeOff).size(SIZE_SMALL).style(style::accent),
            style::tip("Hidden from feed"),
            tooltip::Position::Top,
        ));
    }
    let n = m.terms.len();
    line.push(style::note(format!("({n} {})", if n == 1 { "term" } else { "terms" }))).into()
}

fn vague_line(n: usize) -> Option<String> {
    match n {
        0 => None,
        1 => Some("1 term too vague".into()),
        n => Some(format!("{n} terms too vague")),
    }
}

fn more_terms_line(n: usize) -> String {
    format!("{n} more {} will be offered next time.", if n == 1 { "term" } else { "terms" })
}

/// The inline name field with its Save button: Enter or Save saves, Esc cancels.
fn name_field(value: &str) -> Element<'_, CompareMsg> {
    let save = button(text("Save").size(SIZE_SMALL).style(style::accent))
        .padding([0.0, SPACE[0]])
        .style(style::row)
        .on_press_maybe((!value.trim().is_empty()).then_some(CompareMsg::SaveName));
    let input = text_input("Name", value)
        .id(NAME_ID)
        .style(style::text_input)
        .on_input(CompareMsg::EditName)
        .on_submit(CompareMsg::SaveName)
        .size(SIZE_BODY)
        .padding(SPACE[0])
        .width(220);
    row![input, save].spacing(SPACE[0]).align_y(Center).into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use juttusihti_core::category_compare::{AiCategory, AiMerge, AiProposal, RowEdit};
    use juttusihti_core::pricing::Billing;

    fn input(terms: usize, headlines: usize) -> CompareInput {
        CompareInput {
            groups: vec![],
            terms: (0..terms as i64)
                .map(|i| TermRow { id: i + 1, name: format!("t{i}"), feed_title: "Feed".into() })
                .collect(),
            headlines: (0..headlines).map(|i| format!("h{i}")).collect(),
            more_terms: 0,
            ..Default::default()
        }
    }

    fn plan(input: CompareInput) -> ComparePlan {
        let d = AiDefaults { billing: Billing::ChatGptPlan, ..Default::default() };
        let price = Some(juttusihti_core::pricing::Price::chatgpt_plan(&d.model().unwrap_or_default()));
        ComparePlan::build(&d, input, price, Ok(()))
    }

    #[test]
    fn sends_line_names_categories_and_limits() {
        let mut i = input(12, 30);
        i.mine = vec![mine(10, "A", &[]), mine(11, "B", &[])];
        assert_eq!(
            plan(i).sends_line(),
            concat!(
                "Sends 12 publisher terms with their feed names, 30 headlines, your group names and limits, ",
                "and your 2 category names with their groups and terms to OpenAI."
            )
        );
        let mut i = input(1, 0);
        i.mine = vec![mine(10, "A", &[])];
        assert_eq!(
            plan(i).sends_line(),
            "Sends 1 publisher term with its feed name, your group names and limits, and your 1 category name with its group and terms to OpenAI."
        );
        assert_eq!(
            plan(input(1, 0)).sends_line(),
            "Sends 1 publisher term with its feed name and your group names and limits to OpenAI."
        );
    }

    /// [`compare`] where group 7 is full (2 of 2) with yours 10 and 11; AI 3 goes there and the
    /// AI merges 10 + 11 into "Science and tech".
    fn compare_with_merge() -> (Compare, Vec<Mine>) {
        let (mut c, mut m) = compare();
        for x in &mut m {
            x.group_id = Some(7);
        }
        let mut fill = Room::empty(Detail::Detailed);
        fill.groups.insert(7, juttusihti_core::category_limits::GroupFill { count: 2, limit: 2, own_limit: Some(2) });
        c.set_limits(fill, Detail::Detailed);
        c.draft.edits.insert(1, RowEdit { pairing: Pairing::None, choice: Some(Choice::Skip), ..RowEdit::default() });
        c.draft.edits.insert(2, RowEdit { pairing: Pairing::None, choice: Some(Choice::Skip), ..RowEdit::default() });
        c.draft.edits.insert(3, RowEdit { group: GroupEdit::Set(Some(GroupRef::Existing(7))), ..RowEdit::default() });
        c.draft.proposal.merges =
            vec![AiMerge { temp: 1, name: "Science and tech".into(), kept: 10, members: vec![10, 11] }];
        (c, m)
    }

    #[test]
    fn skipping_a_merge_blocks_apply_again() {
        let (mut c, m) = compare_with_merge();
        assert!(c.rows(&m).full.is_empty(), "the merge makes room");
        assert_eq!(c.update(CompareMsg::MergeChoice(1, false), &m), Outcome::Changed);
        assert!(c.draft.merges[&1].skip);
        c.saved();
        assert!(c.rows(&m).full.contains_key(&3));
        assert_eq!(c.update(CompareMsg::Apply, &m), Outcome::None);
        assert_eq!(c.update(CompareMsg::MergeChoice(1, true), &m), Outcome::Changed);
        assert!(matches!(c.update(CompareMsg::Apply, &m), Outcome::Approve(_)));
    }

    #[test]
    fn a_taken_merge_name_blocks_apply() {
        let (mut c, mut m) = compare_with_merge();
        m.push(Mine { id: 12, name: "Sport".into(), group_id: None, hidden: false, terms: vec![] });
        assert_eq!(c.update(CompareMsg::EditMergeName(1, "sport".into()), &m), Outcome::Changed);
        assert_eq!(c.draft.merges[&1].name.as_deref(), Some("sport"));
        assert_eq!(c.update(CompareMsg::Apply, &m), Outcome::None);
    }

    #[test]
    fn the_view_renders_merges() {
        let (c, m) = compare_with_merge();
        let groups = [Group { id: 7, name: "Tiede".into() }];
        let _ = c.view(&m, &groups, &HashMap::new(), None);
        assert_eq!(
            c.merge_lines(&m, &groups),
            vec![("Make room in Tiede".to_string(), "Environment (2 terms) + Technology (2 terms)".to_string())]
        );
    }

    /// [`compare_with_merge`] with a third category of yours, Weather, in group 7 (now 3 of 3).
    fn compare_with_merge_and_weather() -> (Compare, Vec<Mine>) {
        let (mut c, mut m) = compare_with_merge();
        m.push(Mine { id: 12, name: "Weather".into(), group_id: Some(7), hidden: false, terms: vec![6] });
        m.push(Mine { id: 13, name: "Elsewhere".into(), group_id: None, hidden: false, terms: vec![] });
        let mut fill = Room::empty(Detail::Detailed);
        fill.groups.insert(7, juttusihti_core::category_limits::GroupFill { count: 3, limit: 3, own_limit: Some(3) });
        c.set_limits(fill, Detail::Detailed);
        (c, m)
    }

    #[test]
    fn merge_members_can_be_added_and_removed() {
        let (mut c, m) = compare_with_merge_and_weather();
        let groups = [Group { id: 7, name: "Tiede".into() }];
        assert_eq!(c.merge_adds(1, &m), vec![MemberPick(12, "Weather (1 term)".into())]);
        // Two members: removing one would leave nothing to merge (Skip does that).
        assert_eq!(c.update(CompareMsg::RemoveMergeMember(1, 11), &m), Outcome::None);
        assert_eq!(c.update(CompareMsg::AddMergeMember(1, 13), &m), Outcome::None, "not in the group");
        assert_eq!(c.update(CompareMsg::AddMergeMember(1, 10), &m), Outcome::None, "already a member");

        assert_eq!(c.update(CompareMsg::AddMergeMember(1, 12), &m), Outcome::Changed);
        assert_eq!(c.draft.merges[&1].members, Some(vec![10, 11, 12]));
        assert_eq!(c.merge_lines(&m, &groups)[0].1, "Environment (2 terms) + Technology (2 terms) + Weather (1 term)");
        assert!(c.merge_adds(1, &m).is_empty());
        c.saved();
        assert!(c.rows(&m).full.is_empty(), "three merged into one makes room");

        assert_eq!(c.update(CompareMsg::RemoveMergeMember(1, 10), &m), Outcome::Changed);
        assert_eq!(c.draft.merges[&1].members, Some(vec![11, 12]));
        c.saved();
        // Back to the AI's members: no edit is kept.
        c.update(CompareMsg::AddMergeMember(1, 10), &m);
        c.saved();
        assert_eq!(c.update(CompareMsg::RemoveMergeMember(1, 12), &m), Outcome::Changed);
        assert_eq!(c.draft.merges[&1].members, None);
        let _ = c.view(&m, &groups, &HashMap::new(), None);
    }

    #[test]
    fn a_pairing_to_an_added_member_is_kept_when_frozen() {
        let (mut c, m) = compare_with_merge_and_weather();
        c.update(CompareMsg::AddMergeMember(1, 12), &m);
        c.draft
            .edits
            .insert(1, RowEdit { pairing: Pairing::With(12), choice: Some(Choice::Yours), ..RowEdit::default() });
        let Outcome::Approve(frozen) = c.update(CompareMsg::Apply, &m) else { panic!("Apply runs") };
        assert_eq!(frozen.edits[&1].pairing, Pairing::With(12));
    }

    #[test]
    fn unpriced_run_needs_a_token_limit() {
        let p = plan(input(3, 5));
        let unpriced = ComparePlan { billing: Billing::ApiKey, cost: None, price: None, model: "m1".into(), ..p };
        let none = Limits { max_tokens: None, max_cost: None, max_calls: None, allow_unknown_cost: false };
        let no_limits = ComparePlan { limits: none, ..unpriced.clone() };
        assert_eq!(
            no_limits.blocker().as_deref(),
            Some("No price is known for m1. Set a token limit under AI setup to run it.")
        );
        let with_tokens = ComparePlan {
            limits: Limits { max_tokens: Some(1_000_000), allow_unknown_cost: true, ..none },
            ..unpriced.clone()
        };
        assert_eq!(with_tokens.blocker(), None);
        assert_eq!(
            unknown_note(with_tokens.billing, with_tokens.cost, "m1", &with_tokens.limits).unwrap(),
            "No price is known for m1. This run is limited to 1000000 tokens, not by cost; its cost will show as unknown."
        );
        assert_eq!(unknown_note(Billing::OwnServer, Some(0), "m1", &with_tokens.limits), None);
    }

    #[test]
    fn the_limit_line_names_only_limits_that_hold() {
        let limits =
            Limits { max_tokens: Some(50_000), max_cost: Some(1_000_000), max_calls: None, allow_unknown_cost: true };
        let priced = ComparePlan { billing: Billing::ApiKey, cost: Some(1), limits, ..plan(input(3, 5)) };
        let tokens = format!("{} tokens", thousands(50_000));
        assert_eq!(priced.limit_line(), format!("Limit $1.00 and {tokens} per run."));
        let unpriced = ComparePlan { cost: None, price: None, ..priced };
        assert_eq!(unpriced.limit_line(), format!("Limit {tokens} per run."));
        let none = ComparePlan { limits: Limits { max_tokens: None, ..limits }, ..unpriced };
        assert_eq!(none.limit_line(), "No per-run limit.");
    }

    #[test]
    fn own_server_limit_line_says_no_charge() {
        let tokens = Limits { max_tokens: Some(50_000), max_cost: Some(1_000_000), ..Default::default() };
        assert_eq!(
            limit_line(Billing::OwnServer, Some(0), &tokens),
            format!("Limit {} tokens per run. No charge on your own server.", thousands(50_000))
        );
        assert_eq!(
            limit_line(Billing::OwnServer, Some(0), &Limits::default()),
            "No per-run limit. No charge on your own server."
        );
    }

    #[test]
    fn blocker_when_no_terms() {
        assert_eq!(plan(input(0, 5)).blocker().as_deref(), Some("No publisher terms to compare yet."));
        assert_eq!(plan(input(3, 0)).blocker(), None);
    }

    #[test]
    fn empty_proposal_saves_nothing() {
        assert_eq!(nonempty(AiProposal::default()), Err(NO_CATEGORIES.to_string()));
        assert_eq!(NO_CATEGORIES, "The AI suggested no categories. Nothing was saved.");
        let p = AiProposal {
            categories: vec![AiCategory { temp: 1, name: "A".into(), group: None, terms: vec![], into: None }],
            ..Default::default()
        };
        assert_eq!(nonempty(p.clone()), Ok(p));
    }

    fn ai(temp: u32, name: &str, terms: &[i64]) -> AiCategory {
        AiCategory { temp, name: name.into(), group: None, terms: terms.to_vec(), into: None }
    }

    fn mine(id: i64, name: &str, terms: &[i64]) -> Mine {
        Mine { id, name: name.into(), group_id: None, hidden: false, terms: terms.to_vec() }
    }

    /// AI 1 pairs with your 10, AI 2 with your 11, AI 3 is new.
    fn compare() -> (Compare, Vec<Mine>) {
        let draft = CompareDraft {
            proposal: AiProposal {
                groups: vec![],
                categories: vec![ai(1, "Climate", &[1, 2]), ai(2, "Tech", &[3, 4]), ai(3, "Games", &[5])],
                ..Default::default()
            },
            ..Default::default()
        };
        (Compare::new(7, draft, 0), vec![mine(10, "Environment", &[1, 2]), mine(11, "Technology", &[3, 4])])
    }

    #[test]
    fn choose_marks_the_draft_changed_and_saves_once() {
        let (mut c, m) = compare();
        assert_eq!(c.update(CompareMsg::Choose(1, Choice::Ai), &m), Outcome::Changed);
        assert_eq!(c.update(CompareMsg::Choose(2, Choice::Both), &m), Outcome::None, "a save is in flight");
        assert_eq!(c.draft.edits[&2].choice, Some(Choice::Both), "the edit is kept");
        assert!(c.saved(), "the second change is saved next");
        assert!(!c.saved(), "and then nothing is left");
    }

    /// [`compare`] where the AI filed its "Climate" into your Environment (10).
    fn compare_with_join() -> (Compare, Vec<Mine>) {
        let (c, m) = compare();
        let mut proposal = c.draft.proposal.clone();
        proposal.categories[0].into = Some(10);
        (Compare::new(7, CompareDraft::from_proposal(proposal), 0), m)
    }

    fn labels(options: &[(Choice, String)]) -> Vec<(Choice, &str)> {
        options.iter().map(|(c, l)| (*c, l.as_str())).collect()
    }

    #[test]
    fn a_row_the_ai_joined_offers_join_or_add_as_new() {
        let (mut c, m) = compare_with_join();
        assert_eq!(c.joined_to(1, &m), Some(10));
        assert_eq!(labels(&c.pair_options(1, &m)), [(Choice::Yours, "Join Environment"), (Choice::Both, "Add as new")]);
        assert_eq!(c.joined_to(2, &m), None, "paired by shared terms, not by the AI");
        assert_eq!(
            labels(&c.pair_options(2, &m)),
            [(Choice::Yours, "Yours"), (Choice::Ai, "AI"), (Choice::Both, "Both")]
        );
        // Add as new is today's Both: a new category beside yours.
        assert_eq!(c.update(CompareMsg::Choose(1, Choice::Both), &m), Outcome::Changed);
        assert!(matches!(c.rows(&m).rows[0], Row::Pair { ai: 1, mine: 10, choice: Choice::Both, .. }));
        let _ = c.view(&m, &[], &HashMap::new(), None);
        // Paired by hand with another of yours: the usual choices.
        c.saved();
        c.update(CompareMsg::PairWith(1, Pairing::With(11)), &m);
        assert_eq!(c.joined_to(1, &m), None);
    }

    #[test]
    fn a_join_into_a_merged_category_names_the_merge() {
        let (mut c, mut m) = compare_with_join();
        for x in &mut m {
            x.group_id = Some(7);
        }
        c.draft.proposal.merges = vec![AiMerge { temp: 1, name: "Nature".into(), kept: 11, members: vec![10, 11] }];
        c.draft.proposal.categories[1].terms = vec![9];
        assert_eq!(c.joined_to(1, &m), Some(11));
        assert_eq!(c.pair_options(1, &m)[0].1, "Join Nature");
    }

    #[test]
    fn rows_the_ai_joined_fold_into_one_line() {
        let (mut c, m) = compare_with_join();
        assert_eq!(c.folded(&m), BTreeSet::from([1]), "the row needing no decision is folded");
        assert_eq!(
            c.joined_line(&m).as_deref(),
            Some("1 of the AI's categories matches yours. Its new terms go into yours.")
        );
        let _ = c.view(&m, &[], &HashMap::new(), None);
        assert_eq!(c.update(CompareMsg::ToggleJoined, &m), Outcome::None, "only the view changes");
        assert!(c.show_joined);
        let _ = c.view(&m, &[], &HashMap::new(), None);
        // Add as new stays folded, and the line says so.
        c.update(CompareMsg::Choose(1, Choice::Both), &m);
        assert_eq!(c.folded(&m), BTreeSet::from([1]));
        assert_eq!(
            c.joined_line(&m).as_deref(),
            Some("1 of the AI's categories matches yours. Its new terms go into yours. 1 is added as new.")
        );
    }

    /// The AI's only category is your Environment (10); your Technology (11) has no match.
    fn compare_nothing_to_decide() -> (Compare, Vec<Mine>) {
        let (_, m) = compare();
        let mut climate = ai(1, "Climate", &[1, 2]);
        climate.into = Some(10);
        let proposal = AiProposal { categories: vec![climate], ..Default::default() };
        (Compare::new(7, CompareDraft::from_proposal(proposal), 0), m)
    }

    #[test]
    fn a_note_says_when_there_is_nothing_to_add_or_merge() {
        let (mut c, m) = compare_nothing_to_decide();
        assert_eq!(
            c.nothing_line(&m).as_deref(),
            Some(
                "Nothing to add or merge: the AI's categories fit into yours. Apply files their new terms into your categories."
            )
        );
        assert_eq!(
            c.kept_line(&m).as_deref(),
            Some("1 of your categories has no match in the AI's set and stays as it is.")
        );
        assert_eq!(c.update(CompareMsg::ToggleKept, &m), Outcome::None);
        assert!(c.show_kept);
        let _ = c.view(&m, &[], &HashMap::new(), None);
        // Add as new is a change: no note.
        c.update(CompareMsg::Choose(1, Choice::Both), &m);
        assert_eq!(c.nothing_line(&m), None);
        // Nor with rows to decide.
        let (c, m) = compare_with_join();
        assert_eq!(c.nothing_line(&m), None);
    }

    #[test]
    fn kept_line_counts() {
        assert_eq!(kept_text(40), "40 of your categories have no match in the AI's set and stay as they are.");
    }

    #[test]
    fn joined_line_counts() {
        assert_eq!(joined_text(22, 0), "22 of the AI's categories match yours. Their new terms go into yours.");
        assert_eq!(
            joined_text(3, 2),
            "3 of the AI's categories match yours. Their new terms go into yours. 2 are added as new."
        );
    }

    #[test]
    fn a_joined_row_with_a_problem_is_not_folded() {
        let (mut c, mut m) = compare_with_join();
        for x in &mut m {
            x.group_id = Some(7);
        }
        let mut fill = Room::empty(Detail::Detailed);
        fill.groups.insert(7, juttusihti_core::category_limits::GroupFill { count: 2, limit: 2, own_limit: Some(2) });
        c.set_limits(fill, Detail::Detailed);
        c.update(CompareMsg::Choose(1, Choice::Both), &m);
        assert!(c.rows(&m).full.contains_key(&1), "Add as new overfills the group");
        assert!(c.folded(&m).is_empty(), "shown in the list, with its note, so Apply's block is visible");
    }

    #[test]
    fn use_all_ai_keeps_joined_rows_joined() {
        let (mut c, m) = compare_with_join();
        c.update(CompareMsg::Choose(1, Choice::Both), &m);
        c.saved();
        assert_eq!(c.update(CompareMsg::AllAi, &m), Outcome::Changed);
        let r = c.rows(&m);
        assert!(matches!(r.rows[0], Row::Pair { ai: 1, choice: Choice::Yours, .. }), "{:?}", r.rows);
        assert!(matches!(r.rows[1], Row::Pair { ai: 2, choice: Choice::Ai, .. }), "{:?}", r.rows);
    }

    #[test]
    fn all_ai_and_all_mine_flip_only_pairs() {
        let (mut c, m) = compare();
        let choices = |c: &Compare| {
            c.rows(&m)
                .rows
                .iter()
                .filter_map(|r| match r {
                    Row::Pair { choice, .. } | Row::New { choice, .. } => Some(*choice),
                    Row::Kept { .. } => None,
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(c.update(CompareMsg::AllAi, &m), Outcome::Changed);
        assert_eq!(choices(&c), [Choice::Ai, Choice::Ai, Choice::Add]);
        assert!(!c.draft.edits.contains_key(&3), "the new row is untouched");
        c.saved();
        assert_eq!(c.update(CompareMsg::AllAi, &m), Outcome::None, "nothing left to flip");
        assert_eq!(c.update(CompareMsg::AllMine, &m), Outcome::Changed);
        assert_eq!(choices(&c), [Choice::Yours, Choice::Yours, Choice::Add]);
    }

    #[test]
    fn apply_is_blocked_while_a_name_is_taken() {
        let (mut c, m) = compare();
        // Both under the name of your other category.
        c.draft
            .edits
            .insert(1, RowEdit { choice: Some(Choice::Both), name: Some("technology".into()), ..RowEdit::default() });
        assert!(!c.rows(&m).name_taken.is_empty());
        assert_eq!(c.update(CompareMsg::Apply, &m), Outcome::None);
        assert!(!c.closing());
        // Renamed, it applies.
        c.update(CompareMsg::StartRename(1), &m);
        c.update(CompareMsg::EditName("Climate".into()), &m);
        assert!(matches!(c.update(CompareMsg::Apply, &m), Outcome::Approve(_)), "the typed name is part of Apply");
        assert_eq!(c.draft.edits[&1].name, None, "the AI's own name needs no edit");
        assert!(c.closing());
    }

    #[test]
    fn apply_is_blocked_while_a_group_is_full() {
        let (mut c, m) = compare();
        let mut fill = Room::empty(Detail::Detailed);
        fill.groups.insert(7, juttusihti_core::category_limits::GroupFill { count: 8, limit: 8, own_limit: None });
        c.set_limits(fill, Detail::Detailed);
        c.draft.edits.insert(3, RowEdit { group: GroupEdit::Set(Some(GroupRef::Existing(7))), ..RowEdit::default() });
        assert!(c.rows(&m).full.contains_key(&3));
        assert_eq!(c.update(CompareMsg::Apply, &m), Outcome::None);
        assert_eq!(c.update(CompareMsg::Choose(3, Choice::Skip), &m), Outcome::Changed);
        assert!(matches!(c.update(CompareMsg::Apply, &m), Outcome::Approve(_)));
    }

    #[test]
    fn a_clash_with_a_merge_name_says_so() {
        let (mut c, m) = compare_with_merge();
        c.draft.edits.insert(1, RowEdit { pairing: Pairing::None, choice: Some(Choice::Add), ..RowEdit::default() });
        c.draft.edits.get_mut(&1).unwrap().name = Some("Science and tech".into());
        assert_eq!(c.notes_for(&m, 1), vec![("Same name as the merge above".to_string(), true)]);
    }

    #[test]
    fn ai_on_a_merged_category_notes_the_name() {
        let (mut c, m) = compare_with_merge();
        c.draft.edits.insert(1, RowEdit { pairing: Pairing::With(10), choice: Some(Choice::Ai), ..RowEdit::default() });
        assert_eq!(c.notes_for(&m, 1), vec![("Keeps the name from the merge above".to_string(), false)]);
    }

    #[test]
    fn a_blank_merge_name_shows_the_name_used() {
        let (mut c, m) = compare_with_merge();
        c.update(CompareMsg::EditMergeName(1, "  ".into()), &m);
        let merge = c.draft.proposal.merges[0].clone();
        assert_eq!(c.merge_field(&merge, &m), ("Science and tech".to_string(), "  ".to_string()));
    }

    #[test]
    fn apply_keeps_a_pairing_to_a_merged_member() {
        let (mut c, m) = compare_with_merge();
        c.draft
            .edits
            .insert(1, RowEdit { pairing: Pairing::With(11), choice: Some(Choice::Yours), ..RowEdit::default() });
        let Outcome::Approve(d) = c.update(CompareMsg::Apply, &m) else { panic!("Apply was blocked") };
        assert_eq!(d.edits[&1].pairing, Pairing::With(11), "Apply redirects it again if the merge still runs");
    }

    #[test]
    fn apply_is_blocked_while_two_new_names_clash() {
        let (mut c, m) = compare();
        c.draft.edits.insert(3, RowEdit { name: Some("Climate".into()), ..RowEdit::default() });
        c.draft.edits.insert(1, RowEdit { pairing: Pairing::None, ..RowEdit::default() });
        assert!(!c.rows(&m).name_clash.is_empty());
        assert_eq!(c.update(CompareMsg::Apply, &m), Outcome::None);
        assert_eq!(c.update(CompareMsg::Choose(3, Choice::Skip), &m), Outcome::Changed);
        assert!(matches!(c.update(CompareMsg::Apply, &m), Outcome::Approve(_)));
    }

    #[test]
    fn heading_is_one_line_and_first_time_setup_has_no_yours_column() {
        assert_eq!(HEADING, "AI suggestions — nothing is saved until you apply");
        let (c, m) = compare();
        assert!(shows_yours(&m));
        assert!(!shows_yours(&[]));
        assert!(c.rows(&[]).rows.iter().all(|r| matches!(r, Row::New { .. })), "all rows are new");
        let _ = c.view(&[], &[], &HashMap::new(), None);
    }

    #[test]
    fn pairing_with_the_shown_category_changes_nothing() {
        let (mut c, m) = compare();
        c.update(CompareMsg::Choose(1, Choice::Ai), &m);
        c.saved();
        assert_eq!(c.update(CompareMsg::PairWith(1, Pairing::With(10)), &m), Outcome::None);
        assert_eq!(c.draft.edits[&1].choice, Some(Choice::Ai), "the choice is kept");
        assert_eq!(c.draft.edits[&1].pairing, Pairing::Auto);
        c.update(CompareMsg::Choose(3, Choice::Skip), &m);
        c.saved();
        assert_eq!(c.update(CompareMsg::PairWith(3, Pairing::None), &m), Outcome::None, "already new");
        assert_eq!(c.draft.edits[&3].choice, Some(Choice::Skip));
        assert_eq!(c.update(CompareMsg::PairWith(1, Pairing::With(11)), &m), Outcome::Changed);
    }

    #[test]
    fn pairing_and_group_edits() {
        let (mut c, m) = compare();
        c.update(CompareMsg::Choose(1, Choice::Ai), &m);
        c.saved();
        assert_eq!(c.update(CompareMsg::PairWith(1, Pairing::None), &m), Outcome::Changed);
        assert_eq!(c.draft.edits[&1].choice, None, "a new pairing starts from the default choice");
        c.saved();
        assert_eq!(c.update(CompareMsg::PairWith(1, Pairing::None), &m), Outcome::None);
        assert_eq!(c.update(CompareMsg::SetGroup(3, None), &m), Outcome::Changed);
        assert_eq!(c.draft.edits[&3].group, GroupEdit::Set(None));
        c.saved();
        assert_eq!(c.update(CompareMsg::SetGroup(3, None), &m), Outcome::None);
        assert_eq!(c.update(CompareMsg::ToggleTerms(3), &m), Outcome::None);
        let _ = c.view(&m, &[], &HashMap::new(), None);
    }

    /// 2,000 categories of yours and 500 AI categories, each AI one sharing a term with one of yours.
    fn big_compare() -> (Compare, Vec<Mine>) {
        let mine: Vec<Mine> = (0..2000).map(|i| self::mine(10_000 + i, &format!("Mine {i}"), &[i])).collect();
        let categories = (0..500u32).map(|i| ai(i + 1, &format!("AI {i}"), &[i64::from(i) * 4])).collect();
        let draft = CompareDraft { proposal: AiProposal { categories, ..Default::default() }, ..Default::default() };
        (Compare::new(7, draft, 0), mine)
    }

    fn pair_lists_built_by_view(c: &Compare, m: &[Mine]) -> usize {
        PAIR_LISTS_BUILT.with(|n| n.set(0));
        drop(c.view(m, &[], &HashMap::new(), None));
        PAIR_LISTS_BUILT.with(|n| n.get())
    }

    #[test]
    fn closed_rows_build_no_pair_with_lists() {
        let (mut c, m) = big_compare();
        assert_eq!(pair_lists_built_by_view(&c, &m), 0);
        assert_eq!(c.update(CompareMsg::PairMenu(250), &m), Outcome::None);
        assert!(c.menu_open());
        assert_eq!(pair_lists_built_by_view(&c, &m), 1, "only the open row builds its list");
    }

    #[test]
    fn one_pair_with_menu_opens_at_a_time() {
        let (mut c, m) = compare();
        c.update(CompareMsg::PairMenu(1), &m);
        c.update(CompareMsg::PairMenu(2), &m);
        assert_eq!(c.pair_menu, Some(2), "opening another closes the first");
        c.update(CompareMsg::PairMenu(2), &m);
        assert_eq!(c.pair_menu, None, "pressing again closes it");
        c.update(CompareMsg::PairMenu(1), &m);
        c.update(CompareMsg::Escape, &m);
        assert!(!c.menu_open(), "Esc closes it");
        c.update(CompareMsg::PairMenu(99), &m);
        assert!(!c.menu_open(), "an unknown row opens nothing");
        c.update(CompareMsg::PairMenu(1), &m);
        let _ = c.view(&m, &[], &HashMap::new(), None);
        // Re-picking the shown pairing changes nothing but still closes the menu.
        assert_eq!(c.update(CompareMsg::PairWith(1, Pairing::With(10)), &m), Outcome::None);
        assert!(!c.menu_open());
        c.update(CompareMsg::PairMenu(1), &m);
        assert_eq!(c.update(CompareMsg::PairWith(1, Pairing::With(11)), &m), Outcome::Changed);
        assert!(!c.menu_open(), "choosing closes it");
    }
}
