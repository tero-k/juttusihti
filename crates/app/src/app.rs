//! Application state, messages, update and view.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use iced::keyboard::{self, Key};
use iced::widget::{
    Space, button, column, container, operation, pick_list, pin, responsive, rich_text, row, rule, scrollable, span,
    stack, text, text_editor, text_input, tooltip,
};
use iced::{Center, ContentFit, Element, Fill, Font, Padding, Point, Size, Subscription, Task, Theme, Vector, font};
use juttusihti_analytics::{AnalyticsWorker, Limits};
use juttusihti_article::FetchOutcome;
use juttusihti_core::fulltext::Fulltext;
use juttusihti_core::search::SearchQuery;
use juttusihti_core::store::{ListFilter, Store};
use juttusihti_core::{
    Article, ArticleId, ArticleLabel, ArticleSummary, Feed, FeedId, Folder, FolderId, Label, LabelId, NewFeed, Page,
    View,
};
use juttusihti_fetch::{Fetcher, Policy};
use tokio::sync::Semaphore;

use crate::category_sidebar::{self, Selection};
use crate::db::Db;
use crate::icons::{Icon, icon};
use crate::style::{self, READ_WIDTH, SEMIBOLD, SIZE_ARTICLE_TITLE, SIZE_BODY, SIZE_SMALL, SIZE_TITLE, SPACE};
use crate::{feeds_menu, format, full_article, rail};

const PAGE_SIZE: u32 = 50;
const MAX_PARALLEL_FETCHES: usize = 4;
const SEARCH_ID: &str = "search";
/// The article list's scrollable, so a new category or feed scope can start at the top.
const LIST_ID: &str = "article-list";
/// Fixed heights, so the feeds dropdown can be anchored under its button.
const TOP_BAR_HEIGHT: f32 = 52.0;
const LIST_HEADER_HEIGHT: f32 = 44.0;
/// The status bar row and the rule above it.
const STATUS_BAR_HEIGHT: f32 = 36.0;
/// Left padding of the list header.
const LIST_HEADER_PAD: f32 = 12.0;
/// Width of the label filter by the search box, so long label names cannot squeeze the search.
const LABEL_FILTER_WIDTH: f32 = 200.0;
/// The search term chips take at most this much of the top bar, then scroll.
const SEARCH_CHIPS_MAX_WIDTH: f32 = 480.0;
/// Width of the ⋯ menu above the article list.
const LIST_MENU_WIDTH: f32 = 280.0;
/// Width of the right-click menu on the article body.
const BODY_MENU_WIDTH: f32 = 160.0;

/// The pointer's last position in the window. Kept outside the app state so
/// moving the mouse does not send a message and redraw the screen; it is read
/// only when the body's right-click menu opens.
static POINTER: std::sync::Mutex<Point> = std::sync::Mutex::new(Point::ORIGIN);
/// Diameter of the unread dot in the article list.
const UNREAD_DOT: f32 = 6.0;
/// Height of one headline line: `SIZE_BODY` at Iced's default 1.3 line height. The unread
/// dot is centred on it.
const HEADLINE_LINE: f32 = SIZE_BODY * 1.3;
/// Drops the small ✨ before a rewritten headline onto the headline's text line
/// (the icon is `SIZE_SMALL`, the headline `SIZE_BODY`).
const SPARKLE_DROP: f32 = 3.0;
/// Least height of the picture strip, so the text over it has room.
const HERO_MIN_HEIGHT: f32 = 200.0;
/// Least share of the reading pane's height the picture strip takes.
const HERO_MIN_SHARE: f32 = 0.3;
/// Most share of the reading pane's height the picture strip takes.
const HERO_MAX_SHARE: f32 = 0.45;
/// How much of the cut from a picture taller than its strip comes off the
/// top; the rest comes off the bottom, so faces in the upper part stay.
const HERO_FOCUS_Y: f32 = 0.3;
/// How far above the picture's bottom edge the meta line, headline and
/// actions start: they overlap its lower, faded part.
const HERO_TEXT_OVERLAP: f32 = 130.0;
/// Shown at the end of a fetched article the site keeps for subscribers.
pub const PAYWALL_NOTE: &str = "The rest of this article is for subscribers.";

/// Which list the reader shows: the news stream or the saved articles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    News,
    Saved,
}

/// Which feeds News shows. Saved has no scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    All,
    Folder(FolderId),
    Feed(FeedId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Reader,
    Reports,
    Research,
    Labels,
    Organise,
    Review,
    Stories,
    Timeline,
    Map,
    Providers,
    Settings,
    Help,
}

#[derive(Debug, Clone)]
pub struct Sidebar {
    pub(crate) feeds: Vec<Feed>,
    pub(crate) folders: Vec<Folder>,
    pub(crate) unread: Vec<(FeedId, u64)>,
    /// Every label, for the label filter by the search box.
    pub(crate) labels: Vec<Label>,
}

/// An entry in the label filter: a label, or `None` for "Any label".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LabelChoice(pub Option<LabelId>, pub String);

impl std::fmt::Display for LabelChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.1)
    }
}

#[derive(Debug, Clone)]
pub struct Listing {
    items: Vec<ArticleSummary>,
    total: u64,
    total_is_exact: bool,
    ranked_window: bool,
    interpreted: Option<String>,
    /// AI-rewritten headlines for this page (not rejected ones).
    headlines: std::collections::HashMap<ArticleId, String>,
    /// Articles on this page whose saved fact check found contradicted or misleading claims.
    flagged: std::collections::HashSet<ArticleId>,
}

/// Reads one page of the list with its AI headlines and fact-check flags.
fn read_listing(s: &Store, query: &SearchQuery, page: Page) -> juttusihti_core::Result<Listing> {
    let r = s.search(query, page)?;
    let ids: Vec<ArticleId> = r.items.iter().map(|a| a.id).collect();
    Ok(Listing {
        headlines: s.shown_headlines(&ids)?,
        flagged: s.fact_check_flags(&ids)?,
        items: r.items,
        total: r.total,
        total_is_exact: r.total_is_exact,
        ranked_window: r.ranked_window,
        interpreted: r.interpreted,
    })
}

/// Feed being edited in the feeds dropdown.
#[derive(Debug, Clone)]
pub struct FeedEdit {
    pub(crate) id: FeedId,
    pub(crate) title: String,
    pub(crate) folder: Option<FolderId>,
    pub(crate) new_folder: String,
    /// Category given to the feed's articles that no term maps.
    pub(crate) default_category: Option<juttusihti_core::categories::CategoryId>,
    /// Category group the feed belongs to.
    pub(crate) group: Option<juttusihti_core::categories::GroupId>,
    pub(crate) new_group: String,
}

/// Pick-list entry for a feed's folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderChoice(pub(crate) Option<FolderId>, pub(crate) String);

impl std::fmt::Display for FolderChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.1)
    }
}

/// Pick-list entry for a feed's default category.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CategoryChoice(pub(crate) Option<juttusihti_core::categories::CategoryId>, pub(crate) String);

impl std::fmt::Display for CategoryChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.1)
    }
}

/// Pick-list entry for a feed's category group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupChoice(pub(crate) Option<juttusihti_core::categories::GroupId>, pub(crate) String);

impl std::fmt::Display for GroupChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.1)
    }
}

/// Saves an edited feed: folder, title, default category and group, in that order.
/// A typed new folder or group wins over the picked one. All steps succeed or none
/// is kept.
fn save_feed_edit(s: &Store, edit: FeedEdit) -> juttusihti_core::Result<()> {
    s.conn().execute_batch("SAVEPOINT feed_edit")?;
    match save_feed_steps(s, edit) {
        Ok(()) => Ok(s.conn().execute_batch("RELEASE feed_edit")?),
        Err(e) => {
            let _ = s.conn().execute_batch("ROLLBACK TO feed_edit; RELEASE feed_edit");
            Err(e)
        }
    }
}

fn save_feed_steps(s: &Store, edit: FeedEdit) -> juttusihti_core::Result<()> {
    let folder = match edit.new_folder.trim() {
        "" => edit.folder,
        name => Some(s.create_folder(name)?),
    };
    s.update_feed(edit.id, &edit.title, folder)?;
    s.set_feed_default_category(edit.id, edit.default_category)?;
    let group = match edit.new_group.trim() {
        "" => edit.group,
        name => Some(s.find_or_create_group(name)?),
    };
    s.set_feed_group(edit.id, group)
}

/// The "Read full article" action of the article being read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum FullState {
    #[default]
    Idle,
    Busy,
    Fetched,
    /// The last fetch failed; the one-line note says why.
    Failed(String),
}

#[derive(Debug, Clone)]
pub struct Preview {
    article: Article,
    feed_title: String,
    body: String,
    labels: Vec<ArticleLabel>,
    category: juttusihti_core::categories::ArticleCategory,
    all_categories: Vec<juttusihti_core::categories::Category>,
    headline: Option<juttusihti_core::headlines::Headline>,
    /// Text fetched from the article's page, if any.
    fulltext: Option<Fulltext>,
    /// The fetched picture, decoded, for the hero fade.
    picture: Option<iced::widget::image::Handle>,
    full: FullState,
    /// The article's latest fact check.
    fact_check: Option<juttusihti_core::factcheck::FactCheck>,
}

impl Preview {
    /// Whether the article has enough text for a fact check. The paywall
    /// note appended to the body is not article text.
    fn can_check(&self) -> bool {
        let paywalled = self.fulltext.as_ref().is_some_and(|f| f.paywalled);
        let text = if paywalled { self.body.strip_suffix(PAYWALL_NOTE).unwrap_or(&self.body) } else { &self.body };
        crate::fact_check::can_check(self.fulltext.is_some(), self.article.content.as_deref(), text.trim_end())
    }
}

/// Sets (or with `None` clears) an article's manual category.
fn set_category(
    s: &Store,
    id: ArticleId,
    choice: Option<juttusihti_core::categories::CategoryId>,
) -> juttusihti_core::Result<ArticleId> {
    s.set_article_category(id, choice).map(|_| id)
}

/// Reads an article for the reading pane. The fetched picture is decoded
/// separately ([`decode_picture`]) so the database is not held meanwhile.
fn read_preview(s: &Store, id: ArticleId) -> juttusihti_core::Result<Preview> {
    let article = s.article(id)?;
    let feed_title = s.feed(article.feed_id)?.title;
    let fulltext = s.fulltext(id)?;
    let mut body = s.article_text(id)?;
    if fulltext.as_ref().is_some_and(|f| f.paywalled) {
        if !body.is_empty() {
            body.push_str(
                "

",
            );
        }
        body.push_str(PAYWALL_NOTE);
    }
    Ok(Preview {
        body,
        labels: s.article_labels(id)?,
        category: s.article_category(id)?,
        all_categories: s.categories()?,
        headline: s.headline(id)?,
        full: if fulltext.is_some() { FullState::Fetched } else { FullState::Idle },
        fact_check: s.fact_check(id)?,
        fulltext,
        picture: None,
        feed_title,
        article,
    })
}

/// Loads the reading pane for `id`, marking it read when it is being opened.
async fn load_preview(db: Db, data_dir: PathBuf, id: ArticleId, mark_read: bool) -> Result<Box<Preview>, String> {
    let mut preview = db
        .call(move |s| -> juttusihti_core::Result<Preview> {
            if mark_read {
                s.set_read(id, true)?;
            }
            read_preview(s, id)
        })
        .await?;
    let rel = preview.fulltext.as_ref().and_then(|f| f.picture_path.clone());
    if let Some(path) = rel.and_then(|r| full_article::cache_file(&data_dir, &r)) {
        preview.picture = tokio::task::spawn_blocking(move || decode_picture(&path)).await.ok().flatten();
    }
    Ok(Box::new(preview))
}

/// The article picture strip across the top of the reading pane.
#[derive(Debug, Clone, Copy, PartialEq)]
struct HeroLayout {
    /// Height of the strip, which the fade covers and the picture fills to
    /// [`HeroLayout::picture_height`].
    strip: f32,
    /// The part of the picture (in its pixels) that shows; `None` for all of it.
    crop: Option<iced::Rectangle<u32>>,
}

impl HeroLayout {
    /// The picture stops a pixel above the bottom of its fade. The strip's height
    /// is rarely a whole number of pixels, and the renderer then fades the last
    /// row only partly, while the picture fills it: a bright line under the buttons.
    fn picture_height(&self) -> f32 {
        self.strip - 1.0
    }
}

/// Lays out the article picture for the pane's size. The strip is the
/// picture's own height at the pane's width, kept between [`HERO_MIN_SHARE`]
/// and [`HERO_MAX_SHARE`] of the pane's height (and at least
/// [`HERO_MIN_HEIGHT`]), so it grows and shrinks with the window at any
/// resolution or display scale. The picture always fills the strip; what does
/// not fit is cut evenly from the sides, or from the top and bottom around
/// [`HERO_FOCUS_Y`] of the way down.
fn hero_layout(pane: Size, pic_width: u32, pic_height: u32) -> HeroLayout {
    let least = (pane.height * HERO_MIN_SHARE).max(HERO_MIN_HEIGHT);
    let most = (pane.height * HERO_MAX_SHARE).max(least);
    if pane.width <= 0.0 || pic_width == 0 || pic_height == 0 {
        return HeroLayout { strip: least, crop: None };
    }
    let (pw, ph) = (pic_width as f32, pic_height as f32);
    let strip = (pane.width * ph / pw).clamp(least, most);
    let shown_aspect = pane.width / strip;
    let crop = if pw / ph > shown_aspect {
        // Wider than the strip: cut the sides evenly.
        let w = (ph * shown_aspect).round().max(1.0) as u32;
        iced::Rectangle { x: (pic_width - w.min(pic_width)) / 2, y: 0, width: w, height: pic_height }
    } else {
        // Taller than the strip: keep the part around the focus line.
        let h = (pw / shown_aspect).round().max(1.0) as u32;
        let spare = pic_height - h.min(pic_height);
        iced::Rectangle { x: 0, y: (spare as f32 * HERO_FOCUS_Y).round() as u32, width: pic_width, height: h }
    };
    let whole = crop.width >= pic_width && crop.height >= pic_height;
    HeroLayout { strip, crop: (!whole).then_some(crop) }
}

/// Decodes a cached JPEG to RGBA. A missing or broken file shows no picture.
fn decode_picture(path: &std::path::Path) -> Option<iced::widget::image::Handle> {
    let bytes = std::fs::read(path).ok()?;
    let img = image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg).ok()?.into_rgba8();
    let (w, h) = img.dimensions();
    Some(iced::widget::image::Handle::from_rgba(w, h, img.into_raw()))
}

/// The one-line note for a fetch that brought no text; `None` for a fetch that did.
pub fn outcome_note(o: &FetchOutcome) -> Option<String> {
    match o {
        FetchOutcome::Fetched { .. } => None,
        FetchOutcome::Refused { status } => {
            Some(format!("The site refused the request (HTTP {status}). Open it in the browser to read it."))
        }
        FetchOutcome::Timeout => Some("The site took too long to answer.".into()),
        FetchOutcome::NoArticle => Some("Couldn't find the article text on the page.".into()),
        FetchOutcome::Failed { message } => Some(format!("Fetching failed: {message}")),
    }
}

/// Saves a fetch for `id`, then trims the cache to `limit_bytes` and deletes
/// the evicted pictures. If the article was removed meanwhile, its picture
/// file is deleted instead.
async fn save_fetched(
    db: Db,
    data_dir: PathBuf,
    id: ArticleId,
    text: String,
    paywalled: bool,
    picture_bytes: Option<u64>,
    limit_bytes: u64,
) -> Result<(), String> {
    let picture = picture_bytes.map(|b| (full_article::picture_rel_path(id), b));
    let row = picture.clone();
    let evicted = db
        .call(move |s| -> juttusihti_core::Result<Option<Vec<String>>> {
            match s.save_fulltext(id, &text, paywalled, row.as_ref().map(|(p, b)| (p.as_str(), *b))) {
                Ok(()) => s.enforce_fulltext_limit(limit_bytes).map(Some),
                Err(juttusihti_core::Error::NotFound) => Ok(None),
                Err(e) => Err(e),
            }
        })
        .await?;
    let delete = match &evicted {
        Some(paths) => paths.clone(),
        None => picture.into_iter().map(|(p, _)| p).collect(),
    };
    tokio::task::spawn_blocking(move || full_article::delete_cache_files(&data_dir, &delete))
        .await
        .map_err(|e| e.to_string())??;
    match evicted {
        Some(_) => Ok(()),
        None => Err("The article was removed before its full text was saved.".into()),
    }
}

#[derive(Debug, Clone)]
pub enum Message {
    SidebarLoaded(Result<Sidebar, String>),
    GoPlace(Place),
    SetScope(Scope),
    /// Picks All (false) or Unread (true) in News; already shown does nothing.
    SetUnreadOnly(bool),
    ListLoaded(u64, Result<Listing, String>),
    Open(ArticleId),
    PreviewLoaded(Result<Box<Preview>, String>),
    ToggleSaved,
    ToggleRead,
    OpenInBrowser,
    /// Runs the hidden browser helper for the article being read.
    FetchFullArticle,
    FullArticleDone(ArticleId, FetchOutcome),
    FulltextSaved(ArticleId, Result<(), String>),
    StateChanged(Result<(), String>),
    SearchInput(String),
    SearchSubmit,
    /// Removes one search term chip and searches with the rest.
    RemoveSearchTerm(usize),
    ClearSearch,
    /// Removes the chip of a map place or timeline square.
    ClearFixedList,
    FocusSearch,
    /// Shows only articles with this confirmed label, or any label.
    FilterLabel(LabelChoice),
    /// The categories sidebar.
    Categories(category_sidebar::Msg),
    PrevPage,
    NextPage,
    AddFeedInput(String),
    AddFeed,
    FeedAdded(Result<(FeedId, String), String>),
    /// Asks "Unsubscribe from …?"; `ConfirmUnsubscribe` removes the feed.
    RemoveFeed(FeedId),
    ConfirmUnsubscribe,
    CancelUnsubscribe,
    ToggleFeedsMenu,
    /// Opens or closes the ⋯ menu above the article list.
    ToggleListMenu,
    /// An item picked in the ⋯ menu: closes the menu, then does the item's action.
    MenuPick(Box<Message>),
    /// Closes any open dropdown (click outside, Esc).
    CloseOverlays,
    MarkAllRead,
    RefreshAll,
    Refreshed(FeedId, Result<usize, String>),
    AutoRefresh,
    ImportOpml,
    Imported(Result<(usize, usize), String>),
    ExportOpml,
    Exported(Result<Option<PathBuf>, String>),
    /// Switches between the dark and light theme (Settings → Appearance).
    ToggleTheme,
    ShowScreen(Screen),
    Research(crate::research::Msg),
    Labels(crate::labels::Msg),
    Organise(crate::organise::Msg),
    Review(crate::review::Msg),
    Stories(crate::story_view::Msg),
    Timeline(crate::timeline_view::Msg),
    Map(crate::map_view::Msg),
    MapArticle,
    ToggleHideDismissed,
    ToggleAiHeadlines,
    DecideHeadline(juttusihti_core::Status),
    HeadlineDecided(Result<(), String>),
    Providers(crate::providers::Msg),
    Quick(crate::quick::Msg),
    FactCheck(crate::fact_check::Msg),
    /// Opens the quick AI panel for the list being viewed.
    OpenQuick,
    Settings(crate::settings::Msg),
    RetentionApplied(Result<usize, String>),
    PlacesPruned(Result<usize, String>),
    LabelInput(String),
    AddLabel,
    RemoveLabel(juttusihti_core::LabelId),
    DecideLabel(juttusihti_core::LabelId, juttusihti_core::Status),
    LabelsChanged(Result<Vec<ArticleLabel>, String>),
    SetCategory(Option<juttusihti_core::categories::CategoryId>),
    CategoryChanged(Result<ArticleId, String>),
    EditFeed(FeedId),
    FeedTitle(String),
    FeedFolder(FolderChoice),
    NewFolder(String),
    FeedDefaultCategory(CategoryChoice),
    FeedGroup(GroupChoice),
    NewGroup(String),
    SaveFeed,
    CancelEditFeed,
    FeedSaved(Result<(), String>),
    Reports(crate::reports::Msg),
    Key(keyboard::Key, keyboard::Modifiers),
    /// Selection, copy or click in the read-only article body.
    BodyAction(text_editor::Action),
    /// Right-click on the article body: open its Copy / Select all menu.
    BodyMenu,
    /// Copy the selected body text to the clipboard.
    CopySelection,
    DismissStatus,
    /// Checks for a newer release if the check is on and due (see `update_check`).
    CheckForUpdate,
    UpdateChecked(Option<crate::update_check::Notice>),
    /// Opens the release page of the version in the update notice.
    OpenUpdate,
    /// Hides the update notice until a newer release comes out.
    DismissUpdate,
    UpdateDismissed(Result<(), String>),
    /// Opens one of the app's own fixed web links (Help → About).
    OpenLink(&'static str),
}

/// Where a fixed list came from.
enum ListName {
    /// A place on the map.
    Place(String),
    /// A square of the timeline: "Politics · 19.12."
    Square(String),
}

/// A set of articles the reading list is narrowed to.
struct FixedList {
    name: ListName,
    ids: Vec<ArticleId>,
}

impl FixedList {
    fn chip(&self) -> String {
        match &self.name {
            ListName::Place(name) => format!("Place: {name}"),
            ListName::Square(name) => name.clone(),
        }
    }

