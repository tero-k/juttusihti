//! Geographic map: OpenStreetMap raster tiles (only when the user enables
//! them) with research locations. Places named by AI get coordinates from
//! Wikidata, but only once the user turns place lookups on; until then the
//! screen only explains what lookups send. The list shows where each
//! coordinate came from. The user can also place or clear a place by hand.
//! Each place is one marker; selecting it lists its stories beside the map.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use iced::mouse;
use iced::widget::canvas::{self, Cache, Frame, Geometry, Path, Stroke, Text};
use iced::widget::image::Handle;
use iced::widget::{Space, button, canvas as canvas_widget, column, container, pick_list, row, rule, scrollable, text};
use iced::{Center, Color, Element, Fill, Length, Point, Rectangle, Renderer, Size, Task as Cmd, Theme, Vector};
use juttusihti_ai::places::{LookupSummary, Wikidata, lookup_places};
use juttusihti_core::analysis::SessionSummary;
use juttusihti_core::map_places::{MapPlace, PlaceStory, group_places};
use juttusihti_core::places::{KEY_PLACE_LOOKUPS, country_by_code};
use juttusihti_core::review::LocationRow;
use juttusihti_core::{ArticleId, LocationRole, Status};
use juttusihti_fetch::tiles::{
    ATTRIBUTION, MAX_ZOOM, OSM_COPYRIGHT_URL, OSM_FIX_THE_MAP_URL, OSM_TILE_URL, TILE_SIZE, TileCache, TileClient,
    TileId, lonlat_to_world, visible_tiles, world_to_lonlat,
};

use crate::db::Db;
use crate::icons::Icon;
use crate::review::SessionChoice;
use crate::style::{self, SEMIBOLD, SIZE_BODY, SIZE_SMALL, SPACE};

pub const KEY_TILES_ENABLED: &str = "map_tiles_enabled";
pub const KEY_TILE_URL: &str = "tile_url";
/// Decoded tiles kept in memory; the disk cache holds the rest.
const MEMORY_TILES: usize = 400;

#[derive(Debug, Clone)]
pub enum Msg {
    Loaded(Result<Loaded, String>),
    LocationsLoaded(Result<Vec<LocationRow>, String>),
    Session(SessionChoice),
    EnableTiles(bool),
    EnableLookups,
    DisableLookups,
    LookUp,
    LookedUp(Result<LookupSummary, String>),
    OpenLink(String),
    Viewport(Size),
    Pan(Vector),
    PanEnd,
    Zoom(i8, Point),
    TileLoaded(TileId, Result<Vec<u8>, String>),
    /// Selects the place holding these location rows.
    SelectPlace(Vec<i64>),
    Deselect,
    PlacePlaceMode,
    MapClicked(f64, f64),
    ConfirmPlace,
    ClearPlace,
    /// Rejects one story's location rows.
    NotThisPlace(Vec<i64>),
    CenterOnPlace,
    Done(Result<(), String>),
    OpenUrl(&'static str),
    /// Handled by the app.
    OpenArticle(ArticleId),
    /// Handled by the app: a place name and the stories to list.
    ShowInReader(String, Vec<ArticleId>),
}

/// Sessions, tiles on, tile URL template, lookups on, places still without coordinates.
type Loaded = (Vec<SessionSummary>, bool, String, bool, usize);

/// Places offered for lookup in one pass.
const LOOKUP_LIMIT: u32 = 200;

/// Location rows read for the map.
const LOCATION_LIMIT: u32 = 50_000;

pub struct State {
    db: Db,
    tile_dir: PathBuf,
    client: Option<TileClient>,
    tiles_enabled: bool,
    lookups_enabled: bool,
    /// Places that still have no coordinates and could be looked up.
    unplaced: usize,
    looking_up: bool,
    /// Offer the places found before lookups were turned on.
    offer_existing: bool,
    lookup_result: Option<String>,
    template: String,
    center: (f64, f64),
    zoom: u8,
    size: Size,
    tiles: HashMap<TileId, Handle>,
    pending: HashSet<TileId>,
    failed: usize,
    sessions: Vec<SessionSummary>,
    session: Option<i64>,
    places: Vec<MapPlace>,
    /// More location rows exist than were read.
    at_limit: bool,
    /// The location rows of the selected place; empty when none is.
    selected: Vec<i64>,
    /// The next map click places the selected place.
    placing: bool,
    cache: Cache,
    error: Option<String>,
}

impl State {
    pub fn new(db: Db, tile_dir: PathBuf) -> Self {
        Self {
            db,
            tile_dir,
            client: None,
            tiles_enabled: false,
            lookups_enabled: false,
            unplaced: 0,
            looking_up: false,
            offer_existing: false,
            lookup_result: None,
            template: OSM_TILE_URL.into(),
            // Northern Europe.
            center: lonlat_to_world(18.0, 58.0),
            zoom: 4,
            size: Size::new(800.0, 600.0),
            tiles: HashMap::new(),
            pending: HashSet::new(),
            failed: 0,
            sessions: Vec::new(),
            session: None,
            places: Vec::new(),
            at_limit: false,
            selected: Vec::new(),
            placing: false,
            cache: Cache::new(),
            error: None,
        }
    }

