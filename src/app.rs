//! The map window: Spotter-style station map drawn natively with egui.

use crate::basemap::{BBox, BaseMap};
use crate::client::Client;
use crate::geo;
use crate::grid;
use crate::groups;
use std::collections::HashMap;
use crate::licence::{self, Licences, UpdateState};
use crate::model::{Model, looks_like_call, now_ms};
use crate::msglog;
use crate::mcforms::{self, Catalog};
use crate::stations::{self, Kind, Loc, McHeard, Qso, StationView};
use crate::tiles::TileLayer;

mod tile_download;
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Key, Mesh, Pos2, Rect, RichText, Sense, Shape, Stroke, Vec2,
};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const MIN_ZOOM: f64 = 1.0;
const MAX_ZOOM: f64 = 18.0;
/// Rebuild the station list at least this often, so ages and the time
/// window stay right even when nothing new is heard.
const REBUILD_EVERY: Duration = Duration::from_secs(15);

const WINDOWS: &[(i64, &str)] = &[
    (15, "15 min"),
    (30, "30 min"),
    (60, "1 hour"),
    (120, "2 hours"),
    (180, "3 hours"),
    (360, "6 hours"),
    (720, "12 hours"),
    (1440, "24 hours"),
    (10080, "7 days"),
];

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
pub enum Filter {
    All,
    IHear,
    Mutual,
    Heartbeat,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
pub enum ThemeChoice {
    Auto,
    Dark,
    Light,
}

/// Lowest tile brightness the slider offers, percent.
const TILE_BRIGHTNESS_MIN: u8 = 15;

/// Saved between runs in ~/.config/JS8-MapAware/settings.json.
#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Settings {
    pub cx: f64,
    pub cy: f64,
    pub zoom: f64,
    pub filter: Filter,
    pub window_min: i64,
    pub labels: bool,
    pub lines: bool,
    /// Dashed lines between other stations working each other.
    pub qso_lines: bool,
    /// Labels menu: StatRep / MCForm / QSO badges, place names, legend.
    pub sr_badges: bool,
    pub mcf_badges: bool,
    pub qso_badges: bool,
    pub place_names: bool,
    pub legend: bool,
    pub theme: ThemeChoice,
    /// Draw map tiles from `tile_folder` over the built-in map.
    pub use_tiles: bool,
    /// The folder the user chose (MBTiles files or a z/x/y folder).
    pub tile_folder: Option<PathBuf>,
    /// Tile brightness in the dark theme, percent (100 = as they are).
    pub tile_brightness: u8,
    /// Watched JS8Call groups and their colors.
    pub groups: Vec<WatchedGroup>,
    /// The groups were filled from JS8Call once (don't refill after the
    /// user removes them all).
    pub groups_seeded: bool,
    /// Color tabs on callsigns for the groups a station sent to.
    pub group_colors: bool,
    /// Show only the members of this group.
    pub group_filter: Option<String>,
    /// Where the window was when it closed: [x, y, width, height]
    /// (x, y = top-left of the frame; width, height = inside size).
    pub window: Option<[f32; 4]>,
    pub window_maximized: bool,
    /// Screen pixels per window point when it was saved (display scaling).
    pub window_scale: f32,
    /// Download Map Tiles: another server (else the USGS National Map),
    /// which USGS map, the other server's address, where to save, zooms.
    pub dl_custom: bool,
    pub dl_usgs_map: usize,
    pub dl_url: String,
    pub dl_folder: Option<PathBuf>,
    pub dl_min_z: u8,
    pub dl_max_z: u8,
    /// Where JS8Call's API is: IP address (or computer name) and TCP port.
    pub js8_host: String,
    pub js8_port: u16,
}

/// JS8Call's own defaults for its TCP API.
pub const JS8_DEFAULT_HOST: &str = "127.0.0.1";
pub const JS8_DEFAULT_PORT: u16 = 2442;

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct WatchedGroup {
    pub name: String,
    pub color: [u8; 3],
}

impl Default for Settings {
    fn default() -> Self {
        let (cx, cy) = geo::to_world(39.0, -96.0);
        Settings {
            cx,
            cy,
            zoom: 3.6,
            filter: Filter::All,
            window_min: 120,
            labels: true,
            lines: true,
            qso_lines: true,
            sr_badges: true,
            mcf_badges: true,
            qso_badges: true,
            place_names: true,
            legend: true,
            theme: ThemeChoice::Auto,
            use_tiles: false,
            tile_folder: None,
            tile_brightness: 50,
            groups: Vec::new(),
            groups_seeded: false,
            group_colors: true,
            group_filter: None,
            window: None,
            window_maximized: false,
            window_scale: 1.0,
            dl_custom: false,
            dl_usgs_map: 0,
            dl_url: String::new(),
            dl_folder: None,
            dl_min_z: 0,
            dl_max_z: 12,
            js8_host: JS8_DEFAULT_HOST.into(),
            js8_port: JS8_DEFAULT_PORT,
        }
    }
}

fn settings_path() -> PathBuf {
    dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join("JS8-MapAware").join("settings.json")
}

impl Settings {
    fn load() -> Option<Settings> {
        let text = std::fs::read_to_string(settings_path()).ok()?;
        Self::parse(&text)
    }
    fn parse(text: &str) -> Option<Settings> {
        let v: serde_json::Value = serde_json::from_str(text).ok()?;
        // Older versions had a "Darken tiles" tick box; off = full brightness.
        let undimmed = v.get("tile_brightness").is_none() && v.get("dim_tiles") == Some(&serde_json::Value::Bool(false));
        let mut s: Settings = serde_json::from_value(v).ok()?;
        if undimmed {
            s.tile_brightness = 100;
        }
        s.tile_brightness = s.tile_brightness.clamp(TILE_BRIGHTNESS_MIN, 100);
        if s.js8_host.trim().is_empty() {
            s.js8_host = JS8_DEFAULT_HOST.into();
        }
        if s.js8_port == 0 {
            s.js8_port = JS8_DEFAULT_PORT;
        }
        Some(s)
    }
    fn save(&self) {
        let p = settings_path();
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        if let Ok(t) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(p, t);
        }
    }
}

/// The window place and size saved when MapAware last closed, for main.rs:
/// (top-left, inside size, maximized). If the screen it was on is no longer
/// attached, it is moved onto the main screen (see `screens::place`).
pub fn saved_window() -> Option<(Pos2, Vec2, bool)> {
    let s = Settings::load()?;
    let [x, y, w, h] = s.window?;
    if !(x.is_finite() && y.is_finite() && w >= 200.0 && h >= 150.0) {
        return None;
    }
    // Screens are listed in pixels; the window is saved in points.
    let k = if s.window_scale.is_finite() && s.window_scale > 0.1 { s.window_scale } else { 1.0 };
    let (x, y, w, h) = crate::screens::place(x * k, y * k, w * k, h * k, &crate::screens::list());
    Some((Pos2::new(x / k, y / k), Vec2::new(w / k, h / k), s.window_maximized))
}

/// How strongly to draw a QSO line or outline `age_ms` after its last
/// message: full for 15 minutes, dim until 30, then not at all (None).
pub fn qso_fade(age_ms: i64) -> Option<f32> {
    if age_ms < QSO_DIM_MS {
        Some(1.0)
    } else if age_ms < QSO_GONE_MS {
        Some(0.4)
    } else {
        None
    }
}

/// Map colors for one theme.
struct Palette {
    ocean: Color32,
    land: Color32,
    border: Color32,
    state: Color32,
    country_text: Color32,
    place_text: Color32,
    place_dot: Color32,
    chip_text: Color32,
}

const DARK: Palette = Palette {
    ocean: Color32::from_rgb(0x0a, 0x1c, 0x28),
    land: Color32::from_rgb(0x17, 0x2c, 0x36),
    border: Color32::from_rgb(0x3d, 0x63, 0x73),
    state: Color32::from_rgb(0x28, 0x45, 0x52),
    country_text: Color32::from_rgb(0x6f, 0x8f, 0x9e),
    place_text: Color32::from_rgb(0x8c, 0xa5, 0xb3),
    place_dot: Color32::from_rgb(0x5f, 0x7d, 0x8a),
    chip_text: Color32::from_rgb(0xe8, 0xf1, 0xf6),
};

const LIGHT: Palette = Palette {
    ocean: Color32::from_rgb(0xc6, 0xdd, 0xea),
    land: Color32::from_rgb(0xf3, 0xf1, 0xea),
    border: Color32::from_rgb(0x8d, 0x96, 0x9e),
    state: Color32::from_rgb(0xc4, 0xc8, 0xcc),
    country_text: Color32::from_rgb(0x6b, 0x74, 0x7c),
    place_text: Color32::from_rgb(0x44, 0x4c, 0x53),
    place_dot: Color32::from_rgb(0x72, 0x7a, 0x81),
    chip_text: Color32::from_rgb(0x10, 0x18, 0x20),
};

/// Spotter's station colors (js8map_theme.py COLORS).
fn kind_color(k: Kind, dark: bool) -> Color32 {
    match (k, dark) {
        (Kind::Heard, true) => Color32::from_rgb(0x40, 0xc4, 0xff),
        (Kind::Heard, false) => Color32::from_rgb(0x02, 0x77, 0xbd),
        (Kind::Mutual, true) => Color32::from_rgb(0xf5, 0xa6, 0x23),
        (Kind::Mutual, false) => Color32::from_rgb(0xe6, 0x51, 0x00),
    }
}
fn kind_chip_bg(k: Kind, dark: bool) -> Color32 {
    match (k, dark) {
        (Kind::Heard, true) => Color32::from_rgb(0x0d, 0x3a, 0x5c),
        (Kind::Mutual, true) => Color32::from_rgb(0x3d, 0x2a, 0x08),
        (Kind::Heard, false) => Color32::from_rgb(0xe1, 0xf2, 0xfd),
        (Kind::Mutual, false) => Color32::from_rgb(0xff, 0xec, 0xd6),
    }
}
const HB_GOLD: Color32 = Color32::from_rgb(0xff, 0xd7, 0x00);
const MY_COLOR: Color32 = Color32::from_rgb(0xff, 0x44, 0x22);
/// The StatRep badge (CommStat's report came in for this station).
const STATREP_RED: Color32 = Color32::from_rgb(0xe5, 0x39, 0x35);

/// The dark edge under a line `width` wide, drawn over map tiles.
fn line_edge(width: f32, strength: f32) -> Stroke {
    Stroke::new(width + 2.4, Color32::from_black_alpha((165.0 * strength) as u8))
}

/// QSO lines (other stations working each other).
const QSO_TEAL: Color32 = Color32::from_rgb(0x26, 0xc6, 0xda);
/// Callsign outline for a station in a QSO with another station.
const QSO_PINK: Color32 = Color32::from_rgb(0xff, 0x5c, 0xb8);
/// A QSO older than this is drawn dimmer; older than QSO_GONE_MS, not at all.
const QSO_DIM_MS: i64 = 15 * 60_000;
const QSO_GONE_MS: i64 = 30 * 60_000;

/// MCForm color by series, like Spotter: 1xx station / net, 3xx
/// situation, 5xx area assessment, 7xx group forms, anything else gray.
fn mcf_color(form_id: &str) -> Color32 {
    match form_id.trim_start_matches("F!").chars().next() {
        Some('1') => Color32::from_rgb(0x17, 0xa2, 0xb8),
        Some('3') => Color32::from_rgb(0xfd, 0x7e, 0x14),
        Some('5') => Color32::from_rgb(0x8e, 0x44, 0xad),
        Some('7') => Color32::from_rgb(0x29, 0x79, 0xff),
        _ => Color32::from_rgb(0x6c, 0x75, 0x7d),
    }
}

/// Our own station: a five-pointed star with a white edge.
fn star(painter: &egui::Painter, c: Pos2, r: f32, fill: Color32) {
    let pts: Vec<Pos2> = (0..10)
        .map(|i| {
            let a = std::f32::consts::PI * (i as f32 / 5.0) - std::f32::consts::FRAC_PI_2;
            let rr = if i % 2 == 0 { r } else { r * 0.45 };
            c + Vec2::new(a.cos() * rr, a.sin() * rr)
        })
        .collect();
    // A star isn't convex, so fill it as a fan of triangles from the centre.
    let mut mesh = Mesh::default();
    mesh.colored_vertex(c, fill);
    for p in &pts {
        mesh.colored_vertex(*p, fill);
    }
    for i in 0..10u32 {
        mesh.add_triangle(0, 1 + i, 1 + (i + 1) % 10);
    }
    painter.add(Shape::mesh(mesh));
    painter.add(Shape::closed_line(pts, Stroke::new(1.5, Color32::WHITE)));
}

/// The message log's color for each type of message.
fn log_kind_color(k: msglog::Kind, dark: bool) -> Color32 {
    match k {
        msglog::Kind::StatRep => STATREP_RED,
        msglog::Kind::McForm => Color32::from_rgb(0x29, 0x79, 0xff),
        msglog::Kind::Qso => QSO_PINK,
        msglog::Kind::Group => QSO_TEAL,
        msglog::Kind::Query => Color32::from_rgb(0xab, 0x47, 0xbc),
        msglog::Kind::Auto | msglog::Kind::Other => {
            if dark { Color32::from_gray(150) } else { Color32::from_gray(110) }
        }
    }
}

fn log_hours_name(h: i64) -> &'static str {
    match h {
        1 => "Last hour",
        2 => "Last 2 hours",
        6 => "Last 6 hours",
        12 => "Last 12 hours",
        24 => "Last 24 hours",
        48 => "Last 2 days",
        _ => "Last 7 days",
    }
}

/// The StatRep grid and how it compares with what we know of the station
/// (JS8Call grid, licence address, other places), for the station window:
/// (line, hover text).
fn statrep_grid_line(sr: &stations::StatRep, places: &[crate::model::PlaceRec]) -> (String, String) {
    use stations::SrCheck;
    let g = &sr.grid;
    let why = "CommStat fills the StatRep grid from the sender's JS8Call grid, \
               but the operator can type a different one. StatReps with scope \
               My QTH, Community or County place the station; Region and \
               Other Location ones don't.";
    let line = match sr.check(places) {
        SrCheck::NotUsed(4) => format!("StatRep grid {g} — Region report, not used for their location"),
        SrCheck::NotUsed(_) => format!("StatRep grid {g} — Other Location report, not where they are"),
        _ if g.is_empty() => "StatRep had no grid".to_string(),
        SrCheck::Js8Call => format!("StatRep grid {g} ✔ same as their JS8Call grid"),
        SrCheck::Licence => format!("StatRep grid {g} ✔ near their licence address"),
        SrCheck::KnownPlace(_) => format!("StatRep grid {g} ✔ a place they've been heard from before"),
        SrCheck::NewPlace { js8, town } => {
            let mut t = format!("StatRep grid {g} ⚠ a new place for this station");
            if !js8.is_empty() {
                t += &format!("\nlast JS8Call grid {js8}");
            }
            if !town.is_empty() {
                t += &format!("\nlicence address {town}");
            }
            t
        }
        SrCheck::Unchecked => format!("StatRep grid {g} — not confirmed (nothing to check it against yet)"),
    };
    (line, why.to_string())
}