    fn scope(&self) -> String {
        match &self.name {
            ListName::Place(name) => format!("at “{name}”"),
            ListName::Square(name) => format!("from “{name}”"),
        }
    }
}

pub struct App {
    db: Db,
    /// Where the database, tiles and full article pictures live.
    data_dir: PathBuf,
    /// The article whose full text is being fetched; one at a time.
    fetching: Option<ArticleId>,
    fetcher: Option<Fetcher>,
    fetch_slots: Arc<Semaphore>,
    sidebar: Sidebar,
    place: Place,
    scope: Scope,
    unread_only: bool,
    screen: Screen,
    /// The text being typed in the search field; applied only on Enter.
    search: String,
    /// The applied search, one removable chip per term; every term must match.
    search_terms: Vec<String>,
    /// The label the list is filtered by.
    label_filter: Option<LabelId>,
    /// A map place's or timeline square's articles, which the list is narrowed to.
    fixed_list: Option<FixedList>,
    /// The group or category the list is narrowed to (the categories sidebar).
    category: Selection,
    categories: category_sidebar::State,
    page: Page,
    /// Incremented for every list request, so stale responses are dropped.
    list_generation: u64,
    listing: Listing,
    preview: Option<Preview>,
    /// The reading pane's body as a read-only editor, so it can be selected and copied.
    body_editor: text_editor::Content,
    add_feed: String,
    refreshing: usize,
    status: Option<String>,
    /// Whether the status line reports an error (drawn in the danger colour).
    status_error: bool,
    /// Session of an AI run whose result line is the status, for its "Check AI findings" button.
    status_review: Option<i64>,
    label_input: String,
    feed_edit: Option<FeedEdit>,
    feeds_open: bool,
    /// The ⋯ menu above the article list.
    list_menu_open: bool,
    /// Where the article body's right-click menu is open (window coordinates), if it is.
    body_menu: Option<Point>,
    /// Feed waiting for the "Unsubscribe from …?" answer.
    confirm_unsubscribe: Option<FeedId>,
    reports: crate::reports::State,
    research: crate::research::State,
    labels: crate::labels::State,
    organise: crate::organise::State,
    review: crate::review::State,
    stories: crate::story_view::State,
    timeline: crate::timeline_view::State,
    map: crate::map_view::State,
    hide_dismissed: bool,
    /// Show AI-rewritten headlines in place of clickbait titles.
    ai_headlines: bool,
    providers: crate::providers::State,
    quick: crate::quick::State,
    fact_check: crate::fact_check::State,
    settings: crate::settings::State,
    /// A newer release to mention in the top bar.
    update_notice: Option<crate::update_check::Notice>,
}

impl App {
    pub fn boot(db: Db, db_path: PathBuf) -> (Self, Task<Message>) {
        let (fetcher, status) = match Fetcher::new(Policy::default()) {
            Ok(f) => (Some(f), None),
            Err(e) => (None, Some(format!("Networking unavailable: {e}"))),
        };
        let status_error = status.is_some();
        let analytics = AnalyticsWorker::spawn(db_path.clone(), Limits::default()).ok().map(Arc::new);
        let mut app = Self {
            research: crate::research::State::new(db.clone()),
            labels: crate::labels::State::new(db.clone()),
            organise: crate::organise::State::new(db.clone()),
            categories: category_sidebar::State::new(db.clone()),
            review: crate::review::State::new(db.clone()),
            stories: crate::story_view::State::new(db.clone()),
            timeline: crate::timeline_view::State::new(db.clone()),
            map: crate::map_view::State::new(
                db.clone(),
                db_path.parent().map(|p| p.join("tiles")).unwrap_or_else(|| PathBuf::from("tiles")),
            ),
            hide_dismissed: false,
            ai_headlines: true,
            providers: crate::providers::State::new(db.clone()),
            quick: crate::quick::State::new(db.clone()),
            fact_check: crate::fact_check::State::new(db.clone()),
            settings: crate::settings::State::new(db.clone(), db_path.clone()),
            data_dir: db_path.parent().map(|p| p.to_path_buf()).unwrap_or_default(),
            fetching: None,
            db,
            fetcher,
            fetch_slots: Arc::new(Semaphore::new(MAX_PARALLEL_FETCHES)),
            sidebar: Sidebar { feeds: vec![], folders: vec![], unread: vec![], labels: vec![] },
            place: Place::News,
            scope: Scope::All,
            unread_only: false,
            screen: Screen::Reader,
            search: String::new(),
            search_terms: Vec::new(),
            label_filter: None,
            fixed_list: None,
            category: Selection::All,
            page: Page::first(PAGE_SIZE),
            list_generation: 0,
            listing: Listing {
                items: vec![],
                total: 0,
                total_is_exact: true,
                ranked_window: false,
                interpreted: None,
                headlines: Default::default(),
                flagged: Default::default(),
            },
            preview: None,
            body_editor: text_editor::Content::new(),
            add_feed: String::new(),
            refreshing: 0,
            status,
            status_review: None,
            status_error,
            label_input: String::new(),
            feed_edit: None,
            feeds_open: false,
            list_menu_open: false,
            body_menu: None,
            confirm_unsubscribe: None,
            reports: crate::reports::State::new(analytics.clone()),
            update_notice: None,
        };
        let task = Task::batch([
            app.categories.load_open().map(Message::Categories),
            app.load_sidebar(),
            app.load_list(),
            app.settings.load().map(Message::Settings),
            Task::perform(async { tokio::time::sleep(crate::update_check::FIRST_CHECK_DELAY).await }, |()| {
                Message::CheckForUpdate
            }),
        ]);
        (app, task)
    }

    pub fn title(&self) -> String {
        match self.refreshing {
            0 => "Juttusihti".into(),
            n => format!("Juttusihti — refreshing {n}"),
        }
    }

    pub fn theme(&self) -> Theme {
        crate::style::theme(self.settings.values.dark)
    }

    pub fn subscription(&self) -> Subscription<Message> {
        let keys = keyboard::listen().filter_map(|event| match event {
            keyboard::Event::KeyPressed { key, modifiers, .. } => Some(Message::Key(key, modifiers)),
            _ => None,
        });
        let minutes = self.settings.values.refresh_minutes;
        let refresh = if minutes == 0 {
            Subscription::none()
        } else {
            iced::time::every(Duration::from_secs(u64::from(minutes) * 60)).map(|_| Message::AutoRefresh)
        };
        let organise = match self.screen {
            Screen::Organise => self.organise.subscription().map(Message::Organise),
            Screen::Reader => self.categories.subscription().map(Message::Categories),
            _ => Subscription::none(),
        };
        // Remembers where the pointer is for the body's right-click menu, without a message.
        let pointer = if self.screen == Screen::Reader {
            iced::event::listen_with(|e, _status, _window| {
                if let iced::Event::Mouse(iced::mouse::Event::CursorMoved { position }) = e {
                    *POINTER.lock().unwrap_or_else(|e| e.into_inner()) = position;
                }
                None::<Message>
            })
        } else {
            Subscription::none()
        };
        let updates = if self.settings.values.check_updates {
            iced::time::every(crate::update_check::POLL_INTERVAL).map(|_| Message::CheckForUpdate)
        } else {
            Subscription::none()
        };
        Subscription::batch([keys, refresh, organise, pointer, updates])
    }

    /// Reloads the feeds, unread counts and labels, and the categories with their counts.
    fn load_sidebar(&mut self) -> Task<Message> {
        Task::batch([self.load_feeds(), self.load_categories()])
    }

    /// Reloads the feeds, their unread counts and the labels.
    fn load_feeds(&self) -> Task<Message> {
        let db = self.db.clone();
        Task::perform(
            async move {
                db.call(|s| -> juttusihti_core::Result<_> {
                    Ok(Sidebar {
                        feeds: s.feeds()?,
                        folders: s.folders()?,
                        unread: s.unread_counts()?,
                        labels: s.labels()?,
                    })
                })
                .await
            },
            Message::SidebarLoaded,
        )
    }

    /// After articles were marked read or unread: the unread counts, and the
    /// category counts only while they count unread articles (they are costly).
    fn after_read_change(&mut self) -> Task<Message> {
        if self.list_filter().view == View::Unread {
            Task::batch([self.load_feeds(), self.load_categories()])
        } else {
            self.load_feeds()
        }
    }

    /// Reloads the categories sidebar with counts for the list's All/Unread and feed picker.
    fn load_categories(&mut self) -> Task<Message> {
        self.categories.load(self.list_filter()).map(Message::Categories)
    }

    /// What the article list shows: Saved is one fixed list, News combines
    /// the remembered scope with the Unread choice.
    fn list_filter(&self) -> ListFilter {
        match self.place {
            Place::Saved => ListFilter { view: View::Saved, ..Default::default() },
            Place::News => {
                let view = if self.unread_only { View::Unread } else { View::All };
                match self.scope {
                    Scope::All => ListFilter { view, ..Default::default() },
                    Scope::Feed(id) => ListFilter { view, feed_id: Some(id), ..Default::default() },
                    Scope::Folder(id) => ListFilter { view, folder_id: Some(id), ..Default::default() },
                }
            }
        }
    }

    /// "All feeds", a folder or feed name, or "Saved".
    fn scope_label(&self) -> String {
        if self.place == Place::Saved {
            return "Saved".into();
        }
        match self.scope {
            Scope::All => "All feeds".into(),
            Scope::Feed(id) => {
                self.sidebar.feeds.iter().find(|f| f.id == id).map_or("Feed".into(), |f| f.title.clone())
            }
            Scope::Folder(id) => {
                self.sidebar.folders.iter().find(|f| f.id == id).map_or("Folder".into(), |f| f.name.clone())
            }
        }
    }

    /// The AI popover title: the scope, plus the category, label and search when active.
    fn quick_label(&self) -> String {
        let mut scope = self.scope_label();
        if self.unread_only && self.place == Place::News {
            scope = format!("Unread in {scope}");
        }
        if let Some(name) = self.categories.name(self.category) {
            scope = format!("{scope} in “{name}”");
        }
        if let Some(name) = self.label_filter_name() {
            scope = format!("{scope} labelled “{name}”");
        }
        if let Some(list) = &self.fixed_list {
            scope = format!("{scope} {}", list.scope());
        }
        let search = self.active_search();
        if search.is_empty() { scope } else { format!("{scope} matching “{search}”") }
    }

    /// The query text of the search term chips.
    fn active_search(&self) -> String {
        juttusihti_core::search::join_terms(&self.search_terms)
    }

    fn label_filter_name(&self) -> Option<&str> {
        let id = self.label_filter?;
        self.sidebar.labels.iter().find(|l| l.id == id).map(|l| l.name.as_str())
    }

    /// Whether search text, a label, a map place, a timeline square or a category narrows the list.
    fn is_filtered(&self) -> bool {
        !self.search_terms.is_empty()
            || self.label_filter.is_some()
            || self.fixed_list.is_some()
            || self.category != Selection::All
    }

    /// Replaces the status bar line.
    fn show_status(&mut self, line: String) {
        self.status = Some(line);
        self.status_error = false;
        self.status_review = None;
    }

    /// Replaces the status bar line with an error, drawn in the danger colour.
    fn show_error(&mut self, line: String) {
        self.show_status(line);
        self.status_error = true;
    }

    /// The query behind the article list being viewed.
    fn list_query(&self) -> SearchQuery {
        let filter = self.list_filter();
        SearchQuery {
            text: self.active_search(),
            view: filter.view,
            feed_ids: filter.feed_id.into_iter().collect(),
            folder_ids: filter.folder_id.into_iter().collect(),
            label_ids: self.label_filter.into_iter().collect(),
            group_ids: match self.category {
                Selection::Group(g) => vec![g],
                _ => vec![],
            },
            category_ids: match self.category {
                Selection::Category(c) => vec![c],
                _ => vec![],
            },
            uncategorized: self.category == Selection::Uncategorized,
            category_feed_id: match self.category {
                Selection::Feed(f) => Some(f),
                _ => None,
            },
            // A map place or timeline square lists every story its panel does.
            article_ids: self.fixed_list.as_ref().map(|l| l.ids.clone()).unwrap_or_default(),
            hide_dismissed: self.hide_dismissed && self.fixed_list.is_none(),
            // A hidden category's articles show only when that category is viewed.
            hide_hidden_categories: !matches!(self.category, Selection::Category(_)) && self.fixed_list.is_none(),
            ..Default::default()
        }
    }

    fn load_list(&mut self) -> Task<Message> {
        self.list_generation += 1;
        let generation = self.list_generation;
        let db = self.db.clone();
        let page = self.page;
        let query = self.list_query();
        // An open quick panel follows the list being viewed.
        let retarget = if self.quick.open && !self.quick.is_running() && !self.quick.targets(&query) {
            self.quick.open(query.clone(), self.quick_label()).map(Message::Quick)
        } else {
            Task::none()
        };
        let load = Task::perform(async move { db.call(move |s| read_listing(s, &query, page)).await }, move |r| {
            Message::ListLoaded(generation, r)
        });
        Task::batch([load, retarget])
    }

    fn set_state(&self, id: ArticleId, read: Option<bool>, saved: Option<bool>) -> Task<Message> {
        let db = self.db.clone();
        Task::perform(
            async move {
                db.call(move |s| -> juttusihti_core::Result<()> {
                    if let Some(r) = read {
                        s.set_read(id, r)?;
                    }
                    if let Some(v) = saved {
                        s.set_saved(id, v)?;
                    }
                    Ok(())
                })
                .await
            },
            Message::StateChanged,
        )
    }

    fn refresh_feed(&self, feed: &Feed) -> Option<Task<Message>> {
        let fetcher = self.fetcher.clone()?;
        let db = self.db.clone();
        let slots = self.fetch_slots.clone();
        let (id, url, etag, last_modified) = (feed.id, feed.url.clone(), feed.etag.clone(), feed.last_modified.clone());
        Some(Task::perform(
            async move {
                let _permit = slots.acquire_owned().await.map_err(|e| e.to_string())?;
                let outcome = fetcher.fetch(&url, etag.as_deref(), last_modified.as_deref()).await;
                let parsed = juttusihti_fetch::parse(outcome).await;
                db.call(move |s| juttusihti_fetch::apply(s, id, parsed).map(|st| st.inserted)).await
            },
            move |r| Message::Refreshed(id, r),
        ))
    }

    fn refresh_all(&mut self) -> Task<Message> {
        let tasks: Vec<_> = self.sidebar.feeds.iter().filter_map(|f| self.refresh_feed(f)).collect();
        self.refreshing += tasks.len();
        Task::batch(tasks)
    }

    fn selected_index(&self) -> Option<usize> {
        let id = self.preview.as_ref()?.article.id;
        self.listing.items.iter().position(|a| a.id == id)
    }

    fn open_relative(&mut self, delta: isize) -> Task<Message> {
        let len = self.listing.items.len();
        if len == 0 {
            return Task::none();
        }
        let next = match self.selected_index() {
            Some(i) => (i as isize + delta).clamp(0, len as isize - 1) as usize,
            None => 0,
        };
        let id = self.listing.items[next].id;
        self.update(Message::Open(id))
    }

    /// Closes the feeds dropdown, dropping an unanswered unsubscribe question and an unsaved edit.
    fn close_feeds_menu(&mut self) {
        self.feeds_open = false;
        self.confirm_unsubscribe = None;
        self.feed_edit = None;
    }

    /// Closes the feeds dropdown, the ⋯ menu and the AI popover (an AI run keeps going).
    fn close_overlays(&mut self) {
        self.close_feeds_menu();
        self.list_menu_open = false;
        self.body_menu = None;
        let _ = self.quick.update(crate::quick::Msg::Close);
    }

    /// What "Mark all read" marks.
    fn read_scope(&self) -> ReadScope {
        if self.is_filtered() {
            ReadScope::Query(Box::new(self.list_query()))
        } else {
            ReadScope::List(self.list_filter())
        }
    }

    /// Unread articles in the current News scope.
    fn scope_unread(&self) -> u64 {
        let feeds = &self.sidebar.feeds;
        let in_scope = |f: FeedId| match self.scope {
            Scope::All => true,
            Scope::Feed(id) => f == id,
            Scope::Folder(id) => feeds.iter().any(|x| x.id == f && x.folder_id == Some(id)),
        };
        self.sidebar.unread.iter().filter(|(f, _)| in_scope(*f)).map(|(_, n)| n).sum()
    }

    /// Back to the first page of the reader list after a place/scope change;
    /// the category counts follow the new All/Unread and feed choice.
    fn show_list(&mut self) -> Task<Message> {
        self.screen = Screen::Reader;
        self.page = Page::first(PAGE_SIZE);
        self.preview = None;
        Task::batch([self.load_list(), self.load_categories()])
    }

    /// Narrows the reading list to these articles, read or not, and nothing else.
    fn show_fixed_list(&mut self, list: FixedList) -> Task<Message> {
        self.close_overlays();
        self.search.clear();
        self.search_terms.clear();
        self.label_filter = None;
        self.category = Selection::All;
        self.unread_only = false;
        self.place = Place::News;
        self.scope = Scope::All;
        self.fixed_list = Some(list);
        self.show_list().chain(list_to_top())
    }

