//! Categories screen (organise): groups as headings, categories under them,
//! publisher terms behind "N terms ›", and the Unsorted and Ignored terms.
//! Rows move by dragging their ⋮⋮ grip or with their "Move to…" menu; both
//! go through [`State::drop_op`], so they always do the same thing.

use std::collections::{BTreeSet, HashMap};

use iced::keyboard::{self, key};
use iced::widget::{
    Space, button, column, container, operation, pick_list, row, scrollable, text, text_input, tooltip,
};
use iced::{Center, Element, Fill, Point, Right, Subscription, Task as Cmd, event};
use juttusihti_core::FeedId;
use juttusihti_core::categories::{CategoryId, CategoryNode, Group, GroupFeed, GroupId, GroupNode, TermId, TermRow};
use juttusihti_core::category_compare::{COMPARE_KIND, CompareDraft, Mine, report_text};
use juttusihti_core::category_history::{HistoryEntry, undo_text};
use juttusihti_core::category_limits::{Detail, Fill as Room, GroupFill, LIMIT_RANGE};
use juttusihti_core::category_simplify::{
    DraftGroup, DraftTarget, GroupPreview, SIMPLIFY_KIND, SimplifyDraft, simplify_text,
};
use juttusihti_core::pricing::Catalog;
use juttusihti_core::store::Store;

use crate::db::Db;
use crate::drag::{self, DragMsg, DragState};
use crate::format;
use crate::icons::{Icon, icon};
use crate::organise_compare::{self as ai, Compare, CompareMsg, ComparePlan, Outcome, Panel};
use crate::organise_simplify::{
    self as simplify, FINISH_COMPARE, FINISH_SIMPLIFY, SimplifyMsg, SimplifyOutcome, SimplifyPanel, SimplifyPlan,
    SimplifyView,
};
use crate::style::{self, SIZE_BODY, SIZE_SMALL, SPACE};

/// Something that can be dragged or moved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrgItem {
    Group(GroupId),
    Category(CategoryId),
    Term(TermId),
    /// A feed in a group; it only moves between groups.
    Feed(FeedId),
}

/// Where a dragged row can land.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrgTarget {
    /// In a group (`None`: Ungrouped) before its row at this index. For a
    /// dragged group, `Some(g)` means before group `g` and `None` the end.
    GroupSlot(Option<GroupId>, usize),
    Category(CategoryId),
    Unsorted,
    Ignored,
}

/// Where a publisher term row sits, so its "Move to…" menu can leave that out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TermPlace {
    Unsorted,
    Ignored,
    Category(CategoryId),
}

/// How many unsorted terms show before "Show all": the most frequent ones.
pub(crate) const UNSORTED_SHOWN: usize = 50;

#[cfg(test)]
thread_local! {
    /// How many "Move to…" lists were built, so tests can tell closed rows build none.
    static MENUS_BUILT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Counts a built "Move to…" list (tests only).
fn count_menu() {
    #[cfg(test)]
    MENUS_BUILT.with(|c| c.set(c.get() + 1));
}

/// A "Move to…" entry: where the row goes and how the menu names it.
#[derive(Debug, Clone, PartialEq)]
pub struct Dest(pub OrgTarget, pub String);

impl std::fmt::Display for Dest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.1)
    }
}

/// Pick-list entry for merge targets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target(pub CategoryId, pub String);

impl std::fmt::Display for Target {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.1)
    }
}

/// Pick-list entry for a feed to add to a group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedPick(pub FeedId, pub String);

impl std::fmt::Display for FeedPick {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.1)
    }
}

/// The "Add feed..." entries. Feeds that share a title also show their site,
/// so they can be told apart.
fn feed_picks(feeds: &[GroupFeed]) -> Vec<FeedPick> {
    let shared = |f: &GroupFeed| feeds.iter().filter(|o| o.title.eq_ignore_ascii_case(&f.title)).count() > 1;
    let site = |url: &str| {
        let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
        rest.split('/').next().unwrap_or(rest).to_string()
    };
    feeds
        .iter()
        .map(|f| {
            let label = if shared(f) { format!("{} ({})", f.title, site(&f.url)) } else { f.title.clone() };
            FeedPick(f.id, label)
        })
        .collect()
}

/// "Default for: ..." under a category that is the default of some feeds.
fn default_line(c: &CategoryNode) -> Option<String> {
    (!c.default_for.is_empty()).then(|| format!("Default for: {}", c.default_for.join(", ")))
}

/// A deletion waiting for confirmation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Confirm {
    Group(GroupId),
    Category(CategoryId),
}

/// The name field open inline, with what is typed so far.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Editing {
    NewGroup(String),
    NewCategory(String),
    Group(GroupId, String),
    Category(CategoryId, String),
    /// A group's own limit, as typed; empty means "use the detail level".
    Limit(GroupId, String),
    /// The header's custom detail level, as typed.
    Detail(String),
}

/// "Merge into one category…" waiting for confirmation, with the name typed so far.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Merging {
    group: GroupId,
    name: String,
}

/// Everything the screen shows, loaded in one call.
#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    pub(crate) groups: Vec<GroupNode>,
    pub(crate) ungrouped: Vec<CategoryNode>,
    /// Feeds in no group: the ones "Add feed..." offers.
    pub(crate) ungrouped_feeds: Vec<GroupFeed>,
    /// Articles per category.
    counts: HashMap<CategoryId, u64>,
    /// Terms of the opened categories.
    terms: HashMap<CategoryId, Vec<TermRow>>,
    /// The most frequent first.
    pub(crate) unsorted: Vec<TermRow>,
    ignored: Vec<TermRow>,
    /// Your categories with their terms, as the comparison sees them (loaded only while one
    /// is pending).
    pub(crate) mine: Vec<Mine>,
    /// How full the groups are, and the detail level.
    pub(crate) fill: Room,
    pub(crate) detail: Detail,
    /// The newest merges first, for History.
    pub(crate) history: Vec<HistoryEntry>,
    /// Distinct articles of the group "Merge into one category…" is asked for.
    merge_articles: Option<(GroupId, u64)>,
    /// The AI comparison waiting for Apply or Cancel.
    pending: Option<Box<(i64, CompareDraft)>>,
    /// Names of the terms the comparison may show (loaded only while one is pending).
    compare_terms: HashMap<TermId, TermRow>,
    /// The Simplify draft waiting for Apply or Cancel.
    simplify_pending: Option<Box<(i64, SimplifyDraft)>>,
    /// The pending Simplify draft against the categories now (loaded only while one is pending).
    pub(crate) simplify_preview: Vec<GroupPreview>,
    /// Category names for the Simplify preview (loaded only while a draft is pending).
    pub(crate) simplify_names: HashMap<CategoryId, String>,
}

/// `merging`: the group whose distinct article count the Merge into one question needs.
fn snapshot(
    s: &Store,
    expanded: &BTreeSet<CategoryId>,
    merging: Option<GroupId>,
) -> juttusihti_core::Result<Box<Snapshot>> {
    let tree = s.category_tree()?;
    let counts = s.category_counts(juttusihti_core::store::ListFilter::default())?.categories.into_iter().collect();
    let mut terms = HashMap::new();
    for &id in expanded {
        terms.insert(id, s.category_terms(id)?);
    }
    let unsorted = s.unsorted_terms()?;
    // Only one draft is open at a time: the newest pending one.
    let kind = s.pending_draft_kind()?;
    let pending = if kind == Some(COMPARE_KIND) { s.pending_compare_draft()? } else { None };
    let simplify_pending = if kind == Some(SIMPLIFY_KIND) { s.pending_simplify_draft()? } else { None };
    let (simplify_preview, simplify_names) = match &simplify_pending {
        Some((_, d)) => {
            let all = tree.groups.iter().flat_map(|g| &g.categories).chain(&tree.ungrouped);
            (s.simplify_preview(d)?, all.map(|c| (c.category.id, c.category.name.clone())).collect())
        }
        None => (Vec::new(), HashMap::new()),
    };
    // Names for exactly the terms the pending draft holds, and yours to compare them with.
    let (compare_terms, mine) = match &pending {
        Some((_, d)) => {
            let ids: Vec<TermId> = d.proposal.categories.iter().flat_map(|c| c.terms.iter().copied()).collect();
            (s.term_rows(&ids)?.into_iter().map(|t| (t.id, t)).collect(), s.compare_mine()?)
        }
        None => (HashMap::new(), Vec::new()),
    };
    let merge_articles = match merging.and_then(|g| tree.groups.iter().find(|n| n.group.id == g)) {
        Some(g) => {
            let members = g.categories.iter().map(|c| c.category.id).collect();
            let target = DraftTarget { name: g.group.name.clone(), members, ticked: true };
            let draft = SimplifyDraft {
                groups: vec![DraftGroup { group: Some(g.group.id), targets: vec![target], ..Default::default() }],
            };
            let articles =
                s.simplify_preview(&draft)?.first().and_then(|p| p.targets.first()).map_or(0, |t| t.articles);
            Some((g.group.id, articles))
        }
        None => None,
    };
    Ok(Box::new(Snapshot {
        groups: tree.groups,
        ungrouped: tree.ungrouped,
        ungrouped_feeds: tree.ungrouped_feeds,
        counts,
        terms,
        unsorted,
        ignored: s.ignored_terms()?,
        mine,
        fill: s.fill()?,
        detail: s.category_detail()?,
        history: s.history()?,
        merge_articles,
        pending: pending.map(Box::new),
        compare_terms,
        simplify_pending: simplify_pending.map(Box::new),
        simplify_preview,
        simplify_names,
    }))
}

/// Store work asked for by the screen.
#[derive(Debug, Clone, PartialEq)]
pub enum Op {
    CreateGroup(String),
    CreateCategory(String),
    RenameGroup(GroupId, String),
    DeleteGroup(GroupId, String),
    MoveGroup(GroupId, usize),
    MoveCategory(CategoryId, Option<GroupId>, usize),
    SetFeedGroup(FeedId, Option<GroupId>),
    RenameCategory(CategoryId, String),
    Merge(CategoryId, CategoryId, String),
    DeleteCategory(CategoryId),
    MapTerm(TermId, Option<CategoryId>),
    Ignore(TermId, bool),
    ApproveDraft(i64, Box<CompareDraft>),
    DiscardDraft(i64),
    SetDetail(Detail),
    SetGroupLimit(GroupId, Option<u32>),
    MergeGroupIntoOne(GroupId, String),
    Undo(i64),
    ApproveSimplify(i64, Box<SimplifyDraft>),
    DiscardSimplify(i64),
}

impl Op {
    /// Runs the work and says what to show: its text, or the prompt of a group that is full.
    fn run(self, s: &mut Store) -> Msg {
        match self.apply(s) {
            Err(e @ juttusihti_core::Error::GroupFull { group, .. }) => Msg::Full(group, e.to_string()),
            r => Msg::Done(r.map_err(|e| e.to_string())),
        }
    }

    /// Runs the work; the text is shown on the screen (empty: nothing to say).
    fn apply(self, s: &mut Store) -> juttusihti_core::Result<String> {
        match self {
            Op::CreateGroup(name) => s.create_group(&name).map(|_| format!("Created group “{name}”.")),
            Op::CreateCategory(name) => {
                let similar = s.similar_categories(&name)?;
                let (_, created) = s.create_category_checked(&name)?;
                if !created {
                    return Ok(format!("“{name}” already exists."));
                }
                Ok(match similar.first() {
                    Some(l) if l.name != name => format!("Created “{name}”. Similar existing category: “{}”.", l.name),
                    _ => format!("Created “{name}”."),
                })
            }
            Op::RenameGroup(id, name) => s.rename_group(id, &name).map(|_| format!("Renamed to “{name}”.")),
            Op::DeleteGroup(id, name) => s.delete_group(id).map(|_| {
                format!("Deleted group “{name}”. Its categories are now Ungrouped and its feeds are in no group.")
            }),
            Op::MoveGroup(id, index) => s.move_group(id, index).map(|_| String::new()),
            Op::MoveCategory(id, group, index) => s.move_category(id, group, index).map(|_| String::new()),
            Op::SetFeedGroup(feed, group) => s.set_feed_group(feed, group).map(|_| String::new()),
            Op::RenameCategory(id, name) => s.rename_category(id, &name).map(|_| format!("Renamed to “{name}”.")),
            Op::Merge(from, into, name) => s.merge_categories(from, into).map(|_| format!("Merged into “{name}”.")),
            Op::DeleteCategory(id) => {
                s.delete_category(id).map(|_| "Category deleted. Its terms are Unsorted again.".into())
            }
            Op::MapTerm(id, category) => s.map_term(id, category).map(|_| String::new()),
            Op::Ignore(id, ignored) => s.set_term_ignored(id, ignored).map(|_| String::new()),
            Op::ApproveDraft(id, draft) => s.apply_compare_draft(id, &draft).map(|r| report_text(&r)),
            Op::DiscardDraft(id) => s.discard_compare_draft(id).map(|_| String::new()),
            Op::SetDetail(detail) => s.set_category_detail(detail).map(|_| String::new()),
            Op::SetGroupLimit(id, limit) => s.set_group_limit(id, limit).map(|_| String::new()),
            Op::MergeGroupIntoOne(id, name) => s.merge_group_into_one(id, &name).map(|r| simplify_text(&r)),
            Op::Undo(id) => s.undo(id).map(|r| undo_text(&r)),
            Op::ApproveSimplify(id, draft) => s.apply_simplify_draft(id, &draft).map(|r| simplify_text(&r)),
            Op::DiscardSimplify(id) => s.discard_simplify_draft(id).map(|_| String::new()),
        }
    }
}

/// What a message asks the runtime to do next.
#[derive(Debug, PartialEq)]
enum Effect {
    None,
    Load,
    Run(Op),
    /// Save the name typed so far, then focus the name field that replaced it.
    RunAndFocus(Op),
    /// Focus the inline name field.
    Focus,
    /// Work out the AI estimate for the consent panel (this generation).
    Plan(u64),
    /// Send the consented AI request.
    Suggest,
    /// Store the edited draft (one save at a time; see [`Compare::saved`]).
    SaveDraft(i64, Box<CompareDraft>),
    /// Store the edited draft and focus the name field that just opened.
    SaveDraftAndFocus(i64, Box<CompareDraft>),
    /// Work out the Simplify estimate for these groups (this generation).
    PlanSimplify(u64, Vec<Option<GroupId>>),
    /// Send the consented Simplify request.
    RunSimplify,
    /// Store the edited Simplify draft (one save at a time; see [`SimplifyView::saved`]).
    SaveSimplifyDraft(i64, Box<SimplifyDraft>),
}

#[derive(Debug, Clone)]
pub enum Msg {
    Loaded(Result<Box<Snapshot>, String>),
    Done(Result<String, String>),
    Drag(DragMsg<OrgItem, OrgTarget>),
    MoveTo(OrgItem, Dest),
    /// Opens or closes a row's "Move to…" menu (one is open at a time).
    Menu(OrgItem),
    /// "Add feed..." in a group: the feed joins it.
    AddFeed(GroupId, FeedId),
    /// "Remove from group" on a feed row.
    RemoveFeed(FeedId),
    ToggleTerms(CategoryId),
    ToggleIgnored,
    /// "Show all (N)" or "Show fewer" under the unsorted terms.
    ShowAllUnsorted(bool),
    NewGroup,
    NewCategory,
    /// Click on a group or category name.
    StartRename(OrgItem),
    EditName(String),
    SaveName,
    Escape,
    AskDelete(Confirm),
    ConfirmDelete,
    CancelDelete,
    /// Opens or closes a category's merge and delete actions.
    Actions(CategoryId),
    MergeTarget(Target),
    Merge,
    Ignore(TermId, bool),
    /// "Compare with AI": opens the consent panel.
    Suggest,
    Planned(u64, Result<Box<ComparePlan>, String>),
    /// The consent: sends the request.
    SendSuggest,
    CloseSuggest,
    /// The saved draft, with your categories to compare it with.
    Suggested(Result<ai::Proposed, String>),
    Compare(CompareMsg),
    /// A draft save returned.
    DraftSaved(Result<(), String>),
    /// The header's detail level.
    Detail(Detail),
    /// "Custom" on the detail control: the field holds the level's number now.
    StartCustomDetail,
    EditDetail(String),
    SaveDetail,
    /// Opens or closes a group's ⋯ menu (one menu is open at a time, with "Move to…").
    GroupMenu(GroupId),
    /// "Limit for this group…": the field holds the group's own limit.
    StartLimit(GroupId),
    EditLimit(String),
    SaveLimit,
    /// "Raise the limit" on a full group's prompt: the field holds its limit now.
    RaiseLimit(GroupId),
    AskMergeIntoOne(GroupId),
    EditMergeName(String),
    ConfirmMergeIntoOne,
    CancelMerge,
    ToggleHistory,
    Undo(i64),
    /// A move was refused because the group is full, with the refusal's text.
    Full(Option<GroupId>, String),
    /// "Simplify…" on these groups (`None`: Ungrouped): opens the consent panel.
    SimplifyGroups(Vec<Option<GroupId>>),
    SimplifyPlanned(u64, Result<Box<SimplifyPlan>, String>),
    /// The consent: sends the Simplify request.
    SendSimplify,
    CloseSimplify,
    /// The saved Simplify draft.
    Simplified(Result<(i64, SimplifyDraft), String>),
    Simplify(SimplifyMsg),
    /// A Simplify draft save returned, with the preview of what was saved.
    SimplifySaved(Result<Vec<GroupPreview>, String>),
}

pub(crate) const NAME_ID: &str = "organise-name";

/// Left indent of category rows under their group heading, and of terms under their category.
const INDENT: f32 = 22.0;

pub struct State {
    db: Db,
    snap: Snapshot,
    loaded: bool,
    expanded: BTreeSet<CategoryId>,
    show_ignored: bool,
    show_all_unsorted: bool,
    drag: DragState<OrgItem, OrgTarget>,
    /// The row whose "Move to…" menu is open; only its list is built.
    menu: Option<OrgItem>,
    /// The group whose ⋯ menu is open; never open together with `menu`.
    group_menu: Option<GroupId>,
    /// "Merge into one category…" waiting for confirmation.
    merging: Option<Merging>,
    /// The group a move was refused for, with the refusal (Simplify… or Raise the limit).
    full: Option<(Option<GroupId>, String)>,
    show_history: bool,
    editing: Option<Editing>,
    actions: Option<CategoryId>,
    merge_target: Option<Target>,
    confirm: Option<Confirm>,
    message: Option<Result<String, String>>,
    catalog: Catalog,
    /// The AI consent panel, while open.
    suggest: Option<Panel>,
    /// Drops estimates of a panel that was closed meanwhile.
    generation: u64,
    /// The AI comparison; while open it replaces the normal organising controls.
    compare: Option<Compare>,
    /// Terms left for a later run, for the draft of this id.
    more_terms: Option<(i64, usize)>,
    /// The Simplify consent panel, while open.
    simplify_panel: Option<SimplifyPanel>,
    /// The Simplify preview; while open it replaces the normal organising controls.
    simplify: Option<SimplifyView>,
}

impl State {
    pub fn new(db: Db) -> Self {
        Self {
            db,
            snap: Snapshot::default(),
            loaded: false,
            expanded: BTreeSet::new(),
            show_ignored: false,
            show_all_unsorted: false,
            drag: DragState::default(),
            menu: None,
            group_menu: None,
            merging: None,
            full: None,
            show_history: false,
            editing: None,
            actions: None,
            merge_target: None,
            confirm: None,
            message: None,
            catalog: Catalog::builtin(),
            suggest: None,
            generation: 0,
            compare: None,
            more_terms: None,
            simplify_panel: None,
            simplify: None,
        }
    }