    pub fn load(&self) -> Cmd<Msg> {
        let db = self.db.clone();
        let settings = Cmd::perform(
            async move {
                db.call(|s| -> juttusihti_core::Result<_> {
                    let enabled = s.setting(KEY_TILES_ENABLED)?.is_some_and(|v| v == "1");
                    let template = s.setting(KEY_TILE_URL)?.unwrap_or_else(|| OSM_TILE_URL.into());
                    let lookups = s.setting(KEY_PLACE_LOOKUPS)?.is_some_and(|v| v == "1");
                    let unplaced = s.count_places_to_look_up()? as usize;
                    Ok((s.recent_sessions(50)?, enabled, template, lookups, unplaced))
                })
                .await
            },
            Msg::Loaded,
        );
        Cmd::batch([settings, self.load_locations()])
    }

    fn load_locations(&self) -> Cmd<Msg> {
        let (db, session) = (self.db.clone(), self.session);
        Cmd::perform(async move { db.call(move |s| s.locations(session, LOCATION_LIMIT)).await }, Msg::LocationsLoaded)
    }

    fn act(
        &self,
        f: impl FnOnce(&mut juttusihti_core::store::Store) -> juttusihti_core::Result<()> + Send + 'static,
    ) -> Cmd<Msg> {
        let db = self.db.clone();
        Cmd::perform(async move { db.call(f).await }, Msg::Done)
    }

    fn selected_place(&self) -> Option<&MapPlace> {
        select_matching(&self.places, &self.selected).map(|i| &self.places[i])
    }

    pub fn has_selection(&self) -> bool {
        !self.selected.is_empty()
    }

    fn deselect(&mut self) {
        self.selected.clear();
        self.placing = false;
        self.cache.clear();
    }

    fn world_px(&self) -> f64 {
        f64::from(1u32 << self.zoom) * f64::from(TILE_SIZE)
    }

    /// Requests the tiles in the current viewport that are not loaded yet.
    fn request_tiles(&mut self) -> Cmd<Msg> {
        if !self.tiles_enabled {
            return Cmd::none();
        }
        if self.client.is_none() {
            match TileClient::new(&self.template, TileCache::new(self.tile_dir.clone())) {
                Ok(c) => self.client = Some(c),
                Err(e) => {
                    self.error = Some(e.to_string());
                    return Cmd::none();
                }
            }
        }
        let client = self.client.clone().expect("set above");
        let visible: Vec<TileId> =
            visible_tiles(self.center, self.zoom, self.size.width, self.size.height).into_iter().map(|t| t.0).collect();
        if self.tiles.len() > MEMORY_TILES {
            let keep: HashSet<TileId> = visible.iter().copied().collect();
            self.tiles.retain(|id, _| keep.contains(id));
        }
        let mut cmds = Vec::new();
        for id in visible {
            if self.tiles.contains_key(&id) || !self.pending.insert(id) {
                continue;
            }
            let c = client.clone();
            cmds.push(Cmd::perform(async move { c.tile(id).await.map_err(|e| e.to_string()) }, move |r| {
                Msg::TileLoaded(id, r)
            }));
        }
        Cmd::batch(cmds)
    }

    fn center_on(&mut self, lat: f64, lon: f64) -> Cmd<Msg> {
        self.center = lonlat_to_world(lon, lat);
        self.zoom = self.zoom.max(9);
        self.cache.clear();
        self.request_tiles()
    }