    /// Handles the categories sidebar and what it asks of the app.
    fn on_categories(&mut self, msg: category_sidebar::Msg) -> Task<Message> {
        let (task, event) = self.categories.update(msg);
        let task = task.map(Message::Categories);
        let follow = match event {
            None => Task::none(),
            Some(category_sidebar::Event::Select(s)) => {
                self.category = s;
                self.fixed_list = None;
                self.page = Page::first(PAGE_SIZE);
                self.screen = Screen::Reader;
                self.load_list().chain(list_to_top())
            }
            // The open article's categories and the list's members may have changed.
            Some(category_sidebar::Event::Categorized) => self.load_list(),
            Some(category_sidebar::Event::Organise) => self.update(Message::ShowScreen(Screen::Organise)),
            // A group's articles change when categories move in or out of it.
            Some(category_sidebar::Event::Changed) if matches!(self.category, Selection::Group(_)) => self.load_list(),
            Some(category_sidebar::Event::Changed) => Task::none(),
            // The selection was deleted or merged away (e.g. on the Organise screen).
            Some(category_sidebar::Event::Loaded) if !self.categories.contains(self.category) => {
                self.category = Selection::All;
                self.page = Page::first(PAGE_SIZE);
                self.load_list()
            }
            Some(category_sidebar::Event::Loaded) => Task::none(),
            Some(category_sidebar::Event::Failed(e)) => {
                tracing::warn!(error = %e, "categories sidebar failed");
                self.show_error(e);
                Task::none()
            }
        };
        Task::batch([task, follow])
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::SidebarLoaded(Ok(sidebar)) => {
                self.sidebar = sidebar;
                // The label was deleted or merged away on the Labels screen.
                if self.label_filter.is_some_and(|id| !self.sidebar.labels.iter().any(|l| l.id == id)) {
                    self.label_filter = None;
                    self.page = Page::first(PAGE_SIZE);
                    return self.load_list();
                }
                Task::none()
            }
            Message::Categories(msg) => self.on_categories(msg),
            Message::GoPlace(place) => {
                self.close_overlays();
                self.place = place;
                self.show_list()
            }
            Message::SetScope(scope) => {
                self.close_feeds_menu();
                self.place = Place::News;
                self.scope = scope;
                self.fixed_list = None;
                self.show_list().chain(list_to_top())
            }
            Message::SetUnreadOnly(unread) => {
                if self.place != Place::News || unread == self.unread_only {
                    return Task::none();
                }
                self.unread_only = unread;
                self.show_list()
            }
            Message::ListLoaded(generation, Ok(listing)) => {
                if generation == self.list_generation {
                    self.listing = listing;
                }
                Task::none()
            }
            Message::Open(id) => {
                let was_unread = self.listing.items.iter().any(|a| a.id == id && !a.is_read);
                if let Some(item) = self.listing.items.iter_mut().find(|a| a.id == id) {
                    item.is_read = true;
                }
                let load = self.load_preview(id, true);
                if was_unread { Task::batch([load, self.after_read_change()]) } else { load }
            }
            Message::PreviewLoaded(Ok(mut preview)) => {
                // Reopened while its fetch still runs.
                if self.fetching == Some(preview.article.id) && preview.full != FullState::Fetched {
                    preview.full = FullState::Busy;
                }
                self.body_editor = text_editor::Content::with_text(&preview.body);
                self.preview = Some(*preview);
                Task::none()
            }
            Message::FetchFullArticle => {
                let Some(p) = self.preview.as_ref() else { return Task::none() };
                if !self.can_fetch(p) {
                    return Task::none();
                }
                let Ok(url) = full_article::check_url(p.article.url.as_deref()) else { return Task::none() };
                let id = p.article.id;
                self.fetching = Some(id);
                if let Some(p) = self.preview.as_mut() {
                    p.full = FullState::Busy;
                }
                let want_picture = self.settings.values.fulltext_pictures;
                Task::perform(
                    full_article::fetch(full_article::helper_path(), self.data_dir.clone(), id, url, want_picture),
                    move |outcome| Message::FullArticleDone(id, outcome),
                )
            }
            Message::FullArticleDone(id, outcome) => {
                if self.fetching == Some(id) {
                    self.fetching = None;
                }
                match outcome {
                    FetchOutcome::Fetched { text, paywalled, picture } => {
                        // The pane keeps showing "Fetching…" until the text is saved.
                        let limit = u64::from(self.settings.values.fulltext_cache_mb) * 1_048_576;
                        Task::perform(
                            save_fetched(
                                self.db.clone(),
                                self.data_dir.clone(),
                                id,
                                text,
                                paywalled,
                                picture.map(|p| p.bytes),
                                limit,
                            ),
                            move |r| Message::FulltextSaved(id, r),
                        )
                    }
                    other => {
                        let note = outcome_note(&other).unwrap_or_default();
                        self.fetch_failed(id, note);
                        Task::none()
                    }
                }
            }
            Message::FulltextSaved(id, Ok(())) => {
                if self.preview.as_ref().is_some_and(|p| p.article.id == id) {
                    return self.load_preview(id, false);
                }
                Task::none()
            }
            Message::FulltextSaved(id, Err(e)) => {
                tracing::warn!(article = id, error = %e, "could not save the full article");
                self.fetch_failed(id, e);
                Task::none()
            }
            Message::ToggleSaved => {
                let Some(p) = self.preview.as_mut() else { return Task::none() };
                p.article.is_saved = !p.article.is_saved;
                let (id, saved) = (p.article.id, p.article.is_saved);
                if let Some(item) = self.listing.items.iter_mut().find(|a| a.id == id) {
                    item.is_saved = saved;
                }
                self.set_state(id, None, Some(saved))
            }
            Message::ToggleRead => {
                let Some(p) = self.preview.as_mut() else { return Task::none() };
                p.article.is_read = !p.article.is_read;
                let (id, read) = (p.article.id, p.article.is_read);
                if let Some(item) = self.listing.items.iter_mut().find(|a| a.id == id) {
                    item.is_read = read;
                }
                Task::batch([self.set_state(id, Some(read), None), self.after_read_change()])
            }
            Message::OpenInBrowser => {
                if let Some(url) = self.preview.as_ref().and_then(|p| p.article.url.clone()) {
                    // Only http(s) URLs are ever stored; check again before handing to the OS.
                    if juttusihti_core::feed::is_web_url(&url)
                        && let Err(e) = open::that_detached(&url)
                    {
                        self.show_error(format!("Could not open browser: {e}"));
                    }
                }
                Task::none()
            }
            Message::StateChanged(Ok(())) => Task::none(),
            Message::SearchInput(s) => {
                self.search = s;
                Task::none()
            }
            Message::SearchSubmit => {
                let new = match juttusihti_core::search::split_terms(&self.search) {
                    Ok(new) => new,
                    Err(e) => {
                        // The text stays in the field to be fixed.
                        self.show_error(e.to_string());
                        return Task::none();
                    }
                };
                self.search.clear();
                let before = self.search_terms.len();
                for term in new {
                    if !self.search_terms.contains(&term) {
                        self.search_terms.push(term);
                    }
                }
                self.screen = Screen::Reader;
                if self.search_terms.len() == before {
                    return Task::none();
                }
                self.page = Page::first(PAGE_SIZE);
                self.load_list()
            }
            Message::RemoveSearchTerm(i) => {
                if i >= self.search_terms.len() {
                    return Task::none();
                }
                self.search_terms.remove(i);
                // Excluded words cannot make a search on their own.
                if juttusihti_core::search::parse_query(&self.active_search()).is_err() {
                    self.search_terms.retain(|t| !t.starts_with('-'));
                    if juttusihti_core::search::parse_query(&self.active_search()).is_err() {
                        self.search_terms.clear();
                    }
                }
                self.page = Page::first(PAGE_SIZE);
                self.load_list()
            }
            Message::ClearSearch => {
                self.search.clear();
                self.search_terms.clear();
                self.label_filter = None;
                self.fixed_list = None;
                self.page = Page::first(PAGE_SIZE);
                self.load_list()
            }
            Message::ClearFixedList => {
                self.fixed_list = None;
                self.page = Page::first(PAGE_SIZE);
                self.load_list()
            }
            Message::FilterLabel(LabelChoice(id, _)) => {
                self.label_filter = id;
                self.fixed_list = None;
                self.page = Page::first(PAGE_SIZE);
                self.screen = Screen::Reader;
                self.load_list()
            }
            Message::FocusSearch => operation::focus(SEARCH_ID),
            Message::PrevPage => {
                self.page = self.page.prev();
                self.load_list()
            }
            Message::NextPage => {
                if u64::from(self.page.offset + self.page.limit) < self.listing.total {
                    self.page = self.page.next();
                    return self.load_list();
                }
                Task::none()
            }
            Message::AddFeedInput(s) => {
                self.add_feed = s;
                Task::none()
            }
            Message::AddFeed => {
                let Some(fetcher) = self.fetcher.clone() else { return Task::none() };
                let input = self.add_feed.trim().to_string();
                if input.is_empty() {
                    return Task::none();
                }
                self.show_status(format!("Looking for feeds at {input}…"));
                let db = self.db.clone();
                Task::perform(
                    async move {
                        let found = fetcher.discover(&input).await.map_err(|e| e.to_string())?;
                        let first = found.into_iter().next().ok_or_else(|| format!("No feed found at {input}"))?;
                        let title = first.title.clone().unwrap_or_default();
                        let url = first.url.clone();
                        let id = db
                            .call(move |s| s.add_feed(&NewFeed { url: first.url, title, ..Default::default() }))
                            .await?;
                        Ok((id, url))
                    },
                    Message::FeedAdded,
                )
            }
            Message::FeedAdded(Ok((id, url))) => {
                self.add_feed.clear();
                self.show_status(format!("Subscribed to {url}"));
                let refresh = self.load_sidebar().chain(Task::done(Message::SetScope(Scope::Feed(id))));
                let feed = Feed {
                    id,
                    url,
                    title: String::new(),
                    site_url: None,
                    folder_id: None,
                    etag: None,
                    last_modified: None,
                    last_fetched_at: None,
                    last_error: None,
                    default_category_id: None,
                    category_group_id: None,
                };
                let fetch = self.refresh_feed(&feed).unwrap_or_else(Task::none);
                self.refreshing += 1;
                Task::batch([refresh, fetch])
            }
            Message::RemoveFeed(id) => {
                self.confirm_unsubscribe = Some(id);
                self.feeds_open = true;
                Task::none()
            }
            Message::CancelUnsubscribe => {
                self.confirm_unsubscribe = None;
                Task::none()
            }
            Message::ConfirmUnsubscribe => {
                let Some(id) = self.confirm_unsubscribe.take() else { return Task::none() };
                if self.feed_edit.as_ref().is_some_and(|e| e.id == id) {
                    self.feed_edit = None;
                }
                let db = self.db.clone();
                let remove =
                    Task::perform(async move { db.call(move |s| s.remove_feed(id)).await }, Message::StateChanged)
                        .chain(self.load_sidebar());
                if self.scope != Scope::Feed(id) {
                    // Another feed: stay where we are, minus that feed's articles.
                    if self.preview.as_ref().is_some_and(|p| p.article.feed_id == id) {
                        self.preview = None;
                    }
                    return remove.chain(self.load_list());
                }
                self.place = Place::News;
                self.scope = Scope::All;
                self.preview = None;
                remove.chain(Task::done(Message::SetScope(Scope::All)))
            }
            Message::ToggleFeedsMenu => {
                if self.feeds_open {
                    self.close_feeds_menu();
                } else {
                    self.list_menu_open = false;
                    let _ = self.quick.update(crate::quick::Msg::Close);
                    self.feeds_open = true;
                }
                Task::none()
            }
            Message::ToggleListMenu => {
                let open = !self.list_menu_open;
                self.close_overlays();
                self.list_menu_open = open;
                Task::none()
            }
            Message::MenuPick(pick) => {
                self.list_menu_open = false;
                self.body_menu = None;
                self.update(*pick)
            }
            Message::CloseOverlays => {
                self.close_overlays();
                Task::none()
            }
            Message::MarkAllRead => {
                let db = self.db.clone();
                let scope = self.read_scope();
                for item in &mut self.listing.items {
                    item.is_read = true;
                }
                Task::perform(async move { db.call(move |s| scope.apply(s).map(|_| ())).await }, Message::StateChanged)
                    .chain(self.after_read_change())
            }
            Message::RefreshAll | Message::AutoRefresh => {
                if self.refreshing > 0 {
                    return Task::none();
                }
                self.refresh_all()
            }
            Message::Refreshed(id, result) => {
                self.refreshing = self.refreshing.saturating_sub(1);
                if let Err(e) = &result {
                    let name = self.sidebar.feeds.iter().find(|f| f.id == id).map_or("feed", |f| f.title.as_str());
                    tracing::warn!(feed = id, error = %e, "refresh failed");
                    self.show_error(format!("{name}: {e}"));
                }
                if self.refreshing == 0 {
                    let timeline = match self.screen {
                        Screen::Timeline => self.timeline.load().map(Message::Timeline),
                        _ => Task::none(),
                    };
                    return Task::batch([self.load_sidebar(), self.load_list(), timeline]);
                }
                Task::none()
            }
            Message::ImportOpml => {
                let db = self.db.clone();
                Task::perform(
                    async move {
                        let Some(file) =
                            rfd::AsyncFileDialog::new().add_filter("OPML", &["opml", "xml"]).pick_file().await
                        else {
                            return Ok((0, 0));
                        };
                        let bytes = file.read().await;
                        if bytes.len() > juttusihti_core::opml_io::MAX_OPML_BYTES {
                            return Err("OPML file is too large".to_string());
                        }
                        let xml = String::from_utf8_lossy(&bytes).into_owned();
                        db.call(move |s| juttusihti_core::opml_io::import(s, &xml)).await
                    },
                    Message::Imported,
                )
            }
            Message::Imported(Ok((in_file, added))) => {
                if in_file > 0 {
                    self.show_status(format!("Imported {added} new of {in_file} subscriptions"));
                }
                self.load_sidebar().chain(Task::done(Message::RefreshAll))
            }
            Message::ExportOpml => {
                let db = self.db.clone();
                Task::perform(
                    async move {
                        let xml = db.call(|s| juttusihti_core::opml_io::export(s)).await?;
                        let Some(file) = rfd::AsyncFileDialog::new()
                            .add_filter("OPML", &["opml"])
                            .set_file_name("juttusihti.opml")
                            .save_file()
                            .await
                        else {
                            return Ok(None);
                        };
                        file.write(xml.as_bytes()).await.map_err(|e| e.to_string())?;
                        Ok(Some(file.path().to_path_buf()))
                    },
                    Message::Exported,
                )
            }
            Message::Exported(Ok(path)) => {
                if let Some(p) = path {
                    self.show_status(format!("Exported subscriptions to {}", p.display()));
                }
                Task::none()
            }
            Message::ToggleTheme => {
                let dark = !self.settings.values.dark;
                self.settings.save_theme(dark).map(Message::Settings)
            }
            Message::ShowScreen(screen) => {
                self.close_overlays();
                // A row pressed on the screen being left would start a drag on return.
                if screen != self.screen {
                    self.categories.cancel_drag();
                    self.organise.cancel_drag();
                }
                self.screen = screen;
                match screen {
                    Screen::Reports => self.reports.load().map(Message::Reports),
                    Screen::Research => self.research.load().map(Message::Research),
                    Screen::Labels => self.labels.load().map(Message::Labels),
                    Screen::Organise => self.organise.load().map(Message::Organise),
                    Screen::Review => self.review.load().map(Message::Review),
                    Screen::Stories => self.stories.load().map(Message::Stories),
                    Screen::Timeline => self.timeline.show().map(Message::Timeline),
                    Screen::Map => self.map.load().map(Message::Map),
                    Screen::Providers => self.providers.open().map(Message::Providers),
                    Screen::Settings => self.settings.load().map(Message::Settings),
                    Screen::Reader | Screen::Help => Task::none(),
                }
            }
            Message::Reports(msg) => self.reports.update(msg).map(Message::Reports),
            Message::Research(crate::research::Msg::OpenFindings(id, tab)) => {
                self.screen = Screen::Review;
                self.review.open(id, tab).map(Message::Review)
            }
            Message::Research(crate::research::Msg::OpenScreen(screen)) => self.update(Message::ShowScreen(screen)),
            Message::Research(msg) => {
                // A finished run may have rewritten headlines and added labels and categories.
                let finished = matches!(msg, crate::research::Msg::Run(crate::ai_run::RunEvent::Finished(_)));
                let task = self.research.update(msg).map(Message::Research);
                if finished { Task::batch([task, self.load_list(), self.load_categories()]) } else { task }
            }
            Message::Labels(msg) => {
                // Creates, renames, merges and deletes change the label filter's choices.
                let changed = matches!(msg, crate::labels::Msg::Done(_));
                let task = self.labels.update(msg).map(Message::Labels);
                if changed { Task::batch([task, self.load_feeds()]) } else { task }
            }
            Message::Organise(msg) => {
                // Renames, merges, deletes and moves change the categories sidebar.
                let changed = matches!(msg, crate::organise::Msg::Done(_));
                let task = self.organise.update(msg).map(Message::Organise);
                if changed { Task::batch([task, self.load_sidebar()]) } else { task }
            }
            Message::Review(crate::review::Msg::OpenArticle(id)) => {
                self.screen = Screen::Reader;
                self.update(Message::Open(id))
            }
            Message::Review(crate::review::Msg::OpenScreen(screen)) => self.update(Message::ShowScreen(screen)),
            Message::Review(msg) => self.review.update(msg).map(Message::Review),
            Message::Stories(crate::story_view::Msg::OpenArticle(id))
            | Message::Timeline(crate::timeline_view::Msg::OpenArticle(id))
            | Message::Map(crate::map_view::Msg::OpenArticle(id)) => {
                self.screen = Screen::Reader;
                self.update(Message::Open(id))
            }
            Message::Stories(crate::story_view::Msg::OpenAnalysis) => {
                self.update(Message::ShowScreen(Screen::Research))
            }
            Message::Stories(msg) => self.stories.update(msg).map(Message::Stories),
            Message::Timeline(crate::timeline_view::Msg::OpenOrganise) => {
                self.update(Message::ShowScreen(Screen::Organise))
            }
            Message::Timeline(crate::timeline_view::Msg::ShowList(name, ids)) => {
                // A late answer must not pull the user back from another screen.
                if self.screen != Screen::Timeline {
                    return Task::none();
                }
                self.show_fixed_list(FixedList { name: ListName::Square(name), ids })
            }
            Message::Timeline(msg) => self.timeline.update(msg).map(Message::Timeline),
            Message::Map(crate::map_view::Msg::ShowInReader(name, ids)) => {
                self.show_fixed_list(FixedList { name: ListName::Place(name), ids })
            }
            Message::Map(msg) => self.map.update(msg).map(Message::Map),
            Message::MapArticle => {
                let Some(p) = &self.preview else { return Task::none() };
                let id = p.article.id;
                self.screen = Screen::Stories;
                self.stories.focus_article(id).map(Message::Stories)
            }
            Message::ToggleAiHeadlines => {
                self.ai_headlines = !self.ai_headlines;
                Task::none()
            }
            Message::DecideHeadline(status) => {
                let Some(p) = self.preview.as_mut() else { return Task::none() };
                let Some(h) = p.headline.as_mut() else { return Task::none() };
                h.status = status;
                let id = p.article.id;
                match status {
                    juttusihti_core::Status::Rejected => {
                        self.listing.headlines.remove(&id);
                    }
                    _ => {
                        self.listing.headlines.insert(id, h.headline.clone());
                    }
                }
                let db = self.db.clone();
                Task::perform(
                    async move { db.call(move |s| s.decide_headline(id, status)).await },
                    Message::HeadlineDecided,
                )
            }
            Message::HeadlineDecided(r) => {
                if let Err(e) = r {
                    self.show_error(e);
                }
                Task::none()
            }
            Message::ToggleHideDismissed => {
                self.hide_dismissed = !self.hide_dismissed;
                self.page = Page::first(PAGE_SIZE);
                self.load_list()
            }
            Message::Providers(msg) => self.providers.update(msg).map(Message::Providers),
            Message::OpenQuick => {
                let open = self.quick.open;
                self.close_overlays();
                if open {
                    return Task::none();
                }
                self.quick.open(self.list_query(), self.quick_label()).map(Message::Quick)
            }
            Message::Quick(crate::quick::Msg::OpenSetup) => self.update(Message::ShowScreen(Screen::Providers)),
            Message::Quick(crate::quick::Msg::Review(id)) => {
                self.close_overlays();
                self.screen = Screen::Review;
                self.review.open(id, None).map(Message::Review)
            }
            Message::Quick(msg) => {
                // Show results as they arrive: rewritten headlines and labels.
                // The clickbait check changes nothing shown, so it does not reload the list.
                let refresh = matches!(
                    msg,
                    crate::quick::Msg::Run(crate::ai_run::RunEvent::Progress(juttusihti_ai::Progress::Call { stage, .. }))
                        if stage != "clickbait_check"
                ) || matches!(msg, crate::quick::Msg::Run(crate::ai_run::RunEvent::Finished(_)));
                let task = self.quick.update(msg).map(Message::Quick);
                // A run that finished while the popover was closed reports in the status bar.
                if let Some((line, session, failed)) = self.quick.take_finished() {
                    if failed {
                        self.show_error(line);
                    } else {
                        self.show_status(line);
                    }
                    self.status_review = session;
                }
                // AI runs add categories but leave the feeds' unread counts alone.
                if refresh { Task::batch([task, self.load_list(), self.load_categories()]) } else { task }
            }
            Message::FactCheck(crate::fact_check::Msg::ToggleCard) => {
                if let Some(id) = self.preview.as_ref().map(|p| p.article.id) {
                    self.fact_check.toggle_card(id);
                }
                Task::none()
            }
            Message::FactCheck(msg) => {
                // A finished check shows on the card of the article it was for.
                let reload = match &msg {
                    crate::fact_check::Msg::Finished(id, Ok(_)) => Some(*id),
                    _ => None,
                };
                let task = self.fact_check.update(msg).map(Message::FactCheck);
                match reload {
                    Some(id) => {
                        // The list marks articles whose check found problems.
                        let list = self.load_list();
                        if self.preview.as_ref().is_some_and(|p| p.article.id == id) {
                            Task::batch([task, list, self.load_preview(id, false)])
                        } else {
                            Task::batch([task, list])
                        }
                    }
                    None => task,
                }
            }
            Message::Settings(crate::settings::Msg::SetDark(dark)) => {
                if dark == self.settings.values.dark {
                    return Task::none();
                }
                self.update(Message::ToggleTheme)
            }
            Message::Settings(crate::settings::Msg::ImportOpml) => self.update(Message::ImportOpml),
            Message::Settings(crate::settings::Msg::ExportOpml) => self.update(Message::ExportOpml),
            Message::Settings(msg) => {
                // Apply retention once settings are known at startup, and
                // reload lists after a save (retention may remove articles).
                let follow_up = match &msg {
                    crate::settings::Msg::Loaded(Ok(v)) => {
                        let db = self.db.clone();
                        let prune = Task::perform(
                            async move { db.call(|s| s.prune_saved_places(180)).await },
                            Message::PlacesPruned,
                        );
                        let retention = match v.retention_days {
                            Some(days) => {
                                let db = self.db.clone();
                                Task::perform(
                                    async move { db.call(move |s| s.apply_retention(days)).await },
                                    Message::RetentionApplied,
                                )
                            }
                            None => Task::none(),
                        };
                        Task::batch([retention, prune])
                    }
                    crate::settings::Msg::Saved(Ok((v, _))) => {
                        // Turning the check off hides the notice; turning it on checks (daily at most).
                        let update = if v.check_updates {
                            Task::done(Message::CheckForUpdate)
                        } else {
                            self.update_notice = None;
                            Task::none()
                        };
                        Task::batch([self.load_sidebar(), self.load_list(), update])
                    }
                    _ => Task::none(),
                };
                Task::batch([self.settings.update(msg).map(Message::Settings), follow_up])
            }
            Message::RetentionApplied(Ok(n)) => {
                if n > 0 {
                    tracing::info!(removed = n, "retention applied");
                    return Task::batch([self.load_sidebar(), self.load_list()]);
                }
                Task::none()
            }
            Message::PlacesPruned(Ok(n)) => {
                if n > 0 {
                    tracing::info!(removed = n, "unused saved places pruned");
                }
                Task::none()
            }
            Message::LabelInput(s) => {
                self.label_input = s;
                Task::none()
            }
            Message::AddLabel => {
                let Some(id) = self.preview.as_ref().map(|p| p.article.id) else { return Task::none() };
                let name = self.label_input.trim().to_string();
                if name.is_empty() {
                    return Task::none();
                }
                self.label_input.clear();
                self.label_change(move |s| {
                    let label = s.create_label(&name)?;
                    s.tag_article(id, label, juttusihti_core::Origin::User, None)?;
                    Ok(id)
                })
            }
            Message::RemoveLabel(label) => {
                let Some(id) = self.preview.as_ref().map(|p| p.article.id) else { return Task::none() };
                self.label_change(move |s| s.untag_article(id, label).map(|_| id))
            }
            Message::DecideLabel(label, status) => {
                let Some(id) = self.preview.as_ref().map(|p| p.article.id) else { return Task::none() };
                self.label_change(move |s| s.decide_label(id, label, status).map(|_| id))
            }
            Message::LabelsChanged(Ok(labels)) => {
                if let Some(p) = self.preview.as_mut() {
                    p.labels = labels;
                }
                // Adding a label may have created a new one for the label filter.
                self.load_feeds()
            }
            Message::SetCategory(choice) => {
                let Some(id) = self.preview.as_ref().map(|p| p.article.id) else { return Task::none() };
                let db = self.db.clone();
                Task::perform(
                    async move { db.call(move |s| set_category(s, id, choice)).await },
                    Message::CategoryChanged,
                )
            }
            Message::CategoryChanged(Ok(id)) => {
                let current = self.preview.as_ref().is_some_and(|p| p.article.id == id);
                let reload = if current { self.load_preview(id, false) } else { Task::none() };
                Task::batch([reload, self.load_categories(), self.load_list()])
            }
            Message::EditFeed(id) => {
                self.feeds_open = true;
                self.confirm_unsubscribe = None;
                if let Some(f) = self.sidebar.feeds.iter().find(|f| f.id == id) {
                    self.feed_edit = Some(FeedEdit {
                        id,
                        title: f.title.clone(),
                        folder: f.folder_id,
                        new_folder: String::new(),
                        default_category: f.default_category_id,
                        group: f.category_group_id,
                        new_group: String::new(),
                    });
                }
                Task::none()
            }
            Message::FeedTitle(s) => {
                if let Some(e) = self.feed_edit.as_mut() {
                    e.title = s;
                }
                Task::none()
            }
            Message::FeedFolder(FolderChoice(folder, _)) => {
                if let Some(e) = self.feed_edit.as_mut() {
                    e.folder = folder;
                    e.new_folder.clear();
                }
                Task::none()
            }
            Message::NewFolder(s) => {
                if let Some(e) = self.feed_edit.as_mut() {
                    e.new_folder = s;
                }
                Task::none()
            }
            Message::FeedDefaultCategory(CategoryChoice(category, _)) => {
                if let Some(e) = self.feed_edit.as_mut() {
                    e.default_category = category;
                }
                Task::none()
            }
            Message::FeedGroup(GroupChoice(group, _)) => {
                if let Some(e) = self.feed_edit.as_mut() {
                    e.group = group;
                    e.new_group.clear();
                }
                Task::none()
            }
            Message::NewGroup(s) => {
                if let Some(e) = self.feed_edit.as_mut() {
                    e.new_group = s;
                }
                Task::none()
            }
            Message::CancelEditFeed => {
                self.feed_edit = None;
                Task::none()
            }
            Message::SaveFeed => {
                let Some(edit) = self.feed_edit.take() else { return Task::none() };
                let db = self.db.clone();
                Task::perform(async move { db.call(move |s| save_feed_edit(s, edit)).await }, Message::FeedSaved)
            }
            Message::FeedSaved(Ok(())) => {
                // The feed's default or group can change any list row and the open
                // article's category.
                let reload = match self.preview.as_ref().map(|p| p.article.id) {
                    Some(id) => self.load_preview(id, false),
                    None => Task::none(),
                };
                Task::batch([self.load_sidebar(), self.load_list(), reload])
            }
            Message::Key(key, modifiers) => self.on_key(key, modifiers),
            Message::BodyMenu => {
                self.close_overlays();
                self.body_menu = Some(*POINTER.lock().unwrap_or_else(|e| e.into_inner()));
                Task::none()
            }
            Message::CopySelection => match self.body_editor.selection() {
                Some(selected) => iced::clipboard::write(selected),
                None => Task::none(),
            },
            Message::BodyAction(action) => {
                if !action.is_edit() {
                    self.body_editor.perform(action);
                }
                Task::none()
            }
            Message::DismissStatus => {
                self.status = None;
                self.status_error = false;
                self.status_review = None;
                Task::none()
            }
            Message::CheckForUpdate => Task::perform(
                crate::update_check::run(self.db.clone(), juttusihti_fetch::update::LATEST_RELEASE_API),
                Message::UpdateChecked,
            ),
            Message::UpdateChecked(notice) => {
                self.update_notice = notice;
                Task::none()
            }
            Message::OpenUpdate => {
                if let Some(n) = &self.update_notice
                    && let Err(e) = open::that_detached(&n.url)
                {
                    self.show_error(format!("Could not open browser: {e}"));
                }
                Task::none()
            }
            Message::OpenLink(url) => {
                if let Err(e) = open::that_detached(url) {
                    self.show_error(format!("Could not open browser: {e}"));
                }
                Task::none()
            }
            Message::DismissUpdate => match self.update_notice.take() {
                Some(n) => {
                    Task::perform(crate::update_check::dismiss(self.db.clone(), n.version), Message::UpdateDismissed)
                }
                None => Task::none(),
            },
            Message::UpdateDismissed(Ok(())) => Task::none(),
            Message::SidebarLoaded(Err(e))
            | Message::UpdateDismissed(Err(e))
            | Message::ListLoaded(_, Err(e))
            | Message::PreviewLoaded(Err(e))
            | Message::StateChanged(Err(e))
            | Message::FeedAdded(Err(e))
            | Message::Imported(Err(e))
            | Message::Exported(Err(e))
            | Message::RetentionApplied(Err(e))
            | Message::PlacesPruned(Err(e))
            | Message::LabelsChanged(Err(e))
            | Message::CategoryChanged(Err(e))
            | Message::FeedSaved(Err(e)) => {
                tracing::warn!(error = %e, "operation failed");
                self.show_error(e);
                Task::none()
            }
        }
    }