    pub fn load(&self) -> Cmd<Msg> {
        let db = self.db.clone();
        let expanded = self.expanded.clone();
        let merging = self.merging.as_ref().map(|m| m.group);
        Cmd::perform(async move { db.call(move |s| snapshot(s, &expanded, merging)).await }, Msg::Loaded)
    }

    /// Runs `op` on the store; a full group comes back as [`Msg::Full`], anything else as
    /// [`Msg::Done`].
    fn run(&self, op: Op) -> Cmd<Msg> {
        let db = self.db.clone();
        Cmd::perform(async move { db.call(move |s| Ok::<_, String>(op.run(s))).await }, |r| {
            r.unwrap_or_else(|e| Msg::Done(Err(e)))
        })
    }

    pub fn update(&mut self, msg: Msg) -> Cmd<Msg> {
        match self.handle(msg) {
            Effect::None => Cmd::none(),
            Effect::Load => self.load(),
            Effect::Run(op) => self.run(op),
            Effect::RunAndFocus(op) => {
                Cmd::batch([self.run(op), operation::focus(NAME_ID).chain(operation::select_all(NAME_ID))])
            }
            Effect::Focus => operation::focus(NAME_ID).chain(operation::select_all(NAME_ID)),
            Effect::Plan(generation) => {
                Cmd::perform(ai::plan(self.db.clone(), self.catalog.clone()), move |r| Msg::Planned(generation, r))
            }
            Effect::SaveDraft(id, draft) => {
                let db = self.db.clone();
                Cmd::perform(async move { db.call(move |s| s.update_compare_draft(id, &draft)).await }, Msg::DraftSaved)
            }
            Effect::SaveDraftAndFocus(id, draft) => {
                let db = self.db.clone();
                Cmd::batch([
                    Cmd::perform(
                        async move { db.call(move |s| s.update_compare_draft(id, &draft)).await },
                        Msg::DraftSaved,
                    ),
                    operation::focus(NAME_ID).chain(operation::select_all(NAME_ID)),
                ])
            }
            Effect::Suggest => match &self.suggest {
                Some(Panel::Running(p)) => Cmd::perform(ai::run(self.db.clone(), (**p).clone()), Msg::Suggested),
                _ => Cmd::none(),
            },
            Effect::PlanSimplify(generation, groups) => {
                Cmd::perform(simplify::plan(self.db.clone(), self.catalog.clone(), groups), move |r| {
                    Msg::SimplifyPlanned(generation, r)
                })
            }
            Effect::RunSimplify => match &self.simplify_panel {
                Some(SimplifyPanel::Running(p)) => {
                    Cmd::perform(simplify::run(self.db.clone(), (**p).clone()), Msg::Simplified)
                }
                _ => Cmd::none(),
            },
            Effect::SaveSimplifyDraft(id, draft) => {
                let db = self.db.clone();
                Cmd::perform(async move { db.call(move |s| save_simplify(s, id, &draft)).await }, Msg::SimplifySaved)
            }
        }
    }

    /// Whether a menu, prompt or field is open that Esc closes.
    fn escape_closes(&self) -> bool {
        self.menu.is_some()
            || self.group_menu.is_some()
            || self.merging.is_some()
            || self.full.is_some()
            || self.editing.is_some()
            || self.confirm.is_some()
    }

    /// Pointer tracking while a drag is armed, and Esc (even from inside the
    /// name field, which keeps Esc from the app's key handler) while anything
    /// is open.
    pub fn subscription(&self) -> Subscription<Msg> {
        let dragging = self.drag.dragging().is_some();
        let pointer = if dragging {
            drag::subscription(|p| Msg::Drag(DragMsg::Move(p)), || Msg::Drag(DragMsg::Release))
        } else {
            Subscription::none()
        };
        let naming = self.compare.as_ref().is_some_and(|c| c.editing() || c.menu_open());
        let escape = if naming || dragging || self.escape_closes() {
            event::listen_with(|e, _status, _window| match e {
                iced::Event::Keyboard(keyboard::Event::KeyPressed {
                    key: keyboard::Key::Named(key::Named::Escape),
                    ..
                }) => Some(Msg::Escape),
                _ => None,
            })
        } else {
            Subscription::none()
        };
        Subscription::batch([pointer, escape])
    }

    /// Drops a pressed or dragged row, e.g. when the screen is left mid-drag.
    pub fn cancel_drag(&mut self) {
        self.drag.update(DragMsg::Cancel);
    }

    /// Whether a row is pressed or being dragged (the pointer is tracked).
    #[cfg(test)]
    pub(crate) fn armed(&self) -> bool {
        self.drag.dragging().is_some()
    }

    /// The label and cursor position of the chip to draw at the pointer, while dragging.
    pub fn ghost(&self) -> Option<(&str, Point)> {
        if self.compare.is_some() || self.simplify.is_some() {
            return None;
        }
        self.drag.dragging().filter(|d| d.active).map(|d| (d.label.as_str(), d.cursor))
    }

    fn handle(&mut self, msg: Msg) -> Effect {
        match msg {
            Msg::Loaded(Ok(mut snap)) => {
                self.sync_draft(snap.pending.take().map(|p| *p));
                self.sync_simplify(snap.simplify_pending.take().map(|p| *p));
                self.snap = *snap;
                if let Some(d) = self.compare.as_mut() {
                    d.set_limits(self.snap.fill.clone(), self.snap.detail);
                }
                self.loaded = true;
                let gone: Vec<CategoryId> =
                    self.expanded.iter().copied().filter(|id| self.category(*id).is_none()).collect();
                for id in gone {
                    self.expanded.remove(&id);
                }
                if self.actions.is_some_and(|id| self.category(id).is_none()) {
                    self.actions = None;
                }
                if self.menu.is_some_and(|item| !self.has_row(item)) {
                    self.menu = None;
                }
                if self.group_menu.is_some_and(|g| self.group(g).is_none()) {
                    self.group_menu = None;
                }
                if self.merging.as_ref().is_some_and(|m| self.group(m.group).is_none()) {
                    self.merging = None;
                }
            }
            Msg::Loaded(Err(e)) => self.message = Some(Err(e)),
            Msg::Done(r) => {
                // A failed Approve or Cancel leaves the draft open for another try.
                if r.is_err() {
                    if let Some(d) = self.compare.as_mut() {
                        d.reopen();
                    }
                    if let Some(v) = self.simplify.as_mut() {
                        v.reopen();
                    }
                }
                self.full = None;
                self.message = match r {
                    Ok(m) if m.is_empty() => None,
                    r => Some(r),
                };
                return Effect::Load;
            }
            // The comparison shows its own refusals and stays open for another try.
            Msg::Full(_, e) if self.compare.is_some() || self.simplify.is_some() => {
                return self.handle(Msg::Done(Err(e)));
            }
            Msg::Full(group, e) => {
                self.message = None;
                self.full = Some((group, e));
                return Effect::Load;
            }
            Msg::Drag(m) => {
                if matches!(m, DragMsg::Press(..)) {
                    self.menu = None;
                    self.group_menu = None;
                }
                if let Some((item, target)) = self.drag.update(m) {
                    return self.drop_op(item, target).map_or(Effect::None, Effect::Run);
                }
            }
            Msg::MoveTo(item, Dest(target, _)) => {
                self.menu = None;
                return self.drop_op(item, target).map_or(Effect::None, Effect::Run);
            }
            Msg::Menu(item) => {
                self.group_menu = None;
                self.menu = if self.menu == Some(item) { None } else { Some(item) };
            }
            Msg::AddFeed(group, feed) => return Effect::Run(Op::SetFeedGroup(feed, Some(group))),
            Msg::RemoveFeed(feed) => return Effect::Run(Op::SetFeedGroup(feed, None)),
            Msg::ToggleTerms(id) => {
                if !self.expanded.remove(&id) {
                    self.expanded.insert(id);
                    return Effect::Load;
                }
            }
            Msg::ToggleIgnored => self.show_ignored = !self.show_ignored,
            Msg::ShowAllUnsorted(all) => self.show_all_unsorted = all,
            Msg::NewGroup => return self.open_field(Some(Editing::NewGroup(String::new()))),
            Msg::NewCategory => return self.open_field(Some(Editing::NewCategory(String::new()))),
            Msg::StartRename(item) => {
                let field = match item {
                    OrgItem::Group(id) => self.group(id).map(|g| Editing::Group(id, g.group.name.clone())),
                    OrgItem::Category(id) => self.category(id).map(|c| Editing::Category(id, c.category.name.clone())),
                    OrgItem::Term(_) | OrgItem::Feed(_) => None,
                };
                return if field.is_some() { self.open_field(field) } else { Effect::None };
            }
            Msg::EditName(s) => {
                if let Some(
                    Editing::NewGroup(n) | Editing::NewCategory(n) | Editing::Group(_, n) | Editing::Category(_, n),
                ) = &mut self.editing
                {
                    *n = s;
                }
            }
            Msg::SaveName => return self.take_typed().map_or(Effect::None, Effect::Run),
            Msg::Escape => {
                if let Some(d) = self.compare.as_mut() {
                    d.update(CompareMsg::Escape, &self.snap.mine);
                }
                self.drag.update(DragMsg::Cancel);
                self.menu = None;
                self.group_menu = None;
                self.merging = None;
                self.full = None;
                // A number field's own error goes with it.
                if matches!(self.editing, Some(Editing::Limit(..) | Editing::Detail(_))) && self.message.is_some() {
                    self.message = None;
                }
                self.editing = None;
                self.confirm = None;
            }
            Msg::AskDelete(c) => self.confirm = Some(c),
            Msg::ConfirmDelete => {
                let op = match self.confirm.take() {
                    Some(Confirm::Group(id)) => {
                        Op::DeleteGroup(id, self.group(id).map(|g| g.group.name.clone()).unwrap_or_default())
                    }
                    Some(Confirm::Category(id)) => {
                        self.actions = None;
                        Op::DeleteCategory(id)
                    }
                    None => return Effect::None,
                };
                return Effect::Run(op);
            }
            Msg::CancelDelete => self.confirm = None,
            Msg::Actions(id) => {
                self.actions = if self.actions == Some(id) { None } else { Some(id) };
                self.merge_target = None;
                self.confirm = None;
            }
            Msg::MergeTarget(t) => self.merge_target = Some(t),
            Msg::Merge => {
                let (Some(from), Some(Target(into, name))) = (self.actions, self.merge_target.take()) else {
                    return Effect::None;
                };
                self.actions = None;
                return Effect::Run(Op::Merge(from, into, name));
            }
            Msg::Ignore(id, ignored) => return Effect::Run(Op::Ignore(id, ignored)),
            Msg::Suggest
            | Msg::Planned(..)
            | Msg::SendSuggest
            | Msg::CloseSuggest
            | Msg::Suggested(_)
            | Msg::Compare(_)
            | Msg::DraftSaved(_) => return self.handle_ai(msg),
            Msg::Detail(_)
            | Msg::StartCustomDetail
            | Msg::EditDetail(_)
            | Msg::SaveDetail
            | Msg::GroupMenu(_)
            | Msg::StartLimit(_)
            | Msg::EditLimit(_)
            | Msg::SaveLimit
            | Msg::RaiseLimit(_)
            | Msg::AskMergeIntoOne(_)
            | Msg::EditMergeName(_)
            | Msg::ConfirmMergeIntoOne
            | Msg::CancelMerge
            | Msg::ToggleHistory
            | Msg::Undo(_) => return self.handle_limits(msg),
            Msg::SimplifyGroups(_)
            | Msg::SimplifyPlanned(..)
            | Msg::SendSimplify
            | Msg::CloseSimplify
            | Msg::Simplified(_)
            | Msg::Simplify(_)
            | Msg::SimplifySaved(_) => return self.handle_simplify(msg),
        }
        Effect::None
    }

    /// The detail level, group limits, Merge into one and History.
    fn handle_limits(&mut self, msg: Msg) -> Effect {
        match msg {
            Msg::Detail(detail) => {
                if matches!(self.editing, Some(Editing::Detail(_))) {
                    self.editing = None;
                }
                return Effect::Run(Op::SetDetail(detail));
            }
            Msg::StartCustomDetail => {
                // Already open: keep what is typed.
                if matches!(self.editing, Some(Editing::Detail(_))) {
                    return Effect::Focus;
                }
                let now = self.snap.detail.limit();
                return self.open_field(Some(Editing::Detail(now.to_string())));
            }
            Msg::EditDetail(typed) => {
                if let Some(Editing::Detail(n)) = &mut self.editing {
                    *n = typed;
                }
            }
            Msg::SaveDetail => {
                let Some(Editing::Detail(typed)) = &self.editing else { return Effect::None };
                let Some(Some(n)) = parse_limit(typed) else {
                    self.message = Some(Err("The detail level is a whole number, 1 or more.".into()));
                    return Effect::None;
                };
                self.editing = None;
                return Effect::Run(Op::SetDetail(Detail::Custom(n)));
            }
            Msg::GroupMenu(g) => {
                self.menu = None;
                self.group_menu = if self.group_menu == Some(g) { None } else { Some(g) };
            }
            Msg::StartLimit(g) => {
                self.group_menu = None;
                let own = self.snap.fill.of(Some(g)).own_limit;
                return self.open_field(Some(Editing::Limit(g, own.map(|l| l.to_string()).unwrap_or_default())));
            }
            Msg::RaiseLimit(g) => {
                let now = self.snap.fill.of(Some(g)).limit;
                return self.open_field(Some(Editing::Limit(g, now.to_string())));
            }
            Msg::EditLimit(typed) => {
                if let Some(Editing::Limit(_, n)) = &mut self.editing {
                    *n = typed;
                }
            }
            Msg::SaveLimit => {
                let Some(Editing::Limit(g, typed)) = &self.editing else { return Effect::None };
                let Some(limit) = parse_limit(typed) else {
                    self.message = Some(Err("The limit is a whole number, 1 or more.".into()));
                    return Effect::None;
                };
                let g = *g;
                self.editing = None;
                return Effect::Run(Op::SetGroupLimit(g, limit));
            }
            Msg::AskMergeIntoOne(g) => {
                let Some(name) = self.group(g).map(|n| n.group.name.clone()) else { return Effect::None };
                self.group_menu = None;
                self.merging = Some(Merging { group: g, name });
                // The question's article count comes with the load.
                return Effect::Load;
            }
            Msg::EditMergeName(typed) => {
                if let Some(m) = &mut self.merging {
                    m.name = typed;
                }
            }
            Msg::ConfirmMergeIntoOne => {
                if self.merging.as_ref().is_none_or(|m| m.name.trim().is_empty()) {
                    return Effect::None;
                }
                let m = self.merging.take().expect("checked above");
                return Effect::Run(Op::MergeGroupIntoOne(m.group, m.name.trim().to_string()));
            }
            Msg::CancelMerge => self.merging = None,
            Msg::ToggleHistory => self.show_history = !self.show_history,
            Msg::Undo(id) => return Effect::Run(Op::Undo(id)),
            _ => {}
        }
        Effect::None
    }

    /// The Merge into one question for the group asked about, with the name typed so far.
    fn merge_text(&self) -> Option<String> {
        let m = self.merging.as_ref()?;
        let g = self.group(m.group)?;
        let articles = self.snap.merge_articles.filter(|(id, _)| *id == m.group).map(|(_, n)| n);
        Some(merge_question(g.categories.len(), &g.group.name, m.name.trim(), articles))
    }

    /// The header line when groups are over their limit, and what "Simplify all…" sends.
    fn over_header(&self) -> Option<(String, Msg)> {
        let over = self.snap.fill.over_groups();
        let line = match over.len() {
            0 => return None,
            1 => "1 group is over its limit".to_string(),
            n => format!("{n} groups are over their limit"),
        };
        Some((line, Msg::SimplifyGroups(over)))
    }

    /// The AI comparison messages: consent panel, run and comparison.
    fn handle_ai(&mut self, msg: Msg) -> Effect {
        match msg {
            Msg::Suggest => {
                if self.compare.is_some()
                    || self.compare_blocked().is_some()
                    || matches!(self.suggest, Some(Panel::Planning | Panel::Running(_)))
                {
                    return Effect::None;
                }
                // One consent panel at a time.
                self.simplify_panel = None;
                self.generation += 1;
                self.suggest = Some(Panel::Planning);
                return Effect::Plan(self.generation);
            }
            Msg::Planned(g, r) => {
                if g == self.generation && matches!(self.suggest, Some(Panel::Planning | Panel::Ready(_))) {
                    self.suggest = Some(match r {
                        Ok(p) => Panel::Ready(p),
                        Err(e) => Panel::Failed(e),
                    });
                }
            }
            Msg::SendSuggest => {
                if let Some(Panel::Ready(p)) = &self.suggest
                    && p.blocker().is_none()
                {
                    self.suggest = Some(Panel::Running(p.clone()));
                    return Effect::Suggest;
                }
            }
            Msg::CloseSuggest => {
                if !matches!(self.suggest, Some(Panel::Running(_))) {
                    self.suggest = None;
                }
            }
            Msg::Suggested(Ok(ai::Proposed { id, draft, mine })) => {
                // The terms beyond the sent limit wait for a later run.
                let more = match &self.suggest {
                    Some(Panel::Running(p)) => p.input.more_terms,
                    _ => 0,
                };
                self.suggest = None;
                self.more_terms = Some((id, more));
                // Yours as they were at the save, until the load below refreshes them.
                self.snap.mine = mine;
                self.compare = Some(Compare::new(id, *draft, more));
                // The page's last result is not this dialog's.
                self.message = None;
                return Effect::Load;
            }
            Msg::Suggested(Err(e)) => self.suggest = Some(Panel::Failed(e)),
            Msg::Compare(m) => {
                let Some(d) = self.compare.as_mut() else { return Effect::None };
                return match d.update(m, &self.snap.mine) {
                    Outcome::None => Effect::None,
                    Outcome::Focus => Effect::Focus,
                    Outcome::Changed => Effect::SaveDraft(d.id, Box::new(d.draft.clone())),
                    Outcome::ChangedAndFocus => Effect::SaveDraftAndFocus(d.id, Box::new(d.draft.clone())),
                    // The shown pairing, frozen; the stored draft keeps the edits as made.
                    Outcome::Approve(frozen) => Effect::Run(Op::ApproveDraft(d.id, frozen)),
                    Outcome::Discard => Effect::Run(Op::DiscardDraft(d.id)),
                };
            }
            Msg::DraftSaved(r) => {
                // Once the draft is approved or cancelled (or gone), a save
                // that lost the race to it is expected to find nothing.
                let Some(d) = self.compare.as_mut() else { return Effect::None };
                if let Err(e) = r
                    && !d.closing()
                {
                    self.message = Some(Err(e));
                }
                if d.saved() {
                    return Effect::SaveDraft(d.id, Box::new(d.draft.clone()));
                }
            }
            _ => {}
        }
        Effect::None
    }

    /// Opens the stored draft, or closes the shown one once it is approved or
    /// discarded. The in-memory draft wins over the stored one, which may lag
    /// behind an edit still being saved.
    fn sync_draft(&mut self, pending: Option<(i64, CompareDraft)>) {
        match (&self.compare, pending) {
            (Some(d), Some((id, _))) if d.id == id => {}
            (_, Some((id, draft))) => {
                let more = self.more_terms.filter(|(m, _)| *m == id).map_or(0, |(_, n)| n);
                self.compare = Some(Compare::new(id, draft, more));
                self.suggest = None;
                self.message = None;
            }
            (_, None) => self.compare = None,
        }
    }