    pub fn update(&mut self, msg: Msg) -> Cmd<Msg> {
        match msg {
            Msg::Loaded(Ok((sessions, enabled, template, lookups, unplaced))) => {
                self.sessions = sessions;
                self.tiles_enabled = enabled;
                self.lookups_enabled = lookups;
                self.unplaced = unplaced;
                if template != self.template {
                    self.template = template;
                    self.client = None;
                    self.tiles.clear();
                }
                self.cache.clear();
                return self.request_tiles();
            }
            Msg::Loaded(Err(e)) | Msg::LocationsLoaded(Err(e)) | Msg::Done(Err(e)) => self.error = Some(e),
            Msg::LocationsLoaded(Ok(l)) => {
                self.at_limit = l.len() >= LOCATION_LIMIT as usize;
                self.places = group_places(&l);
                // Places may have moved, or left with a session change or a rejection.
                match self.selected_place().map(|p| p.row_ids.clone()) {
                    Some(rows) => self.selected = rows,
                    None => self.deselect(),
                }
                self.cache.clear();
            }
            Msg::Session(SessionChoice(id, _)) => {
                self.session = if id == 0 { None } else { Some(id) };
                return self.load_locations();
            }
            Msg::EnableTiles(on) => {
                self.tiles_enabled = on;
                self.cache.clear();
                let db = self.db.clone();
                let save = Cmd::perform(
                    async move { db.call(move |s| s.set_setting(KEY_TILES_ENABLED, if on { "1" } else { "0" })).await },
                    Msg::Done,
                );
                return Cmd::batch([save, self.request_tiles()]);
            }
            Msg::EnableLookups | Msg::DisableLookups => {
                let on = matches!(msg, Msg::EnableLookups);
                self.lookups_enabled = on;
                self.offer_existing = on;
                self.lookup_result = None;
                let db = self.db.clone();
                let save = Cmd::perform(
                    async move { db.call(move |s| s.set_setting(KEY_PLACE_LOOKUPS, if on { "1" } else { "0" })).await },
                    Msg::Done,
                );
                return save.chain(self.load());
            }
            Msg::LookUp => {
                if self.looking_up {
                    return Cmd::none();
                }
                self.looking_up = true;
                self.offer_existing = false;
                self.lookup_result = None;
                let store = self.db.shared();
                return Cmd::perform(
                    async move {
                        let wd = Wikidata::new()?;
                        Ok(lookup_places(&store, &wd, LOOKUP_LIMIT, |_, _| {}).await)
                    },
                    Msg::LookedUp,
                );
            }
            Msg::LookedUp(r) => {
                self.looking_up = false;
                match r {
                    Ok(summary) => self.lookup_result = Some(summary_line(&summary)),
                    Err(e) => self.error = Some(e),
                }
                return self.load();
            }
            Msg::OpenLink(url) => {
                let _ = open::that_detached(url);
            }
            Msg::Viewport(size) => {
                self.size = size;
                self.cache.clear();
                return self.request_tiles();
            }
            Msg::Pan(d) => {
                let px = self.world_px();
                self.center.0 = (self.center.0 - f64::from(d.x) / px).rem_euclid(1.0);
                self.center.1 = (self.center.1 - f64::from(d.y) / px).clamp(0.0, 1.0);
                self.cache.clear();
            }
            Msg::PanEnd => return self.request_tiles(),
            Msg::Zoom(dir, cursor) => {
                let new = (i16::from(self.zoom) + i16::from(dir)).clamp(1, i16::from(MAX_ZOOM)) as u8;
                if new == self.zoom {
                    return Cmd::none();
                }
                // Keep the world point under the cursor fixed.
                let off = (f64::from(cursor.x - self.size.width / 2.0), f64::from(cursor.y - self.size.height / 2.0));
                let px = self.world_px();
                let under = (self.center.0 + off.0 / px, self.center.1 + off.1 / px);
                self.zoom = new;
                let px = self.world_px();
                self.center = ((under.0 - off.0 / px).rem_euclid(1.0), (under.1 - off.1 / px).clamp(0.0, 1.0));
                self.cache.clear();
                return self.request_tiles();
            }
            Msg::TileLoaded(id, r) => {
                self.pending.remove(&id);
                match r {
                    Ok(bytes) => {
                        self.tiles.insert(id, Handle::from_bytes(bytes));
                        self.cache.clear();
                    }
                    Err(e) => {
                        self.failed += 1;
                        tracing::debug!(?id, error = %e, "tile failed");
                        if self.failed == 1 || self.failed.is_multiple_of(50) {
                            self.error = Some(format!("Some map tiles could not be loaded: {e}"));
                        }
                    }
                }
            }
            Msg::SelectPlace(rows) => {
                self.selected = rows;
                self.placing = false;
                self.cache.clear();
            }
            Msg::Deselect => {
                self.deselect();
                return self.request_tiles();
            }
            Msg::PlacePlaceMode => self.placing = !self.selected.is_empty(),
            Msg::MapClicked(lat, lon) => {
                if std::mem::take(&mut self.placing) {
                    let rows = self.selected.clone();
                    return self.act(move |s| s.set_locations_coordinates(&rows, Some((lat, lon))).map(|_| ()));
                }
            }
            Msg::ConfirmPlace => {
                let rows = self.selected.clone();
                return self.act(move |s| s.confirm_locations(&rows).map(|_| ()));
            }
            Msg::ClearPlace => {
                let rows = std::mem::take(&mut self.selected);
                self.deselect();
                return self.act(move |s| s.set_locations_coordinates(&rows, None).map(|_| ()));
            }
            Msg::NotThisPlace(rows) => return self.act(move |s| s.reject_locations(&rows).map(|_| ())),
            Msg::CenterOnPlace => {
                if let Some((lat, lon)) = self.selected_place().and_then(|p| p.coordinates) {
                    return self.center_on(lat, lon);
                }
            }
            Msg::Done(Ok(())) => return self.load_locations(),
            Msg::OpenUrl(url) => {
                let _ = open::that_detached(url);
            }
            Msg::OpenArticle(_) | Msg::ShowInReader(..) => {}
        }
        Cmd::none()
    }

    fn view_notice(&self) -> Element<'_, Msg> {
        let card = container(
            column![
                text(COLLECTED_FULL).size(SIZE_BODY).style(style::body),
                text(
                    "The map needs place lookups. To put places on the map, Juttusihti looks up the names of \
                     places found by AI on Wikidata, run by the Wikimedia Foundation. Only place names, the \
                     language to search in and the IDs of the items Wikidata found are sent, never article \
                     text, titles or links. Found coordinates are saved on this computer and deleted after \
                     180 days unused."
                )
                .size(SIZE_BODY)
                .style(style::body),
                style::main_button("Turn on place lookups", Some(Msg::EnableLookups)),
            ]
            .spacing(SPACE[2]),
        )
        .padding(SPACE[2])
        .style(style::card);
        let mut col = column![style::title("Map"), card].spacing(SPACE[2]).padding([SPACE[2], SPACE[3]]);
        if let Some(e) = &self.error {
            col = col.push(text(e).size(SIZE_SMALL).style(style::danger));
        }
        col.into()
    }