    fn load_preview(&self, id: ArticleId, mark_read: bool) -> Task<Message> {
        Task::perform(load_preview(self.db.clone(), self.data_dir.clone(), id, mark_read), Message::PreviewLoaded)
    }

    /// Whether "Read full article" can start for `p`: no other fetch runs, it
    /// has not been fetched, and its link is http(s).
    fn can_fetch(&self, p: &Preview) -> bool {
        self.fetching.is_none()
            && matches!(p.full, FullState::Idle | FullState::Failed(_))
            && full_article::check_url(p.article.url.as_deref()).is_ok()
    }

    /// Shows why a fetch failed: under the button when that article is open,
    /// otherwise in the status bar.
    fn fetch_failed(&mut self, id: ArticleId, note: String) {
        match self.preview.as_mut() {
            Some(p) if p.article.id == id => p.full = FullState::Failed(note),
            _ => self.show_error(note),
        }
    }

    fn on_key(&mut self, key: Key, modifiers: keyboard::Modifiers) -> Task<Message> {
        if modifiers.command() {
            return match key.as_ref() {
                Key::Character("f") => self.update(Message::FocusSearch),
                Key::Character("r") => self.update(Message::RefreshAll),
                _ => Task::none(),
            };
        }
        match key.as_ref() {
            Key::Character("j") | Key::Named(keyboard::key::Named::ArrowDown) => self.open_relative(1),
            Key::Character("k") | Key::Named(keyboard::key::Named::ArrowUp) => self.open_relative(-1),
            Key::Character("s") => self.update(Message::ToggleSaved),
            Key::Character("m") => self.update(Message::ToggleRead),
            // Only where the reading pane with its button is on screen.
            Key::Character("a") if self.screen == Screen::Reader => self.update(Message::FetchFullArticle),
            Key::Character("o") | Key::Named(keyboard::key::Named::Enter) => self.update(Message::OpenInBrowser),
            Key::Character("/") => self.update(Message::FocusSearch),
            Key::Character("n") => self.update(Message::NextPage),
            Key::Character("p") => self.update(Message::PrevPage),
            Key::Character("c") if self.screen == Screen::Reader => {
                self.update(Message::Categories(category_sidebar::Msg::Toggle))
            }
            Key::Named(keyboard::key::Named::Escape) => {
                let close = self.update(Message::CloseOverlays);
                if self.screen == Screen::Map && self.map.has_selection() {
                    return close.chain(self.update(Message::Map(crate::map_view::Msg::Deselect)));
                }
                if self.screen == Screen::Timeline && self.timeline.has_selection() {
                    return close.chain(self.update(Message::Timeline(crate::timeline_view::Msg::Deselect)));
                }
                close
            }
            Key::Named(keyboard::key::Named::F1) => self.update(Message::ShowScreen(Screen::Help)),
            _ => Task::none(),
        }
    }

    // ---- view ----------------------------------------------------------

    pub fn view(&self) -> Element<'_, Message> {
        responsive(move |size| self.view_sized(size)).into()
    }

    /// The whole window; `size` places the ⋯ menu at the right edge of the article list.
    fn view_sized(&self, size: Size) -> Element<'_, Message> {
        // The categories sidebar (and its 1px rule) sits between the rail and the list in the reader.
        let sidebar = self.screen == Screen::Reader && self.categories.open;
        let side = if sidebar { category_sidebar::WIDTH + 1.0 } else { 0.0 };
        // The list takes 2 of 5 parts (a 2:3 split with the reading pane) of what is left
        // after the rail (`rail::WIDTH`), the sidebar and the two 1px vertical rules (rail | list | pane).
        let list_width = ((size.width - rail::WIDTH - side - 2.0) * 2.0 / 5.0).floor().max(0.0);
        let main: Element<'_, Message> = match self.screen {
            Screen::Reader => {
                let mut reader = row![].height(Fill);
                if sidebar {
                    reader = reader
                        .push(self.categories.view(self.category).map(Message::Categories))
                        .push(rule::vertical(1));
                }
                reader
                    .push(container(self.view_list()).width(list_width))
                    .push(rule::vertical(1))
                    .push(container(responsive(move |pane| self.view_preview(pane))).width(Fill))
                    .into()
            }
            Screen::Reports => self.reports.view().map(Message::Reports),
            Screen::Research => self.research.view().map(Message::Research),
            Screen::Labels => self.labels.view().map(Message::Labels),
            Screen::Organise => self.organise.view().map(Message::Organise),
            Screen::Review => self.review.view().map(Message::Review),
            Screen::Stories => self.stories.view().map(Message::Stories),
            Screen::Timeline => self.timeline.view().map(Message::Timeline),
            Screen::Map => self.map.view().map(Message::Map),
            Screen::Providers => self.providers.view().map(Message::Providers),
            Screen::Settings => self.settings.view().map(Message::Settings),
            Screen::Help => crate::help::view(),
        };
        let body = row![rail::view(self.place, self.screen), rule::vertical(1), main].height(Fill);
        let mut layout = column![self.view_top_bar(), rule::horizontal(1), body];
        if let Some(status) = &self.status {
            let message = text(status).size(SIZE_SMALL).width(Fill);
            let message = if self.status_error { message.style(style::danger) } else { message };
            let mut line = row![message].spacing(SPACE[1]).align_y(Center);
            if let Some(id) = self.status_review {
                line = line.push(style::quiet_button(
                    None,
                    "Check AI findings",
                    style::quiet,
                    Some(Message::Quick(crate::quick::Msg::Review(id))),
                ));
            }
            line = line.push(
                button(icon(Icon::Close).size(SIZE_SMALL))
                    .padding(SPACE[0])
                    .style(style::icon)
                    .on_press(Message::DismissStatus),
            );
            // A rule above the status row separates it from the screen.
            let bar = container(line).padding([SPACE[0], SPACE[2]]).style(style::status);
            layout = layout.push(rule::horizontal(1)).push(bar);
        }
        // The menus and the AI popover open just under the list header.
        let below_header = TOP_BAR_HEIGHT + 1.0 + LIST_HEADER_HEIGHT;
        if self.feeds_open && self.screen == Screen::Reader && self.place == Place::News {
            // Under the dropdown button at the left of the list header.
            let anchor = Point::new(rail::WIDTH + 1.0 + side + LIST_HEADER_PAD, below_header);
            let panel = feeds_menu::panel(
                &self.sidebar,
                self.categories.tree(),
                self.scope,
                &self.add_feed,
                self.feed_edit.as_ref(),
                self.confirm_unsubscribe,
                self.fetcher.is_some(),
                feeds_menu::list_max_height(
                    size.height - below_header - if self.status.is_some() { STATUS_BAR_HEIGHT } else { 0.0 },
                    self.feed_edit.is_some(),
                    self.confirm_unsubscribe.is_some(),
                ),
            );
            return style::overlay(layout, panel, anchor, Message::CloseOverlays);
        }
        if self.list_menu_open && self.screen == Screen::Reader {
            // Right-aligned under the ⋯ button at the right of the list header.
            let left = rail::WIDTH + 1.0 + side;
            let x = (left + list_width - LIST_HEADER_PAD - LIST_MENU_WIDTH).max(left);
            return style::overlay(layout, self.view_list_menu(), Point::new(x, below_header), Message::CloseOverlays);
        }
        if let Some(at) = self.body_menu.filter(|_| self.screen == Screen::Reader) {
            let x = at.x.min(size.width - BODY_MENU_WIDTH).max(0.0);
            let y = at.y.min(size.height - 90.0).max(0.0);
            return style::overlay(layout, self.view_body_menu(), Point::new(x, y), Message::CloseOverlays);
        }
        if self.quick.open && self.screen == Screen::Reader {
            // Right-aligned under the ✨ button, like the ⋯ menu.
            let left = rail::WIDTH + 1.0 + side;
            let x = (left + list_width - LIST_HEADER_PAD - crate::quick::WIDTH).max(left);
            let panel = self.quick.view().map(Message::Quick);
            return style::overlay(layout, panel, Point::new(x, below_header), Message::CloseOverlays);
        }
        if matches!(self.screen, Screen::Organise | Screen::Reader) {
            // The dragged row's chip follows the pointer (window coordinates). The stack stays
            // while no drag runs so the screen's widget state survives the drag starting.
            let dragged = if self.screen == Screen::Organise { self.organise.ghost() } else { self.categories.ghost() };
            let ghost: Element<'_, Message> = match dragged {
                Some((label, at)) => pin(crate::drag::ghost(label)).position(at + Vector::new(12.0, 8.0)).into(),
                None => Space::new().into(),
            };
            return stack![layout, ghost].into();
        }
        layout.into()
    }

    fn view_top_bar(&self) -> Element<'_, Message> {
        let brand = text("Juttusihti").size(SIZE_TITLE).font(Font { weight: font::Weight::Bold, ..Font::DEFAULT });
        let placeholder = if self.search_terms.is_empty() { "Search news…" } else { "Add search word… (Enter)" };
        let search = text_input(placeholder, &self.search)
            .style(style::text_input)
            .id(SEARCH_ID)
            .on_input(Message::SearchInput)
            .on_submit(Message::SearchSubmit)
            .size(SIZE_BODY)
            .padding(SPACE[1])
            .width(Fill);
        // The applied search, one chip per term, each with its own ×.
        let terms = (!self.search_terms.is_empty()).then(|| {
            let chips = row(self.search_terms.iter().enumerate().map(|(i, term)| {
                let chip = row![
                    text(term.as_str()).size(SIZE_SMALL),
                    style::icon_button(Icon::Close, "Remove", SIZE_SMALL, Some(Message::RemoveSearchTerm(i))),
                ]
                .spacing(SPACE[0])
                .align_y(Center);
                container(chip).padding([2.0, SPACE[1]]).style(style::chip).into()
            }))
            .spacing(SPACE[1])
            .align_y(Center);
            container(scrollable(chips).direction(scrollable::Direction::Horizontal(
                scrollable::Scrollbar::new().width(2.0).scroller_width(2.0),
            )))
            .max_width(SEARCH_CHIPS_MAX_WIDTH)
        });
        let help = tooltip(
            icon(Icon::Help).style(style::faint),
            style::tip("Search: words, \"phrases\", OR, -exclude, prefix*, title:…"),
            tooltip::Position::Bottom,
        );
        let label_filter = (!self.sidebar.labels.is_empty()).then(|| {
            let any = LabelChoice(None, "Any label".into());
            let mut choices = vec![any.clone()];
            choices.extend(self.sidebar.labels.iter().map(|l| LabelChoice(Some(l.id), l.name.clone())));
            let selected = choices.iter().find(|c| c.0 == self.label_filter).cloned().unwrap_or(any);
            pick_list(choices, Some(selected), Message::FilterLabel)
                .style(style::pick_list)
                .menu_style(style::menu)
                .text_size(SIZE_BODY)
                .padding(SPACE[1])
                .width(LABEL_FILTER_WIDTH)
        });
        let fixed_list = self.fixed_list.as_ref().map(|list| {
            let chip = row![
                text(feeds_menu::shorten(&list.chip(), 40)).size(SIZE_SMALL),
                style::icon_button(Icon::Close, "Remove", SIZE_SMALL, Some(Message::ClearFixedList)),
            ]
            .spacing(SPACE[0])
            .align_y(Center);
            container(chip).padding([2.0, SPACE[1]]).style(style::chip)
        });
        // Clear clears the search, the label and the fixed list; the category stays picked in the sidebar.
        let clear = (!self.search_terms.is_empty() || self.label_filter.is_some() || self.fixed_list.is_some())
            .then(|| style::quiet_button(None, "Clear", style::quiet, Some(Message::ClearSearch)));
        let refresh_tip =
            if self.refreshing > 0 { format!("Refreshing {}", self.refreshing) } else { "Refresh all feeds".into() };
        let refresh = tooltip(
            button(icon(Icon::Refresh))
                .padding(SPACE[1])
                .style(style::icon)
                .on_press_maybe((self.refreshing == 0 && self.fetcher.is_some()).then_some(Message::RefreshAll)),
            style::tip(refresh_tip),
            tooltip::Position::Bottom,
        );
        // A newer release: a quiet pill that opens its release page, with its own ✕.
        let update = self.update_notice.as_ref().map(|n| {
            let pill = row![
                button(text(format!("Update {} available", n.version)).size(SIZE_SMALL))
                    .padding([0.0, 2.0])
                    .style(style::icon_active)
                    .on_press(Message::OpenUpdate),
                style::icon_button(
                    Icon::Close,
                    "Hide until the next version",
                    SIZE_SMALL,
                    Some(Message::DismissUpdate)
                ),
            ]
            .spacing(SPACE[0])
            .align_y(Center);
            tooltip(
                container(pill).padding([2.0, SPACE[1]]).style(style::chip),
                style::tip("Open the release notes and downloads"),
                tooltip::Position::Bottom,
            )
        });
        let settings = tooltip(
            button(icon(Icon::Settings))
                .padding(SPACE[1])
                .style(style::icon)
                .on_press(Message::ShowScreen(Screen::Settings)),
            style::tip("Settings"),
            tooltip::Position::Bottom,
        );
        container(
            row![brand]
                .push(terms)
                .push(search)
                .push(help)
                .push(label_filter)
                .push(fixed_list)
                .push(clear)
                .push(update)
                .push(refresh)
                .push(settings)
                .spacing(SPACE[2])
                .align_y(iced::Center),
        )
        .padding([0.0, SPACE[2]])
        .center_y(TOP_BAR_HEIGHT)
        .into()
    }

    fn view_list(&self) -> Element<'_, Message> {
        let selected = self.preview.as_ref().map(|p| p.article.id);
        let mut list = column![].spacing(1).padding([SPACE[0], SPACE[1]]);
        for a in &self.listing.items {
            list = list.push(self.view_row(a, selected == Some(a.id)));
        }
        if self.listing.items.is_empty() {
            if self.place == Place::News && self.sidebar.feeds.is_empty() && !self.is_filtered() {
                list = list.push(
                    column![
                        text("No feeds yet.").size(SIZE_BODY).style(style::muted),
                        style::main_button("Add a site or feed", Some(Message::ToggleFeedsMenu)),
                    ]
                    .spacing(SPACE[2])
                    .padding(SPACE[3]),
                );
            } else {
                let msg = if self.is_filtered() { "No matches." } else { "No articles." };
                list = list.push(container(text(msg).size(SIZE_BODY).style(style::muted)).padding(SPACE[3]));
            }
        }

        let mut header = row![].spacing(SPACE[1]).align_y(Center);
        // Hidden sidebar: » brings it back, and the picked category is named here.
        if !self.categories.open {
            header = header.push(tooltip(
                button(text("»").size(SIZE_BODY))
                    .padding([0.0, SPACE[1]])
                    .style(style::icon)
                    .on_press(Message::Categories(category_sidebar::Msg::Toggle)),
                style::tip("Show categories (c)"),
                tooltip::Position::Bottom,
            ));
            if let Some(name) = self.categories.name(self.category) {
                header = header.push(text(name).size(SIZE_BODY).font(SEMIBOLD));
            }
        }
        header = match self.place {
            Place::News => header
                .push(feeds_menu::button(self.scope_label(), self.scope_unread(), self.feeds_open))
                .push(style::segmented([(false, "All"), (true, "Unread")], self.unread_only, Message::SetUnreadOnly)),
            Place::Saved => {
                header.push(container(text("Saved").size(SIZE_BODY).font(SEMIBOLD)).padding([0.0, SPACE[1]]))
            }
        };
        let more = header_icon(Icon::More, "More", self.list_menu_open, Message::ToggleListMenu);
        header = header.push(Space::new().width(Fill)).push(self.view_quick_button()).push(more);
        column![container(header).padding([0.0, LIST_HEADER_PAD]).center_y(LIST_HEADER_HEIGHT)]
            .push(rule::horizontal(1))
            .push(scrollable(list).id(LIST_ID).height(Fill))
            .push(rule::horizontal(1))
            .push(self.view_list_footer())
            .into()
    }

    /// The ✨ button; while an AI run goes on it also shows the run's progress.
    fn view_quick_button(&self) -> Element<'_, Message> {
        let mut content = row![icon(Icon::Sparkles)].spacing(SPACE[0]).align_y(Center);
        if let Some(badge) = self.quick.badge() {
            content = content.push(text(badge).size(SIZE_SMALL).style(style::accent));
        } else if self.quick.is_running() {
            // Running, but the first stage has not said how many requests it makes yet.
            let dot = Space::new().width(UNREAD_DOT).height(UNREAD_DOT);
            content = content.push(container(dot).style(style::unread_dot));
        }
        let tip = if self.quick.is_running() { "AI run in progress" } else { "AI for this list" };
        tooltip(
            button(content)
                .padding(SPACE[0] + 2.0)
                .style(if self.quick.open { style::row_selected } else { style::icon })
                .on_press(Message::OpenQuick),
            style::tip(tip),
            tooltip::Position::Bottom,
        )
        .into()
    }

    /// One article: unread dot, headline, "Source · time" and the search snippet.
    fn view_row<'a>(&'a self, a: &'a ArticleSummary, selected: bool) -> Element<'a, Message> {
        let rewritten = self.ai_headlines.then(|| self.listing.headlines.get(&a.id)).flatten();
        let font = if a.is_read { Font::DEFAULT } else { SEMIBOLD };
        let mut title = row![].spacing(SPACE[0] + 2.0);
        if rewritten.is_some() {
            title = title.push(tooltip(
                container(icon(Icon::Sparkles).size(SIZE_SMALL).style(style::faint))
                    .padding(Padding::ZERO.top(SPARKLE_DROP)),
                style::tip("AI-rewritten headline"),
                tooltip::Position::Top,
            ));
        }
        title = title.push(text(rewritten.unwrap_or(&a.title)).size(SIZE_BODY).font(font));

        let mut meta = row![].spacing(SPACE[0] + 2.0).align_y(Center);
        if self.listing.flagged.contains(&a.id) {
            meta = meta.push(tooltip(
                text("!").size(SIZE_SMALL).font(SEMIBOLD).style(style::danger),
                style::tip("Fact check found contradicted or misleading claims"),
                tooltip::Position::Top,
            ));
        }
        meta = meta.push(
            text(format!("{} · {}", a.feed_title, format::list_date(a.effective_at)))
                .size(SIZE_SMALL)
                .style(style::faint),
        );
        if a.is_saved {
            meta = meta.push(icon(Icon::Star).size(SIZE_SMALL).style(style::accent));
        }
        let mut entry = column![title, meta].spacing(2).width(Fill);
        if let Some(snippet) = &a.snippet {
            let spans: Vec<_> = format::snippet_segments(snippet)
                .into_iter()
                .map(|(t, hl)| {
                    let s: iced::widget::text::Span<'_, ()> = span(t);
                    if hl { s.font(SEMIBOLD).underline(true) } else { s }
                })
                .collect();
            entry = entry.push(rich_text(spans).size(SIZE_SMALL).style(style::muted));
        }

        // Unread dot, centred on the first headline line.
        let dot: Element<'_, Message> = if a.is_read {
            Space::new().width(UNREAD_DOT).into()
        } else {
            container(Space::new().width(UNREAD_DOT).height(UNREAD_DOT)).style(style::unread_dot).into()
        };
        let dot = container(dot).padding(Padding::ZERO.top((HEADLINE_LINE - UNREAD_DOT) / 2.0));
        let row_button = button(row![dot, entry].spacing(SPACE[1]))
            .width(Fill)
            .padding([SPACE[1], SPACE[2]])
            .style(if selected { style::row_selected } else { style::row })
            .on_press(Message::Open(a.id));
        if selected {
            let edge = container(Space::new().width(2).height(Fill)).style(style::accent_edge);
            stack![row_button, edge].width(Fill).into()
        } else {
            row_button.into()
        }
    }

    /// Range, page arrows and notes about the search under the list.
    fn view_list_footer(&self) -> Element<'_, Message> {
        let first = self.page.offset + 1;
        let last = u64::from(self.page.offset) + self.listing.items.len() as u64;
        let range = if self.listing.total == 0 {
            "0".to_string()
        } else {
            let plus = if self.listing.total_is_exact { "" } else { "+" };
            format!("{first}–{last} of {}{plus}", self.listing.total)
        };
        let has_next = u64::from(self.page.offset + self.page.limit) < self.listing.total;
        let page_button = |i: Icon, tip: &'static str, target: Option<Message>| {
            tooltip(
                button(icon(i).size(SIZE_BODY)).padding(SPACE[0]).style(style::icon).on_press_maybe(target),
                style::tip(tip),
                tooltip::Position::Top,
            )
        };
        let mut footer = column![].spacing(SPACE[0]);
        if self.listing.ranked_window {
            footer = footer.push(
                text("Very many matches: ranked among the 10,000 newest. Add words or filters to narrow.")
                    .size(SIZE_SMALL)
                    .style(style::faint),
            );
        }
        if let Some(interp) = &self.listing.interpreted {
            footer = footer.push(text(format!("Query: {interp}")).size(SIZE_SMALL).style(style::faint));
        }
        footer = footer.push(
            row![
                text(range).size(SIZE_SMALL).style(style::faint).width(Fill),
                page_button(
                    Icon::ChevronLeft,
                    "Previous page (p)",
                    (self.page.offset > 0).then_some(Message::PrevPage)
                ),
                page_button(Icon::ChevronRight, "Next page (n)", has_next.then_some(Message::NextPage)),
            ]
            .spacing(SPACE[0])
            .align_y(Center),
        );
        container(footer).padding([SPACE[0], LIST_HEADER_PAD]).into()
    }

    /// The ⋯ menu: list-wide actions and, for a single feed, edit and unsubscribe.
    fn view_list_menu(&self) -> Element<'_, Message> {
        let pick = |target: Message| Message::MenuPick(Box::new(target));
        let item = |label: String, target: Message| -> Element<'_, Message> {
            button(text(label).size(SIZE_BODY))
                .width(Fill)
                .padding([SPACE[0] + 2.0, SPACE[1]])
                .style(style::row)
                .on_press(pick(target))
                .into()
        };
        let dismissed = if self.hide_dismissed { "Show dismissed" } else { "Hide dismissed" };
        let mut menu = column![
            item("Mark all read".into(), Message::MarkAllRead),
            item(dismissed.into(), Message::ToggleHideDismissed),
        ]
        .spacing(2);
        // Only offered when this page has rewrites to switch between.
        let rewritten = self.listing.headlines.len();
        if rewritten > 0 {
            let label = if self.ai_headlines {
                format!("Show original headlines ({rewritten} rewritten)")
            } else {
                format!("Show AI headlines ({rewritten})")
            };
            menu = menu.push(item(label, Message::ToggleAiHeadlines));
        }
        if let (Place::News, Scope::Feed(id)) = (self.place, self.scope) {
            menu = menu.push(rule::horizontal(1)).push(item("Edit feed".into(), Message::EditFeed(id))).push(
                container(style::quiet_button(
                    None,
                    "Unsubscribe…",
                    style::quiet_danger,
                    Some(pick(Message::RemoveFeed(id))),
                ))
                .padding([SPACE[0], SPACE[1]]),
            );
        }
        container(menu).width(LIST_MENU_WIDTH).padding(SPACE[1]).style(style::popover).into()
    }

    fn label_change(
        &self,
        f: impl FnOnce(&mut juttusihti_core::store::Store) -> juttusihti_core::Result<ArticleId> + Send + 'static,
    ) -> Task<Message> {
        let db = self.db.clone();
        Task::perform(
            async move {
                db.call(move |s| -> juttusihti_core::Result<Vec<ArticleLabel>> {
                    let id = f(s)?;
                    s.article_labels(id)
                })
                .await
            },
            Message::LabelsChanged,
        )
    }

    /// The article title, or its AI rewrite with the original underneath
    /// and buttons to keep or reject the rewrite.
    fn view_headline<'a>(&'a self, p: &'a Preview) -> Element<'a, Message> {
        use juttusihti_core::Status;
        let original = &p.article.title;
        match &p.headline {
            Some(h) if self.ai_headlines && h.status != Status::Rejected => {
                let mut note = row![
                    icon(Icon::Sparkles).size(SIZE_SMALL).style(style::faint),
                    text("AI-rewritten headline").size(SIZE_SMALL).style(style::faint),
                    Space::new().width(SPACE[0]),
                ]
                .spacing(SPACE[0])
                .align_y(Center);
                if h.status == Status::Suggested {
                    let keep = Some(Message::DecideHeadline(Status::Confirmed));
                    note = note.push(style::quiet_button(None, "Keep", style::quiet, keep));
                }
                let reject = Some(Message::DecideHeadline(Status::Rejected));
                note = note.push(style::quiet_button(None, "Use original", style::quiet, reject));
                column![
                    text(&h.headline).size(SIZE_ARTICLE_TITLE).font(SEMIBOLD),
                    text(format!("Original: {original}")).size(SIZE_SMALL).style(style::muted),
                    note,
                ]
                .spacing(SPACE[1])
                .into()
            }
            _ => text(original).size(SIZE_ARTICLE_TITLE).font(SEMIBOLD).into(),
        }
    }

    /// The article body: selectable, read-only text, so it can be copied.
    fn view_body(&self, empty: bool) -> Element<'_, Message> {
        if empty {
            return text("This entry has no text in the feed. Open it in the browser to read it.")
                .size(SIZE_BODY)
                .line_height(1.6)
                .style(style::body)
                .into();
        }
        let editor = text_editor(&self.body_editor)
            .on_action(Message::BodyAction)
            .key_binding(body_key_binding)
            .size(SIZE_BODY)
            .line_height(1.6)
            .height(iced::Shrink)
            .padding(0)
            .style(style::reader_text);
        iced::widget::mouse_area(editor).on_right_press(Message::BodyMenu).into()
    }

    /// The article body's right-click menu.
    fn view_body_menu(&self) -> Element<'_, Message> {
        let item = |label: &'static str, target: Option<Message>| -> Element<'_, Message> {
            button(text(label).size(SIZE_BODY))
                .width(Fill)
                .padding([SPACE[0] + 2.0, SPACE[1]])
                .style(style::row)
                .on_press_maybe(target.map(|t| Message::MenuPick(Box::new(t))))
                .into()
        };
        let copy = self.body_editor.selection().is_some().then_some(Message::CopySelection);
        let all = Message::BodyAction(text_editor::Action::SelectAll);
        container(column![item("Copy", copy), item("Select all", Some(all))].spacing(2))
            .padding(SPACE[0])
            .width(BODY_MENU_WIDTH)
            .style(style::popover)
            .into()
    }

    /// The reading pane; `pane` is its size, which sets the picture's height.
    fn view_preview(&self, pane: Size) -> Element<'_, Message> {
        let Some(p) = &self.preview else {
            return container(
                column![
                    text("Select an article").size(SIZE_BODY).style(style::faint),
                    text("j/k move · s save · m read/unread · o open · / search").size(SIZE_SMALL).style(style::faint),
                ]
                .spacing(SPACE[1])
                .align_x(Center),
            )
            .center(Fill)
            .into();
        };
        let a = &p.article;
        let mut meta = format!("{} · {}", p.feed_title, format::full_date(a.effective_at));
        if a.published_at.is_none() {
            meta.push_str(" (date fetched; feed gave no date)");
        }
        if let Some(author) = &a.author {
            meta.push_str(&format!(" · {author}"));
        }
        let save = if a.is_saved {
            style::quiet_button(Some(Icon::Star), "Saved", style::quiet_active, Some(Message::ToggleSaved))
        } else {
            style::quiet_button(Some(Icon::Star), "Save", style::quiet, Some(Message::ToggleSaved))
        };
        let open = a.url.as_ref().map(|_| Message::OpenInBrowser);
        let read = if a.is_read { "Mark unread" } else { "Mark read" };
        let fetch = self.can_fetch(p).then_some(Message::FetchFullArticle);
        let full = match &p.full {
            FullState::Busy => style::quiet_button(None, "Fetching…", style::quiet, None),
            FullState::Fetched => style::quiet_button(Some(Icon::Check), "Fetched", style::quiet_active, None),
            FullState::Idle | FullState::Failed(_) => {
                style::quiet_button(None, "Read full article", style::quiet, fetch)
            }
        };
        let check = self.fact_check.action_button(a.id, p.can_check(), p.fact_check.is_some()).map(Message::FactCheck);
        let actions = row![
            save,
            style::quiet_button(Some(Icon::External), "Open in browser", style::quiet, open),
            full,
            check,
            style::quiet_button(None, read, style::quiet, Some(Message::ToggleRead)),
            tooltip(
                style::quiet_button(Some(Icon::Connections), "Connections", style::quiet, Some(Message::MapArticle)),
                style::tip("Relationship map around this article"),
                tooltip::Position::Bottom,
            ),
        ]
        .spacing(SPACE[1])
        .wrap();

        let mut labels = row![].spacing(SPACE[1]).align_y(Center);
        for l in &p.labels {
            let marker = match l.status {
                juttusihti_core::Status::Confirmed => "",
                juttusihti_core::Status::Suggested => " (AI suggestion)",
                juttusihti_core::Status::Rejected => continue,
            };
            let id = l.label.id;
            let chip_button =
                |i: Icon, tip: &'static str, target: Message| style::icon_button(i, tip, SIZE_SMALL, Some(target));
            let mut chip =
                row![text(format!("{}{marker}", l.label.name)).size(SIZE_SMALL)].spacing(SPACE[0]).align_y(Center);
            if l.status == juttusihti_core::Status::Suggested {
                chip = chip
                    .push(chip_button(
                        Icon::Check,
                        "Accept label",
                        Message::DecideLabel(id, juttusihti_core::Status::Confirmed),
                    ))
                    .push(chip_button(
                        Icon::Close,
                        "Reject label",
                        Message::DecideLabel(id, juttusihti_core::Status::Rejected),
                    ));
            } else {
                chip = chip.push(chip_button(Icon::Close, "Remove label", Message::RemoveLabel(id)));
            }
            labels = labels.push(container(chip).padding([2.0, SPACE[1]]).style(style::chip));
        }
        labels = labels.push(
            text_input("+ label", &self.label_input)
                .style(style::text_input)
                .on_input(Message::LabelInput)
                .on_submit(Message::AddLabel)
                .size(SIZE_SMALL)
                .padding([SPACE[0], SPACE[1]])
                .width(140),
        );
        let mut head = column![
            column![text(meta).size(SIZE_SMALL).style(style::muted), self.view_headline(p)].spacing(SPACE[1]),
            actions,
        ]
        .spacing(SPACE[4]);
        if let FullState::Failed(note) = &p.full {
            head = head.push(text(note).size(SIZE_SMALL).style(style::danger));
        }
        let mut rest = column![].spacing(SPACE[4]);
        if let Some(panel) = self.fact_check.view_panel(a.id) {
            rest = rest.push(panel.map(Message::FactCheck));
        }
        if let Some(fc) = &p.fact_check {
            let collapsed = self.fact_check.card_collapsed(a.id);
            rest = rest.push(crate::fact_check::view_card(fc, collapsed).map(Message::FactCheck));
        }
        let rest = rest
            .push(self.view_body(p.body.is_empty()))
            .push(rule::horizontal(1))
            .push(crate::article_category::view(&p.all_categories, &p.category, Message::SetCategory))
            .push(column![text("Labels").size(SIZE_SMALL).style(style::faint), labels.wrap()].spacing(SPACE[1]));
        let width = READ_WIDTH + 2.0 * SPACE[4];
        let picture = p.picture.as_ref().filter(|_| self.settings.values.fulltext_pictures);
        let content: Element<'_, Message> = match picture {
            None => column![head, rest].spacing(SPACE[4]).padding(SPACE[4]).max_width(width).into(),
            Some(handle) => {
                // The picture fills the pane's width; the strip's height scales
                // with the pane, and the part of the picture that does not fit
                // is cropped around its upper third, where faces usually are.
                let (pic_w, pic_h) = match handle {
                    iced::widget::image::Handle::Rgba { width, height, .. } => (*width, *height),
                    _ => (0, 0),
                };
                let layout = hero_layout(pane, pic_w, pic_h);
                let HeroLayout { strip, crop } = layout;
                let pic_height = layout.picture_height();
                // The text sets the hero's height (at least the picture's), and the
                // picture and its fade sit under it.
                let text_over = row![
                    Space::new().width(0).height(strip),
                    container(head)
                        .padding(Padding {
                            top: strip - HERO_TEXT_OVERLAP.min(strip / 2.0),
                            right: SPACE[4],
                            bottom: 0.0,
                            left: SPACE[4],
                        })
                        .max_width(width),
                ];
                let mut picture =
                    iced::widget::image(handle.clone()).content_fit(ContentFit::Cover).width(Fill).height(pic_height);
                if let Some(crop) = crop {
                    picture = picture.crop(crop);
                }
                let hero = stack![]
                    .push(text_over)
                    .push_under(container(Space::new()).width(Fill).height(strip).style(style::hero_fade))
                    // The CPU renderer (tiny-skia) ignores an image's own clip
                    // bounds, so the cropped picture would spill below the hero.
                    // A clipping stack draws it in a layer cut to the hero instead.
                    .push_under(
                        stack![Space::new().width(Fill).height(pic_height), picture].height(pic_height).clip(true),
                    )
                    .width(Fill);
                column![hero, container(rest).padding(SPACE[4]).max_width(width)].spacing(0).into()
            }
        };
        scrollable(content).height(Fill).into()
    }
}