    /// Simplify: consent panel, run and preview.
    fn handle_simplify(&mut self, msg: Msg) -> Effect {
        match msg {
            Msg::SimplifyGroups(groups) => {
                if groups.is_empty()
                    || self.simplify.is_some()
                    || self.simplify_blocked().is_some()
                    || matches!(self.simplify_panel, Some(SimplifyPanel::Planning | SimplifyPanel::Running(_)))
                {
                    return Effect::None;
                }
                self.group_menu = None;
                self.full = None;
                // One consent panel at a time.
                self.suggest = None;
                self.generation += 1;
                self.simplify_panel = Some(SimplifyPanel::Planning);
                return Effect::PlanSimplify(self.generation, groups);
            }
            Msg::SimplifyPlanned(g, r) => {
                if g == self.generation
                    && matches!(self.simplify_panel, Some(SimplifyPanel::Planning | SimplifyPanel::Ready(_)))
                {
                    self.simplify_panel = Some(match r {
                        Ok(p) => SimplifyPanel::Ready(p),
                        Err(e) => SimplifyPanel::Failed(e),
                    });
                }
            }
            Msg::SendSimplify => {
                if let Some(SimplifyPanel::Ready(p)) = &self.simplify_panel
                    && p.blocker().is_none()
                    && self.simplify_blocked().is_none()
                {
                    self.simplify_panel = Some(SimplifyPanel::Running(p.clone()));
                    return Effect::RunSimplify;
                }
            }
            Msg::CloseSimplify => {
                if !matches!(self.simplify_panel, Some(SimplifyPanel::Running(_))) {
                    self.simplify_panel = None;
                }
            }
            Msg::Simplified(Ok((id, draft))) => {
                self.simplify_panel = None;
                self.simplify = Some(SimplifyView::new(id, draft));
                // The page's last result is not this dialog's.
                self.message = None;
                // The preview's counts and names come with the load.
                return Effect::Load;
            }
            Msg::Simplified(Err(e)) => self.simplify_panel = Some(SimplifyPanel::Failed(e)),
            Msg::Simplify(m) => {
                let Some(v) = self.simplify.as_mut() else { return Effect::None };
                if matches!(m, SimplifyMsg::Apply) && !v.can_apply(&self.snap.simplify_preview) {
                    return Effect::None;
                }
                return match v.update(m) {
                    SimplifyOutcome::None => Effect::None,
                    SimplifyOutcome::Changed => Effect::SaveSimplifyDraft(v.id, Box::new(v.draft.clone())),
                    SimplifyOutcome::Approve(draft) => Effect::Run(Op::ApproveSimplify(v.id, draft)),
                    SimplifyOutcome::Discard => Effect::Run(Op::DiscardSimplify(v.id)),
                };
            }
            Msg::SimplifySaved(r) => {
                // A save that lost the race to Apply or Cancel is expected to find nothing.
                let Some(v) = self.simplify.as_mut() else { return Effect::None };
                match r {
                    Ok(preview) if !v.closing() => self.snap.simplify_preview = preview,
                    Err(e) if !v.closing() => self.message = Some(Err(e)),
                    _ => {}
                }
                if v.saved() {
                    return Effect::SaveSimplifyDraft(v.id, Box::new(v.draft.clone()));
                }
            }
            _ => {}
        }
        Effect::None
    }

    /// Opens the stored Simplify draft, or closes the shown one once it is applied or
    /// discarded. The in-memory draft wins over the stored one, which may lag behind an edit.
    fn sync_simplify(&mut self, pending: Option<(i64, SimplifyDraft)>) {
        match (&self.simplify, pending) {
            (Some(v), Some((id, _))) if v.id == id => {}
            (_, Some((id, draft))) => {
                self.simplify = Some(SimplifyView::new(id, draft));
                self.simplify_panel = None;
                self.message = None;
            }
            (_, None) => self.simplify = None,
        }
    }