/// A station's point: a circle, or a diamond for a station that sent a
/// StatRep. Hollow when placed from a licence address.
fn station_point(painter: &egui::Painter, pos: Pos2, radius: f32, diamond: bool, hollow: bool, col: Color32, bg: Color32) {
    if diamond {
        let d = radius * 1.35;
        let pts = vec![pos + Vec2::new(0.0, -d), pos + Vec2::new(d, 0.0), pos + Vec2::new(0.0, d), pos + Vec2::new(-d, 0.0)];
        // A thin white edge tells a diamond from a dot when zoomed out.
        if hollow {
            let e = d + 1.5;
            let outer = vec![pos + Vec2::new(0.0, -e), pos + Vec2::new(e, 0.0), pos + Vec2::new(0.0, e), pos + Vec2::new(-e, 0.0)];
            painter.add(Shape::closed_line(outer, Stroke::new(1.0, Color32::WHITE)));
            painter.add(Shape::convex_polygon(pts, bg, Stroke::new(2.0, col)));
        } else {
            painter.add(Shape::convex_polygon(pts, col, Stroke::new(1.0, Color32::WHITE)));
        }
    } else if hollow {
        painter.circle_filled(pos, radius, bg);
        painter.circle_stroke(pos, radius - 0.5, Stroke::new(2.0, col));
    } else {
        painter.circle_filled(pos, radius, col);
        painter.circle_stroke(pos, radius, Stroke::new(1.0, Color32::from_black_alpha(160)));
    }
}

/// A small colored badge with white text, left edge at `left`, centred on `y`.
fn badge(painter: &egui::Painter, text: &str, color: Color32, left: f32, y: f32, h: f32) -> Rect {
    let font = FontId::proportional((h * 0.72).max(8.0));
    let g = painter.layout_no_wrap(text.into(), font, Color32::WHITE);
    let r = Rect::from_min_size(Pos2::new(left, y - h / 2.0), Vec2::new(g.size().x + 6.0, h));
    painter.rect_filled(r, CornerRadius::same(3), color);
    painter.galley(Pos2::new(r.min.x + 3.0, y - g.size().y / 2.0), g, Color32::WHITE);
    r
}

/// How wide `badge` will draw `text`.
fn badge_width(painter: &egui::Painter, text: &str, h: f32) -> f32 {
    let font = FontId::proportional((h * 0.72).max(8.0));
    painter.layout_no_wrap(text.into(), font, Color32::WHITE).size().x + 6.0
}

/// The MCForm badge text: the newest form's number, "+N" for more.
fn mcf_badge_text(forms: &[McHeard]) -> String {
    match forms {
        [] => String::new(),
        [f] => f.msg.form_id.trim_start_matches("F!").to_string(),
        [f, rest @ ..] => format!("{} +{}", f.msg.form_id.trim_start_matches("F!"), rest.len()),
    }
}

fn kind_name(k: Kind) -> &'static str {
    match k {
        Kind::Heard => "I hear",
        Kind::Mutual => "Mutual",
    }
}

fn speed_name(s: i64) -> &'static str {
    match s {
        0 => "Normal",
        1 => "Fast",
        2 => "Turbo",
        4 => "Slow",
        8 => "Ultra",
        _ => "?",
    }
}

fn age(ms: i64) -> String {
    let s = (ms / 1000).max(0);
    if s < 60 {
        format!("{s}s ago")
    } else if s < 3600 {
        format!("{}m ago", s / 60)
    } else if s < 86400 {
        format!("{}h {:02}m ago", s / 3600, s / 60 % 60)
    } else {
        format!("{}d {}h ago", s / 86400, s / 3600 % 24)
    }
}

/// A path with the home folder shown as "~" (shorter, and doesn't show
/// the user's name).
fn home_short(p: &std::path::Path) -> String {
    match dirs::home_dir().and_then(|h| p.strip_prefix(h).ok().map(|r| r.to_path_buf())) {
        Some(rest) => format!("~/{}", rest.display()),
        None => p.display().to_string(),
    }
}

fn utc(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|t| t.format("%Y-%m-%d %H:%MZ").to_string())
        .unwrap_or_default()
}

/// A station placed on the map.
struct Placed {
    st: StationView,
    /// World position (None = no grid yet).
    world: Option<(f64, f64)>,
}

pub struct MapApp {
    model: Arc<Mutex<Model>>,
    client: Client,
    base: BaseMap,
    s: Settings,
    stations: Vec<Placed>,
    /// Other stations working each other inside the time window.
    qsos: Vec<Qso>,
    built_gen: u64,
    built_at: Instant,
    built_window: i64,
    my_world: Option<(f64, f64)>,
    my_latlon: Option<(f64, f64)>,
    my_call: String,
    my_grid: String,
    my_dial: f64,
    connected: bool,
    status: String,
    selected: Option<String>,
    popup_pos: Pos2,
    find: String,
    focus_find: bool,
    map_rect: Rect,
    applied_theme: Option<ThemeChoice>,
    /// First run: keep fitting the map to the stations for the first
    /// 20 s of data, until the user moves the map.
    fit_pending: bool,
    fit_until: Option<Instant>,
    /// FCC / ISED licence data (None until downloaded).
    lic: Option<Licences>,
    lic_path: PathBuf,
    lic_state: licence::Shared,
    /// Map tiles (None = built-in map only).
    tiles: Option<TileLayer>,
    /// MCForms form files (built-in plus the user's forms folder).
    forms: Catalog,
    /// The MCForm window: (station, form).
    form_view: Option<(String, McHeard)>,
    tile_error: String,
    /// Folder dialog result: Some(Some(folder)) chosen, Some(None) cancelled.
    picked: Arc<Mutex<Option<Option<PathBuf>>>>,
    picking: bool,
    /// Which Settings windows are open.
    win_user: bool,
    win_map: bool,
    win_lic: bool,
    win_db: bool,
    /// The message log window and its filters.
    win_log: bool,
    win_groups: bool,
    /// Download Map Tiles window and its state.
    win_dl: bool,
    dl: tile_download::DlUi,
    /// Callsign → watched groups it sent to in the time window.
    group_of: HashMap<String, Vec<String>>,
    new_group: String,
    group_note: String,
    log: Vec<msglog::LogMsg>,
    log_gen: u64,
    log_kind: Option<msglog::Kind>,
    log_find: String,
    log_hours: i64,
    log_band: bool,
    edit_call: String,
    edit_grid: String,
    /// JS8Call address being typed in Connection and User, and where the
    /// client is connecting now (may come from --host / --port).
    edit_host: String,
    edit_port: String,
    conn_host: String,
    conn_port: u16,
    dump: Option<PathBuf>,
    repaint_ctx: egui::Context,
    /// A "really clear / delete?" question waiting for an answer.
    confirm: Option<Confirm>,
    /// Chosen age for clearing old remembered grids, in days.
    cache_age_days: i64,
    /// Frames left in which to maximize the window (it was maximized
    /// when last closed; window managers ignore the start-up hint).
    maximize_frames: u8,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Confirm {
    Activity,
    Cache,
    CacheOlder,
    Licences,
}

/// "Clear remembered grids not heard for …" choices, in days.
const CACHE_AGES: &[(i64, &str)] =
    &[(91, "3 months"), (182, "6 months"), (365, "1 year"), (548, "1 year 6 months"), (730, "2 years")];

impl MapApp {
    /// `host` / `port` come from --host / --port on the command line; when
    /// not given, the address saved in Settings → Connection and User is used.
    pub fn new(cc: &eframe::CreationContext<'_>, model: Arc<Mutex<Model>>, host: Option<String>, port: Option<u16>, dump: Option<PathBuf>) -> MapApp {
        let loaded = Settings::load();
        let fit_pending = loaded.is_none();
        let mut s = loaded.unwrap_or_default();
        let conn_host = host.unwrap_or_else(|| s.js8_host.clone());
        let conn_port = port.unwrap_or(s.js8_port);
        let ctx = cc.egui_ctx.clone();
        let client = Client::start(conn_host.clone(), conn_port, model.clone(), Arc::new(move || ctx.request_repaint()), dump.clone());
        let maximize_frames = if s.window_maximized { 20 } else { 0 };
        if !s.groups_seeded {
            // First run: watch the groups set in JS8Call.
            if let Some((_, names)) = groups::from_js8call() {
                s.groups = names.into_iter().enumerate().map(|(i, name)| WatchedGroup { name, color: groups::PALETTE[i % groups::PALETTE.len()] }).collect();
            }
            s.groups_seeded = true;
        }
        let (tiles, tile_error) = match &s.tile_folder {
            Some(f) => match TileLayer::open(f, &cc.egui_ctx) {
                Ok(t) => (Some(t), String::new()),
                Err(e) => (None, e),
            },
            None => (None, String::new()),
        };
        MapApp {
            model,
            client,
            base: BaseMap::load(),
            s,
            stations: Vec::new(),
            qsos: Vec::new(),
            built_gen: u64::MAX,
            built_at: Instant::now(),
            built_window: 0,
            my_world: None,
            my_latlon: None,
            my_call: String::new(),
            my_grid: String::new(),
            my_dial: 0.0,
            connected: false,
            status: String::new(),
            selected: None,
            popup_pos: Pos2::new(200.0, 120.0),
            find: String::new(),
            focus_find: false,
            map_rect: Rect::NOTHING,
            applied_theme: None,
            fit_pending,
            fit_until: None,
            lic: Licences::open(&licence::default_path()),
            lic_path: licence::default_path(),
            lic_state: Arc::new(Mutex::new(UpdateState::Idle)),
            forms: Catalog::load(&Catalog::default_folder()),
            form_view: None,
            tiles,
            tile_error,
            picked: Arc::new(Mutex::new(None)),
            picking: false,
            win_user: false,
            win_map: false,
            win_lic: false,
            win_db: false,
            win_log: false,
            win_groups: false,
            win_dl: false,
            dl: Default::default(),
            group_of: HashMap::new(),
            new_group: String::new(),
            group_note: String::new(),
            log: Vec::new(),
            log_gen: u64::MAX,
            log_kind: None,
            log_find: String::new(),
            log_hours: 24,
            log_band: true,
            edit_call: String::new(),
            edit_grid: String::new(),
            edit_host: conn_host.clone(),
            edit_port: conn_port.to_string(),
            conn_host,
            conn_port,
            dump,
            repaint_ctx: cc.egui_ctx.clone(),
            confirm: None,
            cache_age_days: 365,
            maximize_frames,
        }
    }

    /// Remember where the window is and how big, to open there next time.
    /// While maximized or minimized only that is noted, so the normal
    /// place and size are kept for when it is restored.
    fn note_window(&mut self, ctx: &egui::Context) {
        let v = ctx.input(|i| i.viewport().clone());
        if self.maximize_frames > 0 {
            self.maximize_frames -= 1;
            if v.maximized == Some(true) {
                self.maximize_frames = 0;
            } else {
                ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(true));
                ctx.request_repaint_after(Duration::from_millis(100));
                return;
            }
        }
        if v.minimized == Some(true) {
            return;
        }
        let maxed = v.maximized == Some(true) || v.fullscreen == Some(true);
        self.s.window_maximized = maxed;
        if maxed {
            return;
        }
        if let (Some(outer), Some(inner)) = (v.outer_rect, v.inner_rect) {
            self.s.window = Some([outer.min.x, outer.min.y, inner.width(), inner.height()]);
            self.s.window_scale = v.native_pixels_per_point.unwrap_or(1.0);
        }
    }

    fn rebuild_if_needed(&mut self) {
        let m = self.model.lock().unwrap();
        if m.generation == self.built_gen && self.built_window == self.s.window_min && self.built_at.elapsed() < REBUILD_EVERY {
            return;
        }
        let mut list = stations::build(&m, self.s.window_min * 60_000, now_ms());
        self.qsos = stations::qsos(&m, self.s.window_min * 60_000, now_ms());
        let watched: Vec<String> = self.s.groups.iter().map(|g| g.name.clone()).collect();
        self.group_of = groups::members(&m, now_ms() - self.s.window_min * 60_000, &watched);
        if let Some(lic) = &mut self.lic {
            lic.fill(&mut list);
        }
        self.built_gen = m.generation;
        self.built_at = Instant::now();
        self.built_window = self.s.window_min;
        self.my_call = m.my_call.clone();
        self.my_grid = m.my_grid.clone();
        self.my_dial = m.my_dial;
        self.connected = m.connected;
        self.status = m.status.clone();
        drop(m);
        self.my_latlon = grid::grid_to_latlon(&self.my_grid);
        self.my_world = self.my_latlon.map(|(la, lo)| geo::to_world(la, lo));
        self.stations = list
            .into_iter()
            .map(|st| {
                let world = st.latlon.map(|(la, lo)| {
                    // Many stations only give a 4-character grid (about
                    // 110 x 160 km). Spread them inside it so they don't
                    // sit exactly on top of each other.
                    let (la, lo) = if st.grid.len() == 4 && st.loc.from_station() { jitter(&st.call, la, lo) } else { (la, lo) };
                    geo::to_world(la, lo)
                });
                Placed { st, world }
            })
            .collect();
    }

    fn visible(&self, p: &Placed) -> bool {
        if let Some(g) = &self.s.group_filter
            && !self.group_of.get(&p.st.call).is_some_and(|v| v.contains(g))
        {
            return false;
        }
        match self.s.filter {
            Filter::All => true,
            Filter::IHear => p.st.kind == Kind::Heard,
            Filter::Mutual => p.st.kind == Kind::Mutual,
            Filter::Heartbeat => p.st.via_hb,
        }
    }

    fn scale(&self) -> f64 {
        256.0 * 2f64.powf(self.s.zoom)
    }