/// Keys the article body handles itself: only copying and selecting all.
/// Every other key is left to the app, so j/k, s, m and the rest keep working
/// while the body has focus.
fn body_key_binding(key: text_editor::KeyPress) -> Option<text_editor::Binding<Message>> {
    match key.key.as_ref() {
        Key::Character("c") if key.modifiers.command() => Some(text_editor::Binding::Copy),
        Key::Character("a") if key.modifiers.command() => Some(text_editor::Binding::SelectAll),
        Key::Named(keyboard::key::Named::Escape) => Some(text_editor::Binding::Unfocus),
        _ => None,
    }
}

/// An icon button in the list header; `open` shows its panel is up.
fn header_icon<'a>(i: Icon, tip: &'a str, open: bool, target: Message) -> Element<'a, Message> {
    tooltip(
        button(icon(i))
            .padding(SPACE[0] + 2.0)
            .style(if open { style::row_selected } else { style::icon })
            .on_press(target),
        style::tip(tip),
        tooltip::Position::Bottom,
    )
    .into()
}

/// The articles "Mark all read" marks.
#[derive(Debug, Clone)]
enum ReadScope {
    /// Everything in the place and feed scope.
    List(ListFilter),
    /// Exactly the matches of a category or search query.
    Query(Box<SearchQuery>),
}

impl ReadScope {
    fn apply(self, s: &Store) -> juttusihti_core::Result<usize> {
        match self {
            ReadScope::List(filter) => s.mark_all_read(filter),
            ReadScope::Query(q) => s.mark_query_read(&q),
        }
    }
}

/// Scrolls the article list back to its top, where the newest articles are.
fn list_to_top<T>() -> Task<T> {
    operation::snap_to(LIST_ID, operation::RelativeOffset::START)
}

#[cfg(test)]
mod tests {
    use juttusihti_core::categories::{CategoryId, Favourite, GroupId};
    use juttusihti_core::store::Store;

    use super::*;
    use crate::category_sidebar::{
        self, Effect as SidebarEffect, Item as SidebarItem, Msg as SidebarMsg, Op as SidebarOp, Target as SidebarTarget,
    };
    use crate::drag::DragMsg;

    fn app_with_feed() -> (App, FeedId) {
        let store = Store::open_in_memory().unwrap();
        let feed = store
            .add_feed(&NewFeed {
                url: "https://example.com/feed.xml".into(),
                title: "Example".into(),
                ..Default::default()
            })
            .unwrap();
        let (app, _task) = App::boot(Db::new(store), PathBuf::from("test.db"));
        (app, feed)
    }

    impl App {
        fn db_has_feed(&self, id: FeedId) -> bool {
            self.db.shared().lock().unwrap().feeds().unwrap().iter().any(|f| f.id == id)
        }
    }

    #[test]
    fn unsubscribe_asks_first() {
        let (mut app, feed) = app_with_feed();
        let _ = app.update(Message::RemoveFeed(feed));
        assert_eq!(app.confirm_unsubscribe, Some(feed));
        assert!(app.db_has_feed(feed));
        let _ = app.update(Message::CancelUnsubscribe);
        assert_eq!(app.confirm_unsubscribe, None);
    }

    /// Loads the store's feeds into the sidebar, as a reload would.
    fn reload_feeds(app: &mut App) {
        let feeds = app.db.shared().lock().unwrap().feeds().unwrap();
        let _ = app.update(Message::SidebarLoaded(Ok(Sidebar { feeds, ..app.sidebar.clone() })));
    }

    /// Runs the save of a feed edit against the app's store, as the save task does.
    fn save_edit(app: &App, edit: FeedEdit) {
        save_feed_edit(&app.db.shared().lock().unwrap(), edit).unwrap();
    }

    #[test]
    fn saving_a_feed_sets_its_default_category_and_a_new_group() {
        let (mut app, feed) = app_with_feed();
        let sport = app.db.shared().lock().unwrap().create_category("Sport").unwrap();
        reload_feeds(&mut app);
        let _ = app.update(Message::EditFeed(feed));
        let _ = app.update(Message::FeedDefaultCategory(CategoryChoice(Some(sport), "Sport".into())));
        let _ = app.update(Message::NewGroup("Urheilu".into()));
        let edit = app.feed_edit.clone().unwrap();
        save_edit(&app, edit);
        let s = app.db.shared();
        let s = s.lock().unwrap();
        let f = s.feeds().unwrap().into_iter().find(|f| f.id == feed).unwrap();
        assert_eq!(f.default_category_id, Some(sport));
        let g = f.category_group_id.unwrap();
        let tree = s.category_tree().unwrap();
        assert_eq!(tree.groups.iter().find(|x| x.group.id == g).unwrap().group.name, "Urheilu");
    }

    #[test]
    fn a_failing_group_step_saves_nothing() {
        let (mut app, feed) = app_with_feed();
        let sport = app.db.shared().lock().unwrap().create_category("Sport").unwrap();
        reload_feeds(&mut app);
        let _ = app.update(Message::EditFeed(feed));
        let _ = app.update(Message::FeedDefaultCategory(CategoryChoice(Some(sport), "Sport".into())));
        let _ = app.update(Message::NewGroup("!!!".into()));
        let mut edit = app.feed_edit.clone().unwrap();
        edit.title = "Renamed".into();
        edit.new_folder = "Newfolder".into();
        assert!(save_feed_edit(&app.db.shared().lock().unwrap(), edit).is_err());
        let s = app.db.shared();
        let s = s.lock().unwrap();
        let f = s.feeds().unwrap().into_iter().find(|f| f.id == feed).unwrap();
        assert_eq!((f.title.as_str(), f.default_category_id, f.category_group_id), ("Example", None, None));
        assert!(s.folders().unwrap().is_empty());
    }

    #[test]
    fn saving_a_feed_reloads_the_list() {
        let (mut app, feed) = app_with_feed();
        let (sport, a) = {
            let shared = app.db.shared();
            let mut s = shared.lock().unwrap();
            let entry = juttusihti_core::NewArticle {
                guid: "g1".into(),
                url: Some("https://x.test/g1".into()),
                title: "g1".into(),
                summary: None,
                content: None,
                author: None,
                published_at: Some(1_790_812_800),
                terms: vec![],
            };
            s.ingest(feed, &[entry]).unwrap();
            let a = s.conn().query_row("SELECT id FROM articles", [], |r| r.get::<_, i64>(0)).unwrap();
            (s.create_category("Sport").unwrap(), a)
        };
        reload_feeds(&mut app);
        reload_categories(&mut app);
        select(&mut app, Selection::Uncategorized);
        assert_eq!(listed(&app), vec![a]);
        let _ = app.update(Message::EditFeed(feed));
        let _ = app.update(Message::FeedDefaultCategory(CategoryChoice(Some(sport), "Sport".into())));
        save_edit(&app, app.feed_edit.clone().unwrap());
        assert!(listed(&app).is_empty());
        // The save's follow-up reloads sidebar and list, and the open article when there is one.
        let expected = app.load_sidebar().units() + app.load_list().units();
        assert_eq!(app.update(Message::FeedSaved(Ok(()))).units(), expected);
        app.show_preview(a);
        assert_eq!(app.update(Message::FeedSaved(Ok(()))).units(), expected + app.load_preview(a, false).units());
    }

    #[test]
    fn a_new_group_wins_over_the_picked_one_and_none_clears_them() {
        let (mut app, feed) = app_with_feed();
        let (sport, picked) = {
            let s = app.db.shared();
            let s = s.lock().unwrap();
            (s.create_category("Sport").unwrap(), s.create_group("Picked").unwrap())
        };
        reload_feeds(&mut app);
        let _ = app.update(Message::EditFeed(feed));
        let _ = app.update(Message::FeedDefaultCategory(CategoryChoice(Some(sport), "Sport".into())));
        let _ = app.update(Message::FeedGroup(GroupChoice(Some(picked), "Picked".into())));
        let _ = app.update(Message::NewGroup("Typed".into()));
        save_edit(&app, app.feed_edit.clone().unwrap());
        let f =
            |app: &App| app.db.shared().lock().unwrap().feeds().unwrap().into_iter().find(|f| f.id == feed).unwrap();
        assert_ne!(f(&app).category_group_id, Some(picked));
        assert!(f(&app).category_group_id.is_some());
        // Picking a group clears the typed name; "No ..." clears both settings.
        reload_feeds(&mut app);
        let _ = app.update(Message::EditFeed(feed));
        let _ = app.update(Message::FeedGroup(GroupChoice(Some(picked), "Picked".into())));
        assert!(app.feed_edit.as_ref().unwrap().new_group.is_empty());
        let _ = app.update(Message::FeedGroup(GroupChoice(None, "No group".into())));
        let _ = app.update(Message::FeedDefaultCategory(CategoryChoice(None, "No default category".into())));
        save_edit(&app, app.feed_edit.clone().unwrap());
        assert_eq!((f(&app).default_category_id, f(&app).category_group_id), (None, None));
    }