    /// Why Simplify cannot start now: a comparison is pending or running.
    pub(crate) fn simplify_blocked(&self) -> Option<&'static str> {
        (self.compare.is_some() || matches!(self.suggest, Some(Panel::Running(_)))).then_some(FINISH_COMPARE)
    }

    /// Why Compare cannot start now: a Simplify draft is pending or running.
    pub(crate) fn compare_blocked(&self) -> Option<&'static str> {
        (self.simplify.is_some() || matches!(self.simplify_panel, Some(SimplifyPanel::Running(_))))
            .then_some(FINISH_SIMPLIFY)
    }

    /// Whether the Simplify preview's Apply can run.
    #[cfg(test)]
    fn can_apply_simplify(&self) -> bool {
        self.simplify.as_ref().is_some_and(|v| v.can_apply(&self.snap.simplify_preview))
    }

    /// A "Simplify…" button: disabled, saying why, while a comparison is open.
    fn simplify_button<'a>(&self, label: &'a str, msg: Msg) -> Element<'a, Msg> {
        match self.simplify_blocked() {
            None => style::quiet_button(None, label, style::quiet, Some(msg)),
            Some(why) => blocked(style::quiet_button(None, label, style::quiet, None), why),
        }
    }

    fn group(&self, id: GroupId) -> Option<&GroupNode> {
        self.snap.groups.iter().find(|g| g.group.id == id)
    }

    fn categories(&self) -> impl Iterator<Item = &CategoryNode> {
        self.snap.groups.iter().flat_map(|g| &g.categories).chain(&self.snap.ungrouped)
    }

    fn category(&self, id: CategoryId) -> Option<&CategoryNode> {
        self.categories().find(|c| c.category.id == id)
    }

    /// The categories of a group, or the ungrouped ones.
    fn members(&self, group: Option<GroupId>) -> &[CategoryNode] {
        match group {
            Some(g) => self.group(g).map_or(&[], |g| &g.categories),
            None => &self.snap.ungrouped,
        }
    }

    /// Closes the name field and returns the store work for what it holds: a new group or
    /// category, or a changed name. None when the field is empty or unchanged.
    fn take_typed(&mut self) -> Option<Op> {
        match self.editing.take()? {
            Editing::NewGroup(n) if !n.trim().is_empty() => Some(Op::CreateGroup(n.trim().into())),
            Editing::NewCategory(n) if !n.trim().is_empty() => Some(Op::CreateCategory(n.trim().into())),
            Editing::Group(id, n) if self.group(id).is_some_and(|g| renamed(&g.group.name, &n)) => {
                Some(Op::RenameGroup(id, n.trim().into()))
            }
            Editing::Category(id, n) if self.category(id).is_some_and(|c| renamed(&c.category.name, &n)) => {
                Some(Op::RenameCategory(id, n.trim().into()))
            }
            // A valid custom level is saved like a typed name; an unchanged or invalid one is not.
            Editing::Detail(n) => parse_limit(&n)
                .flatten()
                .filter(|&l| l as usize != self.snap.detail.limit())
                .map(|l| Op::SetDetail(Detail::Custom(l))),
            _ => None,
        }
    }

    /// Opens `field`, first saving what the open field holds so a typed name is never lost.
    fn open_field(&mut self, field: Option<Editing>) -> Effect {
        let typed = self.take_typed();
        self.editing = field;
        match typed {
            Some(op) => Effect::RunAndFocus(op),
            None => Effect::Focus,
        }
    }

    /// The store work for dropping `item` on `target`; `None` when nothing would change.
    fn drop_op(&self, item: OrgItem, target: OrgTarget) -> Option<Op> {
        match (item, target) {
            (OrgItem::Group(id), OrgTarget::GroupSlot(before, _)) => {
                let index = |g: GroupId| self.snap.groups.iter().position(|x| x.group.id == g);
                let from = index(id)?;
                let before = match before {
                    Some(b) => index(b)?,
                    None => self.snap.groups.len(),
                };
                drag::reorder(from, before).map(|to| Op::MoveGroup(id, to))
            }
            (OrgItem::Category(id), OrgTarget::GroupSlot(group, index)) => {
                self.category(id)?;
                match self.members(group).iter().position(|c| c.category.id == id) {
                    // Within its own group the row leaves its old place first.
                    Some(from) => drag::reorder(from, index).map(|to| Op::MoveCategory(id, group, to)),
                    None => Some(Op::MoveCategory(id, group, index)),
                }
            }
            (OrgItem::Feed(id), OrgTarget::GroupSlot(group, _)) => {
                let current = self.snap.groups.iter().find(|g| g.feeds.iter().any(|f| f.id == id)).map(|g| g.group.id);
                (current != group).then_some(Op::SetFeedGroup(id, group))
            }
            (OrgItem::Term(id), OrgTarget::Category(category)) => Some(Op::MapTerm(id, Some(category))),
            (OrgItem::Term(id), OrgTarget::Unsorted) => Some(Op::MapTerm(id, None)),
            (OrgItem::Term(id), OrgTarget::Ignored) => Some(Op::Ignore(id, true)),
            _ => None,
        }
    }

    /// Whether the screen still has a row for `item`.
    fn has_row(&self, item: OrgItem) -> bool {
        let snap = &self.snap;
        match item {
            OrgItem::Group(id) => self.group(id).is_some(),
            OrgItem::Category(id) => self.category(id).is_some(),
            OrgItem::Feed(id) => snap.groups.iter().any(|g| g.feeds.iter().any(|f| f.id == id)),
            OrgItem::Term(id) => {
                snap.unsorted.iter().chain(&snap.ignored).chain(snap.terms.values().flatten()).any(|t| t.id == id)
            }
        }
    }

    /// Whether a row's "Move to…" menu would offer anything, without building it: what
    /// [`State::dests`] leaves empty. `group` is a category's own group.
    fn has_dests(&self, item: OrgItem, group: Option<GroupId>) -> bool {
        let snap = &self.snap;
        match item {
            OrgItem::Group(_) => snap.groups.len() > 1,
            // Out of its group, into one, or reordered among two or more.
            OrgItem::Category(_) => group.is_some() || !snap.groups.is_empty() || snap.ungrouped.len() > 1,
            // A feed row is in a group, so Ungrouped is always offered; a term always has
            // Unsorted or Ignored.
            OrgItem::Feed(_) | OrgItem::Term(_) => true,
        }
    }

    /// Where a row's "Move to…" menu can send it, leaving out where it already is.
    fn dests(&self, item: OrgItem) -> Vec<Dest> {
        count_menu();
        match item {
            OrgItem::Group(id) => {
                let mut out: Vec<Dest> = self
                    .snap
                    .groups
                    .iter()
                    .filter(|g| g.group.id != id)
                    .map(|g| Dest(OrgTarget::GroupSlot(Some(g.group.id), 0), format!("Before “{}”", g.group.name)))
                    .collect();
                out.push(Dest(OrgTarget::GroupSlot(None, 0), "To the end".into()));
                out.retain(|d| self.drop_op(item, d.0).is_some());
                out
            }
            OrgItem::Category(id) => {
                let current = self.category(id).and_then(|c| c.group_id);
                let mut out: Vec<Dest> = self
                    .snap
                    .groups
                    .iter()
                    .filter(|g| Some(g.group.id) != current)
                    .map(|g| Dest(OrgTarget::GroupSlot(Some(g.group.id), g.categories.len()), g.group.name.clone()))
                    .collect();
                if current.is_some() {
                    out.push(Dest(OrgTarget::GroupSlot(None, self.snap.ungrouped.len()), "Ungrouped".into()));
                }
                // Reordering within its own group, as dropping on a sibling row does.
                let siblings = self.members(current);
                let place = current.and_then(|g| self.group(g)).map_or("Ungrouped", |g| g.group.name.as_str());
                let reorder = siblings
                    .iter()
                    .enumerate()
                    .map(|(i, c)| Dest(OrgTarget::GroupSlot(current, i), format!("Before “{}”", c.category.name)))
                    .chain([Dest(OrgTarget::GroupSlot(current, siblings.len()), format!("To the end of “{place}”"))])
                    .filter(|d| self.drop_op(item, d.0).is_some());
                out.extend(reorder);
                out
            }
            OrgItem::Feed(_) => {
                let mut out: Vec<Dest> = self
                    .snap
                    .groups
                    .iter()
                    .map(|g| Dest(OrgTarget::GroupSlot(Some(g.group.id), 0), g.group.name.clone()))
                    .collect();
                out.push(Dest(OrgTarget::GroupSlot(None, 0), "Ungrouped".into()));
                out.retain(|d| self.drop_op(item, d.0).is_some());
                out
            }
            // A term's menu depends on where its row is: see `term_dests`.
            OrgItem::Term(_) => vec![],
        }
    }

    /// Where a term's "Move to…" menu can send it from `place`.
    fn term_dests(&self, place: TermPlace) -> Vec<Dest> {
        count_menu();
        let mut out: Vec<Dest> = self
            .categories()
            .filter(|c| place != TermPlace::Category(c.category.id))
            .map(|c| Dest(OrgTarget::Category(c.category.id), c.category.name.clone()))
            .collect();
        if place != TermPlace::Unsorted {
            out.push(Dest(OrgTarget::Unsorted, "Unsorted".into()));
        }
        if place != TermPlace::Ignored {
            out.push(Dest(OrgTarget::Ignored, "Ignored".into()));
        }
        out
    }

    /// The unsorted terms shown: the most frequent ones, or all after "Show all".
    fn shown_unsorted(&self) -> &[TermRow] {
        let all = &self.snap.unsorted;
        if self.show_all_unsorted { all } else { &all[..all.len().min(UNSORTED_SHOWN)] }
    }

    /// The question shown while a deletion waits for confirmation.
    fn confirm_text(&self) -> Option<String> {
        Some(match self.confirm? {
            Confirm::Group(id) => {
                format!("Delete group “{}”? Its categories become Ungrouped.", self.group(id)?.group.name)
            }
            Confirm::Category(_) => "Delete this category from all articles?".into(),
        })
    }

    // ---- view ----------------------------------------------------------

    pub fn view(&self) -> Element<'_, Msg> {
        if let Some(d) = &self.compare {
            let groups: Vec<Group> = self.snap.groups.iter().map(|g| g.group.clone()).collect();
            let snap = &self.snap;
            return d.view(&snap.mine, &groups, &snap.compare_terms, self.message.as_ref()).map(Msg::Compare);
        }
        if let Some(v) = &self.simplify {
            let snap = &self.snap;
            return v.view(&snap.simplify_preview, &snap.simplify_names, self.message.as_ref()).map(Msg::Simplify);
        }
        // While a drag is armed, rows become the drop zones that fit what is dragged.
        let kind = self.drag.dragging().map(|d| d.item);
        let mut body = column![].spacing(SPACE[4]);
        if self.loaded && self.categories().next().is_none() {
            body = body
                .push(style::note("No categories yet. Publisher categories become categories at the next refresh."));
        }
        for g in &self.snap.groups {
            body = body.push(self.view_group(g, kind));
        }
        body = body.push(self.view_new_group());
        if !self.snap.groups.is_empty() || !self.snap.ungrouped.is_empty() {
            body = body.push(self.view_ungrouped(kind));
        }
        body = body.push(self.view_unsorted(kind));
        if !self.snap.ignored.is_empty() || matches!(kind, Some(OrgItem::Term(_))) {
            body = body.push(self.view_ignored(kind));
        }
        body = body.push(self.view_history());

        let header = row![
            style::title("Categories"),
            Space::new().width(Fill),
            style::note("Detail:"),
            style::segmented(detail_levels(self.snap.detail), self.snap.detail, |d| match d {
                Detail::Custom(_) => Msg::StartCustomDetail,
                d => Msg::Detail(d),
            }),
            self.compare_button(),
        ]
        .spacing(SPACE[1])
        .align_y(Center);
        let mut page = column![header].spacing(SPACE[3]).max_width(720.0);
        if let Some(Editing::Detail(typed)) = &self.editing {
            let field = number_field(typed, "Categories per group", Msg::EditDetail, Msg::SaveDetail, 160.0);
            let hint = style::note("1 or more categories in each group without a limit of its own.");
            page = page.push(container(row![field, hint].spacing(SPACE[1]).align_y(Center)).align_right(Fill));
        }
        if let Some((line, simplify)) = self.over_header() {
            page =
                page.push(
                    row![
                        text(line).size(SIZE_SMALL).style(style::danger),
                        self.simplify_button("Simplify all…", simplify),
                    ]
                    .spacing(SPACE[1])
                    .align_y(Center),
                );
        }
        if let Some(panel) = &self.suggest {
            page = page.push(ai::view_panel(panel));
        }
        if let Some(panel) = &self.simplify_panel {
            page = page.push(simplify::view_panel(panel));
        }
        if let Some(full) = self.view_full() {
            page = page.push(full);
        }
        if let Some(m) = &self.message {
            page = page.push(style::message(m));
        }
        page = page.push(scrollable(container(body).padding(iced::padding::right(SPACE[3]))).height(Fill));
        container(page).padding(SPACE[4]).width(Fill).height(Fill).into()
    }

    /// "Compare with AI": disabled, saying why, while a Simplify draft is open.
    fn compare_button(&self) -> Element<'_, Msg> {
        let press = (self.suggest.is_none() && self.loaded && self.compare_blocked().is_none()).then_some(Msg::Suggest);
        let b = style::quiet_button(Some(Icon::Sparkles), "Compare with AI", style::quiet, press);
        match self.compare_blocked() {
            Some(why) => blocked(b, why),
            None => b,
        }
    }

    fn over(&self, t: OrgTarget) -> bool {
        self.drag.dragging().is_some_and(|d| d.active && d.over == Some(t))
    }

    /// A drop zone with an outline.
    fn zone<'a>(&self, content: impl Into<Element<'a, Msg>>, t: OrgTarget) -> Element<'a, Msg> {
        drag::target(content.into(), self.over(t), Msg::Drag(DragMsg::Enter(t)), Msg::Drag(DragMsg::Leave(t)))
    }

    /// A drop zone shown as a line above it.
    fn slot<'a>(&self, content: impl Into<Element<'a, Msg>>, t: OrgTarget) -> Element<'a, Msg> {
        drag::insertion(content.into(), self.over(t), Msg::Drag(DragMsg::Enter(t)), Msg::Drag(DragMsg::Leave(t)))
    }

    fn grip<'a>(&self, item: OrgItem, label: &str, content: impl Into<Element<'a, Msg>>) -> Element<'a, Msg> {
        let label = label.to_string();
        drag::handle(
            content.into(),
            move |p| Msg::Drag(DragMsg::Press(item, label.clone(), p)),
            Msg::Drag(DragMsg::Release),
        )
    }

    /// A group or category name: click to rename, or the open name field.
    fn name<'a>(&'a self, item: OrgItem, name: &'a str, strong: bool) -> Element<'a, Msg> {
        let typed = match (&self.editing, item) {
            (Some(Editing::Group(id, n)), OrgItem::Group(g)) if *id == g => Some(n),
            (Some(Editing::Category(id, n)), OrgItem::Category(c)) if *id == c => Some(n),
            _ => None,
        };
        if let Some(n) = typed {
            return name_field("Name", n);
        }
        let label = text(name).size(SIZE_BODY);
        let label = if strong { label.font(style::SEMIBOLD) } else { label };
        button(label).padding([0.0, SPACE[0]]).style(style::row).on_press(Msg::StartRename(item)).into()
    }

    /// The row's "Move to…" button (the keyboard way to do what dragging does); nothing when
    /// the row has nowhere to go.
    fn move_to(&self, item: OrgItem, available: bool) -> Element<'_, Msg> {
        if !available {
            return Space::new().into();
        }
        style::menu_button("Move to…", self.menu == Some(item), Msg::Menu(item))
    }

    /// The open "Move to…" menu under its row: only the open row builds its list. `place` is
    /// where a term row sits.
    fn move_menu(&self, item: OrgItem, place: Option<TermPlace>) -> Option<Element<'_, Msg>> {
        if self.menu != Some(item) {
            return None;
        }
        let dests = match place {
            Some(p) => self.term_dests(p),
            None => self.dests(item),
        };
        let entries = dests.into_iter().map(|d| style::menu_entry(d.1.clone(), false, Msg::MoveTo(item, d))).collect();
        Some(container(style::menu_list(entries)).width(Fill).align_x(Right).into())
    }

    fn confirm_row(&self) -> Element<'_, Msg> {
        row![
            text(self.confirm_text().unwrap_or_default()).size(SIZE_SMALL),
            style::quiet_button(None, "Delete", style::quiet_danger, Some(Msg::ConfirmDelete)),
            style::quiet_button(None, "Cancel", style::quiet, Some(Msg::CancelDelete)),
        ]
        .spacing(SPACE[1])
        .align_y(Center)
        .into()
    }

    fn view_group<'a>(&'a self, g: &'a GroupNode, kind: Option<OrgItem>) -> Element<'a, Msg> {
        let id = g.group.id;
        let item = OrgItem::Group(id);
        let heading = row![self.grip(item, &g.group.name, self.name(item, &g.group.name, true))]
            .push(self.fill_label(Some(id)))
            .push(Space::new().width(Fill))
            .push(self.move_to(item, self.has_dests(item, None)))
            .push(style::menu_button("⋯", self.group_menu == Some(id), Msg::GroupMenu(id)))
            .push(style::icon_button(Icon::Close, "Delete group", SIZE_SMALL, Some(Msg::AskDelete(Confirm::Group(id)))))
            .spacing(SPACE[1])
            .align_y(Center);
        let mut block =
            column![heading].spacing(SPACE[0]).push(self.move_menu(item, None)).push(self.group_menu_list(g));
        if self.confirm == Some(Confirm::Group(id)) {
            block = block.push(self.confirm_row());
        }
        if let Some(Editing::Limit(g, typed)) = &self.editing
            && *g == id
        {
            block = block.push(self.limit_field(typed));
        }
        if self.merging.as_ref().is_some_and(|m| m.group == id) {
            block = block.push(self.merge_row());
        }
        block = block.push(self.view_members(Some(id), &g.categories, !g.feeds.is_empty(), kind));
        for f in &g.feeds {
            block = block.push(self.view_feed(f));
        }
        if let Some(add) = self.add_feed(id) {
            block = block.push(add);
        }
        match kind {
            Some(OrgItem::Group(_)) => self.slot(block, OrgTarget::GroupSlot(Some(id), 0)),
            Some(OrgItem::Category(_)) => self.zone(block, OrgTarget::GroupSlot(Some(id), g.categories.len())),
            Some(OrgItem::Feed(_)) => self.zone(block, OrgTarget::GroupSlot(Some(id), 0)),
            _ => block.into(),
        }
    }

    /// "+ New group" and "+ New category", each opening its inline name field.
    fn view_new_group(&self) -> Element<'_, Msg> {
        let add = |label: &'static str, msg: Msg| -> Element<'_, Msg> {
            button(text(label).size(SIZE_SMALL).style(style::accent))
                .padding([0.0, SPACE[0]])
                .style(style::row)
                .on_press(msg)
                .into()
        };
        let group = match &self.editing {
            Some(Editing::NewGroup(n)) => name_field("Group name", n),
            _ => add("+ New group", Msg::NewGroup),
        };
        // A new category starts Ungrouped.
        let category = match &self.editing {
            Some(Editing::NewCategory(n)) => name_field("Category name", n),
            _ => add("+ New category", Msg::NewCategory),
        };
        row![group, category].spacing(SPACE[3]).align_y(Center).into()
    }

    fn view_ungrouped(&self, kind: Option<OrgItem>) -> Element<'_, Msg> {
        let cats = &self.snap.ungrouped;
        let heading = row![style::heading("Ungrouped"), self.fill_label(None)].spacing(SPACE[1]).align_y(Center);
        let block = column![heading, self.view_members(None, cats, false, kind)].spacing(SPACE[0]);
        match kind {
            // Above Ungrouped is after the last group.
            Some(OrgItem::Group(_)) => self.slot(block, OrgTarget::GroupSlot(None, 0)),
            Some(OrgItem::Category(_)) => self.zone(block, OrgTarget::GroupSlot(None, cats.len())),
            Some(OrgItem::Feed(_)) => self.zone(block, OrgTarget::GroupSlot(None, 0)),
            _ => block.into(),
        }
    }

    /// Whether a heading shows "Simplify…": when over its limit, and always on Ungrouped once it
    /// holds two or more categories.
    fn offers_simplify(&self, group: Option<GroupId>, over: bool) -> bool {
        over || (group.is_none() && self.snap.ungrouped.len() >= 2)
    }

    /// A heading's count against its limit, in the attention colour with "Simplify…" when over.
    fn fill_label(&self, group: Option<GroupId>) -> Element<'_, Msg> {
        let f = self.snap.fill.of(group);
        let label = text(count_label(&f)).size(SIZE_SMALL).style(if f.over() { style::danger } else { style::muted });
        let mut line = row![label].spacing(SPACE[1]).align_y(Center);
        if self.offers_simplify(group, f.over()) {
            line = line.push(self.simplify_button("Simplify…", Msg::SimplifyGroups(vec![group])));
        }
        line.into()
    }

    /// The open ⋯ menu under a group's heading.
    fn group_menu_list(&self, g: &GroupNode) -> Option<Element<'_, Msg>> {
        let id = g.group.id;
        if self.group_menu != Some(id) {
            return None;
        }
        let simplify = match self.simplify_blocked() {
            None => style::menu_entry("Simplify with AI…", false, Msg::SimplifyGroups(vec![Some(id)])),
            Some(why) => blocked(
                button(text("Simplify with AI…").size(SIZE_SMALL))
                    .width(Fill)
                    .padding([SPACE[0], SPACE[1]])
                    .style(style::row)
                    .into(),
                why,
            ),
        };
        let mut entries = vec![simplify];
        if g.categories.len() > 1 {
            entries.push(style::menu_entry("Merge into one category…", false, Msg::AskMergeIntoOne(id)));
        }
        entries.push(style::menu_entry("Limit for this group…", false, Msg::StartLimit(id)));
        Some(container(style::menu_list(entries)).width(Fill).align_x(Right).into())
    }

    /// A group's own limit as typed: Enter or Save saves, Esc cancels.
    fn limit_field<'a>(&self, typed: &'a str) -> Element<'a, Msg> {
        let field = number_field(typed, "Use the detail level", Msg::EditLimit, Msg::SaveLimit, 160.0);
        let hint = format!("1 or more, or empty to use the detail level ({}).", self.snap.detail.limit());
        container(row![field, style::note(hint)].spacing(SPACE[1]).align_y(Center))
            .padding(iced::padding::left(INDENT).top(SPACE[0]).bottom(SPACE[0]))
            .into()
    }

    /// The Merge into one question, with the name editable.
    fn merge_row(&self) -> Element<'_, Msg> {
        let Some(m) = &self.merging else { return Space::new().into() };
        let ready = !m.name.trim().is_empty();
        let input = text_input("Category name", &m.name)
            .style(style::text_input)
            .on_input(Msg::EditMergeName)
            .on_submit(Msg::ConfirmMergeIntoOne)
            .size(SIZE_BODY)
            .padding(SPACE[0])
            .width(260);
        let actions = row![
            input,
            style::quiet_button(None, "Merge", style::quiet, ready.then_some(Msg::ConfirmMergeIntoOne)),
            style::quiet_button(None, "Cancel", style::quiet, Some(Msg::CancelMerge)),
        ]
        .spacing(SPACE[1])
        .align_y(Center);
        container(column![text(self.merge_text().unwrap_or_default()).size(SIZE_SMALL), actions].spacing(SPACE[1]))
            .padding(iced::padding::left(INDENT).top(SPACE[0]).bottom(SPACE[1]))
            .into()
    }

    /// A refused move's prompt: the refusal, Simplify… and (for a group) Raise the limit.
    fn view_full(&self) -> Option<Element<'_, Msg>> {
        let (group, why) = self.full.as_ref()?;
        let mut line = row![
            text(why).size(SIZE_SMALL).style(style::danger),
            self.simplify_button("Simplify…", Msg::SimplifyGroups(vec![*group])),
        ]
        .spacing(SPACE[1])
        .align_y(Center);
        if let Some(g) = group {
            line = line.push(style::quiet_button(None, "Raise the limit", style::quiet, Some(Msg::RaiseLimit(*g))));
        }
        Some(line.into())
    }

    /// History at the bottom, closed by default: the merges newest first, each with Undo.
    fn view_history(&self) -> Element<'_, Msg> {
        let toggle = button(
            row![
                text("History").size(SIZE_BODY).font(style::SEMIBOLD),
                icon(if self.show_history { Icon::ChevronDown } else { Icon::ChevronRight }).size(SIZE_SMALL),
            ]
            .spacing(SPACE[0])
            .align_y(Center),
        )
        .padding(0)
        .style(style::row)
        .on_press(Msg::ToggleHistory);
        let mut block = column![toggle].spacing(SPACE[0]);
        if !self.show_history {
            return block.into();
        }
        if self.snap.history.is_empty() {
            block = block.push(
                container(text("Nothing merged yet.").size(SIZE_SMALL).style(style::faint))
                    .padding(iced::padding::left(INDENT)),
            );
        }
        for e in &self.snap.history {
            let state: Element<'_, Msg> = match e.undone_at {
                Some(_) => text(entry_state(e)).size(SIZE_SMALL).style(style::faint).into(),
                None => style::quiet_button(None, entry_state(e), style::quiet, Some(Msg::Undo(e.id))),
            };
            block = block.push(
                container(
                    row![
                        text(&e.summary).size(SIZE_SMALL).width(Fill),
                        style::note(format::full_date(e.created_at)),
                        state
                    ]
                    .spacing(SPACE[2])
                    .align_y(Center),
                )
                .padding(iced::padding::left(INDENT).top(2.0).bottom(2.0)),
            );
        }
        block.into()
    }

    fn view_members<'a>(
        &'a self,
        group: Option<GroupId>,
        cats: &'a [CategoryNode],
        has_feeds: bool,
        kind: Option<OrgItem>,
    ) -> Element<'a, Msg> {
        let mut col = column![];
        for (i, c) in cats.iter().enumerate() {
            let r = self.view_category(c);
            col = col.push(match kind {
                Some(OrgItem::Category(_)) => self.slot(r, OrgTarget::GroupSlot(group, i)),
                Some(OrgItem::Term(_)) => self.zone(r, OrgTarget::Category(c.category.id)),
                _ => r,
            });
        }
        if cats.is_empty() && !has_feeds {
            let empty = if group.is_some() { "Empty. Drag categories or feeds here." } else { "Nothing ungrouped." };
            col = col.push(
                container(text(empty).size(SIZE_SMALL).style(style::faint))
                    .padding(iced::padding::left(INDENT).top(SPACE[0]).bottom(SPACE[0])),
            );
        }
        col.into()
    }

    fn view_category<'a>(&'a self, c: &'a CategoryNode) -> Element<'a, Msg> {
        let id = c.category.id;
        let item = OrgItem::Category(id);
        let open = self.expanded.contains(&id);
        let terms: Element<'_, Msg> = match c.term_count {
            0 => text("No terms").size(SIZE_SMALL).style(style::faint).into(),
            n => button(
                row![
                    text(format!("{n} {}", if n == 1 { "term" } else { "terms" })).size(SIZE_SMALL).style(style::muted),
                    icon(if open { Icon::ChevronDown } else { Icon::ChevronRight })
                        .size(SIZE_SMALL)
                        .style(style::muted),
                ]
                .spacing(SPACE[0])
                .align_y(Center),
            )
            .padding([0.0, SPACE[0]])
            .style(style::row)
            .on_press(Msg::ToggleTerms(id))
            .into(),
        };
        let mut line = row![self.grip(item, &c.category.name, self.name(item, &c.category.name, false))]
            .spacing(SPACE[1])
            .align_y(Center);
        line = line
            .push(Space::new().width(Fill))
            .push(terms)
            .push(self.move_to(item, self.has_dests(item, c.group_id)))
            .push(style::icon_button(Icon::More, "Merge, delete…", SIZE_SMALL, Some(Msg::Actions(id))));
        let mut col = column![container(line).padding(iced::padding::left(INDENT).top(2.0).bottom(2.0))]
            .push(self.move_menu(item, None));
        if let Some(d) = default_line(c) {
            col = col.push(
                container(text(d).size(SIZE_SMALL).style(style::muted)).padding(iced::padding::left(INDENT + SPACE[1])),
            );
        }
        if self.actions == Some(id) {
            col = col.push(self.view_actions(c));
        }
        if open {
            for t in self.snap.terms.get(&id).into_iter().flatten() {
                col = col.push(self.view_term(t, TermPlace::Category(id), 2.0 * INDENT));
            }
        }
        col.into()
    }

    /// A feed in a group: draggable to another group, or removed from it.
    fn view_feed<'a>(&'a self, f: &'a GroupFeed) -> Element<'a, Msg> {
        let item = OrgItem::Feed(f.id);
        let name = row![icon(Icon::Rss).size(SIZE_SMALL).style(style::muted), text(&f.title).size(SIZE_BODY)]
            .spacing(SPACE[1])
            .align_y(Center);
        let line = container(
            row![
                self.grip(item, &f.title, name),
                Space::new().width(Fill),
                self.move_to(item, self.has_dests(item, None)),
                style::quiet_button(None, "Remove from group", style::quiet, Some(Msg::RemoveFeed(f.id))),
            ]
            .spacing(SPACE[1])
            .align_y(Center),
        )
        .padding(iced::padding::left(INDENT).top(2.0).bottom(2.0));
        column![line].push(self.move_menu(item, None)).into()
    }

    /// "Add feed...": the feeds in no group; hidden when there are none.
    fn add_feed(&self, group: GroupId) -> Option<Element<'_, Msg>> {
        if self.snap.ungrouped_feeds.is_empty() {
            return None;
        }
        let feeds = feed_picks(&self.snap.ungrouped_feeds);
        Some(
            container(
                pick_list(feeds, None::<FeedPick>, move |p| Msg::AddFeed(group, p.0))
                    .placeholder("Add feed…")
                    .text_size(SIZE_SMALL)
                    .padding([2.0, SPACE[1]])
                    .style(style::pick_list)
                    .menu_style(style::menu),
            )
            .padding(iced::padding::left(INDENT).top(2.0).bottom(2.0))
            .into(),
        )
    }

    /// A category's actions: merge into another, delete.
    fn view_actions<'a>(&'a self, c: &'a CategoryNode) -> Element<'a, Msg> {
        let id = c.category.id;
        let articles = self.snap.counts.get(&id).copied().unwrap_or_default();
        let targets: Vec<Target> = self
            .categories()
            .filter(|o| o.category.id != id)
            .map(|o| Target(o.category.id, o.category.name.clone()))
            .collect();
        let merge = row![
            pick_list(targets, self.merge_target.clone(), Msg::MergeTarget)
                .style(style::pick_list)
                .menu_style(style::menu)
                .placeholder("Merge into…")
                .text_size(SIZE_SMALL),
            style::quiet_button(None, "Merge", style::quiet, self.merge_target.as_ref().map(|_| Msg::Merge)),
        ]
        .spacing(SPACE[1])
        .align_y(Center);
        let delete = if self.confirm == Some(Confirm::Category(id)) {
            self.confirm_row()
        } else {
            style::quiet_button(
                None,
                "Delete category",
                style::quiet_danger,
                Some(Msg::AskDelete(Confirm::Category(id))),
            )
        };
        container(
            column![
                style::note(format!("{articles} {}", if articles == 1 { "article" } else { "articles" })),
                merge,
                delete
            ]
            .spacing(SPACE[1]),
        )
        .padding(iced::padding::left(2.0 * INDENT).top(SPACE[1]).bottom(SPACE[2]))
        .into()
    }

    /// A publisher term with its feed in grey; an ignored one offers Un-ignore instead of Ignore.
    fn view_term<'a>(&'a self, t: &'a TermRow, place: TermPlace, indent: f32) -> Element<'a, Msg> {
        let ignored = place == TermPlace::Ignored;
        let item = OrgItem::Term(t.id);
        let name = row![text(&t.name).size(SIZE_BODY), text(&t.feed_title).size(SIZE_SMALL).style(style::muted)]
            .spacing(SPACE[1])
            .align_y(Center);
        let action = if ignored {
            style::quiet_button(None, "Un-ignore", style::quiet, Some(Msg::Ignore(t.id, false)))
        } else {
            style::quiet_button(None, "Ignore", style::quiet, Some(Msg::Ignore(t.id, true)))
        };
        let line = container(
            row![self.grip(item, &t.name, name), Space::new().width(Fill), action, self.move_to(item, true)]
                .spacing(SPACE[1])
                .align_y(Center),
        )
        .padding(iced::padding::left(indent).top(2.0).bottom(2.0));
        column![line].push(self.move_menu(item, Some(place))).into()
    }

    fn view_unsorted(&self, kind: Option<OrgItem>) -> Element<'_, Msg> {
        let terms = &self.snap.unsorted;
        let heading = row![style::heading("Unsorted terms"), text(terms.len()).size(SIZE_SMALL).style(style::muted)]
            .spacing(SPACE[1])
            .align_y(Center);
        let mut block = column![heading].spacing(SPACE[0]);
        if terms.is_empty() {
            block = block.push(
                container(text("Nothing unsorted.").size(SIZE_SMALL).style(style::faint))
                    .padding(iced::padding::left(INDENT)),
            );
        }
        for t in self.shown_unsorted() {
            block = block.push(self.view_term(t, TermPlace::Unsorted, INDENT));
        }
        if terms.len() > UNSORTED_SHOWN {
            let (label, msg) = if self.show_all_unsorted {
                ("Show fewer".to_string(), Msg::ShowAllUnsorted(false))
            } else {
                (format!("Show all ({})", terms.len()), Msg::ShowAllUnsorted(true))
            };
            block = block.push(
                container(
                    button(text(label).size(SIZE_SMALL).style(style::accent))
                        .padding([0.0, SPACE[0]])
                        .style(style::row)
                        .on_press(msg),
                )
                .padding(iced::padding::left(INDENT)),
            );
        }
        if matches!(kind, Some(OrgItem::Term(_))) { self.zone(block, OrgTarget::Unsorted) } else { block.into() }
    }

    fn view_ignored(&self, kind: Option<OrgItem>) -> Element<'_, Msg> {
        let toggle = button(
            row![
                text(format!("Ignored ({})", self.snap.ignored.len())).size(SIZE_BODY).font(style::SEMIBOLD),
                icon(if self.show_ignored { Icon::ChevronDown } else { Icon::ChevronRight }).size(SIZE_SMALL),
            ]
            .spacing(SPACE[0])
            .align_y(Center),
        )
        .padding(0)
        .style(style::row)
        .on_press(Msg::ToggleIgnored);
        let mut block = column![toggle].spacing(SPACE[0]);
        if self.show_ignored {
            for t in &self.snap.ignored {
                block = block.push(self.view_term(t, TermPlace::Ignored, INDENT));
            }
        }
        if matches!(kind, Some(OrgItem::Term(_))) { self.zone(block, OrgTarget::Ignored) } else { block.into() }
    }
}

/// A disabled control with the reason in its tooltip.
fn blocked<'a>(content: Element<'a, Msg>, why: &'static str) -> Element<'a, Msg> {
    tooltip(content, style::tip(why), tooltip::Position::Top).into()
}

/// Stores the edited Simplify draft and returns its preview.
fn save_simplify(s: &mut Store, id: i64, draft: &SimplifyDraft) -> Result<Vec<GroupPreview>, String> {
    s.update_simplify_draft(id, draft).and_then(|()| s.simplify_preview(draft)).map_err(|e| e.to_string())
}

/// A group's count against its limit: "6 / 8".
fn count_label(f: &GroupFill) -> String {
    format!("{} / {}", f.count, f.limit)
}