    fn to_screen(&self, wx: f64, wy: f64) -> Pos2 {
        let sc = self.scale();
        let c = self.map_rect.center();
        Pos2::new(c.x + ((wx - self.s.cx) * sc) as f32, c.y + ((wy - self.s.cy) * sc) as f32)
    }

    fn to_world(&self, p: Pos2) -> (f64, f64) {
        let sc = self.scale();
        let c = self.map_rect.center();
        (self.s.cx + (p.x - c.x) as f64 / sc, self.s.cy + (p.y - c.y) as f64 / sc)
    }

    /// The part of the world on screen, as a bounding box.
    fn view_bbox(&self) -> BBox {
        let (x0, y0) = self.to_world(self.map_rect.min);
        let (x1, y1) = self.to_world(self.map_rect.max);
        [x0 as f32, y0 as f32, x1 as f32, y1 as f32]
    }

    fn zoom_about(&mut self, new_zoom: f64, anchor: Pos2) {
        let before = self.to_world(anchor);
        self.s.zoom = new_zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        let after = self.to_world(anchor);
        self.s.cx += before.0 - after.0;
        self.s.cy += before.1 - after.1;
        self.clamp_center();
    }

    fn clamp_center(&mut self) {
        self.s.cx = self.s.cx.clamp(0.0, 1.0);
        self.s.cy = self.s.cy.clamp(0.0, 1.0);
    }

    /// Zoom and centre to show every visible station (and us).
    fn fit_all(&mut self) {
        let mut pts: Vec<(f64, f64)> = self.stations.iter().filter(|p| self.visible(p)).filter_map(|p| p.world).collect();
        pts.extend(self.my_world);
        if pts.is_empty() || self.map_rect.width() < 10.0 {
            return;
        }
        let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
        for (x, y) in &pts {
            x0 = x0.min(*x);
            y0 = y0.min(*y);
            x1 = x1.max(*x);
            y1 = y1.max(*y);
        }
        self.s.cx = (x0 + x1) / 2.0;
        self.s.cy = (y0 + y1) / 2.0;
        let w = (x1 - x0).max(1e-4);
        let h = (y1 - y0).max(1e-4);
        let sx = (self.map_rect.width() as f64 - 120.0).max(50.0) / w;
        let sy = (self.map_rect.height() as f64 - 120.0).max(50.0) / h;
        self.s.zoom = (sx.min(sy) / 256.0).log2().clamp(MIN_ZOOM, 9.0);
    }

    /// The "US" view: the lower 48 states, as David set it up on a
    /// 1280-pixel-wide map (zoom 4.83). Fitted to the map's width, so the
    /// same stretch of country shows at any window size.
    fn show_us(&mut self) {
        const US_CX: f64 = 0.2333393499587873;
        const US_CY: f64 = 0.3824740442636478;
        const US_HALF_W: f64 = 0.0881396303114034; // half the view's width, in world units
        self.s.cx = US_CX;
        self.s.cy = US_CY;
        let w = (self.map_rect.width() as f64).max(100.0);
        self.s.zoom = (w / (2.0 * US_HALF_W * 256.0)).log2().clamp(MIN_ZOOM, MAX_ZOOM);
    }

    fn center_on(&mut self, call: &str) {
        if let Some((x, y)) = self.stations.iter().find(|p| p.st.call == call).and_then(|p| p.world) {
            self.s.cx = x;
            self.s.cy = y;
            self.s.zoom = self.s.zoom.max(6.0);
        }
    }

    fn select(&mut self, call: &str, at: Pos2) {
        self.selected = Some(call.to_string());
        self.popup_pos = at + Vec2::new(14.0, -10.0);
    }

    fn apply_theme(&mut self, ctx: &egui::Context) {
        if self.applied_theme != Some(self.s.theme) {
            ctx.set_theme(match self.s.theme {
                ThemeChoice::Auto => egui::ThemePreference::System,
                ThemeChoice::Dark => egui::ThemePreference::Dark,
                ThemeChoice::Light => egui::ThemePreference::Light,
            });
            self.applied_theme = Some(self.s.theme);
        }
    }