    pub fn view(&self) -> Element<'_, Msg> {
        if !self.lookups_enabled {
            return self.view_notice();
        }
        let mut sessions = vec![SessionChoice(0, "All locations".into())];
        sessions.extend(
            self.sessions.iter().map(|s| SessionChoice(s.id, format!("Session #{} · {}", s.id, s.range_label))),
        );
        let selected_session = sessions.iter().find(|c| c.0 == self.session.unwrap_or(0)).cloned();
        let host = self.template.split('/').nth(2).unwrap_or("the tile server").to_string();
        let tiles_note = if self.tiles_enabled {
            style::intro(
                format!("Tiles for the area you view are requested from {host}."),
                format!(
                    "Tiles for the area you view are requested from {host}, which sees your IP address and viewing \
                     area. Tiles are cached locally; nothing is downloaded in the background."
                ),
            )
        } else {
            style::note("Map tiles are off: only a coordinate grid is shown and nothing is sent anywhere.").into()
        };
        let mut top = column![
            row![
                style::title("Map"),
                pick_list(sessions, selected_session, Msg::Session)
                    .style(style::pick_list)
                    .menu_style(style::menu)
                    .text_size(SIZE_SMALL),
                style::check(self.tiles_enabled, format!("Load map tiles from {host}")).on_toggle(Msg::EnableTiles),
                style::check(true, "Look up places on Wikidata")
                    .on_toggle(|on| { if on { Msg::EnableLookups } else { Msg::DisableLookups } }),
            ]
            .spacing(SPACE[2])
            .align_y(Center),
            style::intro(COLLECTED, COLLECTED_FULL),
            tiles_note,
            self.view_lookup_line(),
        ]
        .spacing(SPACE[1])
        .padding([SPACE[2], SPACE[3]]);
        if self.placing {
            let name = self.selected_place().map_or("", |p| p.name.as_str());
            top = top.push(
                container(text(format!("Click the map where “{name}” is.")).size(SIZE_SMALL).style(style::body))
                    .padding([SPACE[0], SPACE[1]])
                    .style(style::card),
            );
        }
        if let Some(e) = &self.error {
            top = top.push(text(e).size(SIZE_SMALL).style(style::danger));
        }

        let program = MapCanvas { state: self };
        let canvas = canvas_widget(program).width(Fill).height(Fill);
        // Tiles overhang the canvas edges, and the CPU renderer clips images only to the enclosing
        // layer. A clipping stack draws every child after the first in a layer of its own bounded
        // by the map, so the tiles sit above an empty base; otherwise they paint over the rail,
        // the header and the places list.
        let mut map = if self.tiles_enabled {
            let markers = canvas_widget(MapMarkers { state: self }).width(Fill).height(Fill);
            let base = Space::new().width(Fill).height(Fill);
            column![iced::widget::stack![base, canvas, markers].clip(true)]
        } else {
            column![canvas]
        };
        let link = |label: &'static str, url: &'static str| {
            button(text(label).size(SIZE_SMALL).style(style::muted))
                .style(style::row)
                .padding([2.0, SPACE[1]])
                .on_press(Msg::OpenUrl(url))
        };
        let mut credits = row![].spacing(SPACE[1]);
        if self.tiles_enabled {
            credits = credits
                .push(link(ATTRIBUTION, OSM_COPYRIGHT_URL))
                .push(link("Report a map issue", OSM_FIX_THE_MAP_URL));
        }
        map = map.push(credits.push(link("Places: Wikidata", WIKIDATA_URL)));
        column![
            top,
            row![container(map).width(Length::FillPortion(3)), rule::vertical(1), self.view_side()].height(Fill)
        ]
        .into()
    }

    /// Counts, the look-up button or its progress, and the result of the last pass.
    fn view_lookup_line(&self) -> Element<'_, Msg> {
        let placed = self.places.iter().filter(|p| p.coordinates.is_some()).count();
        let mut line = row![style::note(format!("{} places found, {placed} on the map", self.places.len()))]
            .spacing(SPACE[2])
            .align_y(Center);
        if self.looking_up {
            line = line.push(style::note("Looking up places on Wikidata…"));
        } else if self.unplaced > 0 {
            let label = if self.offer_existing { "Look up the places already found" } else { "Look up places" };
            line = line.push(style::quiet_button(None, label, style::quiet, Some(Msg::LookUp)));
        }
        if let Some(r) = &self.lookup_result {
            line = line.push(style::note(r));
        }
        line.into()
    }

    fn view_side(&self) -> Element<'_, Msg> {
        let content = match self.selected_place() {
            Some(place) => self.view_place(place),
            None => self.view_all_places(),
        };
        scrollable(content).width(Length::FillPortion(1)).into()
    }

    /// Every place, one entry each.
    fn view_all_places(&self) -> Element<'_, Msg> {
        let mut col = column![style::note(
            "Places looked up automatically are AI suggestions: click one to see its stories and check it."
        )]
        .spacing(SPACE[1])
        .padding(SPACE[2]);
        if self.at_limit {
            col = col.push(style::note("Showing the first 50,000 places."));
        }
        for p in &self.places {
            let name = format!("{}{}", if p.ambiguous { "⚠ " } else { "" }, full_name(p));
            let label = source_label(p.coordinate_source.as_deref(), p.coordinates.is_some());
            let item = column![
                text(name).size(SIZE_BODY).font(SEMIBOLD),
                style::note(format!("{} · {label}", story_count(p.stories.len()))),
            ]
            .spacing(2);
            col = col.push(
                button(item)
                    .style(style::row)
                    .padding(SPACE[1])
                    .width(Fill)
                    .on_press(Msg::SelectPlace(p.row_ids.clone())),
            );
        }
        col.into()
    }

    /// One place: where it came from, what to do with it, and its stories.
    fn view_place<'a>(&'a self, p: &'a MapPlace) -> Element<'a, Msg> {
        let link = |label: String, msg: Msg| {
            button(text(label).size(SIZE_SMALL).style(style::muted)).style(style::row).padding(0).on_press(msg)
        };
        let source = p.coordinate_source.as_deref();
        let label = source_label(source, p.coordinates.is_some());
        let mut facts = row![style::note(format!("{} · ", story_count(p.stories.len())))].align_y(Center);
        facts = match source.and_then(wikidata_url) {
            Some(url) => facts.push(link(format!("{label} ↗"), Msg::OpenLink(url))),
            None => facts.push(style::note(label)),
        };
        let mut col = column![
            link("‹ All places".into(), Msg::Deselect),
            text(full_name(p)).size(SIZE_BODY).font(SEMIBOLD),
            facts
        ]
        .spacing(SPACE[1])
        .padding(SPACE[2]);
        // A user may have placed or cleared a place that still carries an old lookup note.
        if p.ambiguous && source.is_some_and(|s| s.starts_with("wikidata:")) {
            let note = p.lookup_note.as_deref().map(|n| format!(" {n}")).unwrap_or_default();
            col = col.push(style::note(format!("⚠ Several places have this name.{note}")));
        }
        let articles = p.stories.iter().map(|s| s.article_id).collect();
        col = col.push(style::quiet_button(
            None,
            "Show in reading list",
            style::quiet,
            Some(Msg::ShowInReader(p.name.clone(), articles)),
        ));
        let mut actions = row![].spacing(SPACE[0]);
        if !p.confirmed {
            actions = actions.push(style::quiet_button(
                Some(Icon::Check),
                "Confirm all",
                style::quiet,
                Some(Msg::ConfirmPlace),
            ));
        }
        actions = actions.push(style::quiet_button(None, "Place on map", style::quiet, Some(Msg::PlacePlaceMode)));
        if p.coordinates.is_some() {
            actions = actions
                .push(style::quiet_button(None, "Go to", style::quiet, Some(Msg::CenterOnPlace)))
                .push(style::quiet_button(None, "Clear", style::quiet, Some(Msg::ClearPlace)));
        }
        col = col.push(actions.wrap());
        for story in &p.stories {
            col = col.push(rule::horizontal(1)).push(view_story(story));
        }
        col.push(rule::horizontal(1))
            .push(style::note("Only stories the AI has analysed for people and places are listed."))
            .into()
    }
}