/// What "Merge into one category…" asks; the article count once it is known.
fn merge_question(count: usize, group: &str, name: &str, articles: Option<u64>) -> String {
    let what = if count == 1 { "1 category".to_string() } else { format!("{count} categories") };
    let articles = match articles {
        Some(1) => " 1 article.".to_string(),
        Some(n) => format!(" {n} articles."),
        None => String::new(),
    };
    format!("Merge {what} in {group} into one called {name}?{articles} You can undo this in History.")
}

/// A history entry's action: "Undo", or "Undone" once it is.
fn entry_state(e: &HistoryEntry) -> &'static str {
    if e.undone_at.is_some() { "Undone" } else { "Undo" }
}

/// The detail control's options. Custom carries the level's number while it is chosen, so it
/// shows as selected, and reads "Custom (n)".
fn detail_levels(now: Detail) -> [(Detail, String); 4] {
    let custom = match now {
        Detail::Custom(n) => (Detail::Custom(n), format!("Custom ({n})")),
        _ => (Detail::Custom(0), "Custom".to_string()),
    };
    [
        (Detail::Simple, "Simple".to_string()),
        (Detail::Balanced, "Balanced".to_string()),
        (Detail::Detailed, "Detailed".to_string()),
        custom,
    ]
}

/// A number field with its Save button: Enter or Save saves, Esc cancels.
fn number_field<'a>(
    typed: &'a str,
    placeholder: &'a str,
    on_input: fn(String) -> Msg,
    save: Msg,
    width: f32,
) -> Element<'a, Msg> {
    let input = text_input(placeholder, typed)
        .id(NAME_ID)
        .style(style::text_input)
        .on_input(on_input)
        .on_submit(save.clone())
        .size(SIZE_BODY)
        .padding(SPACE[0])
        .width(width);
    let button = button(text("Save").size(SIZE_SMALL).style(style::accent))
        .padding([0.0, SPACE[0]])
        .style(style::row)
        .on_press(save);
    row![input, button].spacing(SPACE[1]).align_y(Center).into()
}

/// A typed group limit: `Some(None)` for empty (use the detail level), `None` when it is not
/// a whole number of 1 or more.
fn parse_limit(typed: &str) -> Option<Option<u32>> {
    let typed = typed.trim();
    if typed.is_empty() {
        return Some(None);
    }
    typed.parse().ok().filter(|l| LIMIT_RANGE.contains(l)).map(Some)
}

/// Whether `typed` is a real change of `name`.
fn renamed(name: &str, typed: &str) -> bool {
    !typed.trim().is_empty() && typed.trim() != name
}

/// The inline name field with its Save button: Enter or Save saves, Esc cancels, and opening
/// another name field saves what is typed here.
fn name_field<'a>(placeholder: &'a str, value: &'a str) -> Element<'a, Msg> {
    let save = button(text("Save").size(SIZE_SMALL).style(style::accent))
        .padding([0.0, SPACE[0]])
        .style(style::row)
        .on_press_maybe((!value.trim().is_empty()).then_some(Msg::SaveName));
    row![name_input(placeholder, value), save].spacing(SPACE[0]).align_y(Center).into()
}

/// The text input itself: Enter saves.
fn name_input<'a>(placeholder: &'a str, value: &'a str) -> iced::widget::TextInput<'a, Msg> {
    text_input(placeholder, value)
        .id(NAME_ID)
        .style(style::text_input)
        .on_input(Msg::EditName)
        .on_submit(Msg::SaveName)
        .size(SIZE_BODY)
        .padding(SPACE[0])
        .width(260)
}

#[cfg(test)]
mod tests {
    use super::*;
    use juttusihti_core::category_history::UndoReport;
    use juttusihti_core::category_limits::GroupFill;
    use juttusihti_core::category_simplify::SimplifyReport;
    use juttusihti_core::store::Store;
    use juttusihti_core::{NewArticle, NewFeed, NewTerm};

    fn state() -> State {
        State::new(Db::new(Store::open_in_memory().unwrap()))
    }

    fn with<T>(st: &State, f: impl FnOnce(&mut Store) -> T) -> T {
        f(&mut st.db.shared().lock().unwrap())
    }

    /// Loads what the screen shows, as the runtime would after `load`.
    fn reload(st: &mut State) {
        let expanded = st.expanded.clone();
        let merging = st.merging.as_ref().map(|m| m.group);
        let snap = with(st, |s| snapshot(s, &expanded, merging)).map_err(|e| e.to_string());
        let _ = st.handle(Msg::Loaded(snap));
    }

    /// Sends `msg` and runs any store work it asks for synchronously.
    fn send(st: &mut State, msg: Msg) {
        let effect = st.handle(msg);
        perform(st, effect);
    }

    /// Does what `effect` asks for, as the runtime would.
    fn perform(st: &mut State, effect: Effect) {
        match effect {
            Effect::Run(op) | Effect::RunAndFocus(op) => {
                let done = with(st, |s| op.run(s));
                let _ = st.handle(done);
                reload(st);
            }
            Effect::Load => reload(st),
            Effect::SaveDraft(id, draft) | Effect::SaveDraftAndFocus(id, draft) => {
                let r = with(st, |s| s.update_compare_draft(id, &draft)).map_err(|e| e.to_string());
                send(st, Msg::DraftSaved(r));
            }
            Effect::SaveSimplifyDraft(id, draft) => {
                let r = with(st, |s| save_simplify(s, id, &draft));
                send(st, Msg::SimplifySaved(r));
            }
            Effect::None
            | Effect::Focus
            | Effect::Plan(_)
            | Effect::Suggest
            | Effect::PlanSimplify(..)
            | Effect::RunSimplify => {}
        }
    }

    fn drag_msgs(item: OrgItem, target: OrgTarget) -> Vec<Msg> {
        let nan = Point::new(f32::NAN, f32::NAN);
        vec![
            Msg::Drag(DragMsg::Press(item, "x".into(), nan)),
            Msg::Drag(DragMsg::Move(Point::new(0.0, 0.0))),
            Msg::Drag(DragMsg::Move(Point::new(40.0, 0.0))),
            Msg::Drag(DragMsg::Enter(target)),
            Msg::Drag(DragMsg::Release),
        ]
    }

    fn drag(st: &mut State, item: OrgItem, target: OrgTarget) {
        for m in drag_msgs(item, target) {
            send(st, m);
        }
    }

    /// The store work a drag would do, without doing it.
    fn drag_op(st: &mut State, item: OrgItem, target: OrgTarget) -> Option<Op> {
        drag_msgs(item, target).into_iter().map(|m| st.handle(m)).fold(None, |acc, e| match e {
            Effect::Run(op) => Some(op),
            _ => acc,
        })
    }

    /// One feed with an article carrying the publisher terms `terms`, left in Unsorted (a
    /// refresh files new terms automatically; these tests start from terms the user has not
    /// filed).
    fn add_terms(st: &State, terms: &[&str]) {
        with(st, |s| {
            let max = |s: &Store, table: &str| -> i64 {
                s.conn().query_row(&format!("SELECT COALESCE(MAX(id), 0) FROM {table}"), [], |r| r.get(0)).unwrap()
            };
            let (old_terms, old_categories) = (max(s, "feed_terms"), max(s, "categories"));
            let f = s
                .add_feed(&NewFeed {
                    url: "https://a.example/rss".into(),
                    title: "Example".into(),
                    ..Default::default()
                })
                .unwrap();
            let a = NewArticle {
                guid: "1".into(),
                url: Some("https://a.example/1".into()),
                title: "Title".into(),
                summary: None,
                content: None,
                author: None,
                published_at: Some(1_790_812_800),
                terms: terms.iter().map(|t| NewTerm { name: (*t).into(), scheme: String::new() }).collect(),
            };
            s.ingest(f, &[a]).unwrap();
            s.conn().execute("UPDATE feed_terms SET category_id = NULL WHERE id > ?1", [old_terms]).unwrap();
            s.conn().execute("DELETE FROM categories WHERE id > ?1", [old_categories]).unwrap();
        });
    }

    fn term_id(st: &State, name: &str) -> TermId {
        let snap = &st.snap;
        snap.unsorted.iter().chain(&snap.ignored).find(|t| t.name == name).unwrap().id
    }

    /// A feed with this title, not yet in a group.
    fn add_feed_titled(st: &State, title: &str) -> juttusihti_core::FeedId {
        with(st, |s| {
            s.add_feed(&NewFeed {
                url: format!("https://{title}.example/rss"),
                title: title.into(),
                ..Default::default()
            })
            .unwrap()
        })
    }

    #[test]
    fn add_feed_tells_feeds_with_the_same_title_apart() {
        let feed = |id, title: &str, url: &str| GroupFeed { id, title: title.into(), url: url.into() };
        let feeds = [
            feed(1, "News", "https://a.example/rss"),
            feed(2, "news", "http://b.example/feed/all.xml"),
            feed(3, "Sport", "https://c.example/rss"),
        ];
        let labels: Vec<String> = feed_picks(&feeds).into_iter().map(|p| p.1).collect();
        assert_eq!(labels, ["News (a.example)", "news (b.example)", "Sport"]);
    }

    fn feed_group(st: &State, feed: juttusihti_core::FeedId) -> Option<GroupId> {
        let tree = with(st, |s| s.category_tree()).unwrap();
        tree.groups.iter().find(|g| g.feeds.iter().any(|f| f.id == feed)).map(|g| g.group.id)
    }

    #[test]
    fn adding_dragging_and_removing_a_group_feed() {
        let mut st = state();
        let (sports, tech) = with(&st, |s| (s.create_group("Sports").unwrap(), s.create_group("Tech").unwrap()));
        let f = add_feed_titled(&st, "Yle");
        reload(&mut st);
        assert_eq!(st.snap.ungrouped_feeds.len(), 1);
        send(&mut st, Msg::AddFeed(sports, f));
        assert_eq!(feed_group(&st, f), Some(sports));
        assert!(st.snap.ungrouped_feeds.is_empty(), "the screen reloads");
        let _ = st.view();

        drag(&mut st, OrgItem::Feed(f), OrgTarget::GroupSlot(Some(tech), 0));
        assert_eq!(feed_group(&st, f), Some(tech));
        drag(&mut st, OrgItem::Feed(f), OrgTarget::GroupSlot(None, 0));
        assert_eq!(feed_group(&st, f), None);

        send(&mut st, Msg::AddFeed(sports, f));
        send(&mut st, Msg::RemoveFeed(f));
        assert_eq!(feed_group(&st, f), None);
    }

    #[test]
    fn dropping_a_feed_on_its_own_group_does_nothing() {
        let mut st = state();
        let sports = with(&st, |s| s.create_group("Sports")).unwrap();
        let f = add_feed_titled(&st, "Yle");
        with(&st, |s| s.set_feed_group(f, Some(sports))).unwrap();
        reload(&mut st);
        assert_eq!(st.drop_op(OrgItem::Feed(f), OrgTarget::GroupSlot(Some(sports), 0)), None);
        assert_eq!(st.drop_op(OrgItem::Feed(f), OrgTarget::GroupSlot(None, 0)), Some(Op::SetFeedGroup(f, None)));
    }

    #[test]
    fn a_feed_cannot_be_dropped_on_categories_or_term_targets() {
        let mut st = state();
        let ai = with(&st, |s| s.create_category("AI")).unwrap();
        let f = add_feed_titled(&st, "Yle");
        reload(&mut st);
        for t in [OrgTarget::Category(ai), OrgTarget::Unsorted, OrgTarget::Ignored] {
            assert_eq!(st.drop_op(OrgItem::Feed(f), t), None);
        }
    }

    #[test]
    fn a_category_shows_the_feeds_it_is_default_for() {
        let mut st = state();
        let ai = with(&st, |s| s.create_category("AI")).unwrap();
        let f = add_feed_titled(&st, "Yle");
        with(&st, |s| s.set_feed_default_category(f, Some(ai))).unwrap();
        reload(&mut st);
        assert_eq!(st.snap.ungrouped[0].default_for, ["Yle"]);
        assert_eq!(default_line(&st.snap.ungrouped[0]).as_deref(), Some("Default for: Yle"));
        let _ = st.view();
    }

    #[test]
    fn creating_an_existing_category_says_so() {
        let mut s = Store::open_in_memory().unwrap();
        assert_eq!(Op::CreateCategory("Tech".into()).apply(&mut s).unwrap(), "Created “Tech”.");
        assert_eq!(Op::CreateCategory("tech".into()).apply(&mut s).unwrap(), "“tech” already exists.");
        assert_eq!(s.categories().unwrap().len(), 1);
    }

    #[test]
    fn organise_never_lists_labels() {
        let mut st = state();
        with(&st, |s| {
            s.create_label("Sää").unwrap();
            s.create_category("Tech").unwrap();
        });
        reload(&mut st);
        let names: Vec<&str> = st.categories().map(|c| c.category.name.as_str()).collect();
        assert_eq!(names, ["Tech"], "a label with no category of that name is not listed");
        assert!(st.snap.groups.is_empty());
        assert!(st.snap.unsorted.iter().chain(&st.snap.ignored).all(|t| t.name != "Sää"));
        let _ = st.view();
    }

    #[test]
    fn dropping_category_on_group_moves_it() {
        let mut st = state();
        let (ai, space, tech) = with(&st, |s| {
            (s.create_category("AI").unwrap(), s.create_category("Space").unwrap(), s.create_group("Tech").unwrap())
        });
        reload(&mut st);
        drag(&mut st, OrgItem::Category(ai), OrgTarget::GroupSlot(Some(tech), 0));
        drag(&mut st, OrgItem::Category(space), OrgTarget::GroupSlot(Some(tech), 0));
        let tree = with(&st, |s| s.category_tree()).unwrap();
        let names: Vec<&str> = tree.groups[0].categories.iter().map(|c| c.category.name.as_str()).collect();
        assert_eq!(names, ["Space", "AI"]);
        assert!(tree.ungrouped.is_empty());
        assert_eq!(st.snap.groups[0].categories.len(), 2, "the screen reloads after a drop");

        // Dropping a row below itself in the same group lands it after the row it was dropped on.
        drag(&mut st, OrgItem::Category(space), OrgTarget::GroupSlot(Some(tech), 2));
        let tree = with(&st, |s| s.category_tree()).unwrap();
        let names: Vec<&str> = tree.groups[0].categories.iter().map(|c| c.category.name.as_str()).collect();
        assert_eq!(names, ["AI", "Space"]);

        // Back to Ungrouped.
        drag(&mut st, OrgItem::Category(ai), OrgTarget::GroupSlot(None, 0));
        let tree = with(&st, |s| s.category_tree()).unwrap();
        assert_eq!(tree.ungrouped[0].category.id, ai);
    }

    #[test]
    fn dropping_term_on_category_maps_it() {
        let mut st = state();
        add_terms(&st, &["Tekoäly"]);
        let ai = with(&st, |s| s.create_category("AI")).unwrap();
        reload(&mut st);
        let t = term_id(&st, "Tekoäly");
        drag(&mut st, OrgItem::Term(t), OrgTarget::Category(ai));
        assert!(st.snap.unsorted.is_empty());
        assert_eq!(st.snap.ungrouped[0].term_count, 1);
        assert_eq!(with(&st, |s| s.category_terms(ai)).unwrap()[0].id, t);

        // Expanding the category lists the term with its feed.
        send(&mut st, Msg::ToggleTerms(ai));
        assert_eq!(st.snap.terms[&ai][0].feed_title, "Example");

        // And back to Unsorted.
        drag(&mut st, OrgItem::Term(t), OrgTarget::Unsorted);
        assert_eq!(st.snap.unsorted.len(), 1);
        assert_eq!(st.snap.ungrouped[0].term_count, 0);
    }

    #[test]
    fn ignore_and_unignore_term() {
        let mut st = state();
        add_terms(&st, &["Sää", "Urheilu"]);
        reload(&mut st);
        let t = term_id(&st, "Sää");
        send(&mut st, Msg::Ignore(t, true));
        assert_eq!(st.snap.ignored.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["Sää"]);
        assert_eq!(st.snap.unsorted.len(), 1);
        send(&mut st, Msg::Ignore(t, false));
        assert!(st.snap.ignored.is_empty());
        assert_eq!(st.snap.unsorted.len(), 2);

        // Dropping on the Ignored section ignores too.
        let u = term_id(&st, "Urheilu");
        drag(&mut st, OrgItem::Term(u), OrgTarget::Ignored);
        assert_eq!(st.snap.ignored[0].id, u);
    }

    #[test]
    fn unsorted_terms_show_the_most_frequent_until_show_all() {
        let mut st = state();
        let names: Vec<String> = (0..UNSORTED_SHOWN + 10).map(|i| format!("Term {i:02}")).collect();
        add_terms(&st, &names.iter().map(String::as_str).collect::<Vec<_>>());
        reload(&mut st);
        assert_eq!(st.shown_unsorted().len(), UNSORTED_SHOWN, "a long list starts short");
        let _ = st.view();
        send(&mut st, Msg::ShowAllUnsorted(true));
        assert_eq!(st.shown_unsorted().len(), UNSORTED_SHOWN + 10);
        let _ = st.view();
        send(&mut st, Msg::ShowAllUnsorted(false));
        assert_eq!(st.shown_unsorted().len(), UNSORTED_SHOWN);
    }

    #[test]
    fn a_term_row_offers_moves_from_where_it_is() {
        let mut st = state();
        add_terms(&st, &["Tekoäly"]);
        let ai = with(&st, |s| s.create_category("AI")).unwrap();
        reload(&mut st);
        let names = |d: Vec<Dest>| d.into_iter().map(|d| d.1).collect::<Vec<_>>();
        assert_eq!(names(st.term_dests(TermPlace::Unsorted)), ["AI", "Ignored"]);
        assert_eq!(names(st.term_dests(TermPlace::Category(ai))), ["Unsorted", "Ignored"]);
        assert_eq!(names(st.term_dests(TermPlace::Ignored)), ["AI", "Unsorted"]);
    }

    #[test]
    fn delete_group_needs_confirmation() {
        let mut st = state();
        let (ai, tech) = with(&st, |s| (s.create_category("AI").unwrap(), s.create_group("Tech").unwrap()));
        with(&st, |s| s.move_category(ai, Some(tech), 0)).unwrap();
        reload(&mut st);

        send(&mut st, Msg::AskDelete(Confirm::Group(tech)));
        assert_eq!(st.snap.groups.len(), 1, "asking deletes nothing");
        assert_eq!(st.confirm_text().as_deref(), Some("Delete group “Tech”? Its categories become Ungrouped."));
        send(&mut st, Msg::Escape);
        assert_eq!(st.confirm, None);
        send(&mut st, Msg::ConfirmDelete);
        assert_eq!(st.snap.groups.len(), 1, "confirming after Esc does nothing");

        send(&mut st, Msg::AskDelete(Confirm::Group(tech)));
        send(&mut st, Msg::ConfirmDelete);
        assert!(st.snap.groups.is_empty());
        assert_eq!(st.snap.ungrouped[0].category.id, ai, "its categories become Ungrouped");
        assert_eq!(st.confirm, None);
    }