    fn keys(&mut self, ctx: &egui::Context) {
        if ctx.egui_wants_keyboard_input() {
            if ctx.input(|i| i.key_pressed(Key::Escape)) {
                self.find.clear();
                ctx.memory_mut(|m| m.surrender_focus(egui::Id::new("find")));
            }
            return;
        }
        let pressed = |k: Key| ctx.input(|i| i.key_pressed(k));
        let center = self.map_rect.center();
        if pressed(Key::F) {
            self.fit_all();
        }
        if pressed(Key::U) {
            self.show_us();
        }
        if pressed(Key::M) {
            self.win_log = !self.win_log;
        }
        if pressed(Key::R) {
            self.client.refresh();
            self.built_gen = u64::MAX;
        }
        if pressed(Key::Slash) {
            self.focus_find = true;
        }
        if pressed(Key::L) {
            self.s.labels = !self.s.labels;
        }
        if pressed(Key::D) {
            let dark = ctx.theme() == egui::Theme::Dark;
            self.s.theme = if dark { ThemeChoice::Light } else { ThemeChoice::Dark };
        }
        if pressed(Key::Num1) {
            self.s.filter = Filter::All;
        }
        if pressed(Key::Num2) {
            self.s.filter = Filter::IHear;
        }
        if pressed(Key::Num3) {
            self.s.filter = Filter::Mutual;
        }
        if pressed(Key::Num4) {
            self.s.filter = Filter::Heartbeat;
        }
        if pressed(Key::Plus) || pressed(Key::Equals) {
            self.zoom_about(self.s.zoom + 1.0, center);
        }
        if pressed(Key::Minus) {
            self.zoom_about(self.s.zoom - 1.0, center);
        }
        if pressed(Key::Escape) {
            self.selected = None;
            self.find.clear();
        }
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        let dark = ui.visuals().dark_mode;
        // A larger bar than egui's default, easier to read and hit.
        {
            let st = ui.style_mut();
            for (ts, font) in st.text_styles.iter_mut() {
                match ts {
                    egui::TextStyle::Body | egui::TextStyle::Button => font.size = 16.0,
                    egui::TextStyle::Small => font.size = 13.0,
                    _ => {}
                }
            }
            st.spacing.button_padding = Vec2::new(8.0, 5.0);
            st.spacing.item_spacing = Vec2::new(10.0, 6.0);
            st.spacing.interact_size.y = 30.0;
        }
        ui.horizontal_wrapped(|ui| {
            let (dot, tip) = if self.connected { (Color32::from_rgb(0x26, 0xa8, 0x69), "Connected to JS8Call") } else { (Color32::from_rgb(0xe8, 0x40, 0x60), "Not connected to JS8Call") };
            let (r, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
            ui.painter().circle_filled(r.center(), 7.0, dot);
            ui.interact(r, egui::Id::new("conn_dot"), Sense::hover()).on_hover_text(tip);
            let me = if self.my_call.is_empty() { "—".to_string() } else { format!("{} {}", self.my_call, self.my_grid) };
            let tip = if self.my_dial > 0.0 {
                format!("JS8Call is on {:.3} MHz — only stations on this band are shown.", self.my_dial / 1e6)
            } else {
                "Your callsign and grid (Settings → Connection and User).".to_string()
            };
            ui.label(RichText::new(me).strong().size(18.0).color(MY_COLOR)).on_hover_text(tip);
            ui.separator();

            // Counts follow the Groups choice.
            let in_group = |p: &&Placed| self.s.group_filter.as_ref().is_none_or(|g| self.group_of.get(&p.st.call).is_some_and(|v| v.contains(g)));
            let count = |f: Filter| self.stations.iter().filter(in_group).filter(|p| match f {
                Filter::All => true,
                Filter::IHear => p.st.kind == Kind::Heard,
                Filter::Mutual => p.st.kind == Kind::Mutual,
                Filter::Heartbeat => p.st.via_hb,
            }).count();
            for (f, name, key, color) in [
                (Filter::All, "All", "1", ui.visuals().text_color()),
                (Filter::IHear, "I hear", "2", kind_color(Kind::Heard, dark)),
                (Filter::Mutual, "Mutual", "3", kind_color(Kind::Mutual, dark)),
                (Filter::Heartbeat, "Heartbeat", "4", if dark { HB_GOLD } else { Color32::from_rgb(0xb0, 0x80, 0x00) }),
            ] {
                let text = RichText::new(format!("{name} {}", count(f))).color(color);
                if ui.selectable_label(self.s.filter == f, text).on_hover_text(format!("Key {key}")).clicked() {
                    self.s.filter = f;
                }
            }
            ui.separator();

            let current = WINDOWS.iter().find(|w| w.0 == self.s.window_min).map(|w| w.1).unwrap_or("?");
            egui::ComboBox::from_id_salt("window")
                .selected_text(format!("Last {current}"))
                .show_ui(ui, |ui| {
                    for (m, name) in WINDOWS {
                        ui.selectable_value(&mut self.s.window_min, *m, *name);
                    }
                });

            let find = ui.add(egui::TextEdit::singleline(&mut self.find).id(egui::Id::new("find")).hint_text("Find  ( / )").desired_width(88.0));
            if self.focus_find {
                find.request_focus();
                self.focus_find = false;
            }
            if find.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                let q = self.find.trim().to_ascii_uppercase();
                if let Some(call) = self.stations.iter().find(|p| p.st.call.contains(&q)).map(|p| p.st.call.clone()) {
                    self.center_on(&call);
                    let at = self.map_rect.center();
                    self.select(&call, at);
                }
            }
            if ui.button("Fit").on_hover_text("Show every station (F)").clicked() {
                self.fit_all();
            }
            if ui.button("US").on_hover_text("Show the United States (U)").clicked() {
                self.show_us();
            }
            // Stays open while boxes are ticked; a click outside closes it.
            egui::containers::menu::MenuButton::new("Labels")
                .config(egui::containers::menu::MenuConfig::new().close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside))
                .ui(ui, |ui| {
                ui.set_min_width(230.0);
                ui.checkbox(&mut self.s.labels, "Callsigns  (L)");
                ui.checkbox(&mut self.s.sr_badges, "StatRep diamonds");
                ui.checkbox(&mut self.s.mcf_badges, "MCForm badges");
                ui.checkbox(&mut self.s.qso_badges, "Pink outline for QSOs");
                ui.checkbox(&mut self.s.place_names, "Place names");
                ui.checkbox(&mut self.s.legend, "Legend");
            })
            .0
            .on_hover_text("Choose what is labelled on the map");
            // Stays open while boxes are ticked; a click outside closes it.
            egui::containers::menu::MenuButton::new("Lines")
                .config(egui::containers::menu::MenuConfig::new().close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside))
                .ui(ui, |ui| {
                ui.set_min_width(230.0);
                ui.checkbox(&mut self.s.lines, "Me to mutual stations");
                ui.checkbox(&mut self.s.qso_lines, "QSOs between other stations");
            })
            .0
            .on_hover_text("Choose which lines are drawn");
            self.groups_menu(ui);
            if ui.button("Log").on_hover_text("Message log: every message heard (M)").clicked() {
                self.win_log = !self.win_log;
            }
            self.settings_menu(ui);
        });
    }

    fn bottom_bar(&mut self, ui: &mut egui::Ui) {
        let no_grid: Vec<String> = self.stations.iter().filter(|p| p.world.is_none() && self.visible(p)).map(|p| p.st.call.clone()).collect();
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(&self.status).small());
            if !no_grid.is_empty() {
                ui.separator();
                ui.label(RichText::new(format!("Not on map — location unknown ({}):", no_grid.len())).small())
                    .on_hover_text("No grid heard from these stations, none remembered, and no US / Canadian licence found.");
                for c in no_grid {
                    if ui.small_button(&c).clicked() {
                        let at = self.map_rect.center();
                        self.select(&c, at);
                    }
                }
            }
            ui.separator();
            self.licence_status(ui);
        });
    }

    /// The Settings menu: each item opens its own small window.
    fn settings_menu(&mut self, ui: &mut egui::Ui) {
        ui.menu_button("Settings", |ui| {
            ui.set_min_width(200.0);
            if ui.button("Connection and User").on_hover_text("JS8Call's IP address and port, your callsign and grid").clicked() {
                self.open_user_info();
                ui.close();
            }
            if ui.button("Map & Colors").on_hover_text("Built-in map or map tiles, tile folder, dark / light").clicked() {
                self.win_map = true;
                ui.close();
            }
            if ui.button("Download Map Tiles").on_hover_text("Download map tiles for an area, to use offline").clicked() {
                self.open_tile_download();
                ui.close();
            }
            if ui.button("Callsign Lookup").on_hover_text("FCC / ISED licence data for stations that never sent a grid").clicked() {
                self.win_lic = true;
                ui.close();
            }
            if ui.button("Groups").on_hover_text("JS8Call groups to watch, and their colors").clicked() {
                self.win_groups = true;
                ui.close();
            }
            if ui.button("Grid Database").on_hover_text("Heard stations and remembered grids: what's stored, and clearing it").clicked() {
                self.win_db = true;
                self.confirm = None;
                ui.close();
            }
        });
    }

    fn open_user_info(&mut self) {
        if !self.win_user {
            self.edit_call = self.my_call.clone();
            self.edit_grid = self.my_grid.clone();
            self.edit_host = self.conn_host.clone();
            self.edit_port = self.conn_port.to_string();
        }
        self.win_user = true;
    }

    /// Draw the open Settings windows.
    fn settings_windows(&mut self, ctx: &egui::Context) {
        let x = self.map_rect.right() - 480.0;
        let y = self.map_rect.top() + 10.0;
        self.settings_window(ctx, "Connection and User", |m| &mut m.win_user, Pos2::new(x, y), Self::connection_and_user_section);
        self.settings_window(ctx, "Map & Colors", |m| &mut m.win_map, Pos2::new(x - 40.0, y + 40.0), Self::map_section);
        self.settings_window(ctx, "Callsign Lookup", |m| &mut m.win_lic, Pos2::new(x - 80.0, y + 80.0), Self::licence_section);
        self.settings_window(ctx, "Grid Database", |m| &mut m.win_db, Pos2::new(x - 120.0, y + 120.0), Self::database_section);
        self.settings_window(ctx, "Groups", |m| &mut m.win_groups, Pos2::new(x - 160.0, y + 160.0), Self::groups_section);
        self.settings_window(ctx, "Download Map Tiles", |m| &mut m.win_dl, Pos2::new(x - 60.0, y + 20.0), Self::tile_download_section);
        if !self.win_dl {
            self.dl.drawing = false;
        }
    }

    fn settings_window(
        &mut self,
        ctx: &egui::Context,
        title: &str,
        flag: fn(&mut MapApp) -> &mut bool,
        pos: Pos2,
        body: fn(&mut MapApp, &mut egui::Ui),
    ) {
        if !*flag(self) {
            return;
        }
        let mut open = true;
        egui::Window::new(title)
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_pos(pos)
            .show(ctx, |ui| {
                ui.set_width(440.0);
                body(self, ui);
            });
        if !open {
            *flag(self) = false;
        }
    }

    fn heading(ui: &mut egui::Ui, text: &str) {
        ui.add_space(4.0);
        ui.label(RichText::new(text).strong().size(16.0));
    }

    fn connection_and_user_section(&mut self, ui: &mut egui::Ui) {
        Self::heading(ui, "JS8Call connection");
        self.connection_section(ui);
        ui.add_space(6.0);
        ui.separator();
        Self::heading(ui, "Your station");
        self.station_section(ui);
    }

    /// Where to find JS8Call's API. Most people never change this: JS8Call
    /// listens on 127.0.0.1 port 2442 unless set otherwise.
    fn connection_section(&mut self, ui: &mut egui::Ui) {
        ui.label(
            RichText::new(
                "The IP address and TCP port of JS8Call's API. Leave them at 127.0.0.1 and 2442 \
                 unless JS8Call runs on another computer or you changed its port \
                 (in JS8Call: File > Settings > Reporting, TCP Server).",
            )
            .weak(),
        );
        ui.add_space(2.0);
        let red = Color32::from_rgb(0xe8, 0x40, 0x60);
        egui::Grid::new("js8conn").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
            ui.label("JS8Call IP address");
            ui.add(egui::TextEdit::singleline(&mut self.edit_host).desired_width(180.0).hint_text(JS8_DEFAULT_HOST))
                .on_hover_text("127.0.0.1 = this computer. For JS8Call on another computer, its IP address (e.g. 192.168.1.50).");
            ui.end_row();
            ui.label("JS8Call port");
            ui.add(egui::TextEdit::singleline(&mut self.edit_port).desired_width(80.0).hint_text("2442"))
                .on_hover_text("JS8Call's TCP Server port (2442 unless you changed it).");
            ui.end_row();
        });
        let host = self.edit_host.trim().to_string();
        let host_ok = !host.is_empty() && !host.contains(char::is_whitespace);
        let port = self.edit_port.trim().parse::<u16>().ok().filter(|p| *p > 0);
        if !host_ok {
            ui.label(RichText::new("Type an IP address, e.g. 127.0.0.1.").small().color(red));
        }
        if port.is_none() {
            ui.label(RichText::new("The port must be a number from 1 to 65535.").small().color(red));
        }
        let changed = host != self.conn_host || port != Some(self.conn_port);
        let is_default = self.conn_host == JS8_DEFAULT_HOST && self.conn_port == JS8_DEFAULT_PORT;
        ui.horizontal(|ui| {
            if ui
                .add_enabled(host_ok && port.is_some() && changed, egui::Button::new("Save and Connect"))
                .on_hover_text("Save this address and reconnect to JS8Call there")
                .clicked()
                && let Some(p) = port
            {
                self.reconnect(host.clone(), p);
            }
            if ui
                .add_enabled(!is_default || changed, egui::Button::new("Use Defaults"))
                .on_hover_text("Go back to 127.0.0.1 port 2442 and reconnect")
                .clicked()
            {
                self.reconnect(JS8_DEFAULT_HOST.into(), JS8_DEFAULT_PORT);
            }
        });
        let (dot, text) = if self.connected {
            (Color32::from_rgb(0x26, 0xa8, 0x69), format!("Connected to JS8Call at {}:{}", self.conn_host, self.conn_port))
        } else {
            (red, format!("Not connected — trying {}:{}", self.conn_host, self.conn_port))
        };
        ui.label(RichText::new(text).color(dot));
    }

    /// Save a new JS8Call address and connect to it in place of the old one.
    fn reconnect(&mut self, host: String, port: u16) {
        self.client.stop();
        self.s.js8_host = host.clone();
        self.s.js8_port = port;
        self.s.save();
        self.conn_host = host.clone();
        self.conn_port = port;
        self.edit_host = host.clone();
        self.edit_port = port.to_string();
        self.model.lock().unwrap().set_connected(false, &format!("Connecting to JS8Call at {host}:{port}…"));
        self.connected = false;
        let model = self.model.clone();
        // The client calls back from its own thread to redraw the window.
        let ctx = self.repaint_ctx.clone();
        self.client = Client::start(host, port, model, Arc::new(move || ctx.request_repaint()), self.dump.clone());
        self.built_gen = u64::MAX;
    }

    fn station_section(&mut self, ui: &mut egui::Ui) {
        let fixed = self.model.lock().unwrap().station_fixed;
        let mut follow = !fixed;
        if ui
            .checkbox(&mut follow, "Use the callsign and grid from JS8Call")
            .on_hover_text("Untick to type your own, for example when JS8Call's grid is only 4 characters or JS8Call isn't running.")
            .changed()
        {
            if follow {
                self.model.lock().unwrap().set_station("", "", false);
                self.client.refresh();
            } else {
                let (c, g) = (self.edit_call.clone(), self.edit_grid.clone());
                self.model.lock().unwrap().set_station(&c, &g, true);
            }
            self.built_gen = u64::MAX;
        }
        egui::Grid::new("station").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
            ui.label("Callsign");
            if follow {
                ui.label(if self.my_call.is_empty() { "— (waiting for JS8Call)" } else { &self.my_call });
            } else {
                ui.add(egui::TextEdit::singleline(&mut self.edit_call).desired_width(140.0));
            }
            ui.end_row();
            ui.label("Grid");
            if follow {
                ui.label(if self.my_grid.is_empty() { "—" } else { &self.my_grid });
            } else {
                ui.add(egui::TextEdit::singleline(&mut self.edit_grid).desired_width(140.0).hint_text("e.g. EM78DH"));
            }
            ui.end_row();
        });
        if !follow {
            let grid_ok = self.edit_grid.trim().is_empty() || !grid::clean_grid(&self.edit_grid).is_empty();
            let call_ok = !self.edit_call.trim().is_empty();
            if !grid_ok {
                ui.label(RichText::new("That isn't a 4- or 6-character Maidenhead grid.").small().color(Color32::from_rgb(0xe8, 0x40, 0x60)));
            }
            let changed = self.edit_call.trim().to_ascii_uppercase() != self.my_call || grid::clean_grid(&self.edit_grid) != self.my_grid;
            if ui.add_enabled(grid_ok && call_ok && changed, egui::Button::new("Save")).clicked() {
                let (c, g) = (self.edit_call.clone(), self.edit_grid.clone());
                let mut m = self.model.lock().unwrap();
                m.set_station(&c, &g, true);
                self.edit_call = m.my_call.clone();
                self.edit_grid = m.my_grid.clone();
                drop(m);
                self.built_gen = u64::MAX;
            }
        }
    }

    fn map_section(&mut self, ui: &mut egui::Ui) {
        ui.radio_value(&mut self.s.use_tiles, false, "Built-in map");
        let label = match &self.tiles {
            Some(t) => format!("Map tiles — {}", t.info.name),
            None => "Map tiles (choose a folder first)".into(),
        };
        ui.add_enabled_ui(self.tiles.is_some(), |ui| {
            ui.radio_value(&mut self.s.use_tiles, true, label);
        });
        if let Some(t) = &self.tiles {
            ui.label(RichText::new(format!("{}, zoom {}–{}\n{}", t.info.what, t.info.min_z, t.info.max_z, home_short(&t.folder))).small().weak());
        }
        if !self.tile_error.is_empty() {
            ui.label(RichText::new(&self.tile_error).small().color(Color32::from_rgb(0xe8, 0x40, 0x60)));
        }
        let choose = if self.picking { "Choosing…" } else { "Choose tile folder…" };
        if ui
            .add_enabled(!self.picking, egui::Button::new(choose))
            .on_hover_text("A folder of .mbtiles files (like SitRepMapper's), or a z/x/y tile folder")
            .clicked()
        {
            self.pick_folder(ui.ctx().clone());
        }
        if ui.button("Download tiles").on_hover_text("Download map tiles for an area (USGS National Map or another server)").clicked() {
            self.open_tile_download();
        }
        ui.label("Tile brightness in the dark theme");
        ui.add(egui::Slider::new(&mut self.s.tile_brightness, TILE_BRIGHTNESS_MIN..=100).suffix("%"))
            .on_hover_text("Lower makes the lines and stations stand out more");
        if let Some(t) = &self.tiles
            && !t.info.credit.is_empty()
        {
            ui.label(RichText::new("Tile credits").small().strong());
            ui.add(egui::Label::new(RichText::new(&t.info.credit).small().weak()).wrap());
        }
        Self::heading(ui, "Colors");
        ui.horizontal(|ui| {
            ui.radio_value(&mut self.s.theme, ThemeChoice::Auto, "Auto (system)");
            ui.radio_value(&mut self.s.theme, ThemeChoice::Dark, "Dark");
            ui.radio_value(&mut self.s.theme, ThemeChoice::Light, "Light");
        });
        ui.label(RichText::new("The D key switches between dark and light.").small().weak());
    }

    /// Ask "are you sure?" under a button. Returns true when confirmed.
    fn confirm_row(&mut self, ui: &mut egui::Ui, which: Confirm, question: &str) -> bool {
        if self.confirm != Some(which) {
            return false;
        }
        let mut yes = false;
        ui.horizontal(|ui| {
            ui.label(RichText::new(question).color(Color32::from_rgb(0xe8, 0x40, 0x60)));
            if ui.button("Yes").clicked() {
                yes = true;
                self.confirm = None;
            }
            if ui.button("Cancel").clicked() {
                self.confirm = None;
            }
        });
        yes
    }

    fn licence_section(&mut self, ui: &mut egui::Ui) {
        ui.label(
            RichText::new("Places US and Canadian stations that never sent a grid at their licence address. Used only after JS8Call and the remembered grids.")
                .small()
                .weak(),
        );
        let state = self.lic_state.lock().unwrap().clone();
        let running = matches!(state, UpdateState::Running(_));
        match &self.lic {
            Some(l) => {
                let i = &l.info;
                let size = std::fs::metadata(&self.lic_path).map(|m| m.len()).unwrap_or(0);
                egui::Grid::new("lic").num_columns(2).spacing([10.0, 4.0]).show(ui, |ui| {
                    ui.label("FCC (US)");
                    ui.label(format!("{} calls, file of {}", i.fcc_count, i.fcc_date));
                    ui.end_row();
                    ui.label("ISED (Canada)");
                    ui.label(format!("{} calls, file of {}", i.ised_count, i.ised_date));
                    ui.end_row();
                    ui.label("Stored");
                    ui.label(format!("{} — {}", mb(size), home_short(&self.lic_path)));
                    ui.end_row();
                });
                ui.label(RichText::new("The FCC renews its file every Sunday; it's only downloaded when you ask.").small().weak());
            }
            None => {
                ui.label("Not downloaded.");
            }
        }
        match &state {
            UpdateState::Running(text) => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(text);
                });
            }
            UpdateState::Failed(e) => {
                ui.label(RichText::new(format!("Last update failed: {e}")).color(Color32::from_rgb(0xe8, 0x40, 0x60)));
            }
            _ => {}
        }
        ui.horizontal(|ui| {
            let what = if self.lic.is_some() { "Update now (≈200 MB download)" } else { "Download (≈200 MB)" };
            if ui.add_enabled(!running, egui::Button::new(what)).clicked() {
                self.start_licence_update(ui.ctx().clone());
            }
            if self.lic.is_some() && ui.add_enabled(!running, egui::Button::new("Delete…")).clicked() {
                self.confirm = Some(Confirm::Licences);
            }
        });
        if self.confirm_row(ui, Confirm::Licences, "Delete the licence data?") {
            self.lic = None;
            let _ = std::fs::remove_file(&self.lic_path);
            self.built_gen = u64::MAX;
        }
    }

    fn group_color(&self, name: &str) -> Option<Color32> {
        self.s.groups.iter().find(|g| g.name == name).map(|g| Color32::from_rgb(g.color[0], g.color[1], g.color[2]))
    }

    /// Members of a group heard in the time window.
    fn group_count(&self, name: &str) -> usize {
        self.group_of.values().filter(|v| v.iter().any(|g| g == name)).count()
    }

    /// The Groups menu in the top bar: show one group's members, or all.
    fn groups_menu(&mut self, ui: &mut egui::Ui) {
        let title = match &self.s.group_filter {
            Some(g) => format!("{g} only"),
            None => "Groups".to_string(),
        };
        let mut btn = egui::Button::new(title);
        if self.s.group_filter.is_some() {
            btn = btn.fill(ui.visuals().selection.bg_fill);
        }
        egui::containers::menu::MenuButton::from_button(btn)
            .ui(ui, |ui| {
                ui.set_min_width(220.0);
                if ui.radio(self.s.group_filter.is_none(), "All stations").clicked() {
                    self.s.group_filter = None;
                    ui.close();
                }
                let list: Vec<(String, Color32, usize)> = self.s.groups.iter().map(|g| (g.name.clone(), Color32::from_rgb(g.color[0], g.color[1], g.color[2]), self.group_count(&g.name))).collect();
                if list.is_empty() {
                    ui.label(RichText::new("No groups watched yet: add them under Settings, Groups").weak());
                }
                for (name, color, n) in list {
                    ui.horizontal(|ui| {
                        let sel = self.s.group_filter.as_deref() == Some(name.as_str());
                        if ui.radio(sel, RichText::new(format!("{name}  ({n})")).color(color)).on_hover_text(format!("Show only the {n} stations heard sending to {name}")).clicked() {
                            self.s.group_filter = Some(name.clone());
                            ui.close();
                        }
                    });
                }
                ui.separator();
                ui.checkbox(&mut self.s.group_colors, "Group colors on callsigns");
                if ui.button("Groups List").clicked() {
                    self.win_groups = true;
                    ui.close();
                }
            })
            .0
            .on_hover_text("Show the members of one JS8Call group");
    }

    /// Settings ▸ Groups: the watched groups and their colors.
    fn groups_section(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("A station counts as a member of a group once it is heard sending to it (in the time window). Its callsign gets a tab in the group's color.").small());
        ui.add_space(4.0);
        let mut remove: Option<usize> = None;
        let counts: Vec<usize> = self.s.groups.iter().map(|g| self.group_count(&g.name)).collect();
        egui::Grid::new("groups_grid").num_columns(4).spacing([10.0, 4.0]).show(ui, |ui| {
            for (i, g) in self.s.groups.iter_mut().enumerate() {
                ui.color_edit_button_srgb(&mut g.color).on_hover_text("Change the color");
                ui.label(RichText::new(&g.name).monospace().strong());
                ui.label(format!("{} heard", counts[i]));
                if ui.small_button("Remove").clicked() {
                    remove = Some(i);
                }
                ui.end_row();
            }
        });
        if let Some(i) = remove {
            let g = self.s.groups.remove(i);
            if self.s.group_filter.as_deref() == Some(g.name.as_str()) {
                self.s.group_filter = None;
            }
            self.built_gen = u64::MAX;
        }
        ui.horizontal(|ui| {
            let r = ui.add(egui::TextEdit::singleline(&mut self.new_group).hint_text("@GROUP").desired_width(110.0));
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            if ui.button("Add").clicked() || enter {
                match groups::clean_name(&self.new_group) {
                    Some(n) if !self.s.groups.iter().any(|g| g.name == n) => {
                        let color = groups::PALETTE[self.s.groups.len() % groups::PALETTE.len()];
                        self.s.groups.push(WatchedGroup { name: n, color });
                        self.new_group.clear();
                        self.group_note.clear();
                        self.built_gen = u64::MAX;
                    }
                    Some(n) => self.group_note = format!("{n} is already in the list."),
                    None => self.group_note = "A group name is letters and digits, like @MAGNET.".into(),
                }
            }
        });
        ui.add_space(4.0);
        if ui.button("Add the groups set in JS8Call").on_hover_text("Reads Callsign Groups from JS8Call's settings (Settings, General, Station), from every JS8Call copy on this computer").clicked() {
            match groups::from_js8call() {
                Some((file, names)) => {
                    let mut added = 0;
                    for n in names {
                        if !self.s.groups.iter().any(|g| g.name == n) {
                            let color = groups::PALETTE[self.s.groups.len() % groups::PALETTE.len()];
                            self.s.groups.push(WatchedGroup { name: n, color });
                            added += 1;
                        }
                    }
                    let fnames: Vec<String> = file.iter().filter_map(|f| f.file_name()).map(|f| f.to_string_lossy().to_string()).collect();
                    self.group_note = format!("Added {added} from {}.", fnames.join(", "));
                    self.built_gen = u64::MAX;
                }
                None => self.group_note = "No callsign groups found in JS8Call's settings.".into(),
            }
        }
        if !self.group_note.is_empty() {
            ui.label(RichText::new(&self.group_note).small());
        }
    }

    fn database_section(&mut self, ui: &mut egui::Ui) {
        let st = self.model.lock().unwrap().db_stats();
        egui::Grid::new("db").num_columns(2).spacing([10.0, 4.0]).show(ui, |ui| {
            ui.label("Heard");
            let since = st.oldest.map(|t| format!(", since {}", utc(t))).unwrap_or_default();
            ui.label(format!("{} stations, {} records (kept {} days{since})", st.calls, st.records, crate::model::KEEP_DAYS));
            ui.end_row();
            ui.label("Remembered grids");
            ui.label(format!("{} callsigns (kept for good)", st.remembered));
            ui.end_row();
            ui.label("Stored");
            match &st.path {
                Some(p) => ui.label(format!("{} — {}", mb(st.bytes), home_short(p))),
                None => ui.label("in memory only"),
            };
            ui.end_row();
        });
        ui.horizontal(|ui| {
            if ui.button("Clear heard stations…").on_hover_text("Forget the last 7 days of activity. Remembered grids stay.").clicked() {
                self.confirm = Some(Confirm::Activity);
            }
            if ui.button("Clear all remembered grids…").on_hover_text("Forget every callsign's remembered grid.").clicked() {
                self.confirm = Some(Confirm::Cache);
            }
        });
        if self.confirm_row(ui, Confirm::Activity, "Forget every station heard?") {
            self.model.lock().unwrap().clear_activity(now_ms());
            self.selected = None;
            self.built_gen = u64::MAX;
        }
        if self.confirm_row(ui, Confirm::Cache, "Forget every remembered grid?") {
            self.model.lock().unwrap().clear_cache();
            self.built_gen = u64::MAX;
        }
        ui.add_space(6.0);
        ui.label(RichText::new("Clear old remembered grids").strong());
        let cutoff = now_ms() - self.cache_age_days * 24 * 3600 * 1000;
        let old = self.model.lock().unwrap().cache_older_than(cutoff);
        ui.horizontal(|ui| {
            ui.label("Not heard for");
            let name = CACHE_AGES.iter().find(|a| a.0 == self.cache_age_days).map(|a| a.1).unwrap_or("?");
            egui::ComboBox::from_id_salt("cache_age").selected_text(name).width(150.0).show_ui(ui, |ui| {
                for (d, n) in CACHE_AGES {
                    if ui.selectable_value(&mut self.cache_age_days, *d, *n).clicked() {
                        self.confirm = None;
                    }
                }
            });
            ui.label(format!("{old} callsign{}", if old == 1 { "" } else { "s" }));
            if ui.add_enabled(old > 0, egui::Button::new("Clear…")).clicked() {
                self.confirm = Some(Confirm::CacheOlder);
            }
        });
        let q = format!("Forget {old} remembered grid{}?", if old == 1 { "" } else { "s" });
        if self.confirm_row(ui, Confirm::CacheOlder, &q) {
            let n = self.model.lock().unwrap().clear_cache_older_than(cutoff);
            self.model.lock().unwrap().status = format!("Forgot {n} remembered grids not heard for {}", CACHE_AGES.iter().find(|a| a.0 == self.cache_age_days).map(|a| a.1).unwrap_or(""));
            self.built_gen = u64::MAX;
        }
        ui.add_space(6.0);
        let folder = st.path.as_ref().and_then(|p| p.parent().map(PathBuf::from));
        if let Some(dir) = folder
            && ui.button("Open data folder").clicked()
        {
            open_folder(&dir);
        }
    }

    fn start_licence_update(&mut self, ctx: egui::Context) {
        *self.lic_state.lock().unwrap() = UpdateState::Running("Starting download…".into());
        licence::start_update(self.lic_path.clone(), self.lic_state.clone(), move || ctx.request_repaint());
    }

    /// Open the system's folder dialog without blocking the map.
    fn pick_folder(&mut self, ctx: egui::Context) {
        self.picking = true;
        let start = self.s.tile_folder.clone().or_else(dirs::document_dir).or_else(dirs::home_dir);
        let out = self.picked.clone();
        std::thread::spawn(move || {
            let mut d = rfd::FileDialog::new().set_title("Choose a map tile folder");
            if let Some(dir) = start {
                d = d.set_directory(dir);
            }
            let r = d.pick_folder();
            *out.lock().unwrap() = Some(r);
            ctx.request_repaint();
        });
    }

    /// Take in a folder chosen in the dialog.
    fn check_picked(&mut self, ctx: &egui::Context) {
        let Some(r) = self.picked.lock().unwrap().take() else { return };
        self.picking = false;
        let Some(folder) = r else { return };
        match TileLayer::open(&folder, ctx) {
            Ok(t) => {
                self.model.lock().unwrap().status = format!("Map tiles: {} ({}, zoom {}–{})", t.info.name, t.info.what, t.info.min_z, t.info.max_z);
                self.tiles = Some(t);
                self.tile_error.clear();
                self.s.tile_folder = Some(folder);
                self.s.use_tiles = true;
                self.s.save();
            }
            Err(e) => self.tile_error = e,
        }
    }

    /// Licence data in the bottom bar: progress while downloading, else
    /// the file dates (Settings has the buttons).
    fn licence_status(&mut self, ui: &mut egui::Ui) {
        let state = self.lic_state.lock().unwrap().clone();
        match state {
            UpdateState::Running(text) => {
                ui.spinner();
                ui.label(RichText::new(text).small());
                ui.ctx().request_repaint_after(Duration::from_millis(500));
            }
            UpdateState::Failed(e) => {
                ui.label(RichText::new(format!("Licence update failed: {e}")).small().color(Color32::from_rgb(0xe8, 0x40, 0x60)));
            }
            _ => {
                let text = match &self.lic {
                    Some(l) => format!("Licences: FCC {} · ISED {}", l.info.fcc_date, l.info.ised_date),
                    None => "No licence data (Settings)".into(),
                };
                if ui.add(egui::Label::new(RichText::new(text).small()).sense(Sense::click())).on_hover_text("Open Callsign Lookup").clicked() {
                    self.win_lic = true;
                }
            }
        }}

    /// Draw the tiles on screen. Where a tile isn't read yet (or the files
    /// have none at this zoom), the nearest lower-zoom tile is scaled up.
    /// Returns the screen areas covered.
    fn draw_tiles(&mut self, painter: &egui::Painter, dark: bool) -> Vec<Rect> {
        let mut covered = Vec::new();
        if !self.s.use_tiles {
            return covered;
        }
        let vb = self.view_bbox();
        let (zoom, rect) = (self.s.zoom, self.map_rect);
        let tint = if dark { Color32::from_gray((self.s.tile_brightness as f32 * 2.55).round() as u8) } else { Color32::WHITE };
        let screen = |me: &MapApp, wx: f64, wy: f64| me.to_screen(wx, wy);
        let Some(layer) = self.tiles.as_mut() else { return covered };
        let (min_z, max_z) = (layer.info.min_z as i32, layer.info.max_z as i32);
        if zoom < min_z as f64 - 2.0 {
            return covered; // far too zoomed out for these tiles
        }
        layer.begin_frame();
        let z = (zoom.round() as i32).clamp(min_z, max_z);
        let n = 1i64 << z;
        let cell = |v: f32| ((v as f64) * n as f64).floor() as i64;
        let (x0, x1) = (cell(vb[0]).max(0), cell(vb[2]).min(n - 1));
        let (y0, y1) = (cell(vb[1]).max(0), cell(vb[3]).min(n - 1));
        if x1 < x0 || y1 < y0 || (x1 - x0 + 1) * (y1 - y0 + 1) > 400 {
            return covered;
        }
        let mut draws: Vec<(egui::TextureId, Rect, Rect)> = Vec::new();
        let mut boxes: Vec<(i64, i64, Rect)> = Vec::new();
        for y in y0..=y1 {
            for x in x0..=x1 {
                let a = screen(self, x as f64 / n as f64, y as f64 / n as f64);
                let b = screen(self, (x + 1) as f64 / n as f64, (y + 1) as f64 / n as f64);
                boxes.push((x, y, Rect::from_min_max(a, b)));
            }
        }
        let layer = self.tiles.as_mut().unwrap();
        for (x, y, r) in boxes {
            for up in 0..=(z - min_z) {
                let pz = z - up;
                let (px, py) = (x >> up, y >> up);
                // Being read, or no such tile: try the lower-zoom tile under it.
                if let Some(Some(tex)) = layer.get((pz as u8, px as u32, py as u32), true) {
                    let size = 1.0 / (1i64 << up) as f32;
                    let u = (x - (px << up)) as f32 * size;
                    let v = (y - (py << up)) as f32 * size;
                    draws.push((tex.id(), r, Rect::from_min_size(Pos2::new(u, v), Vec2::splat(size))));
                    covered.push(r.intersect(rect));
                    break;
                }
            }
        }
        for (id, r, uv) in draws {
            painter.image(id, r, uv, tint);
        }
        covered
    }

    fn draw_map(&mut self, ui: &mut egui::Ui) {
        let (response, painter) = ui.allocate_painter(ui.available_size(), Sense::click_and_drag());
        self.map_rect = response.rect;
        if self.fit_pending && self.stations.iter().any(|p| p.world.is_some()) {
            let until = *self.fit_until.get_or_insert_with(|| Instant::now() + Duration::from_secs(20));
            self.fit_all();
            if Instant::now() > until {
                self.fit_pending = false;
            }
        }
        let dark = ui.visuals().dark_mode;
        let pal = if dark { &DARK } else { &LIGHT };

        // ── Pan and zoom ──
        // While drawing a download area, dragging draws instead of panning.
        let drawing = self.dl_draw_input(ui, &response);
        if !drawing && response.dragged() || (response.hovered() && ui.input(|i| i.smooth_scroll_delta.y != 0.0)) {
            self.fit_pending = false;
        }
        if !drawing && response.dragged() {
            let d = response.drag_delta();
            let sc = self.scale();
            self.s.cx -= d.x as f64 / sc;
            self.s.cy -= d.y as f64 / sc;
            self.clamp_center();
        }
        if let Some(hover) = response.hover_pos() {
            let (scroll, pinch) = ui.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta()));
            let dz = scroll as f64 / 240.0 + (pinch as f64).log2();
            if dz != 0.0 {
                self.zoom_about(self.s.zoom + dz, hover);
            }
        }
        if response.double_clicked()
            && let Some(p) = response.interact_pointer_pos()
        {
            self.zoom_about(self.s.zoom + 1.0, p);
        }

        // ── Base map ──
        let rect = self.map_rect;
        painter.rect_filled(rect, CornerRadius::ZERO, pal.ocean);
        let vb = self.view_bbox();
        let sc = self.scale() as f32;
        let c = rect.center();
        let (cx, cy) = (self.s.cx as f32, self.s.cy as f32);
        let tf = |p: [f32; 2]| Pos2::new(c.x + (p[0] - cx) * sc, c.y + (p[1] - cy) * sc);
        let overlaps = |b: &BBox| b[0] <= vb[2] && b[2] >= vb[0] && b[1] <= vb[3] && b[3] >= vb[1];
        // Skip outline detail smaller than about a pixel.
        let step = |n: usize, b: &BBox| -> usize {
            let size = ((b[2] - b[0]).max(b[3] - b[1]) * sc).max(1.0);
            if size < 3.0 { usize::MAX } else { ((n as f32 / size / 2.0) as usize).max(1) }
        };

        for (areas, fill) in [(&self.base.land, pal.land), (&self.base.lakes, pal.ocean)] {
            let mut mesh = Mesh::default();
            for a in areas.iter().filter(|a| overlaps(&a.bbox)) {
                let base = mesh.vertices.len() as u32;
                for p in &a.verts {
                    mesh.colored_vertex(tf(*p), fill);
                }
                for t in a.tris.chunks_exact(3) {
                    mesh.add_triangle(base + t[0], base + t[1], base + t[2]);
                }
            }
            painter.add(Shape::mesh(mesh));
        }
        let border = Stroke::new(if self.s.zoom > 5.0 { 1.0 } else { 0.7 }, pal.border);
        let mut shapes = Vec::new();
        for a in self.base.land.iter().filter(|a| overlaps(&a.bbox)) {
            for r in &a.rings {
                let st = step(r.len(), &a.bbox);
                if st == usize::MAX {
                    continue;
                }
                let mut pts: Vec<Pos2> = a.verts[r.clone()].iter().step_by(st).map(|p| tf(*p)).collect();
                pts.push(tf(a.verts[r.start]));
                shapes.push(Shape::line(pts, border));
            }
        }
        if self.s.zoom >= 3.0 {
            let st_stroke = Stroke::new(0.7, pal.state);
            for l in self.base.states.iter().filter(|l| overlaps(&l.bbox)) {
                let st = step(l.pts.len(), &l.bbox);
                if st == usize::MAX {
                    continue;
                }
                let mut pts: Vec<Pos2> = l.pts.iter().step_by(st).map(|p| tf(*p)).collect();
                if let Some(last) = l.pts.last() {
                    pts.push(tf(*last));
                }
                shapes.push(Shape::line(pts, st_stroke));
            }
        }
        painter.extend(shapes);

        // ── Map tiles, over the built-in map ──
        let tile_rects = self.draw_tiles(&painter, dark);
        let in_tiles = |p: Pos2| tile_rects.iter().any(|r| r.contains(p));

        // ── Names: countries, then towns (the tiles have their own) ──
        let zoom = self.s.zoom as f32;
        let mut taken: Vec<Rect> = Vec::new();
        let free = |taken: &Vec<Rect>, r: Rect| !taken.iter().any(|t| t.intersects(r));
        if zoom < 7.0 && self.s.place_names {
            let font = FontId::proportional(if zoom < 4.0 { 11.0 } else { 13.0 });
            for l in self.base.countries.iter().filter(|l| l.min_zoom <= zoom + 0.5) {
                let p = tf(l.pos);
                if !rect.contains(p) || in_tiles(p) {
                    continue;
                }
                let g = painter.layout_no_wrap(l.name.to_uppercase(), font.clone(), pal.country_text);
                let r = Rect::from_center_size(p, g.size());
                if free(&taken, r) {
                    painter.galley(r.min, g, pal.country_text);
                    taken.push(r.expand(4.0));
                }
            }
        }
        let place_font = FontId::proportional(11.5);
        let mut shown = 0;
        for l in self.base.places.iter().filter(|l| self.s.place_names && l.min_zoom <= zoom + 1.0) {
            if shown > 250 {
                break;
            }
            let p = tf(l.pos);
            if !rect.contains(p) || in_tiles(p) {
                continue;
            }
            let g = painter.layout_no_wrap(l.name.clone(), place_font.clone(), pal.place_text);
            let r = Rect::from_min_size(p + Vec2::new(4.0, -g.size().y / 2.0), g.size());
            if free(&taken, r) {
                painter.circle_filled(p, if l.capital { 2.5 } else { 1.8 }, pal.place_dot);
                painter.galley(r.min, g, pal.place_text);
                taken.push(r.expand(2.0));
                shown += 1;
            }
        }

        // ── Stations ──
        let me = self.my_world.map(|(x, y)| self.to_screen(x, y));
        let mut order: Vec<usize> = (0..self.stations.len()).filter(|i| self.stations[*i].world.is_some() && self.visible(&self.stations[*i])).collect();
        // Draw the most important last (on top): mutual, then most recent.
        order.sort_by_key(|i| {
            let s = &self.stations[*i].st;
            (s.kind == Kind::Mutual, s.last_seen)
        });
        let pos_of = |p: &Placed| p.world.map(|(x, y)| self.to_screen(x, y)).unwrap();

        // Over map tiles the lines are more solid and get a dark edge, so they
        // show on any background. The edges go under all the lines.
        let on_tiles = !tile_rects.is_empty();
        let mut edges: Vec<Shape> = Vec::new();
        let mut lines: Vec<Shape> = Vec::new();
        if self.s.lines
            && let Some(me) = me
        {
            let col = kind_color(Kind::Mutual, dark).gamma_multiply(if on_tiles { 0.9 } else { 0.45 });
            for i in &order {
                let p = &self.stations[*i];
                if p.st.kind == Kind::Mutual {
                    let ends = [me, pos_of(p)];
                    if on_tiles {
                        edges.push(Shape::line_segment(ends, line_edge(1.2, 1.0)));
                    }
                    lines.push(Shape::line_segment(ends, Stroke::new(1.2, col)));
                }
            }
        }

        // How long since each station's latest QSO message.
        let now = now_ms();
        let mut qso_age: std::collections::HashMap<&str, i64> = std::collections::HashMap::new();
        for q in &self.qsos {
            for c in [q.a.as_str(), q.b.as_str()] {
                let a = now - q.last_ts;
                qso_age.entry(c).and_modify(|v| *v = (*v).min(a)).or_insert(a);
            }
        }
        if self.s.qso_lines {
            let at = |call: &str| {
                self.stations.iter().find(|p| p.st.call == call && p.world.is_some() && self.visible(p)).map(pos_of)
            };
            for q in &self.qsos {
                let Some(f) = qso_fade(now - q.last_ts) else { continue };
                if let (Some(a), Some(b)) = (at(&q.a), at(&q.b)) {
                    // Older QSOs are dimmer, but must still show over tiles.
                    let fade = if !on_tiles { 0.8 * f } else if f < 1.0 { 0.6 } else { 0.9 };
                    if on_tiles {
                        edges.extend(Shape::dashed_line(&[a, b], line_edge(1.4, fade), 7.0, 5.0));
                    }
                    lines.extend(Shape::dashed_line(&[a, b], Stroke::new(1.4, QSO_TEAL.gamma_multiply(fade)), 7.0, 5.0));
                }
            }
        }
        painter.extend(edges);
        painter.extend(lines);

        let find = self.find.trim().to_ascii_uppercase();
        let radius = (3.5 + (zoom - 3.0).max(0.0) * 0.5).min(8.0);
        let mut hits: Vec<(Pos2, String)> = Vec::new();
        // Callsign labels can be clicked too: (label box, dot position, call).
        let mut label_hits: Vec<(Rect, Pos2, String)> = Vec::new();
        // MCForm badges: a click opens the form itself.
        let mut badge_hits: Vec<(Rect, String)> = Vec::new();
        for i in &order {
            let p = &self.stations[*i];
            let pos = pos_of(p);
            if !rect.expand(40.0).contains(pos) {
                continue;
            }
            let col = kind_color(p.st.kind, dark);
            if p.st.via_hb {
                painter.circle_stroke(pos, radius + 2.5, Stroke::new(1.5, HB_GOLD));
            }
            let found = !find.is_empty() && p.st.call.contains(&find);
            let sel = self.selected.as_deref() == Some(p.st.call.as_str());
            if found || sel {
                painter.circle_stroke(pos, radius + 6.0, Stroke::new(2.0, ui.visuals().strong_text_color()));
            }
            // Hollow = placed from a licence address, like Spotter.
            // Only a StatRep inside the time filter makes a diamond.
            let diamond = p.st.statrep_recent && self.s.sr_badges;
            station_point(&painter, pos, radius, diamond, !p.st.loc.from_station(), col, kind_chip_bg(p.st.kind, dark));
            if let Some(f) = p.st.recent_mcforms().first()
                && self.s.mcf_badges
                && !self.s.labels
            {
                let c = Rect::from_center_size(pos + Vec2::new(-radius * 0.9, -radius * 0.9), Vec2::splat(6.0));
                painter.rect_filled(c, CornerRadius::same(1), mcf_color(&f.msg.form_id));
                painter.rect_stroke(c, CornerRadius::same(1), Stroke::new(1.0, Color32::WHITE), egui::StrokeKind::Outside);
                badge_hits.push((c.expand(3.0), p.st.call.clone()));
            }
            hits.push((pos, p.st.call.clone()));
        }

        // Labels, most important first so they win any overlap.
        if self.s.labels {
            let px = (8.0 + (zoom - 4.0).clamp(0.0, 8.0) * (10.0 / 8.0)).round();
            let font = FontId::monospace(px);
            let mut taken: Vec<Rect> = me.map(|m| vec![Rect::from_center_size(m, Vec2::splat(16.0))]).unwrap_or_default();
            for i in order.iter().rev() {
                let p = &self.stations[*i];
                let pos = pos_of(p);
                if !rect.contains(pos) {
                    continue;
                }
                let g = painter.layout_no_wrap(p.st.call.clone(), font.clone(), pal.chip_text);
                // Group colors: a tab on the left of the callsign per group.
                let tabs: Vec<Color32> = if self.s.group_colors {
                    self.group_of.get(&p.st.call).map(|v| v.iter().filter_map(|n| self.group_color(n)).take(3).collect()).unwrap_or_default()
                } else {
                    Vec::new()
                };
                let tab_w = tabs.len() as f32 * 5.5;
                let mut r = Rect::from_min_size(pos + Vec2::new(radius + 4.0, -g.size().y / 2.0 - 1.0), g.size() + Vec2::new(8.0 + tab_w, 2.0));
                let mcf = if self.s.mcf_badges { mcf_badge_text(p.st.recent_mcforms()) } else { String::new() };
                let h = r.height();
                let mut badge_w = 0.0;
                if !mcf.is_empty() {
                    badge_w += badge_width(&painter, &mcf, h) + 2.0;
                }
                // In a QSO: pink outline, dimmer after 15 min, none after 30.
                let qso_age = qso_age.get(p.st.call.as_str()).copied();
                let qso_f = qso_age.and_then(qso_fade).filter(|_| self.s.qso_badges);
                let qso = qso_f.is_some();
                let whole = Rect::from_min_max(r.min, r.max + Vec2::new(badge_w, 0.0));
                if !free(&taken, whole) {
                    continue;
                }
                painter.rect_filled(r, CornerRadius::same(3), kind_chip_bg(p.st.kind, dark).gamma_multiply(0.92));
                let border = if qso {
                    let fresh = qso_f == Some(1.0);
                    Stroke::new(2.0, if fresh { QSO_PINK } else { QSO_PINK.gamma_multiply(0.45) })
                } else {
                    Stroke::new(1.0, kind_color(p.st.kind, dark))
                };
                for (k, c) in tabs.iter().enumerate() {
                    let x = r.min.x + 2.0 + k as f32 * 5.5;
                    let corner = if k == 0 { CornerRadius { nw: 2, sw: 2, ne: 0, se: 0 } } else { CornerRadius::ZERO };
                    painter.rect_filled(Rect::from_min_max(Pos2::new(x, r.min.y + 2.0), Pos2::new(x + 4.0, r.max.y - 2.0)), corner, *c);
                }
                painter.rect_stroke(r, CornerRadius::same(3), border, egui::StrokeKind::Inside);
                painter.galley(r.min + Vec2::new(4.0 + tab_w, 1.0), g, pal.chip_text);
                let mut label = r;
                if !mcf.is_empty() {
                    let b = badge(&painter, &mcf, mcf_color(&p.st.recent_mcforms()[0].msg.form_id), label.max.x + 2.0, r.center().y, h);
                    badge_hits.push((b.expand(1.0), p.st.call.clone()));
                    label = label.union(b);
                }

                r = label;
                taken.push(r);
                label_hits.push((r, pos, p.st.call.clone()));
            }
        }

        // Our own station.
        if let Some(m) = me {
            star(&painter, m, 9.0, MY_COLOR);
            if self.s.labels {
                let (at, font) = (m + Vec2::new(10.0, -10.0), FontId::proportional(13.0));
                if on_tiles {
                    // A thin black outline, so it reads over any tiles.
                    for (x, y) in [(-1.0, -1.0), (0.0, -1.0), (1.0, -1.0), (-1.0, 0.0), (1.0, 0.0), (-1.0, 1.0), (0.0, 1.0), (1.0, 1.0)] {
                        painter.text(at + Vec2::new(x, y), Align2::LEFT_BOTTOM, &self.my_call, font.clone(), Color32::BLACK);
                    }
                }
                painter.text(at, Align2::LEFT_BOTTOM, &self.my_call, font, MY_COLOR);
            }
        }

        // Legend, bottom-left (only what is switched on).
        if self.s.legend {
            self.draw_legend(&painter, rect, dark, pal);
        }
        self.dl_draw_area(&painter);
        if drawing {
            return;
        }

        // ── Clicks and hover ──
        // A label is drawn over any dot beneath it, so it is checked first.
        let under = |p: Pos2| -> Option<(Pos2, String)> {
            label_hits
                .iter()
                .find(|(r, _, _)| r.expand(1.0).contains(p))
                .map(|(_, pos, c)| (*pos, c.clone()))
                .or_else(|| nearest(&hits, p, radius + 6.0))
        };
        let on_badge = |p: Pos2| badge_hits.iter().find(|(r, _)| r.contains(p)).map(|(_, c)| c.clone());
        if let Some(hp) = response.hover_pos() {
            if let Some(call) = on_badge(hp) {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                let tip = self.stations.iter().find(|p| p.st.call == call).and_then(|p| p.st.recent_mcforms().first()).map(|f| {
                    format!("{call}: {} {} — click to read", f.msg.form_id, self.forms.get(&f.msg.form_id).map(|x| x.title.as_str()).unwrap_or("(unknown form)"))
                });
                response.clone().on_hover_text(tip.unwrap_or(call));
            } else if let Some((_, call)) = under(hp) {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                response.clone().on_hover_text(call);
            }
        }
        if response.clicked()
            && let Some(cp) = response.interact_pointer_pos()
        {
            if let Some(call) = on_badge(cp) {
                if let Some(f) = self.stations.iter().find(|p| p.st.call == call).and_then(|p| p.st.recent_mcforms().first()).cloned() {
                    self.form_view = Some((call, f));
                }
            } else {
                match under(cp) {
                    Some((pos, call)) => self.select(&call, pos),
                    None => self.selected = None,
                }
            }
        }
    }

    fn popup(&mut self, ctx: &egui::Context) {
        let Some(call) = self.selected.clone() else { return };
        // A station that drops out of the time window keeps its selection,
        // so its popup comes back if it is heard again.
        let Some(p) = self.stations.iter().find(|p| p.st.call == call) else { return };
        let st = p.st.clone();
        let dark = ctx.theme() == egui::Theme::Dark;
        let now = now_ms();
        let history = self.history(&call);
        let mut open = true;
        let mut open_form: Option<McHeard> = None;
        let mut open_jump: Option<String> = None;
        let mut open_log = false;
        egui::Window::new(RichText::new(&call).strong().monospace().size(16.0))
            .id(egui::Id::new("station_popup"))
            .open(&mut open)
            .current_pos(self.popup_pos)
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(kind_name(st.kind)).color(kind_color(st.kind, dark)).strong());
                    if st.via_hb {
                        ui.label(RichText::new("· via heartbeat").color(if dark { HB_GOLD } else { Color32::from_rgb(0xb0, 0x80, 0x00) }));
                    }
                });
                if let Some(sr) = &st.statrep {
                    let mut text = format!("StatRep received {} ({})", utc(sr.ts), age(now - sr.ts));
                    if sr.count > 1 {
                        text += &format!(" — {} in the last 7 days", sr.count);
                    }
                    if let Some(v) = &sr.via {
                        text += &format!("\nforwarded by {v}");
                    }
                    ui.label(RichText::new(text).color(STATREP_RED).strong()).on_hover_text("Open CommStat to read it.");
                    let (line, tip) = statrep_grid_line(sr, &st.places);
                    ui.label(RichText::new(line).small()).on_hover_text(tip);
                }
                let mut jump: Option<String> = None;
                for q in self.qsos.iter().filter(|q| q.a == st.call || q.b == st.call) {
                    let other = if q.a == st.call { &q.b } else { &q.a };
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Working").color(QSO_TEAL).strong());
                        if ui.link(RichText::new(other).monospace().strong()).on_hover_text("Show that station").clicked() {
                            jump = Some(other.clone());
                        }
                        ui.label(RichText::new(format!("{} message{}, last {}", q.messages, if q.messages == 1 { "" } else { "s" }, utc(q.last_ts))).small());
                    });
                }
                if let Some(c) = jump {
                    open_jump = Some(c);
                }
                for f in st.mcforms.iter().take(5) {
                    ui.horizontal(|ui| {
                        let title = self.forms.get(&f.msg.form_id).map(|x| x.title.clone()).unwrap_or_else(|| "unknown form".into());
                        ui.label(RichText::new(format!("MCForm {} {}", f.msg.form_id, title)).color(mcf_color(&f.msg.form_id)).strong());
                        ui.label(RichText::new(utc(f.ts)).small());
                        if ui.link("Open form").clicked() {
                            open_form = Some(f.clone());
                        }
                    });
                }
                egui::Grid::new("station_grid").num_columns(2).spacing([12.0, 3.0]).show(ui, |ui| {
                    ui.label("Location");
                    let day = |ts: i64| chrono::DateTime::from_timestamp_millis(ts).map(|d| d.format("%Y-%m-%d").to_string()).unwrap_or_default();
                    match st.loc {
                        Loc::Js8Call => ui.label(format!("{} (from JS8Call)", st.grid)),
                        Loc::StatRep => ui.label(format!("{} (from their StatRep, {})", st.grid, day(st.loc_ts))),
                        Loc::Text => ui.label(format!("{} (in their message)", st.grid)),
                        Loc::Cache => ui.label(format!("{} (remembered, heard {})", st.grid, day(st.loc_ts))),
                        Loc::Fcc | Loc::Ised => ui.label(format!(
                            "≈ {} — {} licence address\n{}",
                            st.grid,
                            if st.loc == Loc::Fcc { "FCC" } else { "Canadian" },
                            st.place
                        )),
                        Loc::None => ui.label("unknown — not on map"),
                    };
                    ui.end_row();
                    let others: Vec<String> = st
                        .places
                        .iter()
                        .filter(|p| !(p.grid.starts_with(&st.grid) || (!st.grid.is_empty() && st.grid.starts_with(&p.grid))) || !st.loc.from_station())
                        .map(|p| {
                            let how = match (p.js8, p.statrep) {
                                (true, true) => "JS8Call + StatRep",
                                (true, false) => "JS8Call",
                                _ => "StatRep",
                            };
                            format!("{} ({how}, last {})", p.grid, day(p.last))
                        })
                        .collect();
                    if !others.is_empty() {
                        ui.label("Also heard from");
                        ui.label(others.join("\n")).on_hover_text("Other places this station has been heard from (its JS8Call grid or a StatRep), kept like the remembered grids.");
                        ui.end_row();
                    }
                    ui.label("I hear them");
                    ui.label(RichText::new(format!("{:+.0} dB", st.snr_rx)).strong());
                    ui.end_row();
                    ui.label("They hear me");
                    ui.label(match st.snr_tx {
                        Some(v) => RichText::new(format!("{v:+} dB")).strong(),
                        None if st.kind == Kind::Mutual => RichText::new("yes (no SNR given)"),
                        None => RichText::new("not reported"),
                    });
                    ui.end_row();
                    if let (Some(me), Some(them)) = (self.my_latlon, st.latlon) {
                        let (km, brg) = geo::distance_bearing(me, them);
                        ui.label("Distance");
                        ui.label(format!("{:.0} km / {:.0} mi, {:.0}° {}", km, km * 0.621_371, brg, geo::compass(brg)));
                        ui.end_row();
                    }
                    if st.dial > 0.0 || st.offset > 0.0 {
                        ui.label("Frequency");
                        ui.label(format!("{:.3} MHz  +{:.0} Hz", st.dial / 1e6, st.offset));
                        ui.end_row();
                    }
                    ui.label("Speed");
                    ui.label(speed_name(st.speed));
                    ui.end_row();
                    ui.label("Last heard");
                    ui.label(format!("{}  ({})", utc(st.last_seen), age(now - st.last_seen)));
                    ui.end_row();
                    ui.label("First heard");
                    ui.label(utc(st.first_seen));
                    ui.end_row();
                    ui.label("Decodes");
                    ui.label(st.decodes.to_string());
                    ui.end_row();
                });
                if !history.is_empty() {
                    ui.separator();
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Recent").small().strong());
                        if ui.small_button("Message log").on_hover_text("Every message sent by or to this station").clicked() {
                            open_log = true;
                        }
                    });
                    for (ts, text) in history {
                        ui.label(RichText::new(format!("{}  {}", chrono::DateTime::from_timestamp_millis(ts).map(|t| t.format("%H:%MZ").to_string()).unwrap_or_default(), text)).monospace().small());
                    }
                }
            });
        if !open {
            self.selected = None;
        }
        if let Some(f) = open_form {
            self.form_view = Some((call.clone(), f));
        }
        if let Some(c) = open_jump {
            self.center_on(&c);
            let at = self.map_rect.center();
            self.select(&c, at);
        }
        if open_log {
            self.log_find = call;
            self.log_kind = None;
            self.win_log = true;
        }
    }

    /// The message log window: every message heard, newest first, with a
    /// type filter and a search box (like Spotter's Traffic table).
    fn log_window(&mut self, ctx: &egui::Context) {
        if !self.win_log {
            return;
        }
        {
            let m = self.model.lock().unwrap();
            if m.generation != self.log_gen {
                self.log = msglog::build(&m, now_ms() - 7 * 86_400_000);
                self.log_gen = m.generation;
            }
        }
        let dark = ctx.global_style().visuals.dark_mode;
        let now = now_ms();
        let cutoff = now - self.log_hours * 3_600_000;
        let find = self.log_find.trim().to_ascii_uppercase();
        let my_dial = self.my_dial;
        let band = self.log_band;
        let shown_base: Vec<&msglog::LogMsg> = self
            .log
            .iter()
            .rev()
            .filter(|l| l.ts >= cutoff && (!band || stations::on_band(my_dial, l.dial)))
            .filter(|l| find.is_empty() || l.from.contains(&find) || l.to.contains(&find) || l.text.to_ascii_uppercase().contains(&find))
            .collect();
        let count = |k: msglog::Kind| shown_base.iter().filter(|l| l.kind == k).count();
        let counts: Vec<(msglog::Kind, usize)> = msglog::Kind::ALL.iter().map(|k| (*k, count(*k))).collect();
        let total = shown_base.len();
        let kind = self.log_kind;
        let rows: Vec<msglog::LogMsg> = shown_base.into_iter().filter(|l| kind.is_none_or(|k| l.kind == k)).cloned().collect();
        let mut open = true;
        let mut jump: Option<String> = None;
        let mut form: Option<(String, McHeard)> = None;
        let max_h = (self.map_rect.height() - 40.0).max(240.0);
        egui::Window::new(RichText::new("Message Log").strong())
            .id(egui::Id::new("message_log"))
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_pos(self.map_rect.left_bottom() + Vec2::new(20.0, -460.0))
            .default_size([960.0, 420.0])
            .max_height(max_h)
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if ui.selectable_label(self.log_kind.is_none(), format!("All {total}")).clicked() {
                        self.log_kind = None;
                    }
                    for (k, n) in &counts {
                        let sel = self.log_kind == Some(*k);
                        let txt = RichText::new(format!("{} {n}", k.name())).color(log_kind_color(*k, dark));
                        if ui.selectable_label(sel, txt).on_hover_text(k.help()).clicked() {
                            self.log_kind = if sel { None } else { Some(*k) };
                        }
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Find");
                    ui.add(egui::TextEdit::singleline(&mut self.log_find).hint_text("callsign or words").desired_width(160.0));
                    if !self.log_find.is_empty() && ui.small_button("Clear").clicked() {
                        self.log_find.clear();
                    }
                    ui.separator();
                    egui::ComboBox::from_id_salt("log_hours")
                        .selected_text(log_hours_name(self.log_hours))
                        .show_ui(ui, |ui| {
                            for h in [1, 2, 6, 12, 24, 48, 168] {
                                ui.selectable_value(&mut self.log_hours, h, log_hours_name(h));
                            }
                        });
                    ui.checkbox(&mut self.log_band, "This band only")
                        .on_hover_text("Only messages on the band JS8Call is tuned to");
                });
                ui.separator();
                let w = [92.0, 92.0, 34.0, 84.0, 84.0, 62.0];
                let head = |ui: &mut egui::Ui, t: &str, w: f32| {
                    ui.add_sized([w, 16.0], egui::Label::new(RichText::new(t).small().strong()).halign(egui::Align::Min));
                };
                ui.horizontal(|ui| {
                    for (t, w) in ["Time (UTC)", "Freq", "SNR", "From", "To", "Type"].iter().zip(w) {
                        head(ui, t, w);
                    }
                    head(ui, "Message", 200.0);
                });
                if rows.is_empty() {
                    ui.label(RichText::new("No messages heard in this time.").weak());
                    return;
                }
                let today = chrono::Utc::now().format("%m-%d").to_string();
                let row_h = ui.text_style_height(&egui::TextStyle::Body) + 4.0;
                egui::ScrollArea::both().auto_shrink([false, false]).show_rows(ui, row_h, rows.len(), |ui, range| {
                    for l in &rows[range] {
                        ui.horizontal(|ui| {
                            let t = chrono::DateTime::from_timestamp_millis(l.ts);
                            let day = t.map(|t| t.format("%m-%d").to_string()).unwrap_or_default();
                            let hm = t.map(|t| t.format("%H:%M:%S").to_string()).unwrap_or_default();
                            let when = if day == today { hm } else { format!("{day} {}", &hm[..5.min(hm.len())]) };
                            ui.add_sized([w[0], row_h], egui::Label::new(RichText::new(when).monospace()).halign(egui::Align::Min))
                                .on_hover_text(utc(l.ts));
                            let freq = if l.dial > 0.0 { format!("{:.3} +{:.0}", l.dial / 1e6, l.offset) } else { String::new() };
                            ui.add_sized([w[1], row_h], egui::Label::new(RichText::new(freq).monospace().small()).halign(egui::Align::Min));
                            ui.add_sized([w[2], row_h], egui::Label::new(RichText::new(format!("{:+.0}", l.snr)).monospace().small()).halign(egui::Align::Min));
                            for (call, wd) in [(&l.from, w[3]), (&l.to, w[4])] {
                                if looks_like_call(call) {
                                    let mut txt = RichText::new(call.as_str()).monospace();
                                    if l.sent && call == &l.from {
                                        txt = txt.color(MY_COLOR);
                                    }
                                    if ui.add_sized([wd, row_h], egui::Link::new(txt)).on_hover_text(format!("Show {call} on the map")).clicked() {
                                        jump = Some(call.clone());
                                    }
                                } else {
                                    ui.add_sized([wd, row_h], egui::Label::new(RichText::new(call.as_str()).monospace()).halign(egui::Align::Min));
                                }
                            }
                            let color = match l.kind {
                                msglog::Kind::McForm => mcforms::parse_message(&l.body()).map(|f| mcf_color(&f.form_id)).unwrap_or(log_kind_color(l.kind, dark)),
                                k => log_kind_color(k, dark),
                            };
                            ui.add_sized([w[5], row_h], egui::Label::new(RichText::new(l.kind.name()).color(color).strong()).halign(egui::Align::Min));
                            match l.kind {
                                // The report itself is CommStat's job.
                                msglog::Kind::StatRep => {
                                    ui.label(RichText::new("StatRep — read it in CommStat").italics().weak());
                                }
                                msglog::Kind::McForm => {
                                    if let Some(msg) = mcforms::parse_message(&l.body()) {
                                        if ui.small_button("Open").on_hover_text("Read the form").clicked() {
                                            form = Some((l.from.clone(), McHeard { ts: l.ts, msg: msg.clone(), text: l.body() }));
                                        }
                                        let title = self.forms.get(&msg.form_id).map(|f| f.title.clone()).unwrap_or_default();
                                        ui.label(format!("{} {title}", msg.form_id));
                                    }
                                }
                                _ => {
                                    let text = if l.text.is_empty() { "…".to_string() } else { l.text.clone() };
                                    let text = if l.sent { format!("{text}   (sent by you)") } else { text };
                                    ui.add(egui::Label::new(RichText::new(text).monospace()).truncate()).on_hover_text(l.body());
                                }
                            }
                        });
                    }
                });
            });
        if !open {
            self.win_log = false;
        }
        if let Some(c) = jump {
            self.center_on(&c);
            let at = self.map_rect.center();
            self.select(&c, at);
        }
        if form.is_some() {
            self.form_view = form;
        }
    }

    fn draw_legend(&self, painter: &egui::Painter, rect: Rect, dark: bool, pal: &Palette) {
        enum Mark {
            Dot(Color32),
            Ring(Color32),
            Hollow,
            Dash(Color32),
            Outline(Color32),
            Tab(Color32),
            Diamond,
            Series,
        }
        let mut items: Vec<(Mark, String)> = [
            (Mark::Dot(kind_color(Kind::Heard, dark)), "I hear"),
            (Mark::Dot(kind_color(Kind::Mutual, dark)), "Mutual"),
            (Mark::Ring(HB_GOLD), "Heard via heartbeat"),
            (Mark::Hollow, "Hollow = licence address (approx.)"),
        ]
        .into_iter()
        .map(|(m, t)| (m, t.to_string()))
        .collect();
        if self.s.sr_badges {
            items.push((Mark::Diamond, "Diamond = sent a StatRep (see CommStat)".into()));
        }
        if self.s.mcf_badges {
            items.push((Mark::Series, "MCForm, by series (click to read)".into()));
        }
        if self.s.qso_badges {
            items.push((Mark::Outline(QSO_PINK), "In a QSO (dim after 15 min)".into()));
        }
        if self.s.qso_lines {
            items.push((Mark::Dash(QSO_TEAL), "QSO between other stations".into()));
        }
        if self.s.group_colors && self.s.labels {
            // Only groups with someone on the map.
            for g in &self.s.groups {
                let n = self.stations.iter().filter(|p| p.world.is_some() && self.visible(p) && self.group_of.get(&p.st.call).is_some_and(|v| v.contains(&g.name))).count();
                if n > 0 {
                    items.push((Mark::Tab(Color32::from_rgb(g.color[0], g.color[1], g.color[2])), format!("Sent to {}  ({n})", g.name)));
                }
            }
        }
        let font = FontId::proportional(12.0);
        let lg = rect.left_bottom() + Vec2::new(10.0, -10.0);
        let h = items.len() as f32 * 16.0;
        // Lay the text out first, so the panel can fit the longest line.
        let items: Vec<_> = items
            .into_iter()
            .map(|(mark, name)| {
                let indent = if matches!(mark, Mark::Series) { 31.0 } else { 16.0 };
                (mark, indent, painter.layout_no_wrap(name, font.clone(), pal.place_text))
            })
            .collect();
        let w = items.iter().map(|(_, indent, text)| indent + text.size().x).fold(0.0, f32::max);
        // A backing panel keeps the legend readable over map tiles.
        let panel = Rect::from_min_max(Pos2::new(lg.x - 6.0, lg.y - h - 6.0), Pos2::new(lg.x + w + 8.0, lg.y + 8.0));
        painter.rect_filled(panel, CornerRadius::same(5), pal.ocean.gamma_multiply(0.85));
        let mut y = lg.y - h + 4.0;
        for (mark, indent, text) in items {
            match mark {
                Mark::Dot(c) => {
                    painter.circle_filled(Pos2::new(lg.x + 6.0, y), 5.0, c);
                }
                Mark::Ring(c) => {
                    painter.circle_stroke(Pos2::new(lg.x + 6.0, y), 6.5, Stroke::new(1.5, c));
                }
                Mark::Hollow => {
                    painter.circle_stroke(Pos2::new(lg.x + 6.0, y), 4.5, Stroke::new(2.0, pal.place_text));
                }
                Mark::Diamond => {
                    station_point(painter, Pos2::new(lg.x + 6.0, y), 4.5, true, false, pal.place_text, pal.ocean);
                }
                Mark::Series => {
                    for (k, id) in ["1", "3", "5", "7"].iter().enumerate() {
                        let r = Rect::from_min_size(Pos2::new(lg.x - 1.0 + k as f32 * 7.0, y - 5.0), Vec2::new(6.0, 10.0));
                        painter.rect_filled(r, CornerRadius::same(1), mcf_color(id));
                    }
                }
                Mark::Tab(c) => {
                    let r = Rect::from_min_size(Pos2::new(lg.x - 1.0, y - 6.0), Vec2::new(14.0, 12.0));
                    painter.rect_filled(r, CornerRadius::same(3), kind_chip_bg(Kind::Mutual, dark));
                    painter.rect_filled(Rect::from_min_size(Pos2::new(lg.x + 1.0, y - 4.0), Vec2::new(4.0, 8.0)), CornerRadius::same(1), c);
                }
                Mark::Outline(c) => {
                    let r = Rect::from_min_size(Pos2::new(lg.x - 1.0, y - 6.0), Vec2::new(14.0, 12.0));
                    painter.rect_filled(r, CornerRadius::same(3), kind_chip_bg(Kind::Mutual, dark));
                    painter.rect_stroke(r, CornerRadius::same(3), Stroke::new(2.0, c), egui::StrokeKind::Inside);
                }
                Mark::Dash(c) => {
                    painter.extend(Shape::dashed_line(&[Pos2::new(lg.x - 1.0, y), Pos2::new(lg.x + 13.0, y)], Stroke::new(1.5, c), 4.0, 3.0));
                }
            }
            painter.galley(Pos2::new(lg.x + indent, y - text.size().y / 2.0), text, pal.place_text);
            y += 16.0;
        }
    }

    /// The MCForm window: the form decoded against its form file.
    fn form_window(&mut self, ctx: &egui::Context) {
        let Some((call, f)) = self.form_view.clone() else { return };
        let form = self.forms.get(&f.msg.form_id).cloned();
        let folder = self.forms.folder.clone();
        let title = form.as_ref().map(|x| x.title.clone()).unwrap_or_else(|| "Unknown form".into());
        let mut open = true;
        let max_h = (self.map_rect.height() - 80.0).max(200.0);
        egui::Window::new(RichText::new(format!("{call} — {} {title}", f.msg.form_id)).strong())
            .id(egui::Id::new("mcform_window"))
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_width(460.0)
            .default_pos(Pos2::new(self.map_rect.left() + 60.0, self.map_rect.top() + 20.0))
            .show(ctx, |ui| {
                egui::Grid::new("mcf_head").num_columns(2).spacing([12.0, 3.0]).show(ui, |ui| {
                    ui.label("From");
                    ui.label(RichText::new(&call).strong().monospace());
                    ui.end_row();
                    ui.label("Heard");
                    ui.label(format!("{}  ({})", utc(f.ts), age(now_ms() - f.ts)));
                    ui.end_row();
                    if let Some(t) = mcforms::datecode_ms(&f.msg.datecode, f.ts) {
                        // The sender's own clock time (not UTC), so time zones can
                        // move it up to about 14 hours either way from "Heard".
                        ui.label("Filled in");
                        let days = (f.ts - t - 14 * 3_600_000) / 86_400_000;
                        let note = if days >= 1 { format!("  — {days} day{} before it was heard", if days == 1 { "" } else { "s" }) } else { String::new() };
                        let wall = chrono::DateTime::from_timestamp_millis(t).map(|d| d.format("%Y-%m-%d %H:%M").to_string()).unwrap_or_default();
                        ui.label(format!("{wall} (sender's clock){note}"))
                            .on_hover_text("MCForms carry the time on the sender's own clock, not UTC");
                        ui.end_row();
                    }
                });
                ui.separator();
                egui::ScrollArea::vertical().max_height(max_h).show(ui, |ui| {
                    match &form {
                        Some(form) => {
                            let d = mcforms::decode(form, &f.msg);
                            let filled: Vec<_> = d.fields.iter().filter(|x| !x.2.is_empty()).collect();
                            if !filled.is_empty() {
                                egui::Grid::new("mcf_fields").num_columns(2).spacing([12.0, 3.0]).show(ui, |ui| {
                                    for (code, label, value) in filled {
                                        let name = if label.is_empty() { code.clone() } else { label.clone() };
                                        ui.label(RichText::new(name).weak());
                                        ui.label(RichText::new(value).strong());
                                        ui.end_row();
                                    }
                                });
                                ui.add_space(6.0);
                            }
                            let mut section = String::new();
                            for (sec, q, code, a, ok) in &d.answers {
                                if !sec.is_empty() && *sec != section {
                                    section = sec.clone();
                                    ui.add_space(4.0);
                                    ui.label(RichText::new(sec).strong().size(15.0));
                                }
                                ui.label(RichText::new(q).weak());
                                let text = RichText::new(format!("{code}  {a}"));
                                ui.label(if *ok { text.strong() } else { text.color(STATREP_RED) });
                                ui.add_space(2.0);
                            }
                            for p in &d.problems {
                                ui.label(RichText::new(format!("⚠ {p}")).color(STATREP_RED));
                            }
                        }
                        None => {
                            ui.label(format!("MapAware doesn't have the form file for {}. Put it in the forms folder to read this form.", f.msg.form_id));
                            if !f.msg.answers.is_empty() {
                                ui.label(format!("Answer codes: {}", f.msg.answers));
                            }
                            for (code, value) in &f.msg.fields {
                                ui.label(format!("{code}: {value}"));
                            }
                        }
                    }
                    if !f.msg.comment.is_empty() {
                        ui.add_space(4.0);
                        ui.label(RichText::new("Comment").weak());
                        ui.label(RichText::new(&f.msg.comment).strong());
                    }
                    ui.add_space(6.0);
                    ui.label(RichText::new(format!("As heard: {}", f.text.trim_end_matches('♢').trim())).small().weak().monospace());
                });
                ui.separator();
                ui.horizontal(|ui| {
                    if ui.small_button("Station info").clicked() {
                        let at = self.map_rect.center();
                        self.select(&call, at);
                    }
                    if ui.small_button("Open forms folder").on_hover_text(format!("Add or update a form by putting its .txt file in\n{}\n(read when MapAware starts)", home_short(&folder))).clicked() {
                        let _ = std::fs::create_dir_all(&folder);
                        open_folder(&folder);
                    }
                });
            });
        if !open {
            self.form_view = None;
        }
    }

    /// Up to 8 recent lines sent by or to a station, newest first.
    fn history(&self, call: &str) -> Vec<(i64, String)> {
        let m = self.model.lock().unwrap();
        let mut v: Vec<(i64, String)> = Vec::new();
        for d in m.directed.iter().rev().filter(|d| d.from == call || d.to == call).take(20) {
            v.push((d.ts, d.text.trim_end_matches('♢').trim().to_string()));
        }
        for b in m.band_text.iter().rev().filter(|b| b.call == call).take(20) {
            v.push((b.ts, b.text.trim().to_string()));
        }
        for (_, text) in v.iter_mut() {
            match crate::model::statrep_in(text) {
                Some(crate::model::StatRepIn::Own) => *text = "StatRep (see CommStat)".into(),
                Some(crate::model::StatRepIn::Forwarded(c)) => *text = format!("StatRep forwarded for {c} (see CommStat)"),
                None => {
                    if let Some(f) = mcforms::parse_message(text) {
                        *text = format!("MCForm {} {}", f.form_id, self.forms.get(&f.form_id).map(|x| x.title.as_str()).unwrap_or(""));
                    }
                }
            }
        }
        v.sort_by(|a, b| b.0.cmp(&a.0));
        v.dedup_by(|a, b| a.1 == b.1 && (a.0 - b.0).abs() < 120_000);
        v.truncate(8);
        v
    }
}