/// One story of a place: why it is there, and a way to read or drop it.
fn view_story(s: &PlaceStory) -> Element<'_, Msg> {
    let roles = s.roles.iter().map(|r| role_label(*r)).collect::<Vec<_>>().join(", ");
    let status = if s.status == Status::Confirmed { "confirmed" } else { "AI suggestion" };
    let date = crate::format::list_date(s.effective_at);
    let mut item = column![
        style::note(format!("{} · {date} · {roles} · {status}", s.feed_name)),
        button(text(&s.title).size(SIZE_BODY))
            .style(style::row)
            .padding(0)
            .width(Fill)
            .on_press(Msg::OpenArticle(s.article_id)),
    ]
    .spacing(2);
    if let Some(e) = &s.evidence {
        item = item.push(text(format!("“{e}”")).size(SIZE_SMALL).style(style::faint));
    }
    item.push(style::quiet_button(None, "Not this place", style::quiet, Some(Msg::NotThisPlace(s.row_ids.clone()))))
        .into()
}

/// "Ruka, Finland", so places of one name can be told apart. A country is just its name.
fn full_name(p: &MapPlace) -> String {
    let is_country = p.coordinate_source.as_deref() == Some("country-list");
    match p.country.as_deref().and_then(country_by_code) {
        Some(c) if !is_country => format!("{}, {}", p.name, c.en),
        _ => p.name.clone(),
    }
}

fn story_count(n: usize) -> String {
    if n == 1 { "1 story".into() } else { format!("{n} stories") }
}

/// The place that shares the most location rows with `selected`, if any does.
pub fn select_matching(places: &[MapPlace], selected: &[i64]) -> Option<usize> {
    let selected: HashSet<i64> = selected.iter().copied().collect();
    if selected.is_empty() {
        return None;
    }
    let shared = |p: &MapPlace| p.row_ids.iter().filter(|id| selected.contains(id)).count();
    places
        .iter()
        .enumerate()
        .map(|(i, p)| (shared(p), std::cmp::Reverse(i)))
        .max()
        .filter(|(n, _)| *n > 0)
        .map(|(_, i)| i.0)
}

fn marker_label(name: &str, stories: usize) -> String {
    if stories > 1 { format!("{name} · {stories}") } else { name.to_string() }
}

/// How places get from articles to the map, in one line.
const COLLECTED: &str =
    "Places are collected from your articles by AI, when you run an analysis with People & places on.";
/// The same in full, behind the "?".
const COLLECTED_FULL: &str = "When you run an AI analysis with People & places on, the AI reads the articles you chose \
     (their headlines, descriptions or full text, depending on the run) and lists the places they mention. For each \
     one it notes the words in the article that name it, whether the story happened there or only mentions it, and \
     the country when it can tell. The AI never gives coordinates: countries come from a built-in list, and towns \
     and villages are looked up by name on Wikidata. Articles you have not analysed are not on the map, and the AI \
     can be wrong: click a place to check its stories.";

const WIKIDATA_URL: &str = "https://www.wikidata.org/";

/// Where a place's coordinates came from, for the places list.
fn source_label(source: Option<&str>, has_coordinates: bool) -> &'static str {
    match source {
        Some(s) if s.starts_with("wikidata:") => "Wikidata",
        Some("country-list") => "Country list (from Wikidata)",
        Some("user") => "Placed by you",
        Some("not-found") => "Not found on Wikidata",
        Some("cleared") => "Not placed (cleared)",
        _ if has_coordinates => "Placed",
        _ => "Not placed",
    }
}