    #[test]
    fn opening_the_edit_form_preselects_default_category_and_group() {
        let (mut app, feed) = app_with_feed();
        let (sport, g) = {
            let s = app.db.shared();
            let s = s.lock().unwrap();
            let sport = s.create_category("Sport").unwrap();
            let g = s.create_group("Urheilu").unwrap();
            s.set_feed_default_category(feed, Some(sport)).unwrap();
            s.set_feed_group(feed, Some(g)).unwrap();
            (sport, g)
        };
        reload_feeds(&mut app);
        reload_categories(&mut app);
        let _ = app.update(Message::EditFeed(feed));
        let e = app.feed_edit.as_ref().unwrap();
        assert_eq!((e.default_category, e.group), (Some(sport), Some(g)));
        app.feeds_open = true;
        let _ = app.view();
    }

    #[test]
    fn unsubscribing_current_feed_falls_back_to_all() {
        let (mut app, feed) = app_with_feed();
        let _ = app.update(Message::SetScope(Scope::Feed(feed)));
        let _ = app.update(Message::RemoveFeed(feed));
        let _ = app.update(Message::ConfirmUnsubscribe);
        assert_eq!(app.scope, Scope::All);
    }

    #[test]
    fn unread_toggle_is_news_only() {
        let (mut app, _) = app_with_feed();
        let _ = app.update(Message::GoPlace(Place::Saved));
        let _ = app.update(Message::SetUnreadOnly(true));
        assert!(!app.unread_only);
    }

    #[test]
    fn unread_segments_set_rather_than_toggle() {
        let (mut app, _) = app_with_feed();
        let _ = app.update(Message::SetUnreadOnly(true));
        let _ = app.update(Message::SetUnreadOnly(true));
        assert!(app.unread_only);
        let _ = app.update(Message::SetUnreadOnly(false));
        assert!(!app.unread_only);
    }

    #[test]
    fn list_menu_toggles_and_closes_on_escape() {
        let (mut app, _) = app_with_feed();
        let _ = app.update(Message::ToggleListMenu);
        assert!(app.list_menu_open);
        let _ = app.update(Message::ToggleListMenu);
        assert!(!app.list_menu_open);
        let _ = app.update(Message::ToggleListMenu);
        let _ = app.update(Message::Key(Key::Named(keyboard::key::Named::Escape), Default::default()));
        assert!(!app.list_menu_open);
    }

    #[test]
    fn f1_opens_help() {
        let (mut app, _) = app_with_feed();
        let _ = app.update(Message::Key(Key::Named(keyboard::key::Named::F1), Default::default()));
        assert_eq!(app.screen, Screen::Help);
        let _ = app.view();
    }

    #[test]
    fn changing_place_or_screen_closes_menus() {
        let (mut app, _) = app_with_feed();
        let _ = app.update(Message::ToggleFeedsMenu);
        let _ = app.update(Message::ShowScreen(Screen::Reports));
        assert!(!app.feeds_open);
        let _ = app.update(Message::ToggleListMenu);
        let _ = app.update(Message::GoPlace(Place::Saved));
        assert!(!app.list_menu_open);
    }

    #[test]
    fn ai_popover_is_one_of_the_overlays() {
        let (mut app, _) = app_with_feed();
        let _ = app.update(Message::ToggleListMenu);
        let _ = app.update(Message::OpenQuick);
        assert!(app.quick.open);
        assert!(!app.list_menu_open);
        let _ = app.update(Message::ToggleFeedsMenu);
        assert!(app.feeds_open);
        assert!(!app.quick.open);
        let _ = app.update(Message::OpenQuick);
        let _ = app.update(Message::Key(Key::Named(keyboard::key::Named::Escape), Default::default()));
        assert!(!app.quick.open);
        let _ = app.update(Message::OpenQuick);
        let _ = app.update(Message::OpenQuick);
        assert!(!app.quick.open);
    }

    /// The app with one label, "Sää", loaded into the sidebar as a reload would.
    fn app_with_label() -> (App, LabelId) {
        let (mut app, _) = app_with_feed();
        let id = app.db.shared().lock().unwrap().create_label("Sää").unwrap();
        let labels = app.db.shared().lock().unwrap().labels().unwrap();
        let _ = app.update(Message::SidebarLoaded(Ok(Sidebar { labels, ..app.sidebar.clone() })));
        (app, id)
    }

    #[test]
    fn label_filter_narrows_the_list() {
        let (mut app, label) = app_with_label();
        assert!(app.list_query().label_ids.is_empty());
        let _ = app.update(Message::FilterLabel(LabelChoice(Some(label), "Sää".into())));
        assert_eq!(app.list_query().label_ids, vec![label]);
        assert!(!app.list_query().include_suggested, "only confirmed labels");
        assert_eq!(app.quick_label(), "All feeds labelled “Sää”");
        let _ = app.update(Message::FilterLabel(LabelChoice(None, "Any label".into())));
        assert!(app.list_query().label_ids.is_empty());
    }

    #[test]
    fn clear_also_clears_the_label_filter() {
        let (mut app, label) = app_with_label();
        let _ = app.update(Message::FilterLabel(LabelChoice(Some(label), "Sää".into())));
        assert!(app.is_filtered());
        let _ = app.update(Message::ClearSearch);
        assert_eq!(app.label_filter, None);
        assert!(!app.is_filtered());
    }

    fn show_place(app: &mut App, name: &str, ids: &[ArticleId]) {
        let _ = app.update(Message::Map(crate::map_view::Msg::ShowInReader(name.into(), ids.to_vec())));
    }

    #[test]
    fn show_in_reader_filters_to_the_place_and_clears_other_filters() {
        let (mut app, a, b) = app_with_articles();
        let feed = app.sidebar.feeds.first().map_or(1, |f| f.id);
        app.scope = Scope::Feed(feed);
        app.place = Place::Saved;
        app.search_terms = vec!["vaalit".into()];
        app.label_filter = Some(1);
        app.category = Selection::Uncategorized;
        app.unread_only = true;
        app.hide_dismissed = true;
        app.screen = Screen::Map;
        show_place(&mut app, "Oulu", &[a, b]);
        assert_eq!(app.screen, Screen::Reader);
        let q = app.list_query();
        assert_eq!(q.article_ids, vec![a, b]);
        assert!(q.text.is_empty() && q.label_ids.is_empty() && q.feed_ids.is_empty());
        assert_eq!((app.category, app.unread_only, app.place), (Selection::All, false, Place::News));
        assert!(!q.hide_dismissed && !q.hide_hidden_categories, "all of the place's stories are listed");
        assert!(app.is_filtered());
        assert_eq!(listed(&app).len(), 2);
        let _ = app.view();
    }

    #[test]
    fn clearing_the_place_chip_removes_the_filter() {
        let (mut app, a, _) = app_with_articles();
        show_place(&mut app, "Oulu", &[a]);
        assert_eq!(listed(&app), vec![a]);
        let _ = app.update(Message::ClearFixedList);
        assert!(!app.is_filtered());
        assert_eq!(listed(&app).len(), 2);
    }

    #[test]
    fn another_filter_choice_replaces_the_place() {
        let (mut app, a, _) = app_with_articles();
        let choices = [
            Message::ClearSearch,
            Message::SetScope(Scope::All),
            Message::FilterLabel(LabelChoice(None, "Any label".into())),
        ];
        for message in choices {
            show_place(&mut app, "Oulu", &[a]);
            let _ = app.update(message);
            assert!(app.fixed_list.is_none());
        }
        // Like a label, the place stays when going to Saved and back.
        show_place(&mut app, "Oulu", &[a]);
        let _ = app.update(Message::GoPlace(Place::News));
        assert!(app.fixed_list.is_some());
        select(&mut app, Selection::Uncategorized);
        assert!(app.fixed_list.is_none());
    }

    #[test]
    fn quick_label_names_the_place() {
        let (mut app, a, _) = app_with_articles();
        show_place(&mut app, "Oulu", &[a]);
        assert_eq!(app.quick_label(), "All feeds at “Oulu”");
        assert_eq!(app.fixed_list.as_ref().unwrap().chip(), "Place: Oulu");
    }

    #[test]
    fn the_timeline_answers_esc_and_organise() {
        use crate::timeline_view::Msg;
        let (mut app, _, _) = app_with_articles();
        app.screen = Screen::Timeline;
        app.timeline.select_something();
        assert!(app.timeline.has_selection());
        let _ = app.update(Message::Key(Key::Named(keyboard::key::Named::Escape), Default::default()));
        assert!(!app.timeline.has_selection());
        assert_eq!(app.screen, Screen::Timeline);
        let _ = app.update(Message::Timeline(Msg::OpenOrganise));
        assert_eq!(app.screen, Screen::Organise);
    }

    #[test]
    fn refreshed_feeds_show_on_the_open_timeline() {
        let (mut app, _) = app_with_feed();
        let mut loads = |screen, refreshing| {
            app.screen = screen;
            app.refreshing = refreshing;
            let before = app.timeline.loads();
            let _ = app.update(Message::Refreshed(1, Err("offline".into())));
            app.timeline.loads() - before
        };
        assert_eq!(loads(Screen::Timeline, 2), 0, "a feed is still on its way");
        assert_eq!(loads(Screen::Timeline, 1), 1);
        assert_eq!(loads(Screen::Reader, 1), 0);
    }

    #[test]
    fn a_late_square_does_not_leave_another_screen() {
        let (mut app, a, _) = app_with_articles();
        app.screen = Screen::Settings;
        app.search_terms = vec!["vaalit".into()];
        let square = crate::timeline_view::Msg::ShowList("Politics".into(), vec![a]);
        let _ = app.update(Message::Timeline(square));
        assert_eq!(app.screen, Screen::Settings);
        assert!(app.fixed_list.is_none() && app.search_terms == ["vaalit"]);
    }

    #[test]
    fn a_timeline_square_opens_in_the_reading_list() {
        let (mut app, a, b) = app_with_articles();
        app.scope = Scope::Feed(1);
        app.place = Place::Saved;
        app.search_terms = vec!["vaalit".into()];
        app.label_filter = Some(1);
        app.category = Selection::Uncategorized;
        app.unread_only = true;
        app.screen = Screen::Timeline;
        let square = crate::timeline_view::Msg::ShowList("Politics · 19.12.".into(), vec![a, b]);
        let _ = app.update(Message::Timeline(square));
        assert_eq!(app.screen, Screen::Reader);
        let q = app.list_query();
        assert_eq!(q.article_ids, vec![a, b]);
        assert!(q.text.is_empty() && q.label_ids.is_empty() && q.feed_ids.is_empty());
        assert_eq!((app.category, app.unread_only, app.place), (Selection::All, false, Place::News));
        assert_eq!(app.fixed_list.as_ref().unwrap().chip(), "Politics · 19.12.");
        assert_eq!(app.quick_label(), "All feeds from “Politics · 19.12.”");
        let _ = app.view();
    }

    #[test]
    fn the_relationship_map_opens_articles_and_the_analysis() {
        let (mut app, _) = app_with_feed();
        let _ = app.update(Message::ShowScreen(Screen::Stories));
        assert_eq!(app.screen, Screen::Stories);
        let _ = app.update(Message::Stories(crate::story_view::Msg::OpenArticle(1)));
        assert_eq!(app.screen, Screen::Reader);
        let _ = app.update(Message::Stories(crate::story_view::Msg::OpenAnalysis));
        assert_eq!(app.screen, Screen::Research);
    }

    #[test]
    fn escape_on_the_map_returns_to_all_places() {
        let (mut app, _) = app_with_feed();
        app.screen = Screen::Map;
        let _ = app.update(Message::Map(crate::map_view::Msg::SelectPlace(vec![1])));
        assert!(app.map.has_selection());
        let _ = app.update(Message::Key(Key::Named(keyboard::key::Named::Escape), Default::default()));
        assert!(!app.map.has_selection());
    }

    #[test]
    fn label_filter_drops_a_deleted_label() {
        let (mut app, label) = app_with_label();
        let _ = app.update(Message::FilterLabel(LabelChoice(Some(label), "Sää".into())));
        let _ = app.update(Message::SidebarLoaded(Ok(Sidebar { labels: vec![], ..app.sidebar.clone() })));
        assert_eq!(app.label_filter, None);
    }

    /// Loads the labels into the sidebar, as a reload would.
    fn reload_labels(app: &mut App) {
        let labels = app.db.shared().lock().unwrap().labels().unwrap();
        let _ = app.update(Message::SidebarLoaded(Ok(Sidebar { labels, ..app.sidebar.clone() })));
    }

    fn listed(app: &App) -> Vec<ArticleId> {
        let s = app.db.shared();
        let s = s.lock().unwrap();
        read_listing(&s, &app.list_query(), app.page).unwrap().items.into_iter().map(|a| a.id).collect()
    }

    #[test]
    fn label_filter_uses_only_confirmed_labels() {
        use juttusihti_core::Origin;
        let (mut app, a, b) = app_with_articles();
        let label = {
            let shared = app.db.shared();
            let s = shared.lock().unwrap();
            let l = s.create_label("Sää").unwrap();
            s.tag_article(a, l, Origin::User, None).unwrap();
            // An AI suggestion nobody has accepted yet.
            s.tag_article(b, l, Origin::Ai, None).unwrap();
            l
        };
        reload_labels(&mut app);
        let _ = app.update(Message::FilterLabel(LabelChoice(Some(label), "Sää".into())));
        assert_eq!(listed(&app), vec![a]);
        app.db.shared().lock().unwrap().decide_label(b, label, juttusihti_core::Status::Confirmed).unwrap();
        let mut both = listed(&app);
        both.sort_unstable();
        assert_eq!(both, vec![a, b], "an accepted suggestion counts");
    }

    #[test]
    fn label_filter_and_category_combine() {
        use juttusihti_core::Origin;
        let (mut app, a, b) = app_with_articles();
        let (label, tech) = {
            let shared = app.db.shared();
            let s = shared.lock().unwrap();
            let l = s.create_label("Sää").unwrap();
            s.tag_article(a, l, Origin::User, None).unwrap();
            s.tag_article(b, l, Origin::User, None).unwrap();
            let tech = s.create_category("Tech").unwrap();
            s.set_article_category(a, Some(tech)).unwrap();
            (l, tech)
        };
        reload_labels(&mut app);
        reload_categories(&mut app);
        let _ = app.update(Message::FilterLabel(LabelChoice(Some(label), "Sää".into())));
        select(&mut app, Selection::Category(tech));
        let q = app.list_query();
        assert_eq!(q.label_ids, vec![label]);
        assert_eq!(q.category_ids, vec![tech]);
        assert_eq!(listed(&app), vec![a], "only articles with both");
        assert_eq!(app.quick_label(), "All feeds in “Tech” labelled “Sää”");
        // Clear clears the search and the label, not the category.
        let _ = app.update(Message::ClearSearch);
        assert_eq!(app.label_filter, None);
        assert_eq!(app.category, Selection::Category(tech));
        assert!(app.is_filtered());
        assert_eq!(listed(&app), vec![a]);
    }

    #[test]
    fn sidebar_never_lists_labels() {
        let (mut app, _) = app_with_categories();
        file_an_article_in_each(&mut app);
        app.db.shared().lock().unwrap().create_label("Sää").unwrap();
        reload_labels(&mut app);
        reload_categories(&mut app);
        let _ = app.update(Message::Categories(SidebarMsg::Find("Sää".into())));
        assert!(app.categories.matches().is_empty(), "a label is not a category");
        let _ = app.update(Message::Categories(SidebarMsg::Find("Politics".into())));
        assert_eq!(app.categories.matches().len(), 2);
    }

    /// Ids of the categories set up by [`app_with_categories`].
    struct Cats {
        tech: GroupId,
        local: GroupId,
        ai: CategoryId,
        local_politics: CategoryId,
        politics: CategoryId,
    }

    /// Reloads the categories sidebar from the store, as a reload would.
    fn reload_categories(app: &mut App) {
        let filter = app.list_filter();
        let data = crate::category_sidebar::read_data(&app.db.shared().lock().unwrap(), filter).unwrap();
        let _ = app.update(Message::Categories(SidebarMsg::Loaded(filter, Ok(data))));
    }

    /// Groups "Tech" (Artificial Intelligence, Space) and "Local" (Local politics),
    /// and the ungrouped "Politics", loaded into the sidebar.
    fn app_with_categories() -> (App, Cats) {
        let (mut app, _) = app_with_feed();
        let cats = {
            let shared = app.db.shared();
            let mut s = shared.lock().unwrap();
            let tech = s.create_group("Tech").unwrap();
            let local = s.create_group("Local").unwrap();
            let ai = s.create_category("Artificial Intelligence").unwrap();
            let space = s.create_category("Space").unwrap();
            let local_politics = s.create_category("Local politics").unwrap();
            let politics = s.create_category("Politics").unwrap();
            s.move_category(ai, Some(tech), 0).unwrap();
            s.move_category(space, Some(tech), 1).unwrap();
            s.move_category(local_politics, Some(local), 0).unwrap();
            Cats { tech, local, ai, local_politics, politics }
        };
        reload_categories(&mut app);
        (app, cats)
    }

    /// Files one new article in each category, so the sidebar lists them all; returns
    /// the article filed in each category, by category id.
    fn file_an_article_in_each(app: &mut App) -> std::collections::HashMap<CategoryId, ArticleId> {
        let filed = {
            let shared = app.db.shared();
            let mut s = shared.lock().unwrap();
            let feed = s.feeds().unwrap()[0].id;
            let cats: Vec<CategoryId> = s.categories().unwrap().into_iter().map(|c| c.id).collect();
            let entries: Vec<juttusihti_core::NewArticle> = cats
                .iter()
                .map(|c| juttusihti_core::NewArticle {
                    guid: format!("in-{c}"),
                    url: Some(format!("https://www.is.fi/c/{c}")),
                    title: format!("In {c}"),
                    summary: None,
                    content: None,
                    author: None,
                    published_at: Some(1_790_812_800),
                    terms: vec![],
                })
                .collect();
            s.ingest(feed, &entries).unwrap();
            cats.into_iter()
                .map(|c| {
                    let a: ArticleId = s
                        .conn()
                        .query_row("SELECT id FROM articles WHERE guid = ?1", [format!("in-{c}")], |r| r.get(0))
                        .unwrap();
                    s.set_article_category(a, Some(c)).unwrap();
                    (c, a)
                })
                .collect()
        };
        reload_categories(app);
        filed
    }

    #[test]
    fn categories_without_stored_articles_are_not_listed() {
        let (mut app, c) = app_with_categories();
        let _ = app.update(Message::Categories(SidebarMsg::Find("POL".into())));
        assert!(app.categories.matches().is_empty(), "no category holds an article yet");
        {
            let shared = app.db.shared();
            let mut s = shared.lock().unwrap();
            let feed = s.feeds().unwrap()[0].id;
            let e = juttusihti_core::NewArticle {
                guid: "p".into(),
                url: Some("https://www.is.fi/p".into()),
                title: "P".into(),
                summary: None,
                content: None,
                author: None,
                published_at: Some(1_790_812_800),
                terms: vec![],
            };
            s.ingest(feed, &[e]).unwrap();
            let a: ArticleId =
                s.conn().query_row("SELECT id FROM articles WHERE guid = 'p'", [], |r| r.get(0)).unwrap();
            s.set_article_category(a, Some(c.politics)).unwrap();
            // Read articles still count: the rule is "stored", not "unread".
            s.set_read(a, true).unwrap();
        }
        let _ = app.update(Message::SetUnreadOnly(true));
        reload_categories(&mut app);
        let found: Vec<_> = app.categories.matches().into_iter().map(|m| m.selection).collect();
        assert_eq!(found, vec![Selection::Category(c.politics)]);
    }

    #[test]
    fn a_hidden_category_leaves_the_list_until_it_is_viewed() {
        let (mut app, c) = app_with_categories();
        let filed = file_an_article_in_each(&mut app);
        let _ = app.update(Message::Categories(SidebarMsg::SetHidden(c.politics, true)));
        app.db.shared().lock().unwrap().set_category_hidden(c.politics, true).unwrap();
        reload_categories(&mut app);
        assert!(app.categories.is_hidden(c.politics));
        assert!(app.list_query().hide_hidden_categories);
        assert!(!listed(&app).contains(&filed[&c.politics]), "left out of All articles");
        assert!(listed(&app).contains(&filed[&c.ai]));
        select(&mut app, Selection::Category(c.politics));
        assert!(!app.list_query().hide_hidden_categories);
        assert_eq!(listed(&app), vec![filed[&c.politics]], "its own view still lists it");
    }

    fn select(app: &mut App, s: Selection) {
        let _ = app.update(Message::Categories(SidebarMsg::Select(s)));
    }

    #[test]
    fn selecting_group_filters_by_group() {
        let (mut app, c) = app_with_categories();
        assert_eq!(app.category, Selection::All);
        assert!(app.list_query().group_ids.is_empty());
        select(&mut app, Selection::Group(c.tech));
        assert_eq!(app.list_query().group_ids, vec![c.tech]);
        assert!(app.list_query().category_ids.is_empty());
        assert_eq!(app.quick_label(), "All feeds in “Tech”");
        select(&mut app, Selection::All);
        assert!(app.list_query().group_ids.is_empty());
    }

    #[test]
    fn selecting_uncategorized_filters_to_uncategorized() {
        let (mut app, _) = app_with_categories();
        select(&mut app, Selection::Uncategorized);
        let q = app.list_query();
        assert!(q.uncategorized && q.group_ids.is_empty() && q.category_ids.is_empty());
        assert_eq!(app.quick_label(), "All feeds in “Uncategorized”");
        assert!(app.is_filtered());
        select(&mut app, Selection::All);
        assert!(!app.list_query().uncategorized);
    }

    #[test]
    fn ungrouped_folds_and_unfolds_when_an_ungrouped_category_is_picked() {
        let (mut app, cats) = app_with_categories();
        assert!(app.categories.ungrouped_open(), "Ungrouped starts unfolded");
        app.categories.handle(SidebarMsg::FoldUngrouped);
        assert!(!app.categories.ungrouped_open());
        app.categories.handle(SidebarMsg::Select(Selection::Category(cats.ai)));
        assert!(!app.categories.ungrouped_open(), "a grouped pick leaves Ungrouped folded");
        app.categories.handle(SidebarMsg::Select(Selection::Category(cats.politics)));
        assert!(app.categories.ungrouped_open(), "picking an ungrouped category unfolds it");
    }