    #[test]
    fn move_to_menu_matches_drag() {
        let mut st = state();
        add_terms(&st, &["Tekoäly"]);
        let (ai, space, tech, sci) = with(&st, |s| {
            (
                s.create_category("AI").unwrap(),
                s.create_category("Space").unwrap(),
                s.create_group("Tech").unwrap(),
                s.create_group("Science").unwrap(),
            )
        });
        with(&st, |s| s.move_category(space, Some(tech), 0)).unwrap();
        reload(&mut st);
        let t = term_id(&st, "Tekoäly");

        // A category moved to a group lands at its end, as when dropped on the group.
        let dests = st.dests(OrgItem::Category(ai));
        let to_tech = dests.iter().find(|d| d.1 == "Tech").unwrap().clone();
        assert!(!dests.iter().any(|d| d.1 == "Ungrouped"), "not offered where it already is");
        let by_menu = st.handle(Msg::MoveTo(OrgItem::Category(ai), to_tech));
        let by_drag = drag_op(&mut st, OrgItem::Category(ai), OrgTarget::GroupSlot(Some(tech), 1));
        assert_eq!(Some(Op::MoveCategory(ai, Some(tech), 1)), by_drag);
        assert!(matches!(by_menu, Effect::Run(op) if Some(&op) == by_drag.as_ref()));

        // A term moved to a category, or ignored.
        let dests = st.term_dests(TermPlace::Unsorted);
        for (name, target) in [("AI", OrgTarget::Category(ai)), ("Ignored", OrgTarget::Ignored)] {
            let d = dests.iter().find(|d| d.1 == name).unwrap().clone();
            let by_menu = st.handle(Msg::MoveTo(OrgItem::Term(t), d));
            let by_drag = drag_op(&mut st, OrgItem::Term(t), target);
            assert!(by_drag.is_some());
            assert!(matches!(by_menu, Effect::Run(op) if Some(&op) == by_drag.as_ref()), "{name}");
        }

        // A group moved before another group.
        let d = st.dests(OrgItem::Group(sci)).into_iter().find(|d| d.1 == "Before “Tech”").unwrap();
        let by_menu = st.handle(Msg::MoveTo(OrgItem::Group(sci), d));
        let by_drag = drag_op(&mut st, OrgItem::Group(sci), OrgTarget::GroupSlot(Some(tech), 0));
        assert_eq!(by_drag, Some(Op::MoveGroup(sci, 0)));
        assert!(matches!(by_menu, Effect::Run(op) if Some(&op) == by_drag.as_ref()));

        // Reordering within a group: Space is first in Tech, AI joins after it.
        let first = st.dests(OrgItem::Category(ai))[0].clone();
        assert_eq!(first.1, "Tech");
        send(&mut st, Msg::MoveTo(OrgItem::Category(ai), first));
        let dests = st.dests(OrgItem::Category(ai));
        assert!(!dests.iter().any(|d| d.1 == "Before “AI”" || d.1 == "To the end of “Tech”"), "no-op moves");
        let d = dests.iter().find(|d| d.1 == "Before “Space”").unwrap().clone();
        let by_menu = st.handle(Msg::MoveTo(OrgItem::Category(ai), d));
        let by_drag = drag_op(&mut st, OrgItem::Category(ai), OrgTarget::GroupSlot(Some(tech), 0));
        assert_eq!(by_drag, Some(Op::MoveCategory(ai, Some(tech), 0)));
        assert!(matches!(by_menu, Effect::Run(op) if Some(&op) == by_drag.as_ref()));
        let d = st.dests(OrgItem::Category(space)).into_iter().find(|d| d.1 == "To the end of “Tech”").unwrap();
        assert_eq!(
            st.handle(Msg::MoveTo(OrgItem::Category(space), d)),
            Effect::Run(Op::MoveCategory(space, Some(tech), 1))
        );
        let d = st.dests(OrgItem::Category(ai)).into_iter().find(|d| d.1 == "Before “Space”").unwrap();
        send(&mut st, Msg::MoveTo(OrgItem::Category(ai), d));
        let tree = with(&st, |s| s.category_tree()).unwrap();
        let names: Vec<&str> = tree.groups[0].categories.iter().map(|c| c.category.name.as_str()).collect();
        assert_eq!(names, ["AI", "Space"]);
    }

    #[test]
    fn new_category_is_created_ungrouped_with_similar_name_warning() {
        let mut st = state();
        with(&st, |s| s.create_category("Urheilu")).unwrap();
        reload(&mut st);
        send(&mut st, Msg::NewCategory);
        send(&mut st, Msg::Escape);
        assert_eq!(st.editing, None, "Esc cancels");
        send(&mut st, Msg::NewCategory);
        send(&mut st, Msg::EditName("  Urheilua ".into()));
        send(&mut st, Msg::SaveName);
        assert_eq!(st.editing, None);
        let names: Vec<&str> = st.snap.ungrouped.iter().map(|c| c.category.name.as_str()).collect();
        assert_eq!(names, ["Urheilu", "Urheilua"]);
        assert_eq!(st.message, Some(Ok("Created “Urheilua”. Similar existing category: “Urheilu”.".to_string())));
        send(&mut st, Msg::NewCategory);
        send(&mut st, Msg::EditName("Talous".into()));
        send(&mut st, Msg::SaveName);
        assert_eq!(st.message, Some(Ok("Created “Talous”.".to_string())));
    }

    #[test]
    fn a_new_group_is_confirmed() {
        let mut st = state();
        send(&mut st, Msg::NewGroup);
        send(&mut st, Msg::EditName(" Talous ".into()));
        send(&mut st, Msg::SaveName);
        assert_eq!(st.snap.groups.iter().map(|g| g.group.name.as_str()).collect::<Vec<_>>(), ["Talous"]);
        assert_eq!(st.message, Some(Ok("Created group “Talous”.".to_string())));
    }

    #[test]
    fn a_typed_name_is_saved_when_another_field_opens() {
        let mut st = state();
        send(&mut st, Msg::NewGroup);
        send(&mut st, Msg::EditName("Urheilu".into()));
        assert!(matches!(st.handle(Msg::NewCategory), Effect::RunAndFocus(Op::CreateGroup(n)) if n == "Urheilu"));
        assert_eq!(st.editing, Some(Editing::NewCategory(String::new())), "the new field opens");

        let mut st = state();
        send(&mut st, Msg::NewCategory);
        send(&mut st, Msg::EditName("Talous".into()));
        send(&mut st, Msg::NewGroup);
        assert_eq!(st.snap.ungrouped.iter().map(|c| c.category.name.as_str()).collect::<Vec<_>>(), ["Talous"]);
        assert_eq!(st.editing, Some(Editing::NewGroup(String::new())));
    }

    #[test]
    fn a_typed_rename_is_saved_when_a_new_field_opens() {
        let mut st = state();
        let ai = with(&st, |s| s.create_category("AI")).unwrap();
        reload(&mut st);
        send(&mut st, Msg::StartRename(OrgItem::Category(ai)));
        send(&mut st, Msg::EditName("Tekoäly".into()));
        send(&mut st, Msg::NewGroup);
        assert_eq!(st.snap.ungrouped[0].category.name, "Tekoäly");
    }

    #[test]
    fn an_empty_field_is_just_replaced() {
        let mut st = state();
        send(&mut st, Msg::NewGroup);
        assert_eq!(st.handle(Msg::NewCategory), Effect::Focus);
        assert_eq!(st.editing, Some(Editing::NewCategory(String::new())));
    }

    /// 2,000 categories in four groups, 100 ungrouped and 500 unsorted terms, all shown.
    fn big_state() -> State {
        let mut st = state();
        let category = |id: i64, group: Option<GroupId>| CategoryNode {
            category: juttusihti_core::categories::Category { id, name: format!("Category {id}") },
            group_id: group,
            term_count: 0,
            default_for: vec![],
            hidden: false,
        };
        let groups = (1..=4)
            .map(|g| GroupNode {
                group: Group { id: g, name: format!("Group {g}") },
                categories: (0..500).map(|i| category(g * 1000 + i, Some(g))).collect(),
                feeds: vec![],
            })
            .collect();
        let term = |id: i64| TermRow { id, name: format!("term {id}"), feed_title: "Feed".into() };
        st.snap = Snapshot {
            groups,
            ungrouped: (0..100).map(|i| category(90_000 + i, None)).collect(),
            unsorted: (0..500).map(|i| term(100_000 + i)).collect(),
            ..Snapshot::default()
        };
        st.loaded = true;
        st.show_all_unsorted = true;
        st
    }

    fn menus_built_by_view(st: &State) -> usize {
        MENUS_BUILT.with(|c| c.set(0));
        drop(st.view());
        MENUS_BUILT.with(|c| c.get())
    }

    #[test]
    fn closed_rows_build_no_move_to_lists() {
        let mut st = big_state();
        assert_eq!(menus_built_by_view(&st), 0);
        for item in [OrgItem::Category(2000), OrgItem::Term(100_499), OrgItem::Group(3)] {
            send(&mut st, Msg::Menu(item));
            assert_eq!(st.menu, Some(item));
            assert_eq!(menus_built_by_view(&st), 1, "only the open row builds its list");
        }
    }

    #[test]
    fn one_move_to_menu_opens_at_a_time() {
        let mut st = big_state();
        let (a, b) = (OrgItem::Category(1000), OrgItem::Term(100_000));
        send(&mut st, Msg::Menu(a));
        send(&mut st, Msg::Menu(b));
        assert_eq!(st.menu, Some(b), "opening another closes the first");
        send(&mut st, Msg::Menu(b));
        assert_eq!(st.menu, None, "pressing again closes it");
        send(&mut st, Msg::Menu(a));
        send(&mut st, Msg::Escape);
        assert_eq!(st.menu, None, "Esc closes it");
        send(&mut st, Msg::Menu(a));
        let _ = st.handle(Msg::Drag(DragMsg::Press(b, "x".into(), Point::new(0.0, 0.0))));
        assert_eq!(st.menu, None, "dragging closes it");
    }

    #[test]
    fn choosing_a_move_to_entry_moves_and_closes_the_menu() {
        let mut st = state();
        let (ai, tech) = with(&st, |s| (s.create_category("AI").unwrap(), s.create_group("Tech").unwrap()));
        reload(&mut st);
        send(&mut st, Msg::Menu(OrgItem::Category(ai)));
        let to_tech = st.dests(OrgItem::Category(ai)).into_iter().find(|d| d.1 == "Tech").unwrap();
        let by_menu = st.handle(Msg::MoveTo(OrgItem::Category(ai), to_tech));
        assert_eq!(st.menu, None, "choosing closes it");
        let by_drag = drag_op(&mut st, OrgItem::Category(ai), OrgTarget::GroupSlot(Some(tech), 0));
        assert_eq!(by_drag, Some(Op::MoveCategory(ai, Some(tech), 0)));
        assert!(matches!(by_menu, Effect::Run(op) if Some(&op) == by_drag.as_ref()));
    }

    #[test]
    fn the_menu_closes_when_its_row_is_gone() {
        let mut st = state();
        let (ai, _) = with(&st, |s| (s.create_category("AI").unwrap(), s.create_category("Space").unwrap()));
        reload(&mut st);
        send(&mut st, Msg::Menu(OrgItem::Category(ai)));
        reload(&mut st);
        assert_eq!(st.menu, Some(OrgItem::Category(ai)), "a reload keeps it while the row is there");
        with(&st, |s| s.delete_category(ai)).unwrap();
        reload(&mut st);
        assert_eq!(st.menu, None);
    }

    #[test]
    fn move_to_shows_exactly_when_its_menu_would_offer_something() {
        let check = |st: &State| {
            let items = st
                .snap
                .groups
                .iter()
                .map(|g| (OrgItem::Group(g.group.id), None))
                .chain(st.categories().map(|c| (OrgItem::Category(c.category.id), c.group_id)));
            for (item, group) in items {
                assert_eq!(st.has_dests(item, group), !st.dests(item).is_empty(), "{item:?}");
            }
        };
        let mut st = state();
        let ai = with(&st, |s| s.create_category("AI")).unwrap();
        reload(&mut st);
        check(&st);
        let space = with(&st, |s| s.create_category("Space")).unwrap();
        reload(&mut st);
        check(&st);
        let tech = with(&st, |s| s.create_group("Tech")).unwrap();
        with(&st, |s| s.move_category(ai, Some(tech), 0)).unwrap();
        reload(&mut st);
        check(&st);
        with(&st, |s| s.move_category(space, Some(tech), 1)).unwrap();
        with(&st, |s| s.create_group("Science")).unwrap();
        reload(&mut st);
        check(&st);
    }

    #[test]
    fn move_to_moves() {
        let mut st = state();
        let (ai, _tech) = with(&st, |s| (s.create_category("AI").unwrap(), s.create_group("Tech").unwrap()));
        reload(&mut st);
        // And it really moves.
        let first = st.dests(OrgItem::Category(ai))[0].clone();
        send(&mut st, Msg::MoveTo(OrgItem::Category(ai), first));
        assert_eq!(with(&st, |s| s.category_tree()).unwrap().groups[0].categories.len(), 1);
    }

    // ---- Compare with AI -----------------------------------------------

    use juttusihti_ai::categorize::MAX_TERMS;
    use juttusihti_core::ai_defaults::AiDefaults;
    use juttusihti_core::category_compare::{AiCategory, AiProposal, Choice, MAX_HEADLINES, Pairing, RowEdit};
    use juttusihti_core::pricing::{Billing, Price, Provider};

    /// A plan on a ChatGPT plan (a known, zero price) for what the store would send now.
    fn compare_plan(st: &State, ready: Result<(), String>) -> Box<ComparePlan> {
        let d = AiDefaults { billing: Billing::ChatGptPlan, ..Default::default() };
        let input = with(st, |s| s.compare_input(MAX_TERMS, MAX_HEADLINES)).unwrap();
        Box::new(ComparePlan::build(&d, input, Some(Price::chatgpt_plan(&d.model().unwrap_or_default())), ready))
    }

    fn pending(st: &State) -> Option<(i64, CompareDraft)> {
        with(st, |s| s.pending_compare_draft()).unwrap()
    }

    /// Stores `draft` as the pending comparison and reloads the screen.
    fn open_compare(st: &mut State, draft: &CompareDraft) -> i64 {
        let id = with(st, |s| s.save_compare_draft(draft, Provider::Openai, "m")).unwrap();
        reload(st);
        id
    }

    fn compare_msg(st: &mut State, m: CompareMsg) {
        send(st, Msg::Compare(m));
    }

    fn ai_cat(temp: u32, name: &str, terms: &[TermId]) -> AiCategory {
        AiCategory { temp, name: name.into(), group: None, terms: terms.to_vec(), into: None }
    }

    fn proposal(categories: Vec<AiCategory>) -> CompareDraft {
        CompareDraft { proposal: AiProposal { categories, ..Default::default() }, ..Default::default() }
    }

    /// Terms "Tekoäly" and "Robotit" filed in your "Tech", "Avaruus" unsorted; the AI pairs
    /// "Technology" with Tech and proposes a new "Space".
    fn tech_and_space(st: &mut State) -> (CompareDraft, CategoryId, [TermId; 3]) {
        add_terms(st, &["Tekoäly", "Robotit", "Avaruus"]);
        reload(st);
        let ids = [term_id(st, "Tekoäly"), term_id(st, "Robotit"), term_id(st, "Avaruus")];
        let tech = with(st, |s| s.create_category("Tech")).unwrap();
        with(st, |s| {
            s.map_term(ids[0], Some(tech)).unwrap();
            s.map_term(ids[1], Some(tech)).unwrap();
        });
        let draft = proposal(vec![ai_cat(1, "Technology", &ids[..2]), ai_cat(2, "Space", &ids[2..])]);
        (draft, tech, ids)
    }

    #[test]
    fn the_button_opens_the_consent_panel_and_sends_nothing_until_send() {
        let mut st = state();
        add_terms(&st, &["Tekoäly", "Avaruus"]);
        reload(&mut st);

        assert_eq!(st.handle(Msg::Suggest), Effect::Plan(st.generation), "opening only estimates");
        assert!(matches!(st.suggest, Some(Panel::Planning)));
        let plan = compare_plan(&st, Ok(()));
        assert_eq!(
            plan.sends_line(),
            "Sends 2 publisher terms with their feed names and your group names and limits to OpenAI."
        );
        assert_eq!(plan.blocker(), None);
        assert_eq!(st.handle(Msg::Planned(st.generation, Ok(plan.clone()))), Effect::None);
        assert!(matches!(st.suggest, Some(Panel::Ready(_))));
        let _ = st.view();
        assert_eq!(st.handle(Msg::CloseSuggest), Effect::None);
        assert!(st.suggest.is_none(), "Cancel closes the panel");
        assert!(pending(&st).is_none(), "nothing was sent or saved");

        // A late estimate for the closed panel is dropped.
        let old = st.generation;
        let _ = st.handle(Msg::Suggest);
        assert_eq!(st.handle(Msg::Planned(old, Ok(plan.clone()))), Effect::None);
        assert!(matches!(st.suggest, Some(Panel::Planning)));

        // Not ready: Send does nothing.
        let not_ready = compare_plan(&st, Err("Add an API key under AI setup.".into()));
        assert_eq!(not_ready.blocker().as_deref(), Some("Add an API key under AI setup."));
        let _ = st.handle(Msg::Planned(st.generation, Ok(not_ready)));
        assert_eq!(st.handle(Msg::SendSuggest), Effect::None);

        // Ready: Send is the one thing that sends.
        let _ = st.handle(Msg::Planned(st.generation, Ok(plan)));
        assert_eq!(st.handle(Msg::SendSuggest), Effect::Suggest);
        assert!(matches!(st.suggest, Some(Panel::Running(_))));
        assert_eq!(st.handle(Msg::Suggest), Effect::None, "no second run while one is going");
        let _ = st.view();

        // A failure shows in the panel and saves nothing.
        let _ = st.handle(Msg::Suggested(Err("the provider declined".into())));
        assert!(matches!(&st.suggest, Some(Panel::Failed(e)) if e == "the provider declined"));
        assert!(st.compare.is_none() && pending(&st).is_none());
    }

    #[test]
    fn no_terms_or_a_tight_limit_disables_send() {
        let st = state();
        let plan = compare_plan(&st, Ok(()));
        assert_eq!(plan.blocker().as_deref(), Some("No publisher terms to compare yet."));
        add_terms(&st, &["Tekoäly"]);
        let plan = compare_plan(&st, Ok(()));
        let tight =
            ComparePlan { limits: juttusihti_core::budget::Limits { max_tokens: Some(10), ..plan.limits }, ..*plan };
        assert!(tight.blocker().unwrap().contains("more than the per-run limit"));
        assert_eq!(tight.limit_line(), "Limit 10 tokens per run. Your ChatGPT plan's usage limits apply.");
    }

    /// The page's last result (here a Simplify Apply) is not part of a dialog opened later:
    /// shown in it, it read as if the AI had merged something.
    #[test]
    fn an_earlier_result_line_does_not_follow_into_the_ai_suggestions() {
        let mut st = state();
        let (draft, _, _) = tech_and_space(&mut st);
        st.message = Some(Ok("Kotimaa 12 → 9. 3 categories merged; no articles removed. Undo is in History.".into()));
        open_compare(&mut st, &draft);
        assert!(st.compare.is_some());
        assert_eq!(st.message, None);
    }

    #[test]
    fn an_earlier_result_line_does_not_follow_into_the_simplify_preview() {
        let mut st = state();
        let (g, _, cats) = urheilu(&mut st);
        st.message = Some(Ok("Added 2 categories.".into()));
        let draft = simplify_draft(g, &[("Jääkiekko", &cats[..3], true)]);
        open_simplify(&mut st, &draft);
        assert!(st.simplify.is_some());
        assert_eq!(st.message, None);
    }