/// The Wikidata page behind a `wikidata:Q…` source, when it is well formed.
fn wikidata_url(source: &str) -> Option<String> {
    let id = source.strip_prefix("wikidata:")?;
    let digits = id.strip_prefix('Q')?;
    (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
        .then(|| format!("https://www.wikidata.org/wiki/{id}"))
}

/// One line for the end of a lookup pass; a stop reason replaces the counts.
fn summary_line(s: &LookupSummary) -> String {
    if let Some(reason) = &s.stopped {
        return format!("Place lookup stopped: {reason}. The rest stay unplaced and are tried next time.");
    }
    let mut parts = vec![format!("Placed {}", s.placed)];
    if s.not_found > 0 {
        parts.push(format!("{} not found on Wikidata", s.not_found));
    }
    if s.from_saved > 0 {
        parts.push(format!("{} from saved places", s.from_saved));
    }
    parts.join(" · ")
}

fn role_label(r: LocationRole) -> &'static str {
    match r {
        LocationRole::Event => "event location",
        LocationRole::Publisher => "publisher location",
        LocationRole::EntityAssociated => "associated with an entity",
        LocationRole::Mentioned => "mentioned",
    }
}

struct MapCanvas<'a> {
    state: &'a State,
}

/// Pointer travel, in pixels, that still counts as a click.
const CLICK_SLOP: f32 = 3.0;

#[derive(Default)]
pub struct Interaction {
    drag: Option<Point>,
    last_size: Option<Size>,
    /// Where the button went down, until the pointer moves far enough to be a pan.
    pressed: Option<Point>,
}

impl MapCanvas<'_> {
    fn left_top(&self, size: Size) -> (f64, f64) {
        let px = self.state.world_px();
        (
            self.state.center.0 * px - f64::from(size.width) / 2.0,
            self.state.center.1 * px - f64::from(size.height) / 2.0,
        )
    }

    /// Screen position of a coordinate, choosing the world copy nearest the centre.
    fn to_screen(&self, size: Size, lat: f64, lon: f64) -> Point {
        let px = self.state.world_px();
        let (wx, wy) = lonlat_to_world(lon, lat);
        let mut dx = wx - self.state.center.0;
        if dx > 0.5 {
            dx -= 1.0;
        } else if dx < -0.5 {
            dx += 1.0;
        }
        Point::new(size.width / 2.0 + (dx * px) as f32, size.height / 2.0 + ((wy - self.state.center.1) * px) as f32)
    }

    fn to_lonlat(&self, size: Size, p: Point) -> (f64, f64) {
        let px = self.state.world_px();
        let (left, top) = self.left_top(size);
        world_to_lonlat((left + f64::from(p.x)) / px, (top + f64::from(p.y)) / px)
    }

    /// Placed places in drawing order: the selected one last, so it is on top.
    fn drawn(&self) -> impl DoubleEndedIterator<Item = (&MapPlace, (f64, f64))> {
        let selected = self.state.selected_place().map(|p| p as *const MapPlace);
        let is_selected = move |p: &MapPlace| Some(p as *const MapPlace) == selected;
        let placed = move || self.state.places.iter().filter_map(|p| Some((p, p.coordinates?)));
        placed().filter(move |(p, _)| !is_selected(p)).chain(placed().filter(move |(p, _)| is_selected(p)))
    }

    /// The topmost marker under the pointer.
    fn hit(&self, size: Size, p: Point) -> Option<&MapPlace> {
        self.drawn().rev().find(|(_, (la, lo))| self.to_screen(size, *la, *lo).distance(p) <= 9.0).map(|(m, _)| m)
    }
}

impl MapCanvas<'_> {
    /// One marker: a solid dot with a white edge when confirmed, a ring when
    /// only suggested, plus its name when selected or zoomed in.
    fn draw_marker(
        &self,
        frame: &mut Frame,
        size: Size,
        place: &MapPlace,
        selected: bool,
        data: &crate::style::DataColors,
        label_color: Color,
    ) {
        let Some((lat, lon)) = place.coordinates else { return };
        let p = self.to_screen(size, lat, lon);
        let color = match place.role {
            LocationRole::Event => data.clay,
            LocationRole::Publisher => data.amber,
            LocationRole::EntityAssociated => data.sage,
            LocationRole::Mentioned => data.slate,
        };
        let dot = Path::circle(p, if selected { 8.0 } else { 6.0 });
        if place.confirmed {
            frame.fill(&dot, color);
            frame.stroke(&dot, Stroke::default().with_width(1.5).with_color(Color::WHITE));
        } else {
            frame.fill(&dot, Color { a: 0.35, ..color });
            frame.stroke(&dot, Stroke::default().with_width(2.0).with_color(color));
        }
        if selected || self.state.zoom >= 7 {
            frame.fill_text(Text {
                content: marker_label(&place.name, place.stories.len()),
                position: Point::new(p.x + 9.0, p.y - 7.0),
                color: label_color,
                size: SIZE_SMALL.into(),
                ..Text::default()
            });
        }
    }

    fn draw_markers(&self, frame: &mut Frame, size: Size, data: &crate::style::DataColors, label_color: Color) {
        let selected = self.state.selected_place().map(|p| p as *const MapPlace);
        for (place, _) in self.drawn() {
            self.draw_marker(frame, size, place, Some(place as *const MapPlace) == selected, data, label_color);
        }
    }
}

/// Markers, labels and the attribution drawn in a layer above the map tiles: a canvas draws images above
/// its own shapes, so with tiles on the dots must live in a second canvas.
struct MapMarkers<'a> {
    state: &'a State,
}