    #[test]
    fn organise_link_in_the_sidebar_header_opens_the_categories_screen() {
        let (mut app, _) = app_with_categories();
        assert_eq!(app.categories.handle(SidebarMsg::Organise), SidebarEffect::Organise);
        let _ = app.update(Message::Categories(SidebarMsg::Organise));
        assert_eq!(app.screen, Screen::Organise);
    }

    /// A ready plan on a ChatGPT plan for what the store would send now.
    fn categorize_plan(app: &App) -> Box<crate::categorize_ai::Plan> {
        use juttusihti_core::ai_defaults::AiDefaults;
        use juttusihti_core::pricing::{Billing, Price};
        let d = AiDefaults { billing: Billing::ChatGptPlan, ..Default::default() };
        let (articles, eligible) =
            app.db.shared().lock().unwrap().articles_to_categorize(app.list_filter(), 100).unwrap();
        let price = Some(Price::chatgpt_plan(&d.model().unwrap_or_default()));
        Box::new(crate::categorize_ai::Plan::build(&d, articles, eligible, Default::default(), price, Ok(())))
    }

    #[test]
    fn uncategorized_sparkles_opens_the_sidebar_panel_not_the_quick_popover() {
        use crate::categorize_ai::Panel;
        let (mut app, _) = app_with_categories();
        let category = app.category;
        assert_eq!(app.categories.handle(SidebarMsg::FindWithAi), SidebarEffect::PlanAi(1));
        assert!(matches!(app.categories.ai_panel(), Some(Panel::Planning)));
        let _ = app.update(Message::Categories(SidebarMsg::CloseAi));
        let _ = app.update(Message::Categories(SidebarMsg::FindWithAi));
        assert!(!app.quick.open, "the quick AI popover stays closed");
        assert!(matches!(app.categories.ai_panel(), Some(Panel::Planning)));
        assert_eq!(app.category, category, "the list is not changed");
        let _ = app.update(Message::Categories(SidebarMsg::CloseAi));
        assert!(app.categories.ai_panel().is_none());
    }

    #[test]
    fn sending_finds_categories_once_and_reloads_when_done() {
        use crate::categorize_ai::Panel;
        let (mut app, _, _) = app_with_articles();
        let plan = categorize_plan(&app);
        assert_eq!(plan.articles.len(), 2);
        assert_eq!(plan.blocker(), None);
        let SidebarEffect::PlanAi(g) = app.categories.handle(SidebarMsg::FindWithAi) else { panic!() };
        let _ = app.update(Message::Categories(SidebarMsg::AiPlanned(g, Ok(plan))));
        assert!(matches!(app.categories.ai_panel(), Some(Panel::Ready(_))));
        assert_eq!(app.categories.handle(SidebarMsg::SendAi), SidebarEffect::RunAi);
        assert!(matches!(app.categories.ai_panel(), Some(Panel::Running(_))));
        assert_eq!(app.categories.handle(SidebarMsg::FindWithAi), SidebarEffect::None, "no second run");
        assert_eq!(app.categories.handle(SidebarMsg::CloseAi), SidebarEffect::None);
        assert!(matches!(app.categories.ai_panel(), Some(Panel::Running(_))), "a run cannot be closed");

        let generation = app.list_generation;
        let line = "Categorized 2 of 2 articles; 1 new category.".to_string();
        let _ = app.update(Message::Categories(SidebarMsg::AiDone(Ok(line.clone()))));
        assert!(matches!(app.categories.ai_panel(), Some(Panel::Done(l)) if *l == line));
        assert!(app.list_generation > generation, "the list reloads");
    }

    #[test]
    fn a_failed_run_shows_the_error() {
        use crate::categorize_ai::Panel;
        let (mut app, _, _) = app_with_articles();
        let plan = categorize_plan(&app);
        let SidebarEffect::PlanAi(g) = app.categories.handle(SidebarMsg::FindWithAi) else { panic!() };
        let _ = app.categories.handle(SidebarMsg::AiPlanned(g, Ok(plan)));
        let _ = app.categories.handle(SidebarMsg::SendAi);
        let generation = app.list_generation;
        let _ = app.update(Message::Categories(SidebarMsg::AiDone(Err("the provider declined".into()))));
        assert!(matches!(app.categories.ai_panel(), Some(Panel::Failed(e)) if e == "the provider declined"));
        assert_eq!(app.list_generation, generation);
    }

    #[test]
    fn no_articles_to_categorize_disables_send() {
        let (mut app, _) = app_with_categories();
        let plan = categorize_plan(&app);
        assert!(plan.articles.is_empty());
        assert_eq!(plan.blocker().as_deref(), Some("No uncategorized articles without publisher categories."));
        let SidebarEffect::PlanAi(g) = app.categories.handle(SidebarMsg::FindWithAi) else { panic!() };
        let _ = app.categories.handle(SidebarMsg::AiPlanned(g, Ok(plan)));
        assert_eq!(app.categories.handle(SidebarMsg::SendAi), SidebarEffect::None);
    }

    #[test]
    fn mark_all_read_with_uncategorized_marks_only_the_matches() {
        let (mut app, a, b) = app_with_articles();
        {
            let shared = app.db.shared();
            let s = shared.lock().unwrap();
            let l = s.create_category("Tech").unwrap();
            s.set_article_category(a, Some(l)).unwrap();
        }
        reload_categories(&mut app);
        select(&mut app, Selection::Uncategorized);
        app.read_scope().apply(&app.db.shared().lock().unwrap()).unwrap();
        let read = |app: &App, id| app.db.shared().lock().unwrap().article(id).unwrap().is_read;
        assert!(!read(&app, a), "a categorized article stays unread");
        assert!(read(&app, b));
    }

    #[test]
    fn selecting_category_filters_by_category() {
        let (mut app, c) = app_with_categories();
        select(&mut app, Selection::Category(c.ai));
        assert_eq!(app.list_query().category_ids, vec![c.ai]);
        assert!(app.list_query().group_ids.is_empty());
        assert!(app.list_query().label_ids.is_empty(), "categories are not labels");
        assert!(app.is_filtered());
        // Clear clears the search, not the category.
        app.search_terms = vec!["vaalit".into()];
        let _ = app.update(Message::ClearSearch);
        assert!(app.search_terms.is_empty());
        assert_eq!(app.category, Selection::Category(c.ai));
    }

    #[test]
    fn clicking_a_row_selects_it_and_dragging_moves_it() {
        let (mut app, c) = app_with_categories();
        let nan = Point::new(f32::NAN, f32::NAN);
        // A press and release without movement is a click.
        for m in [DragMsg::Press(SidebarItem::Group(c.local), "Local".into(), nan), DragMsg::Release] {
            let _ = app.update(Message::Categories(SidebarMsg::Drag(m)));
        }
        assert_eq!(app.category, Selection::Group(c.local));
        // Dragging Local before Tech moves it to the top.
        let drag = [
            DragMsg::Press(SidebarItem::Group(c.local), "Local".into(), nan),
            DragMsg::Move(Point::new(0.0, 0.0)),
            DragMsg::Move(Point::new(0.0, 40.0)),
            DragMsg::Enter(SidebarTarget::GroupSlot(Some(c.tech), 0)),
        ];
        for m in drag {
            let _ = app.categories.handle(SidebarMsg::Drag(m));
        }
        let effect = app.categories.handle(SidebarMsg::Drag(DragMsg::Release));
        assert_eq!(effect, SidebarEffect::Run(SidebarOp::MoveGroup(c.local, 0)));
        assert_eq!(app.category, Selection::Group(c.local), "a drag does not select");
    }

    #[test]
    fn drop_zones_appear_only_once_a_drag_starts() {
        let (mut app, c) = app_with_categories();
        let nan = Point::new(f32::NAN, f32::NAN);
        let _ = app.categories.handle(SidebarMsg::Drag(DragMsg::Press(SidebarItem::Group(c.tech), "Tech".into(), nan)));
        let _ = app.categories.handle(SidebarMsg::Drag(DragMsg::Move(Point::new(0.0, 0.0))));
        assert_eq!(app.categories.dragged(), None, "a press (a click) keeps the calm layout");
        let _ = app.categories.handle(SidebarMsg::Drag(DragMsg::Move(Point::new(0.0, 40.0))));
        assert_eq!(app.categories.dragged(), Some(SidebarItem::Group(c.tech)));
        let _ = app.categories.handle(SidebarMsg::Escape);
        assert_eq!(app.categories.dragged(), None);
    }

    #[test]
    fn favourites_toggle_from_the_menu() {
        let (mut app, c) = app_with_categories();
        let fav = Favourite::Category(c.politics);
        let effect = app.categories.handle(SidebarMsg::SetFavourite(fav, true));
        assert_eq!(effect, SidebarEffect::Run(SidebarOp::Favourite(fav, true)));
        let SidebarEffect::Run(op) = effect else { unreachable!() };
        op.apply(&mut app.db.shared().lock().unwrap()).unwrap();
        reload_categories(&mut app);
        assert!(app.categories.is_favourite(fav));
        assert_eq!(app.categories.menu_label(fav), "Remove from favourites");
        assert_eq!(app.categories.menu_label(Favourite::Group(c.tech)), "Add to favourites");
    }

    #[test]
    fn deleted_selection_falls_back_to_all() {
        let (mut app, c) = app_with_categories();
        select(&mut app, Selection::Category(c.ai));
        app.db.shared().lock().unwrap().delete_category(c.ai).unwrap();
        reload_categories(&mut app);
        assert_eq!(app.category, Selection::All);
        select(&mut app, Selection::Group(c.local));
        reload_categories(&mut app);
        assert_eq!(app.category, Selection::Group(c.local), "still there");
        app.db.shared().lock().unwrap().delete_group(c.local).unwrap();
        reload_categories(&mut app);
        assert_eq!(app.category, Selection::All);
    }

    #[test]
    fn sidebar_open_state_is_remembered() {
        let (mut app, _) = app_with_feed();
        assert!(category_sidebar::read_open(&app.db.shared().lock().unwrap()).unwrap(), "open by default");
        assert!(app.categories.open);
        let effect = app.categories.handle(SidebarMsg::Toggle);
        assert!(!app.categories.open);
        let SidebarEffect::Run(op) = effect else { panic!("toggling saves the setting") };
        op.apply(&mut app.db.shared().lock().unwrap()).unwrap();
        let shared = app.db.shared();
        let store = shared.lock().unwrap();
        assert_eq!(store.setting(category_sidebar::OPEN_KEY).unwrap().as_deref(), Some("0"));
        assert!(!category_sidebar::read_open(&store).unwrap());
        drop(store);
        // The next start reads it back.
        let mut fresh = category_sidebar::State::new(app.db.clone());
        let _ = fresh.handle(SidebarMsg::OpenLoaded(Ok(false)));
        assert!(!fresh.open);
    }

    #[test]
    fn find_shows_flat_matches() {
        let (mut app, c) = app_with_categories();
        file_an_article_in_each(&mut app);
        let _ = app.update(Message::Categories(SidebarMsg::Find("POL".into())));
        let found: Vec<_> = app.categories.matches().into_iter().map(|m| (m.selection, m.name, m.group)).collect();
        assert_eq!(
            found,
            vec![
                (Selection::Category(c.local_politics), "Local politics", Some("Local")),
                (Selection::Category(c.politics), "Politics", None),
            ]
        );
        let _ = app.update(Message::Categories(SidebarMsg::Find("tech".into())));
        let found: Vec<_> = app.categories.matches().into_iter().map(|m| m.selection).collect();
        assert_eq!(found, vec![Selection::Group(c.tech)]);
        let _ = app.update(Message::Categories(SidebarMsg::ClearFind));
        assert!(app.categories.find.is_empty());
        let _ = app.update(Message::Categories(SidebarMsg::Find("x".into())));
        let _ = app.update(Message::Categories(SidebarMsg::Escape));
        assert!(app.categories.find.is_empty(), "Esc clears");
    }

    /// Two feeds, "Ars" in group Tekno and "Other" in no group, with one article each.
    fn app_with_group_feeds() -> (App, FeedId, FeedId, ArticleId, ArticleId) {
        let (mut app, _) = app_with_feed();
        let (ars, other, a, b) = {
            let shared = app.db.shared();
            let mut s = shared.lock().unwrap();
            let add = |s: &Store, title: &str| {
                s.add_feed(&NewFeed {
                    url: format!("https://{title}.test/f"),
                    title: title.into(),
                    ..Default::default()
                })
                .unwrap()
            };
            let ars = add(&s, "Ars");
            let other = add(&s, "Other");
            let tekno = s.create_group("Teknologia").unwrap();
            s.set_feed_group(ars, Some(tekno)).unwrap();
            let entry = |g: &str| juttusihti_core::NewArticle {
                guid: g.into(),
                url: Some(format!("https://x.test/{g}")),
                title: g.into(),
                summary: None,
                content: None,
                author: None,
                published_at: Some(1_790_812_800),
                terms: vec![],
            };
            s.ingest(ars, &[entry("ars1")]).unwrap();
            s.ingest(other, &[entry("other1")]).unwrap();
            let id = |g: &str| {
                s.conn().query_row("SELECT id FROM articles WHERE guid = ?", [g], |r| r.get::<_, i64>(0)).unwrap()
            };
            (ars, other, id("ars1"), id("other1"))
        };
        reload_categories(&mut app);
        (app, ars, other, a, b)
    }

    #[test]
    fn selecting_a_group_feed_lists_its_articles() {
        let (mut app, ars, _other, a, _b) = app_with_group_feeds();
        select(&mut app, Selection::Feed(ars));
        assert_eq!(app.list_query().category_feed_id, Some(ars));
        assert_eq!(listed(&app), vec![a]);
        assert_eq!(app.categories.name(Selection::Feed(ars)), Some("Ars"));
    }

    #[test]
    fn a_group_feed_under_another_feed_scope_lists_nothing() {
        let (mut app, ars, other, _a, _b) = app_with_group_feeds();
        let _ = app.update(Message::SetScope(Scope::Feed(other)));
        select(&mut app, Selection::Feed(ars));
        assert!(listed(&app).is_empty());
    }

    #[test]
    fn group_feed_selection_falls_back_when_it_leaves_its_group() {
        let (mut app, ars, _other, _a, _b) = app_with_group_feeds();
        select(&mut app, Selection::Feed(ars));
        reload_categories(&mut app);
        assert_eq!(app.category, Selection::Feed(ars));
        app.db.shared().lock().unwrap().set_feed_group(ars, None).unwrap();
        reload_categories(&mut app);
        assert_eq!(app.category, Selection::All);
    }

    #[test]
    fn find_matches_group_feeds_by_title() {
        let (mut app, ars, _other, _a, _b) = app_with_group_feeds();
        let _ = app.update(Message::Categories(SidebarMsg::Find("ARS".into())));
        let found: Vec<_> = app.categories.matches().into_iter().map(|m| (m.selection, m.name, m.group)).collect();
        assert_eq!(found, vec![(Selection::Feed(ars), "Ars", Some("Teknologia"))]);
    }

    #[test]
    fn c_toggles_sidebar() {
        let (mut app, _) = app_with_feed();
        assert!(app.categories.open);
        let _ = app.update(Message::Key(Key::Character("c".into()), Default::default()));
        assert!(!app.categories.open);
        let _ = app.view();
        let _ = app.update(Message::Key(Key::Character("c".into()), Default::default()));
        assert!(app.categories.open);
        let _ = app.view();
    }

    #[test]
    fn search_terms_are_chips_that_can_be_removed() {
        let (mut app, _) = app_with_feed();
        let search = |app: &mut App, s: &str| {
            let _ = app.update(Message::SearchInput(s.into()));
            let _ = app.update(Message::SearchSubmit);
        };
        // Typed text is not applied until Enter.
        let _ = app.update(Message::SearchInput("Macron".into()));
        assert_eq!(app.list_query().text, "");
        search(&mut app, "Macron Ranska");
        assert_eq!(app.search_terms, ["Macron", "Ranska"]);
        assert_eq!(app.search, "", "Enter empties the field");
        assert_eq!(app.list_query().text, "Macron Ranska");
        // Emptying the field leaves the chips as they are.
        let _ = app.update(Message::SearchInput(String::new()));
        assert_eq!(app.list_query().text, "Macron Ranska");
        search(&mut app, "Macron a OR b");
        assert_eq!(app.search_terms, ["Macron", "Ranska", "Macron a OR b"]);
        assert_eq!(app.list_query().text, "Macron Ranska (Macron a OR b)");
        let _ = app.update(Message::RemoveSearchTerm(2));
        search(&mut app, "macron");
        search(&mut app, "Ranska");
        assert_eq!(app.search_terms, ["Macron", "Ranska", "macron"], "the same term is added once");
        let _ = app.update(Message::RemoveSearchTerm(2));
        let _ = app.update(Message::RemoveSearchTerm(0));
        assert_eq!(app.list_query().text, "Ranska");
        let _ = app.update(Message::RemoveSearchTerm(0));
        assert_eq!(app.list_query().text, "");
        assert!(!app.is_filtered());
    }

    #[test]
    fn a_bad_search_stays_in_the_field_and_lone_exclusions_go() {
        let (mut app, _) = app_with_feed();
        let _ = app.update(Message::SearchInput("\"open".into()));
        let _ = app.update(Message::SearchSubmit);
        assert!(app.search_terms.is_empty());
        assert_eq!(app.search, "\"open");
        assert!(app.status_error);
        let _ = app.update(Message::SearchInput("vaalit -kunta".into()));
        let _ = app.update(Message::SearchSubmit);
        assert_eq!(app.search_terms, ["vaalit", "-kunta"]);
        let _ = app.update(Message::RemoveSearchTerm(0));
        assert!(app.search_terms.is_empty(), "an excluded word alone is no search");
    }

    #[test]
    fn ai_popover_title_names_the_search() {
        let (mut app, _) = app_with_feed();
        assert_eq!(app.quick_label(), "All feeds");
        app.search_terms = vec!["vaalit".into()];
        assert_eq!(app.quick_label(), "All feeds matching “vaalit”");
        let _ = app.update(Message::SetUnreadOnly(true));
        assert_eq!(app.quick_label(), "Unread in All feeds matching “vaalit”");
        app.search_terms.clear();
        assert_eq!(app.quick_label(), "Unread in All feeds");
        let _ = app.update(Message::GoPlace(Place::Saved));
        assert_eq!(app.quick_label(), "Saved");
    }

    #[test]
    fn run_finished_while_closed_reports_in_the_status_bar() {
        let (mut app, _) = app_with_feed();
        app.quick.start_test_run(7);
        assert!(!app.quick.open);
        let finished = crate::ai_run::RunEvent::Finished(Ok(juttusihti_ai::RunSummary::default()));
        let _ = app.update(Message::Quick(crate::quick::Msg::Run(finished)));
        assert_eq!(
            app.status.as_deref(),
            Some("Stopped (finished): 0 results from 0 requests, 0 tokens, cost unknown.")
        );
        assert!(!app.status_error);
        assert_eq!(app.status_review, Some(7));
        let _ = app.update(Message::DismissStatus);
        assert_eq!((app.status.as_deref(), app.status_review), (None, None));
    }

    #[test]
    fn check_ai_findings_links_to_the_other_screens() {
        let (mut app, _) = app_with_feed();
        for screen in [Screen::Labels, Screen::Organise, Screen::Map] {
            let _ = app.update(Message::ShowScreen(Screen::Review));
            let _ = app.update(Message::Review(crate::review::Msg::OpenScreen(screen)));
            assert_eq!(app.screen, screen);
        }
    }

    #[test]
    fn custom_analysis_opens_the_screens_it_links_to() {
        let (mut app, _) = app_with_feed();
        for screen in [Screen::Providers, Screen::Map, Screen::Labels, Screen::Reader] {
            let _ = app.update(Message::ShowScreen(Screen::Research));
            let _ = app.update(Message::Research(crate::research::Msg::OpenScreen(screen)));
            assert_eq!(app.screen, screen);
        }
        let tab = Some(crate::review::Tab::Answer);
        let _ = app.update(Message::Research(crate::research::Msg::OpenFindings(7, tab)));
        assert_eq!(app.screen, Screen::Review);
    }

    #[test]
    fn errors_mark_the_status_and_messages_clear_it() {
        let (mut app, _) = app_with_feed();
        let _ = app.update(Message::StateChanged(Err("boom".into())));
        assert_eq!(app.status.as_deref(), Some("boom"));
        assert!(app.status_error);
        app.show_status("Subscribed".into());
        assert!(!app.status_error);
        let _ = app.update(Message::HeadlineDecided(Err("nope".into())));
        assert!(app.status_error);
        let _ = app.update(Message::DismissStatus);
        assert!(!app.status_error);
    }

    #[test]
    fn appearance_switch_sets_the_theme() {
        let (mut app, _) = app_with_feed();
        assert!(app.settings.values.dark);
        let _ = app.update(Message::Settings(crate::settings::Msg::SetDark(false)));
        assert!(!app.settings.values.dark);
        let _ = app.update(Message::Settings(crate::settings::Msg::SetDark(false)));
        assert!(!app.settings.values.dark);
        let _ = app.update(Message::Settings(crate::settings::Msg::SetDark(true)));
        assert!(app.settings.values.dark);
    }

    #[test]
    fn update_notice_hides_when_dismissed_or_turned_off() {
        let notice = || crate::update_check::Notice {
            version: juttusihti_fetch::update::Version::new(99, 0, 0),
            url: "https://github.com/tero-k/juttusihti/releases/tag/v99.0.0".into(),
        };
        let (mut app, _) = app_with_feed();
        let _ = app.update(Message::UpdateChecked(Some(notice())));
        assert_eq!(app.update_notice, Some(notice()));
        let _ = app.update(Message::DismissUpdate);
        assert_eq!(app.update_notice, None);

        let _ = app.update(Message::UpdateChecked(Some(notice())));
        let off = crate::settings::Values { check_updates: false, ..Default::default() };
        let _ = app.update(Message::Settings(crate::settings::Msg::Saved(Ok((off, 0)))));
        assert_eq!(app.update_notice, None);
    }

    #[test]
    fn escape_closes_overlays() {
        let (mut app, _) = app_with_feed();
        let _ = app.update(Message::ToggleFeedsMenu);
        let _ = app.update(Message::Key(Key::Named(keyboard::key::Named::Escape), Default::default()));
        assert!(!app.feeds_open);
    }