fn nearest(hits: &[(Pos2, String)], p: Pos2, max: f32) -> Option<(Pos2, String)> {
    hits.iter()
        .map(|(pos, c)| (pos.distance(p), *pos, c))
        .filter(|(d, _, _)| *d <= max)
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, pos, c)| (pos, c.clone()))
}

fn mb(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / 1e6)
}

/// Show a folder in the system's file manager.
fn open_folder(dir: &std::path::Path) {
    let cmd = if cfg!(target_os = "windows") {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let _ = std::process::Command::new(cmd).arg(dir).spawn();
}

/// A fixed spot inside a 4-character grid square, picked from the callsign.
fn jitter(call: &str, lat: f64, lon: f64) -> (f64, f64) {
    let mut h: u64 = 1469598103934665603;
    for b in call.bytes() {
        h = (h ^ b as u64).wrapping_mul(1099511628211);
    }
    let a = (h & 0xffff) as f64 / 65535.0 - 0.5;
    let b = ((h >> 16) & 0xffff) as f64 / 65535.0 - 0.5;
    (lat + b * 0.8, lon + a * 1.6)
}

impl eframe::App for MapApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let finished = matches!(*self.lic_state.lock().unwrap(), UpdateState::Done(_));
        if finished {
            let msg = std::mem::replace(&mut *self.lic_state.lock().unwrap(), UpdateState::Idle);
            self.lic = Licences::open(&self.lic_path);
            self.built_gen = u64::MAX; // place stations again
            if let UpdateState::Done(m) = msg {
                self.model.lock().unwrap().status = m;
            }
        }
        self.check_picked(ctx);
        self.dl_logic(ctx);
        self.apply_theme(ctx);
        self.rebuild_if_needed();
        self.keys(ctx);
        self.note_window(ctx);
        ctx.request_repaint_after(REBUILD_EVERY);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let frame = egui::Frame::side_top_panel(ui.style()).inner_margin(egui::Margin::symmetric(12, 8));
        egui::Panel::top("top").frame(frame).show(ui, |ui| self.top_bar(ui));
        egui::Panel::bottom("bottom").show(ui, |ui| self.bottom_bar(ui));
        egui::CentralPanel::no_frame().show(ui, |ui| self.draw_map(ui));
        let ctx = ui.ctx().clone();
        self.popup(&ctx);
        self.form_window(&ctx);
        self.log_window(&ctx);
        self.settings_windows(&ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.client.stop();
        if let Some(d) = &self.dl.running {
            d.cancel();
        }
        self.s.save();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qso_lines_dim_after_15_and_go_after_30_minutes() {
        let min = 60_000;
        assert_eq!(qso_fade(0), Some(1.0));
        assert_eq!(qso_fade(14 * min + 59_000), Some(1.0));
        assert_eq!(qso_fade(15 * min), Some(0.4));
        assert_eq!(qso_fade(29 * min + 59_000), Some(0.4));
        assert_eq!(qso_fade(30 * min), None);
        assert_eq!(qso_fade(90 * min), None);
    }

    #[test]
    fn old_darken_tiles_setting_becomes_brightness() {
        let b = |t: &str| Settings::parse(t).unwrap().tile_brightness;
        assert_eq!(b("{}"), 50);
        assert_eq!(b(r#"{"dim_tiles": true}"#), 50);
        assert_eq!(b(r#"{"dim_tiles": false}"#), 100);
        assert_eq!(b(r#"{"dim_tiles": false, "tile_brightness": 55}"#), 55);
        assert_eq!(b(r#"{"tile_brightness": 0}"#), TILE_BRIGHTNESS_MIN);
    }
}