    #[test]
    fn a_pending_compare_draft_opens_the_view() {
        let mut st = state();
        let (draft, _, _) = tech_and_space(&mut st);
        assert!(st.compare.is_none());
        let id = open_compare(&mut st, &draft);
        let c = st.compare.as_ref().expect("the pending draft opens on load");
        assert_eq!((c.id, &c.draft), (id, &draft));
        assert_eq!(st.snap.compare_terms.len(), 3, "term names for the expanded rows");
        // Named by id, not by rank: an ignored term (out of what is sent now) keeps its name.
        let avaruus = draft.proposal.categories[1].terms[0];
        with(&st, |s| s.set_term_ignored(avaruus, true)).unwrap();
        reload(&mut st);
        assert_eq!(st.snap.compare_terms[&avaruus].name, "Avaruus");
        compare_msg(&mut st, CompareMsg::ToggleTerms(1));
        compare_msg(&mut st, CompareMsg::ToggleTerms(2));
        let _ = st.view();

        // A run's answer opens too, with the terms left for later.
        let mut st = state();
        let id = with(&st, |s| s.save_compare_draft(&draft, Provider::Openai, "m")).unwrap();
        let mut plan = compare_plan(&st, Ok(()));
        plan.input.more_terms = 3;
        st.suggest = Some(Panel::Running(plan));
        let proposed = ai::Proposed { id, draft: Box::new(draft.clone()), mine: vec![] };
        assert_eq!(st.handle(Msg::Suggested(Ok(proposed))), Effect::Load);
        assert!(st.suggest.is_none());
        reload(&mut st);
        assert_eq!(st.compare.as_ref().map(|c| (c.id, c.more_terms)), Some((id, 3)));
        let _ = st.view();

        // Cancel discards it and normal organising returns; no names are loaded without a draft.
        compare_msg(&mut st, CompareMsg::Cancel);
        assert!(st.compare.is_none() && pending(&st).is_none());
        assert!(st.snap.compare_terms.is_empty());
        assert!(st.snap.mine.is_empty(), "nor your categories");
    }

    #[test]
    fn apply_runs_approve_draft_and_reports() {
        let mut st = state();
        let (draft, tech, ids) = tech_and_space(&mut st);
        let id = open_compare(&mut st, &draft);
        compare_msg(&mut st, CompareMsg::Choose(1, Choice::Ai));
        assert_eq!(pending(&st).unwrap().1.edits[&1].choice, Some(Choice::Ai), "every edit is stored");

        let Effect::Run(Op::ApproveDraft(i, applied)) = st.handle(Msg::Compare(CompareMsg::Apply)) else {
            panic!("Apply applies the draft")
        };
        assert_eq!(i, id);
        assert_eq!(st.handle(Msg::Compare(CompareMsg::Apply)), Effect::None, "a second press does nothing");
        assert_eq!(st.handle(Msg::Compare(CompareMsg::Choose(1, Choice::Both))), Effect::None, "no edits after it");
        let r = with(&st, |s| Op::ApproveDraft(i, applied).apply(s)).map_err(|e| e.to_string());
        let _ = st.handle(Msg::Done(r));
        reload(&mut st);
        assert_eq!(st.message, Some(Ok("Renamed 1, added 1 category, moved 1 term.".to_string())));
        assert!(st.compare.is_none(), "normal organising returns");
        assert!(pending(&st).is_none());
        let names: Vec<&str> = st.snap.ungrouped.iter().map(|c| c.category.name.as_str()).collect();
        assert_eq!(names, ["Technology", "Space"]);
        assert_eq!(st.snap.ungrouped[0].category.id, tech, "yours was renamed, not replaced");
        assert!(st.snap.unsorted.iter().all(|t| t.id != ids[2]));
    }

    #[test]
    fn apply_keeps_the_pairing_that_was_shown() {
        let mut st = state();
        let (draft, tech, ids) = tech_and_space(&mut st);
        open_compare(&mut st, &draft);
        compare_msg(&mut st, CompareMsg::Choose(1, Choice::Ai));
        // Meanwhile (e.g. a background refresh) Tech's terms are filed elsewhere, so pairing
        // now would pick Gadgets; the screen still shows Technology paired with Tech.
        let gadgets = with(&st, |s| s.create_category("Gadgets")).unwrap();
        with(&st, |s| {
            s.map_term(ids[0], Some(gadgets)).unwrap();
            s.map_term(ids[1], Some(gadgets)).unwrap();
        });
        let Effect::Run(Op::ApproveDraft(i, applied)) = st.handle(Msg::Compare(CompareMsg::Apply)) else {
            panic!("Apply applies the draft")
        };
        assert_eq!(applied.edits[&1].pairing, Pairing::With(tech), "the shown pair is frozen");
        assert_eq!(applied.edits[&1].choice, Some(Choice::Ai));
        assert_eq!(applied.edits[&2].pairing, Pairing::None, "the shown new row stays new");
        assert_eq!(applied.edits[&2].choice, Some(Choice::Add));
        with(&st, |s| Op::ApproveDraft(i, applied).apply(s)).unwrap();
        let names: HashMap<CategoryId, String> =
            with(&st, |s| s.compare_mine()).unwrap().into_iter().map(|m| (m.id, m.name)).collect();
        assert_eq!(names[&tech], "Technology", "the category shown is the one renamed");
        assert_eq!(names[&gadgets], "Gadgets");
    }

    #[test]
    fn a_failed_apply_reopens_the_comparison() {
        let mut st = state();
        let (draft, _, _) = tech_and_space(&mut st);
        open_compare(&mut st, &draft);
        assert!(matches!(st.handle(Msg::Compare(CompareMsg::Apply)), Effect::Run(Op::ApproveDraft(..))));
        let _ = st.view();
        let _ = st.handle(Msg::Done(Err("database is busy".into())));
        assert!(matches!(st.handle(Msg::Compare(CompareMsg::Apply)), Effect::Run(Op::ApproveDraft(..))));
    }

    #[test]
    fn a_full_group_refusing_apply_reopens_the_comparison() {
        let mut st = state();
        let (draft, _, _) = tech_and_space(&mut st);
        open_compare(&mut st, &draft);
        assert!(matches!(st.handle(Msg::Compare(CompareMsg::Apply)), Effect::Run(Op::ApproveDraft(..))));
        let _ = st.handle(Msg::Full(None, "Ungrouped is full (8 of 8)".into()));
        assert_eq!(st.full, None, "the comparison shows its own refusal");
        assert_eq!(st.message, Some(Err("Ungrouped is full (8 of 8)".into())));
        assert!(matches!(st.handle(Msg::Compare(CompareMsg::Apply)), Effect::Run(Op::ApproveDraft(..))));
    }

    #[test]
    fn apply_waits_while_a_name_is_taken() {
        let mut st = state();
        let (mut draft, _, _) = tech_and_space(&mut st);
        draft.proposal.categories[1].name = "tech".into();
        draft.edits.insert(2, RowEdit { pairing: Pairing::None, ..RowEdit::default() });
        open_compare(&mut st, &draft);
        let _ = st.view();
        assert_eq!(st.handle(Msg::Compare(CompareMsg::Apply)), Effect::None);
        // Skipping the row frees Apply.
        compare_msg(&mut st, CompareMsg::Choose(2, Choice::Skip));
        assert!(matches!(st.handle(Msg::Compare(CompareMsg::Apply)), Effect::Run(Op::ApproveDraft(..))));
    }

    #[test]
    fn a_save_that_loses_the_race_to_apply_keeps_the_message() {
        let mut st = state();
        let (draft, _, _) = tech_and_space(&mut st);
        open_compare(&mut st, &draft);

        // An edit's save is still in flight when Apply runs.
        let Effect::SaveDraft(id, edited) = st.handle(Msg::Compare(CompareMsg::Choose(2, Choice::Skip))) else {
            panic!("an edit saves")
        };
        send(&mut st, Msg::Compare(CompareMsg::Apply));
        let applied = st.message.clone();
        assert!(matches!(&applied, Some(Ok(_))));
        let late = with(&st, |s| s.update_compare_draft(id, &edited)).map_err(|e| e.to_string());
        assert!(late.is_err(), "the draft is no longer pending");
        assert_eq!(st.handle(Msg::DraftSaved(late)), Effect::None);
        assert_eq!(st.message, applied, "the late save does not replace the success message");
    }

    #[test]
    fn saves_run_one_at_a_time_and_send_the_latest_draft() {
        let mut st = state();
        let (draft, _, _) = tech_and_space(&mut st);
        open_compare(&mut st, &draft);

        let first = st.handle(Msg::Compare(CompareMsg::Choose(1, Choice::Ai)));
        assert!(matches!(first, Effect::SaveDraft(..)));
        let second = st.handle(Msg::Compare(CompareMsg::Choose(2, Choice::Skip)));
        assert_eq!(second, Effect::None, "waits for the save in flight");
        let latest = st.compare.as_ref().unwrap().draft.clone();
        let Effect::SaveDraft(_, again) = st.handle(Msg::DraftSaved(Ok(()))) else { panic!("saves again") };
        assert_eq!(*again, latest, "the follow-up save carries the latest draft");
        assert_eq!(st.handle(Msg::DraftSaved(Ok(()))), Effect::None, "nothing more to save");

        // A real save failure while the draft is open is shown; the draft stays.
        let _ = st.handle(Msg::Compare(CompareMsg::Choose(1, Choice::Both)));
        let _ = st.handle(Msg::DraftSaved(Err("disk full".into())));
        assert_eq!(st.message, Some(Err("disk full".to_string())));
        assert!(st.compare.is_some());
    }

    #[test]
    fn a_name_typed_in_the_comparison_is_saved_and_esc_cancels() {
        let mut st = state();
        let (draft, _, _) = tech_and_space(&mut st);
        open_compare(&mut st, &draft);
        assert_eq!(st.handle(Msg::Compare(CompareMsg::StartRename(2))), Effect::Focus);
        compare_msg(&mut st, CompareMsg::EditName("Avaruus".into()));
        let _ = st.view();
        // Opening another name field keeps what was typed.
        assert!(matches!(st.handle(Msg::Compare(CompareMsg::StartRename(1))), Effect::SaveDraftAndFocus(..)));
        assert_eq!(st.compare.as_ref().unwrap().draft.edits[&2].name.as_deref(), Some("Avaruus"));
        compare_msg(&mut st, CompareMsg::EditName("Nope".into()));
        send(&mut st, Msg::Escape);
        assert!(!st.compare.as_ref().unwrap().editing());
        assert_eq!(st.compare.as_ref().unwrap().draft.edits.get(&1).and_then(|e| e.name.clone()), None);
    }

    #[test]
    fn leaving_the_screen_drops_a_pressed_row() {
        let mut st = state();
        let ai = with(&st, |s| s.create_category("AI")).unwrap();
        reload(&mut st);
        let nan = Point::new(f32::NAN, f32::NAN);
        send(&mut st, Msg::Drag(DragMsg::Press(OrgItem::Category(ai), "AI".into(), nan)));
        assert!(st.armed());
        st.cancel_drag();
        assert!(!st.armed());
    }

    #[test]
    fn hidden_and_grouped_categories_render() {
        let mut st = state();
        let (mut draft, tech, _) = tech_and_space(&mut st);
        let g = with(&st, |s| s.create_group("Tiede")).unwrap();
        with(&st, |s| s.set_category_hidden(tech, true)).unwrap();
        draft.proposal.categories[1].group = Some(juttusihti_core::category_compare::GroupRef::Existing(g));
        draft.proposal.vague = vec![99];
        open_compare(&mut st, &draft);
        assert!(st.snap.mine.iter().any(|m| m.id == tech && m.hidden));
        compare_msg(&mut st, CompareMsg::ToggleTerms(1));
        let _ = st.view();
    }

    // ---- detail level, limits, Merge into one, History ----------------------------------------

    /// A group holding these categories, filed while the default level (8) has room.
    fn group_of(st: &State, name: &str, cats: &[&str]) -> (GroupId, Vec<CategoryId>) {
        with(st, |s| {
            let g = s.create_group(name).unwrap();
            let ids = cats
                .iter()
                .enumerate()
                .map(|(i, c)| {
                    let id = s.create_category(c).unwrap();
                    s.move_category(id, Some(g), i).unwrap();
                    id
                })
                .collect();
            (g, ids)
        })
    }

    #[test]
    fn detail_control_sets_the_level() {
        let mut st = state();
        let (g, _) = group_of(&st, "Sport", &["Hockey"]);
        reload(&mut st);
        assert_eq!(st.snap.detail, Detail::Balanced);
        assert_eq!(st.snap.fill.of(Some(g)).limit, 8);
        let effect = st.handle(Msg::Detail(Detail::Simple));
        assert_eq!(effect, Effect::Run(Op::SetDetail(Detail::Simple)));
        perform(&mut st, effect);
        assert_eq!(st.snap.detail, Detail::Simple);
        assert_eq!(st.snap.fill.of(Some(g)).limit, 4);
        let _ = st.view();
    }

    #[test]
    fn custom_detail_takes_a_number() {
        let mut st = state();
        let (g, _) = group_of(&st, "Sport", &["Hockey"]);
        reload(&mut st);
        assert_eq!(detail_levels(st.snap.detail)[3].1, "Custom");
        send(&mut st, Msg::StartCustomDetail);
        assert_eq!(st.editing, Some(Editing::Detail("8".into())));
        let _ = st.view();
        for bad in ["x", "0", "-3", "1.5", ""] {
            send(&mut st, Msg::EditDetail(bad.into()));
            assert_eq!(st.handle(Msg::SaveDetail), Effect::None, "{bad:?}");
            assert_eq!(st.message, Some(Err("The detail level is a whole number, 1 or more.".into())));
            assert!(matches!(st.editing, Some(Editing::Detail(_))), "the field stays open");
        }
        assert_eq!(with(&st, |s| s.category_detail()).unwrap(), Detail::Balanced, "nothing saved");
        send(&mut st, Msg::EditDetail(" 10 ".into()));
        let effect = st.handle(Msg::SaveDetail);
        assert_eq!(effect, Effect::Run(Op::SetDetail(Detail::Custom(10))));
        assert_eq!(st.editing, None);
        perform(&mut st, effect);
        assert_eq!(st.snap.detail, Detail::Custom(10));
        assert_eq!(st.snap.fill.of(Some(g)).limit, 10);
        assert_eq!(detail_levels(st.snap.detail)[3], (Detail::Custom(10), "Custom (10)".to_string()));
        let _ = st.view();

        // Choosing a named level again closes an open custom field.
        send(&mut st, Msg::StartCustomDetail);
        assert_eq!(st.editing, Some(Editing::Detail("10".into())));
        let effect = st.handle(Msg::Detail(Detail::Simple));
        assert_eq!(st.editing, None);
        perform(&mut st, effect);
        assert_eq!(st.snap.detail, Detail::Simple);
    }

    #[test]
    fn custom_detail_field_keeps_what_is_typed() {
        let mut st = state();
        let (g, _) = group_of(&st, "Sport", &["Hockey"]);
        reload(&mut st);
        send(&mut st, Msg::StartCustomDetail);
        send(&mut st, Msg::EditDetail("20".into()));
        assert_eq!(st.handle(Msg::StartCustomDetail), Effect::Focus);
        assert_eq!(st.editing, Some(Editing::Detail("20".into())), "clicking Custom again keeps it");

        // Opening another field saves a valid, changed number.
        let effect = st.handle(Msg::StartLimit(g));
        assert_eq!(effect, Effect::RunAndFocus(Op::SetDetail(Detail::Custom(20))));
        assert!(matches!(st.editing, Some(Editing::Limit(..))));

        // An unchanged number is not saved; Esc takes the field's error with it.
        send(&mut st, Msg::Escape);
        send(&mut st, Msg::StartCustomDetail);
        assert_eq!(st.handle(Msg::StartLimit(g)), Effect::Focus);
        send(&mut st, Msg::Escape);
        send(&mut st, Msg::StartCustomDetail);
        send(&mut st, Msg::EditDetail("x".into()));
        let _ = st.handle(Msg::SaveDetail);
        assert!(st.message.is_some());
        send(&mut st, Msg::Escape);
        assert_eq!((&st.editing, &st.message), (&None, &None));
    }

    #[test]
    fn group_heading_shows_count_and_limit() {
        assert_eq!(count_label(&GroupFill { count: 6, limit: 8, own_limit: None }), "6 / 8");
        assert_eq!(count_label(&GroupFill { count: 41, limit: 8, own_limit: Some(8) }), "41 / 8");
    }

    #[test]
    fn a_full_move_offers_simplify_and_raise() {
        let mut st = state();
        let (g, _) = group_of(&st, "Sport", &["A", "B", "C", "D"]);
        let e = with(&st, |s| {
            s.set_category_detail(Detail::Simple).unwrap();
            s.create_category("E").unwrap()
        });
        reload(&mut st);
        drag(&mut st, OrgItem::Category(e), OrgTarget::GroupSlot(Some(g), 4));
        assert_eq!(st.full, Some((Some(g), "Sport is full (4 of 4)".to_string())));
        assert_eq!(st.message, None, "the prompt is shown instead of an error line");
        assert_eq!(st.snap.ungrouped.len(), 1, "nothing moved");
        let _ = st.view();

        send(&mut st, Msg::RaiseLimit(g));
        assert_eq!(st.editing, Some(Editing::Limit(g, "4".into())));
        for bad in ["x", "0", "-3"] {
            send(&mut st, Msg::EditLimit(bad.into()));
            assert_eq!(st.handle(Msg::SaveLimit), Effect::None, "{bad}");
            assert_eq!(st.message, Some(Err("The limit is a whole number, 1 or more.".into())));
            assert!(matches!(st.editing, Some(Editing::Limit(..))), "the field stays open");
        }
        assert_eq!(with(&st, |s| s.fill()).unwrap().of(Some(g)).own_limit, None, "nothing saved");
        let _ = st.view();

        send(&mut st, Msg::EditLimit(" 6 ".into()));
        let effect = st.handle(Msg::SaveLimit);
        assert_eq!(effect, Effect::Run(Op::SetGroupLimit(g, Some(6))));
        perform(&mut st, effect);
        assert_eq!(st.editing, None);
        assert_eq!(st.full, None);
        assert_eq!(st.message, None);
        assert_eq!(st.snap.fill.of(Some(g)).limit, 6);

        // Opened from the menu, the field holds the group's own limit; empty uses the level.
        send(&mut st, Msg::GroupMenu(g));
        send(&mut st, Msg::StartLimit(g));
        assert_eq!(st.group_menu, None);
        assert_eq!(st.editing, Some(Editing::Limit(g, "6".into())));
        send(&mut st, Msg::EditLimit(String::new()));
        let effect = st.handle(Msg::SaveLimit);
        assert_eq!(effect, Effect::Run(Op::SetGroupLimit(g, None)));
        perform(&mut st, effect);
        assert_eq!(st.snap.fill.of(Some(g)).limit, 4);
    }

    #[test]
    fn one_menu_is_open_at_a_time() {
        let mut st = state();
        let (g, cats) = group_of(&st, "Sport", &["A"]);
        reload(&mut st);
        send(&mut st, Msg::Menu(OrgItem::Category(cats[0])));
        send(&mut st, Msg::GroupMenu(g));
        assert_eq!((st.menu, st.group_menu), (None, Some(g)));
        let _ = st.view();
        send(&mut st, Msg::Menu(OrgItem::Category(cats[0])));
        assert_eq!((st.menu, st.group_menu), (Some(OrgItem::Category(cats[0])), None));
        send(&mut st, Msg::GroupMenu(g));
        send(&mut st, Msg::GroupMenu(g));
        assert_eq!(st.group_menu, None, "pressing again closes it");
        send(&mut st, Msg::GroupMenu(g));
        send(&mut st, Msg::Escape);
        assert_eq!(st.group_menu, None, "Esc closes it");
    }

    #[test]
    fn esc_closes_the_full_group_prompt_on_its_own() {
        let mut st = state();
        let (g, _) = group_of(&st, "Urheilu", &["Jääkiekko"]);
        reload(&mut st);
        send(&mut st, Msg::Full(Some(g), "Urheilu is full (8 of 8)".into()));
        assert!(st.full.is_some());
        assert!(st.escape_closes(), "Esc is listened for with only the prompt open");
        send(&mut st, Msg::Escape);
        assert!(st.full.is_none());
        assert!(!st.escape_closes());
    }