    /// The app with two articles in one feed, ids returned oldest first.
    fn app_with_articles() -> (App, ArticleId, ArticleId) {
        let (app, feed) = app_with_feed();
        let ids = {
            let shared = app.db.shared();
            let mut s = shared.lock().unwrap();
            let entries: Vec<juttusihti_core::NewArticle> = (1..=2)
                .map(|i| juttusihti_core::NewArticle {
                    guid: i.to_string(),
                    url: Some(format!("https://www.is.fi/a/{i}")),
                    title: format!("Title {i}"),
                    summary: Some(format!("Teaser {i}")),
                    content: None,
                    author: None,
                    published_at: Some(1_790_812_800 + i),
                    terms: vec![],
                })
                .collect();
            s.ingest(feed, &entries).unwrap();
            let mut st = s.conn().prepare("SELECT id FROM articles ORDER BY id").unwrap();
            st.query_map([], |r| r.get::<_, i64>(0)).unwrap().collect::<Result<Vec<_>, _>>().unwrap()
        };
        (app, ids[0], ids[1])
    }

    impl App {
        fn show_preview(&mut self, id: ArticleId) {
            let p = read_preview(&self.db.shared().lock().unwrap(), id).unwrap();
            let _ = self.update(Message::PreviewLoaded(Ok(Box::new(p))));
        }
    }

    fn fetched(text: &str, paywalled: bool) -> FetchOutcome {
        FetchOutcome::Fetched { text: text.into(), paywalled, picture: None }
    }

    #[test]
    fn choosing_a_category_sets_the_manual_one() {
        let (mut app, a, _) = app_with_articles();
        let cat = app.db.shared().lock().unwrap().create_category("Sport").unwrap();
        app.show_preview(a);
        set_category(&app.db.shared().lock().unwrap(), a, Some(cat)).unwrap();
        app.show_preview(a);
        assert_eq!(app.preview.as_ref().unwrap().category.manual.as_ref().map(|c| c.id), Some(cat));
        let got = app.db.shared().lock().unwrap().article_category(a).unwrap();
        assert_eq!(got.manual.map(|c| c.id), Some(cat));
    }

    #[test]
    fn automatic_clears_the_manual_choice() {
        let (mut app, a, _) = app_with_articles();
        let cat = app.db.shared().lock().unwrap().create_category("Sport").unwrap();
        app.db.shared().lock().unwrap().set_article_category(a, Some(cat)).unwrap();
        app.show_preview(a);
        assert!(app.preview.as_ref().unwrap().category.manual.is_some());
        set_category(&app.db.shared().lock().unwrap(), a, None).unwrap();
        app.show_preview(a);
        assert!(app.preview.as_ref().unwrap().category.manual.is_none());
        assert!(app.db.shared().lock().unwrap().article_category(a).unwrap().manual.is_none());
    }

    #[test]
    fn outcome_note_copy() {
        assert_eq!(
            outcome_note(&FetchOutcome::Refused { status: 403 }).as_deref(),
            Some("The site refused the request (HTTP 403). Open it in the browser to read it.")
        );
        assert_eq!(outcome_note(&FetchOutcome::Timeout).as_deref(), Some("The site took too long to answer."));
        assert_eq!(
            outcome_note(&FetchOutcome::NoArticle).as_deref(),
            Some("Couldn't find the article text on the page.")
        );
        assert_eq!(
            outcome_note(&FetchOutcome::Failed {
                message: "The browser engine is missing. Reinstall Juttusihti.".into()
            })
            .as_deref(),
            Some("Fetching failed: The browser engine is missing. Reinstall Juttusihti.")
        );
        assert_eq!(outcome_note(&fetched("x", false)), None);
    }

    #[test]
    fn result_for_other_article_does_not_replace_preview() {
        let (mut app, a, b) = app_with_articles();
        app.show_preview(a);
        let _ = app.update(Message::FetchFullArticle);
        assert_eq!(app.fetching, Some(a));
        assert_eq!(app.preview.as_ref().unwrap().full, FullState::Busy);
        app.show_preview(b);
        let before = app.preview.as_ref().unwrap().body.clone();
        let task = app.update(Message::FullArticleDone(a, fetched("Full text of A", false)));
        assert!(task.units() >= 1, "a save task for A is issued");
        assert_eq!(app.fetching, None);
        let p = app.preview.as_ref().unwrap();
        assert_eq!((p.article.id, p.body.as_str(), &p.full), (b, before.as_str(), &FullState::Idle));
    }

    #[test]
    fn saving_fetched_text_stores_it_for_that_article() {
        let (app, a, _) = app_with_articles();
        let dir = tempfile::tempdir().unwrap();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let r = rt.block_on(save_fetched(
            app.db.clone(),
            dir.path().into(),
            a,
            "Full text of A".into(),
            false,
            None,
            1 << 30,
        ));
        assert_eq!(r, Ok(()));
        let s = app.db.shared();
        let s = s.lock().unwrap();
        assert_eq!(s.fulltext(a).unwrap().unwrap().text, "Full text of A");
        let p = read_preview(&s, a).unwrap();
        assert_eq!((p.body.as_str(), &p.full), ("Full text of A", &FullState::Fetched));
    }

    #[test]
    fn article_body_can_be_selected_but_not_edited() {
        let (mut app, _, _) = app_with_articles();
        app.body_editor = text_editor::Content::with_text("Body text");
        let _ = app.update(Message::BodyAction(text_editor::Action::SelectAll));
        assert_eq!(app.body_editor.selection().as_deref(), Some("Body text"));
        let _ = app.update(Message::BodyAction(text_editor::Action::Edit(text_editor::Edit::Insert('x'))));
        let _ = app.update(Message::BodyAction(text_editor::Action::Edit(text_editor::Edit::Backspace)));
        assert_eq!(app.body_editor.text(), "Body text");
    }

    #[test]
    fn body_menu_opens_on_right_click_and_closes_after_a_pick() {
        let (mut app, _, _) = app_with_articles();
        app.body_editor = text_editor::Content::with_text("Body text");
        let _ = app.update(Message::BodyMenu);
        assert!(app.body_menu.is_some());
        let _ = app.update(Message::MenuPick(Box::new(Message::BodyAction(text_editor::Action::SelectAll))));
        assert!(app.body_menu.is_none());
        assert_eq!(app.body_editor.selection().as_deref(), Some("Body text"));
        let _ = app.update(Message::BodyMenu);
        let _ = app.update(Message::CloseOverlays);
        assert!(app.body_menu.is_none());
    }

    #[test]
    fn body_keys_leave_shortcuts_to_the_app() {
        let press = |key: Key, modifiers: keyboard::Modifiers| text_editor::KeyPress {
            modified_key: key.clone(),
            key,
            physical_key: keyboard::key::Physical::Unidentified(keyboard::key::NativeCode::Unidentified),
            modifiers,
            text: None,
            status: text_editor::Status::Focused { is_hovered: false },
        };
        for k in ["j", "k", "s", "m", "o", "c"] {
            assert!(body_key_binding(press(Key::Character(k.into()), Default::default())).is_none(), "{k}");
        }
        assert!(matches!(
            body_key_binding(press(Key::Character("c".into()), keyboard::Modifiers::CTRL)),
            Some(text_editor::Binding::Copy)
        ));
    }

    #[test]
    fn saving_for_a_removed_article_deletes_its_picture() {
        let (app, a, _) = app_with_articles();
        let dir = tempfile::tempdir().unwrap();
        let pic = dir.path().join(crate::full_article::picture_rel_path(a));
        std::fs::create_dir_all(pic.parent().unwrap()).unwrap();
        std::fs::write(&pic, "jpeg").unwrap();
        app.db.shared().lock().unwrap().conn().execute("DELETE FROM articles WHERE id = ?1", [a]).unwrap();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let r = rt.block_on(save_fetched(app.db.clone(), dir.path().into(), a, "t".into(), false, Some(4), 1 << 30));
        assert!(r.is_err());
        assert!(!pic.exists());
    }

    #[test]
    fn fetch_disabled_while_another_runs() {
        let (mut app, a, b) = app_with_articles();
        app.show_preview(a);
        let _ = app.update(Message::FetchFullArticle);
        app.show_preview(b);
        assert!(!app.can_fetch(app.preview.as_ref().unwrap()));
        let task = app.update(Message::FetchFullArticle);
        assert_eq!(task.units(), 0);
        assert_eq!(app.fetching, Some(a));
        assert_eq!(app.preview.as_ref().unwrap().full, FullState::Idle);
        // Shortcut `a` does the same.
        let _ = app.update(Message::Key(Key::Character("a".into()), Default::default()));
        assert_eq!(app.fetching, Some(a));
        let _ = app.update(Message::FullArticleDone(a, FetchOutcome::Timeout));
        assert!(app.can_fetch(app.preview.as_ref().unwrap()));
        let _ = app.update(Message::Key(Key::Character("a".into()), Default::default()));
        assert_eq!(app.fetching, Some(b));
        let _ = app.view();
    }

    #[test]
    fn fetch_shortcut_works_only_on_the_reader_screen() {
        let (mut app, a, _) = app_with_articles();
        app.show_preview(a);
        let _ = app.update(Message::ShowScreen(Screen::Settings));
        assert_ne!(app.screen, Screen::Reader);
        let task = app.update(Message::Key(Key::Character("a".into()), Default::default()));
        assert_eq!(task.units(), 0);
        assert_eq!(app.fetching, None);
        let _ = app.update(Message::ShowScreen(Screen::Reader));
        let _ = app.update(Message::Key(Key::Character("a".into()), Default::default()));
        assert_eq!(app.fetching, Some(a));
    }

    #[test]
    fn failure_returns_the_button_with_a_note() {
        let (mut app, a, _) = app_with_articles();
        app.show_preview(a);
        let _ = app.update(Message::FetchFullArticle);
        let _ = app.update(Message::FullArticleDone(a, FetchOutcome::NoArticle));
        let p = app.preview.as_ref().unwrap();
        assert_eq!(p.full, FullState::Failed("Couldn't find the article text on the page.".into()));
        assert!(app.can_fetch(p));
        let _ = app.view();
    }

    #[test]
    fn hero_scales_with_the_pane_and_crops_around_the_upper_part() {
        use iced::Rectangle;
        let lay = |w: f32, h: f32, pw: u32, ph: u32| hero_layout(Size::new(w, h), pw, ph);
        // A 1000 px tall pane: the strip is 300–450 px.
        // Narrow pane: the strip keeps its least height and the sides are cut evenly.
        let l = lay(400.0, 1000.0, 1600, 900);
        assert_eq!(l.strip, 300.0);
        assert_eq!(l.crop, Some(Rectangle { x: 200, y: 0, width: 1200, height: 900 }));
        // In between, the strip is the picture's own height and all of it shows.
        assert_eq!(lay(640.0, 1000.0, 1600, 900), HeroLayout { strip: 360.0, crop: None });
        // Wide pane: the strip stops at 45 % and the cut is mostly from the bottom.
        let l = lay(1100.0, 1000.0, 1600, 900);
        assert_eq!(l.strip, 450.0);
        let c = l.crop.unwrap();
        assert_eq!((c.x, c.width, c.height), (0, 1600, 655));
        assert_eq!(c.y, 74, "30 % of the 245 px cut comes off the top");
        // The strip follows the pane's height, never under the least height.
        assert_eq!(lay(1100.0, 600.0, 1600, 900).strip, 270.0);
        assert_eq!(lay(1100.0, 400.0, 1600, 900).strip, HERO_MIN_HEIGHT);
        // A tall portrait picture shows its upper part.
        let c = lay(600.0, 1000.0, 900, 1600).crop.unwrap();
        assert_eq!((c.x, c.y, c.width, c.height), (0, 278, 900, 675));
        // Empty sizes keep the least height and crop nothing.
        for (w, pw, ph) in [(0.0, 1600, 900), (800.0, 0, 900), (800.0, 1600, 0)] {
            assert_eq!(lay(w, 1000.0, pw, ph), HeroLayout { strip: 300.0, crop: None });
        }
    }

    #[test]
    fn hero_picture_ends_above_the_bottom_of_its_fade() {
        // Window sizes give the strip a fractional height, so its last pixel row
        // is only partly faded; picture in that row shows as a bright line.
        for height in 400..1200 {
            let l = hero_layout(Size::new(1306.0, height as f32), 1600, 900);
            assert!(l.picture_height() <= l.strip - 1.0, "pane height {height}: {l:?}");
        }
    }

    #[test]
    fn cached_jpeg_decodes_and_garbage_shows_no_picture() {
        let dir = tempfile::tempdir().unwrap();
        let good = dir.path().join("1.jpg");
        image::RgbImage::from_pixel(8, 4, image::Rgb([200, 120, 40])).save(&good).unwrap();
        match decode_picture(&good) {
            Some(iced::widget::image::Handle::Rgba { width, height, .. }) => assert_eq!((width, height), (8, 4)),
            other => panic!("unexpected {other:?}"),
        }
        let bad = dir.path().join("2.jpg");
        std::fs::write(&bad, "not a jpeg").unwrap();
        assert!(decode_picture(&bad).is_none());
        assert!(decode_picture(&dir.path().join("missing.jpg")).is_none());
    }

    #[test]
    fn paywalled_fetch_shows_note() {
        let (app, a, _) = app_with_articles();
        let s = app.db.shared();
        let s = s.lock().unwrap();
        s.save_fulltext(a, "Public part.", true, None).unwrap();
        let p = read_preview(&s, a).unwrap();
        assert!(p.body.starts_with("Public part."), "{}", p.body);
        assert!(p.body.ends_with(PAYWALL_NOTE), "{}", p.body);
        assert_eq!(PAYWALL_NOTE, "The rest of this article is for subscribers.");
    }

    #[test]
    fn paywall_note_does_not_count_toward_a_fact_check() {
        let (app, a, _) = app_with_articles();
        let s = app.db.shared();
        let s = s.lock().unwrap();
        s.save_fulltext(a, &"x".repeat(290), true, None).unwrap();
        let p = read_preview(&s, a).unwrap();
        assert!(p.body.chars().count() >= crate::fact_check::MIN_CHECK_CHARS, "the note makes it long enough");
        assert!(!p.can_check(), "290 characters of article text are too few");
        s.save_fulltext(a, &"x".repeat(300), true, None).unwrap();
        assert!(read_preview(&s, a).unwrap().can_check());
    }

    #[test]
    fn preview_loads_saved_fact_check() {
        use juttusihti_core::factcheck::{ClaimResult, FactCheck, Verdict};
        use juttusihti_core::pricing::{Billing, Provider};
        let (mut app, a, b) = app_with_articles();
        let fc = FactCheck {
            article_id: a,
            checked_at: 1_790_900_000,
            provider: Provider::Openai,
            model: "gpt-6.1-sol".into(),
            billing: Billing::ApiKey,
            prompt_version: 1,
            language: "fi".into(),
            web_search: false,
            claims: vec![ClaimResult {
                quote: "Q".into(),
                verdict: Verdict::Contradicted,
                reason: "R".into(),
                sources: vec![],
            }],
            guidelines: vec![],
            cost: Some(1234),
            lookup_problem: None,
        };
        app.db.shared().lock().unwrap().save_fact_check(&fc).unwrap();
        app.show_preview(a);
        assert_eq!(app.preview.as_ref().unwrap().fact_check.as_ref(), Some(&fc));
        let _ = app.view();
        assert!(app.fact_check.card_collapsed(a), "a card starts collapsed");
        let _ = app.update(Message::FactCheck(crate::fact_check::Msg::ToggleCard));
        assert!(!app.fact_check.card_collapsed(a));
        let _ = app.view();
        // A finished check reloads the list, and the preview while its article is shown.
        let done = |fc: &FactCheck| Message::FactCheck(crate::fact_check::Msg::Finished(a, Ok(Box::new(fc.clone()))));
        assert_eq!(app.update(done(&fc)).units(), 2);
        app.show_preview(b);
        assert_eq!(app.preview.as_ref().unwrap().fact_check, None);
        assert_eq!(app.update(done(&fc)).units(), 1);
    }

    #[test]
    fn listing_marks_flagged_articles() {
        use juttusihti_core::factcheck::{ClaimResult, FactCheck, Verdict};
        use juttusihti_core::pricing::{Billing, Provider};
        let (mut app, a, _b) = app_with_articles();
        let check = |verdict| FactCheck {
            article_id: a,
            checked_at: 1_790_900_000,
            provider: Provider::Openai,
            model: "gpt-6.1-sol".into(),
            billing: Billing::ApiKey,
            prompt_version: 1,
            language: "fi".into(),
            web_search: false,
            claims: vec![ClaimResult { quote: "Q".into(), verdict, reason: "R".into(), sources: vec![] }],
            guidelines: vec![],
            cost: None,
            lookup_problem: None,
        };
        let list = |app: &App| {
            let shared = app.db.shared();
            let s = shared.lock().unwrap();
            read_listing(&s, &app.list_query(), app.page).unwrap()
        };
        app.db.shared().lock().unwrap().save_fact_check(&check(Verdict::Contradicted)).unwrap();
        let listing = list(&app);
        assert_eq!(listing.flagged, [a].into_iter().collect());
        app.listing = listing;
        let _ = app.view();
        app.db.shared().lock().unwrap().save_fact_check(&check(Verdict::Supported)).unwrap();
        assert!(list(&app).flagged.is_empty());
    }

    #[test]
    fn read_changes_reload_category_counts_only_when_they_count_unread() {
        let (mut app, a, b) = app_with_articles();
        let relist = |app: &mut App| {
            let items = read_listing(&app.db.shared().lock().unwrap(), &app.list_query(), app.page).unwrap().items;
            app.listing.items = items;
        };
        app.show_preview(a);
        relist(&mut app);
        // All: the read state, and the feeds' unread counts; the category counts stay.
        let all = app.update(Message::ToggleRead).units();
        let open_all = app.update(Message::Open(b)).units();
        let _ = app.update(Message::SetUnreadOnly(true));
        app.show_preview(a);
        let unread = app.update(Message::ToggleRead).units();
        app.db.shared().lock().unwrap().set_read(b, false).unwrap();
        relist(&mut app);
        let open_unread = app.update(Message::Open(b)).units();
        assert_eq!(unread, all + 1, "Unread also reloads the category counts");
        assert_eq!(open_unread, open_all + 1);
    }

    #[test]
    fn mark_all_read_keeps_to_the_selected_category() {
        let (mut app, a, b) = app_with_articles();
        let l = {
            let shared = app.db.shared();
            let s = shared.lock().unwrap();
            let l = s.create_category("Tech").unwrap();
            s.set_article_category(a, Some(l)).unwrap();
            l
        };
        reload_categories(&mut app);
        select(&mut app, Selection::Category(l));
        let read = |app: &App, id| app.db.shared().lock().unwrap().article(id).unwrap().is_read;
        app.read_scope().apply(&app.db.shared().lock().unwrap()).unwrap();
        assert!(read(&app, a));
        assert!(!read(&app, b), "an article outside the category stays unread");
        // A search narrows it the same way; with neither, the whole scope is marked.
        select(&mut app, Selection::All);
        app.search_terms = vec!["nothing-matches-this".into()];
        app.read_scope().apply(&app.db.shared().lock().unwrap()).unwrap();
        assert!(!read(&app, b));
        app.search_terms.clear();
        app.read_scope().apply(&app.db.shared().lock().unwrap()).unwrap();
        assert!(read(&app, b));
    }

    #[test]
    fn c_toggles_the_sidebar_only_in_the_reader() {
        let (mut app, _) = app_with_feed();
        let _ = app.update(Message::ShowScreen(Screen::Settings));
        let _ = app.update(Message::Key(Key::Character("c".into()), Default::default()));
        assert!(app.categories.open, "c is not a shortcut on other screens");
    }

    #[test]
    fn a_tap_selects_once_and_leaves_no_drag_armed() {
        let (mut app, c) = app_with_categories();
        let nan = Point::new(f32::NAN, f32::NAN);
        // The row's own release and the window's release both arrive.
        for m in [DragMsg::Press(SidebarItem::Group(c.local), "Local".into(), nan), DragMsg::Release, DragMsg::Release]
        {
            let _ = app.update(Message::Categories(SidebarMsg::Drag(m)));
        }
        assert_eq!(app.category, Selection::Group(c.local));
        assert!(!app.categories.armed());
        let _ = app.categories.handle(SidebarMsg::Drag(DragMsg::Move(Point::new(0.0, 0.0))));
        let _ = app.categories.handle(SidebarMsg::Drag(DragMsg::Move(Point::new(0.0, 40.0))));
        assert_eq!(app.categories.ghost(), None, "no drag without a held button");
    }

    #[test]
    fn leaving_the_reader_or_hiding_the_sidebar_drops_a_pressed_row() {
        let (mut app, c) = app_with_categories();
        let nan = Point::new(f32::NAN, f32::NAN);
        let press =
            || Message::Categories(SidebarMsg::Drag(DragMsg::Press(SidebarItem::Group(c.tech), "Tech".into(), nan)));
        let _ = app.update(press());
        assert!(app.categories.armed());
        let _ = app.update(Message::ShowScreen(Screen::Settings));
        assert!(!app.categories.armed(), "another screen");
        let _ = app.update(Message::ShowScreen(Screen::Reader));
        let _ = app.update(press());
        let _ = app.update(Message::Categories(SidebarMsg::Toggle));
        assert!(!app.categories.armed(), "the sidebar was hidden");
    }

    #[test]
    fn news_combines_scope_and_unread() {
        let (mut app, feed) = app_with_feed();
        let _ = app.update(Message::SetScope(Scope::Feed(feed)));
        let _ = app.update(Message::SetUnreadOnly(true));
        assert_eq!(app.list_filter(), ListFilter { view: View::Unread, feed_id: Some(feed), folder_id: None });
    }

    #[test]
    fn saved_ignores_scope_and_news_remembers_it() {
        let (mut app, feed) = app_with_feed();
        let _ = app.update(Message::SetScope(Scope::Feed(feed)));
        let _ = app.update(Message::GoPlace(Place::Saved));
        assert_eq!(app.list_filter(), ListFilter { view: View::Saved, ..Default::default() });
        let _ = app.update(Message::ShowScreen(Screen::Reports));
        let _ = app.update(Message::GoPlace(Place::News));
        assert_eq!(app.list_filter().feed_id, Some(feed));
    }
}