impl canvas::Program<Msg> for MapMarkers<'_> {
    type State = ();

    fn draw(
        &self,
        _st: &(),
        renderer: &Renderer,
        theme: &Theme,
        bounds: Rectangle,
        _c: mouse::Cursor,
    ) -> Vec<Geometry> {
        let data = crate::style::data_colors(theme);
        let map = MapCanvas { state: self.state };
        let size = bounds.size();
        let mut frame = Frame::new(renderer, size);
        map.draw_markers(&mut frame, size, &data, Color::from_rgb(0.1, 0.1, 0.1));
        // Attribution on the map itself, bottom-right.
        let w = 214.0;
        frame.fill_rectangle(
            Point::new(size.width - w, size.height - 20.0),
            Size::new(w, 20.0),
            Color::from_rgba(1.0, 1.0, 1.0, 0.8),
        );
        frame.fill_text(Text {
            content: ATTRIBUTION.into(),
            position: Point::new(size.width - w + 6.0, size.height - 18.0),
            color: Color::from_rgb(0.1, 0.1, 0.1),
            size: SIZE_SMALL.into(),
            ..Text::default()
        });
        vec![frame.into_geometry()]
    }
}

impl canvas::Program<Msg> for MapCanvas<'_> {
    type State = Interaction;

    fn update(
        &self,
        st: &mut Interaction,
        event: &canvas::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Msg>> {
        if st.last_size != Some(bounds.size()) {
            st.last_size = Some(bounds.size());
            return Some(canvas::Action::publish(Msg::Viewport(bounds.size())));
        }
        let pos = cursor.position_in(bounds);
        match event {
            canvas::Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                let p = pos?;
                let y = match delta {
                    mouse::ScrollDelta::Lines { y, .. } | mouse::ScrollDelta::Pixels { y, .. } => *y,
                };
                let dir = if y > 0.0 {
                    1
                } else if y < 0.0 {
                    -1
                } else {
                    return None;
                };
                Some(canvas::Action::publish(Msg::Zoom(dir, p)).and_capture())
            }
            canvas::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let p = pos?;
                if self.state.placing {
                    let (lon, lat) = self.to_lonlat(bounds.size(), p);
                    return Some(canvas::Action::publish(Msg::MapClicked(lat, lon)).and_capture());
                }
                if let Some(place) = self.hit(bounds.size(), p) {
                    return Some(canvas::Action::publish(Msg::SelectPlace(place.row_ids.clone())).and_capture());
                }
                st.drag = Some(p);
                st.pressed = Some(p);
                Some(canvas::Action::capture())
            }
            canvas::Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                let (Some(start), Some(p)) = (st.drag, pos) else { return None };
                if st.pressed.is_some_and(|at| at.distance(p) <= CLICK_SLOP) {
                    return None;
                }
                st.pressed = None;
                st.drag = Some(p);
                Some(canvas::Action::publish(Msg::Pan(p - start)).and_capture())
            }
            canvas::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                st.drag.take()?;
                // A click on empty map deselects; a drag was a pan.
                let msg = if st.pressed.take().is_some() { Msg::Deselect } else { Msg::PanEnd };
                Some(canvas::Action::publish(msg).and_capture())
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        _st: &Interaction,
        renderer: &Renderer,
        theme: &Theme,
        bounds: Rectangle,
        _c: mouse::Cursor,
    ) -> Vec<Geometry> {
        let pal = theme.palette();
        let data = crate::style::data_colors(theme);
        let s = self.state;
        let geometry = s.cache.draw(renderer, bounds.size(), |frame: &mut Frame| {
            let size = bounds.size();
            frame.fill_rectangle(Point::ORIGIN, size, Color { a: 1.0, ..pal.background });
            if s.tiles_enabled {
                for (id, x, y) in visible_tiles(s.center, s.zoom, size.width, size.height) {
                    if let Some(h) = s.tiles.get(&id) {
                        frame.draw_image(Rectangle::new(Point::new(x, y), Size::new(TILE_SIZE, TILE_SIZE)), h);
                    }
                }
            } else {
                // Reference grid every 10° (30° when zoomed far out).
                let step = if s.zoom <= 3 { 30.0 } else { 10.0 };
                let grid = Stroke::default().with_color(Color { a: 0.15, ..pal.text });
                let mut lon = -180.0;
                while lon <= 180.0 {
                    let a = self.to_screen(size, 85.0, lon);
                    let b = self.to_screen(size, -85.0, lon);
                    frame.stroke(&Path::line(a, b), grid);
                    lon += step;
                }
                let mut lat = -80.0;
                while lat <= 80.0 {
                    let a = self.to_screen(size, lat, -179.9);
                    let b = self.to_screen(size, lat, 179.9);
                    frame.stroke(&Path::line(Point::new(0.0, a.y), Point::new(size.width, b.y)), grid);
                    frame.fill_text(Text {
                        content: format!("{lat}°"),
                        position: Point::new(4.0, a.y - 14.0),
                        color: Color { a: 0.5, ..pal.text },
                        size: SIZE_SMALL.into(),
                        ..Text::default()
                    });
                    lat += step;
                }
            }
            if !s.tiles_enabled {
                self.draw_markers(frame, size, &data, pal.text);
            }
        });
        vec![geometry]
    }

    fn mouse_interaction(&self, st: &Interaction, bounds: Rectangle, cursor: mouse::Cursor) -> mouse::Interaction {
        match cursor.position_in(bounds) {
            Some(_) if self.state.placing => mouse::Interaction::Crosshair,
            Some(_) if st.drag.is_some() => mouse::Interaction::Grabbing,
            Some(p) if self.hit(bounds.size(), p).is_some() => mouse::Interaction::Pointer,
            Some(_) => mouse::Interaction::Grab,
            None => mouse::Interaction::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(name: &str, rows: &[i64], coordinates: Option<(f64, f64)>) -> MapPlace {
        MapPlace {
            name: name.into(),
            coordinates,
            coordinate_source: None,
            ambiguous: false,
            lookup_note: None,
            country: None,
            confirmed: false,
            role: LocationRole::Event,
            row_ids: rows.to_vec(),
            stories: Vec::new(),
        }
    }

    #[test]
    fn selection_follows_rows_after_they_move() {
        let after = [place("Kemi", &[3], Some((65.7, 24.6))), place("Oulu", &[1, 2], Some((60.0, 20.0)))];
        assert_eq!(select_matching(&after, &[1, 2]), Some(1));
    }

    #[test]
    fn selection_ignores_other_places_rows() {
        let places = [place("Y", &[3], None), place("X", &[1, 2], None)];
        assert_eq!(select_matching(&places, &[1, 2]), Some(1));
        assert_eq!(select_matching(&places, &[]), None);
    }

    #[test]
    fn selection_drops_when_no_rows_remain() {
        assert_eq!(select_matching(&[place("Y", &[3], None)], &[1, 2]), None);
        assert_eq!(select_matching(&[], &[1, 2]), None);
    }

    #[test]
    fn a_place_is_named_with_its_country() {
        let mut p = place("Ruka", &[1], Some((66.2, 29.1)));
        assert_eq!(full_name(&p), "Ruka");
        p.country = Some("FI".into());
        assert_eq!(full_name(&p), "Ruka, Finland");
        p.name = "Suomi".into();
        p.coordinate_source = Some("country-list".into());
        assert_eq!(full_name(&p), "Suomi");
    }

    #[test]
    fn marker_label_shows_count_only_above_one() {
        assert_eq!(marker_label("Oulu", 5), "Oulu · 5");
        assert_eq!(marker_label("Oulu", 1), "Oulu");
    }

    fn row(id: i64, article_id: i64, name: &str, coordinates: Option<(f64, f64)>) -> LocationRow {
        LocationRow {
            id,
            article_id,
            article_title: format!("Story {article_id}"),
            feed_name: "Kaleva".into(),
            effective_at: 1_790_812_800 + article_id,
            place_name: name.into(),
            country: None,
            coordinates,
            role: LocationRole::Event,
            evidence: Some("Oulussa".into()),
            coordinate_source: None,
            ambiguous: false,
            origin: juttusihti_core::Origin::Ai,
            status: Status::Suggested,
            lookup_note: None,
            found_country: None,
        }
    }

    fn state() -> State {
        let store = juttusihti_core::store::Store::open_in_memory().unwrap();
        State::new(Db::new(store), PathBuf::new())
    }

    #[test]
    fn reloading_keeps_or_drops_the_selected_place() {
        let mut s = state();
        s.lookups_enabled = true;
        let oulu = Some((65.0, 25.5));
        let _ = s.update(Msg::LocationsLoaded(Ok(vec![row(1, 1, "Oulu", oulu), row(2, 2, "Oulu", oulu)])));
        let _ = s.view();
        let _ = s.update(Msg::SelectPlace(vec![1, 2]));
        let _ = s.view();
        // One story was rejected: the panel stays on the place.
        let _ = s.update(Msg::LocationsLoaded(Ok(vec![row(2, 2, "Oulu", oulu)])));
        assert_eq!(s.selected, vec![2]);
        let _ = s.update(Msg::PlacePlaceMode);
        assert!(s.placing);
        // Another session without this place: nothing is selected or about to be placed.
        let _ = s.update(Msg::LocationsLoaded(Ok(vec![row(9, 9, "Kemi", None)])));
        assert!(s.selected.is_empty() && !s.placing);
    }

    #[test]
    fn the_selected_marker_is_on_top() {
        let mut s = state();
        let (a, b) = ((58.0, 18.0), (58.0, 18.0001));
        let _ = s.update(Msg::LocationsLoaded(Ok(vec![row(1, 1, "A", Some(a)), row(2, 2, "B", Some(b))])));
        let size = Size::new(800.0, 600.0);
        let at = Point::new(400.0, 300.0);
        let top = |s: &State| MapCanvas { state: s }.hit(size, at).map(|p| p.name.clone());
        assert_eq!(top(&s).as_deref(), Some("B"), "the last drawn wins");
        let _ = s.update(Msg::SelectPlace(vec![1]));
        assert_eq!(top(&s).as_deref(), Some("A"));
    }

    #[test]
    fn source_labels() {
        assert_eq!(source_label(Some("wikidata:Q1757"), true), "Wikidata");
        assert_eq!(source_label(Some("country-list"), true), "Country list (from Wikidata)");
        assert_eq!(source_label(Some("user"), true), "Placed by you");
        assert_eq!(source_label(Some("not-found"), false), "Not found on Wikidata");
        assert_eq!(source_label(Some("cleared"), false), "Not placed (cleared)");
        assert_eq!(source_label(None, false), "Not placed");
    }

    #[test]
    fn wikidata_links() {
        assert_eq!(wikidata_url("wikidata:Q1757").as_deref(), Some("https://www.wikidata.org/wiki/Q1757"));
        assert_eq!(wikidata_url("wikidata:Q1757x"), None);
        assert_eq!(wikidata_url("user"), None);
    }

    #[test]
    fn summary_lines() {
        let s = LookupSummary { placed: 41, not_found: 12, from_saved: 3, ..LookupSummary::default() };
        assert_eq!(summary_line(&s), "Placed 41 · 12 not found on Wikidata · 3 from saved places");
        let s = LookupSummary { stopped: Some("Wikidata is busy".into()), ..LookupSummary::default() };
        assert_eq!(
            summary_line(&s),
            "Place lookup stopped: Wikidata is busy. The rest stay unplaced and are tried next time."
        );
    }
}