    #[test]
    fn ungrouped_offers_simplify_from_two_categories() {
        let mut st = state();
        let (g, _) = group_of(&st, "Urheilu", &["Jääkiekko", "Hiihto"]);
        with(&st, |s| {
            s.create_category("Yksi").unwrap();
        });
        reload(&mut st);
        assert_eq!(st.snap.ungrouped.len(), 1);
        assert!(!st.offers_simplify(None, false), "one category is nothing to simplify");
        assert!(st.offers_simplify(None, true), "over its limit still offers it");
        assert!(!st.offers_simplify(Some(g), false), "a group within its limit does not");
        with(&st, |s| {
            s.create_category("Kaksi").unwrap();
        });
        reload(&mut st);
        assert!(st.offers_simplify(None, false));
        let _ = st.view();
    }

    #[test]
    fn merge_into_one_confirms_and_reports() {
        assert_eq!(
            merge_question(41, "Urheilu", "Urheilu", Some(112)),
            "Merge 41 categories in Urheilu into one called Urheilu? 112 articles. You can undo this in History."
        );
        let mut st = state();
        add_terms(&st, &["a", "b"]);
        let (g, cats) = group_of(&st, "Urheilu", &["Jääkiekko", "Jalkapallo", "Hiihto"]);
        reload(&mut st);
        let (a, b) = (term_id(&st, "a"), term_id(&st, "b"));
        with(&st, |s| {
            s.map_term(a, Some(cats[0])).unwrap();
            s.map_term(b, Some(cats[1])).unwrap();
        });
        send(&mut st, Msg::GroupMenu(g));
        send(&mut st, Msg::AskMergeIntoOne(g));
        assert_eq!(st.group_menu, None);
        // One article in two categories counts once.
        assert_eq!(
            st.merge_text().as_deref(),
            Some("Merge 3 categories in Urheilu into one called Urheilu? 1 article. You can undo this in History.")
        );
        let _ = st.view();
        send(&mut st, Msg::EditMergeName("Talviurheilu".into()));
        assert!(st.merge_text().unwrap().contains("into one called Talviurheilu?"));
        send(&mut st, Msg::EditMergeName("Urheilu".into()));

        let effect = st.handle(Msg::ConfirmMergeIntoOne);
        assert_eq!(effect, Effect::Run(Op::MergeGroupIntoOne(g, "Urheilu".into())));
        perform(&mut st, effect);
        let report = SimplifyReport { groups: vec![("Urheilu".into(), 3, 1)], merged: 2, skipped: 0 };
        assert_eq!(st.message, Some(Ok(simplify_text(&report))));
        assert!(st.merging.is_none());
        let names: Vec<&str> = st.snap.groups[0].categories.iter().map(|c| c.category.name.as_str()).collect();
        assert_eq!(names, ["Urheilu"]);

        // A blank name merges nothing.
        send(&mut st, Msg::AskMergeIntoOne(g));
        send(&mut st, Msg::EditMergeName("  ".into()));
        assert_eq!(st.handle(Msg::ConfirmMergeIntoOne), Effect::None);
    }

    #[test]
    fn history_lists_and_undoes() {
        let mut st = state();
        let (g, _) = group_of(&st, "Urheilu", &["A", "B"]);
        reload(&mut st);
        assert!(!st.show_history, "closed by default");
        send(&mut st, Msg::AskMergeIntoOne(g));
        send(&mut st, Msg::ConfirmMergeIntoOne);
        send(&mut st, Msg::ToggleHistory);
        assert!(st.show_history);
        assert_eq!(st.snap.history.len(), 1);
        assert_eq!(entry_state(&st.snap.history[0]), "Undo");
        let _ = st.view();

        let id = st.snap.history[0].id;
        let effect = st.handle(Msg::Undo(id));
        assert_eq!(effect, Effect::Run(Op::Undo(id)));
        perform(&mut st, effect);
        assert_eq!(st.message, Some(Ok(undo_text(&UndoReport { restored: 1, ..Default::default() }))));
        assert_eq!(entry_state(&st.snap.history[0]), "Undone");
        assert_eq!(st.snap.groups[0].categories.len(), 2);
        let _ = st.view();
    }

    #[test]
    fn header_counts_over_limit_groups() {
        let mut st = state();
        let mut groups = Vec::new();
        for name in ["X", "Y", "Z"] {
            let cats: Vec<String> = (0..5).map(|k| format!("{name}{k}")).collect();
            let cats: Vec<&str> = cats.iter().map(String::as_str).collect();
            groups.push(group_of(&st, name, &cats).0);
        }
        reload(&mut st);
        assert!(st.over_header().is_none(), "5 of 8 is within the limit");

        with(&st, |s| s.set_category_detail(Detail::Simple)).unwrap();
        reload(&mut st);
        let (line, msg) = st.over_header().unwrap();
        assert_eq!(line, "3 groups are over their limit");
        let Msg::SimplifyGroups(over) = msg else { panic!("Simplify all… simplifies") };
        assert_eq!(over, st.snap.fill.over_groups());
        assert_eq!(over, groups.iter().map(|g| Some(*g)).collect::<Vec<_>>());
        let _ = st.view();

        with(&st, |s| {
            s.set_category_detail(Detail::Balanced).unwrap();
            s.set_group_limit(groups[1], Some(4)).unwrap();
        });
        reload(&mut st);
        assert_eq!(st.over_header().unwrap().0, "1 group is over its limit");
    }

    // ---- Simplify with AI ----------------------------------------------

    use crate::organise_simplify::{
        FINISH_COMPARE, FINISH_SIMPLIFY, NOTHING_TO_MERGE, SimplifyPanel, SimplifyPlan, TargetLine, clash_text,
        count_text, describe, keep, still_over,
    };
    use juttusihti_core::category_simplify::GroupPreview;

    /// Urheilu with Jääkiekko, Liiga, NHL, Hiihto and Ampumahiihto, each with one article of
    /// its own; Kotimaa with Talous.
    fn urheilu(st: &mut State) -> (GroupId, GroupId, Vec<CategoryId>) {
        let names = ["Jääkiekko", "Liiga", "NHL", "Hiihto", "Ampumahiihto"];
        for n in names {
            add_terms(st, &[&format!("t-{n}")]);
        }
        reload(st);
        let terms: Vec<TermId> = names.iter().map(|n| term_id(st, &format!("t-{n}"))).collect();
        let (g, cats) = group_of(st, "Urheilu", &names);
        let (k, _) = group_of(st, "Kotimaa", &["Talous"]);
        with(st, |s| {
            for (t, c) in terms.iter().zip(&cats) {
                s.map_term(*t, Some(*c)).unwrap();
            }
        });
        reload(st);
        (g, k, cats)
    }

    /// A draft for one group: targets as `(name, members, ticked)`.
    fn simplify_draft(group: GroupId, targets: &[(&str, &[CategoryId], bool)]) -> SimplifyDraft {
        SimplifyDraft {
            groups: vec![DraftGroup {
                group: Some(group),
                reason: "Merged by sport.".into(),
                targets: targets
                    .iter()
                    .map(|(name, members, ticked)| DraftTarget {
                        name: (*name).into(),
                        members: members.to_vec(),
                        ticked: *ticked,
                    })
                    .collect(),
            }],
        }
    }

    fn simplify_plan(st: &State, groups: &[Option<GroupId>]) -> Box<SimplifyPlan> {
        let d = AiDefaults { billing: Billing::ChatGptPlan, ..Default::default() };
        let input = with(st, |s| s.simplify_input(groups)).unwrap();
        Box::new(SimplifyPlan::build(&d, input, Some(Price::chatgpt_plan(&d.model().unwrap_or_default())), Ok(())))
    }

    fn pending_simplify(st: &State) -> Option<(i64, SimplifyDraft)> {
        with(st, |s| s.pending_simplify_draft()).unwrap()
    }

    /// Stores `draft` as the pending Simplify draft and reloads the screen.
    fn open_simplify(st: &mut State, draft: &SimplifyDraft) -> i64 {
        let id = with(st, |s| s.save_simplify_draft(draft, Provider::Openai, "m")).unwrap();
        reload(st);
        id
    }

    fn previews(st: &State) -> &[GroupPreview] {
        &st.snap.simplify_preview
    }

    #[test]
    fn simplify_opens_consent_then_saves_a_draft() {
        let mut st = state();
        let (g, k, cats) = urheilu(&mut st);
        assert_eq!(
            st.handle(Msg::SimplifyGroups(vec![Some(g), Some(k)])),
            Effect::PlanSimplify(st.generation, vec![Some(g), Some(k)])
        );
        assert!(matches!(st.simplify_panel, Some(SimplifyPanel::Planning)));
        let plan = simplify_plan(&st, &[Some(g), Some(k)]);
        assert_eq!(
            plan.sends_line(),
            "Sends your group names and limits, and the names of 6 categories in 2 groups with up to 5 publisher \
             terms, the article count and whether each is hidden, to OpenAI. Not article text."
        );
        assert_eq!(plan.blocker(), None);
        assert_eq!(st.handle(Msg::SimplifyPlanned(st.generation, Ok(plan))), Effect::None);
        assert!(matches!(st.simplify_panel, Some(SimplifyPanel::Ready(_))));
        let _ = st.view();
        assert!(pending_simplify(&st).is_none(), "nothing is sent or saved before Send");

        assert_eq!(st.handle(Msg::SendSimplify), Effect::RunSimplify);
        assert!(matches!(st.simplify_panel, Some(SimplifyPanel::Running(_))));
        assert_eq!(st.handle(Msg::SimplifyGroups(vec![Some(g)])), Effect::None, "no second run while one is going");
        let _ = st.view();

        // The run saves the validated answer, then the preview opens.
        let draft = simplify_draft(g, &[("Jääkiekko", &cats[..3], true), ("Hiihto", &cats[3..], true)]);
        let id = with(&st, |s| keep(s, &draft, Provider::Openai, "m")).unwrap();
        let effect = st.handle(Msg::Simplified(Ok((id, draft.clone()))));
        assert_eq!(effect, Effect::Load);
        perform(&mut st, effect);
        assert!(st.simplify_panel.is_none());
        assert_eq!(pending_simplify(&st), Some((id, draft.clone())));
        let v = st.simplify.as_ref().expect("the preview is open");
        assert_eq!((v.id, &v.draft), (id, &draft));
        assert_eq!(count_text(&previews(&st)[0]), "5 → 2");
        let _ = st.view();
    }

    #[test]
    fn preview_edits_are_saved() {
        let mut st = state();
        let (g, _, cats) = urheilu(&mut st);
        let draft = simplify_draft(g, &[("Jääkiekko", &cats[..3], true), ("Hiihtolajit", &cats[3..], true)]);
        let id = open_simplify(&mut st, &draft);
        assert_eq!(count_text(&previews(&st)[0]), "5 → 2");

        let effect = st.handle(Msg::Simplify(SimplifyMsg::Tick(0, 0, false)));
        let Effect::SaveSimplifyDraft(i, ref edited) = effect else { panic!("saves the draft: {effect:?}") };
        assert_eq!(i, id);
        assert!(!edited.groups[0].targets[0].ticked);
        perform(&mut st, effect);
        assert_eq!(count_text(&previews(&st)[0]), "5 → 4", "the count follows the edit");

        let effect = st.handle(Msg::Simplify(SimplifyMsg::EditName(0, 1, "Talvilajit".into())));
        let Effect::SaveSimplifyDraft(_, ref edited) = effect else { panic!("saves the draft: {effect:?}") };
        assert_eq!(edited.groups[0].targets[1].name, "Talvilajit");
        perform(&mut st, effect);
        let stored = pending_simplify(&st).unwrap().1;
        assert_eq!(&stored, &st.simplify.as_ref().unwrap().draft, "every edit is stored");

        // One save at a time: an edit during a save waits for it.
        let first = st.handle(Msg::Simplify(SimplifyMsg::Tick(0, 0, true)));
        assert!(matches!(first, Effect::SaveSimplifyDraft(..)));
        assert_eq!(st.handle(Msg::Simplify(SimplifyMsg::EditName(0, 1, "Talvi".into()))), Effect::None);
        let r = with(&st, |s| s.simplify_preview(&s.pending_simplify_draft().unwrap().unwrap().1));
        let again = st.handle(Msg::SimplifySaved(r.map_err(|e| e.to_string())));
        let Effect::SaveSimplifyDraft(_, latest) = again else { panic!("saves again") };
        assert_eq!(latest.groups[0].targets[1].name, "Talvi");
        let _ = st.view();
    }

    #[test]
    fn take_out_keeps_a_member() {
        let mut st = state();
        let (g, _, cats) = urheilu(&mut st);
        let hiihto = cats[3];
        let draft = simplify_draft(g, &[("Talviurheilu", &cats[3..], true), ("Jääkiekko", &cats[..3], true)]);
        open_simplify(&mut st, &draft);
        send(&mut st, Msg::Simplify(SimplifyMsg::Open(0, 0)));
        let _ = st.view();
        send(&mut st, Msg::Simplify(SimplifyMsg::TakeOut(0, 0, hiihto)));
        let v = st.simplify.as_ref().unwrap();
        let targets = &v.draft.groups[0].targets;
        assert_eq!(targets.len(), 3);
        assert_eq!(targets[0].members, [cats[4]]);
        assert_eq!(targets[1].members, [hiihto]);
        assert_eq!(describe(&targets[1], &st.snap.simplify_names), TargetLine::Stays("Hiihto".into()));
        assert_eq!(pending_simplify(&st).unwrap().1, v.draft, "stored");
        assert_eq!(count_text(&previews(&st)[0]), "5 → 3");
        let _ = st.view();
    }

    #[test]
    fn clash_disables_apply() {
        assert_eq!(clash_text(&("Talous".into(), "Kotimaa".into())), "Same name as your Talous in Kotimaa");
        let mut st = state();
        let (g, _, cats) = urheilu(&mut st);
        let draft = simplify_draft(g, &[("talous", &cats[..3], true), ("Hiihto", &cats[3..], true)]);
        open_simplify(&mut st, &draft);
        assert_eq!(previews(&st)[0].targets[0].clash, Some(("Talous".into(), "Kotimaa".into())));
        assert!(!st.can_apply_simplify());
        assert_eq!(st.handle(Msg::Simplify(SimplifyMsg::Apply)), Effect::None, "Apply waits");
        let _ = st.view();

        // Unticked, it no longer blocks.
        send(&mut st, Msg::Simplify(SimplifyMsg::Tick(0, 0, false)));
        assert!(st.can_apply_simplify());
    }

    #[test]
    fn still_over_is_shown() {
        let mut st = state();
        let (g, _, cats) = urheilu(&mut st);
        with(&st, |s| s.set_group_limit(g, Some(3))).unwrap();
        let draft = simplify_draft(g, &[("Jääkiekko", &cats[..2], true)]);
        open_simplify(&mut st, &draft);
        let p = &previews(&st)[0];
        assert_eq!(still_over(p).as_deref(), Some("4 / 3: still over the limit"));
        assert!(st.can_apply_simplify(), "Apply is still allowed");
        let _ = st.view();
        let within = GroupPreview { after: 3, ..p.clone() };
        assert_eq!(still_over(&within), None);
    }

    #[test]
    fn apply_reports_and_closes() {
        let mut st = state();
        let (g, _, cats) = urheilu(&mut st);
        let draft = simplify_draft(g, &[("Jääkiekko", &cats[..3], true), ("Hiihtolajit", &cats[3..], true)]);
        let id = open_simplify(&mut st, &draft);
        let effect = st.handle(Msg::Simplify(SimplifyMsg::Apply));
        assert_eq!(effect, Effect::Run(Op::ApproveSimplify(id, Box::new(draft.clone()))));
        assert_eq!(st.handle(Msg::Simplify(SimplifyMsg::Apply)), Effect::None, "a second press does nothing");
        perform(&mut st, effect);
        let report = SimplifyReport { groups: vec![("Urheilu".into(), 5, 2)], merged: 3, skipped: 0 };
        assert_eq!(st.message, Some(Ok(simplify_text(&report))));
        assert!(st.simplify.is_none(), "the normal list returns");
        assert!(pending_simplify(&st).is_none());
        assert!(st.snap.simplify_preview.is_empty() && st.snap.simplify_names.is_empty());
        let names: Vec<&str> = st.snap.groups[0].categories.iter().map(|c| c.category.name.as_str()).collect();
        assert_eq!(names, ["Jääkiekko", "Hiihtolajit"]);

        // Cancel discards a draft.
        let id = open_simplify(&mut st, &simplify_draft(g, &[("A", &[cats[0]], true)]));
        assert_eq!(st.handle(Msg::Simplify(SimplifyMsg::Cancel)), Effect::Run(Op::DiscardSimplify(id)));
        perform(&mut st, Effect::Run(Op::DiscardSimplify(id)));
        assert!(st.simplify.is_none() && pending_simplify(&st).is_none());
    }

    #[test]
    fn one_draft_at_a_time() {
        let mut st = state();
        let (g, _, cats) = urheilu(&mut st);
        let compare = proposal(vec![ai_cat(1, "Technology", &[])]);
        let cid = open_compare(&mut st, &compare);
        assert_eq!(st.simplify_blocked(), Some(FINISH_COMPARE));
        assert_eq!(FINISH_COMPARE, "Finish or cancel the comparison first.");
        assert_eq!(st.handle(Msg::SimplifyGroups(vec![Some(g)])), Effect::None);
        assert!(st.simplify_panel.is_none());
        // A run that ends while a comparison is pending saves nothing.
        let draft = simplify_draft(g, &[("Jääkiekko", &cats[..3], true)]);
        assert_eq!(with(&st, |s| keep(s, &draft, Provider::Openai, "m")), Err(FINISH_COMPARE.to_string()));
        perform(&mut st, Effect::Run(Op::DiscardDraft(cid)));
        assert_eq!(st.simplify_blocked(), None);

        open_simplify(&mut st, &draft);
        assert_eq!(st.compare_blocked(), Some(FINISH_SIMPLIFY));
        assert_eq!(FINISH_SIMPLIFY, "Finish or cancel Simplify first.");
        assert_eq!(st.handle(Msg::Suggest), Effect::None);
        assert!(st.suggest.is_none());
        let _ = st.view();

        // A Compare run in flight blocks Simplify too, and opening one panel closes the other.
        let mut st = state();
        let (g, _, _) = urheilu(&mut st);
        let _ = st.handle(Msg::SimplifyGroups(vec![Some(g)]));
        let _ = st.handle(Msg::Suggest);
        assert!(st.simplify_panel.is_none() && st.suggest.is_some());
        st.suggest = Some(Panel::Running(compare_plan(&st, Ok(()))));
        assert_eq!(st.simplify_blocked(), Some(FINISH_COMPARE));
        let _ = st.view();
    }

    #[test]
    fn empty_answer_saves_nothing() {
        assert_eq!(NOTHING_TO_MERGE, "The AI found nothing to merge. Nothing was saved.");
        let mut st = state();
        let (g, _, cats) = urheilu(&mut st);
        let _ = st.handle(Msg::SimplifyGroups(vec![Some(g)]));
        let _ = st.handle(Msg::SimplifyPlanned(st.generation, Ok(simplify_plan(&st, &[Some(g)]))));
        let _ = st.handle(Msg::SendSimplify);
        let draft = simplify_draft(g, &[("Jääkiekko", &[cats[0]], false), ("Liiga", &[cats[1]], false)]);
        let r = with(&st, |s| keep(s, &draft, Provider::Openai, "m"));
        assert_eq!(r, Err(NOTHING_TO_MERGE.to_string()));
        let _ = st.handle(Msg::Simplified(r.map(|id| (id, draft))));
        assert!(matches!(&st.simplify_panel, Some(SimplifyPanel::Failed(e)) if e == NOTHING_TO_MERGE));
        assert!(st.simplify.is_none() && pending_simplify(&st).is_none());
        let _ = st.view();
    }
}
