//! The map window: Spotter-style station map drawn natively with egui.

use crate::basemap::{BBox, BaseMap};
use crate::client::Client;
use crate::geo;
use crate::grid;
use crate::licence::{self, Licences, UpdateState};
use crate::model::{Model, now_ms};
use crate::stations::{self, Kind, Loc, StationView};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Key, Mesh, Pos2, Rect, RichText, Sense, Shape, Stroke, Vec2,
};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const MIN_ZOOM: f64 = 1.0;
const MAX_ZOOM: f64 = 14.0;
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
    pub theme: ThemeChoice,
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
            theme: ThemeChoice::Auto,
        }
    }
}

fn settings_path() -> PathBuf {
    dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join("JS8-MapAware").join("settings.json")
}

impl Settings {
    fn load() -> Option<Settings> {
        let text = std::fs::read_to_string(settings_path()).ok()?;
        serde_json::from_str(&text).ok()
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

/// Map colours for one theme.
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

/// Spotter's station colours (js8map_theme.py COLORS).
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
}

impl MapApp {
    pub fn new(cc: &eframe::CreationContext<'_>, model: Arc<Mutex<Model>>, host: String, port: u16, dump: Option<PathBuf>) -> MapApp {
        let ctx = cc.egui_ctx.clone();
        let client = Client::start(host, port, model.clone(), Arc::new(move || ctx.request_repaint()), dump);
        let loaded = Settings::load();
        let fit_pending = loaded.is_none();
        MapApp {
            model,
            client,
            base: BaseMap::load(),
            s: loaded.unwrap_or_default(),
            stations: Vec::new(),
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
        }
    }

    fn rebuild_if_needed(&mut self) {
        let m = self.model.lock().unwrap();
        if m.generation == self.built_gen && self.built_window == self.s.window_min && self.built_at.elapsed() < REBUILD_EVERY {
            return;
        }
        let mut list = stations::build(&m, self.s.window_min * 60_000, now_ms());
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
            st.spacing.button_padding = Vec2::new(10.0, 5.0);
            st.spacing.item_spacing = Vec2::new(10.0, 6.0);
            st.spacing.interact_size.y = 30.0;
        }
        ui.horizontal_wrapped(|ui| {
            let (dot, tip) = if self.connected { (Color32::from_rgb(0x26, 0xa8, 0x69), "Connected to JS8Call") } else { (Color32::from_rgb(0xe8, 0x40, 0x60), "Not connected to JS8Call") };
            let (r, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
            ui.painter().circle_filled(r.center(), 7.0, dot);
            ui.interact(r, egui::Id::new("conn_dot"), Sense::hover()).on_hover_text(tip);
            let me = if self.my_call.is_empty() { "—".to_string() } else { format!("{} {}", self.my_call, self.my_grid) };
            ui.label(RichText::new(me).strong().size(18.0).color(MY_COLOR));
            if self.my_dial > 0.0 {
                ui.label(format!("{:.3} MHz", self.my_dial / 1e6));
            }
            ui.separator();

            let count = |f: Filter| self.stations.iter().filter(|p| match f {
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

            let find = ui.add(egui::TextEdit::singleline(&mut self.find).id(egui::Id::new("find")).hint_text("Find call  ( / )").desired_width(150.0));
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
            ui.toggle_value(&mut self.s.labels, "Labels").on_hover_text("Callsign labels (L)");
            ui.toggle_value(&mut self.s.lines, "Lines").on_hover_text("Lines from you to mutual stations");
            egui::ComboBox::from_id_salt("theme")
                .selected_text(match self.s.theme {
                    ThemeChoice::Auto => "Auto",
                    ThemeChoice::Dark => "Dark",
                    ThemeChoice::Light => "Light",
                })
                .width(80.0)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.s.theme, ThemeChoice::Auto, "Auto (system)");
                    ui.selectable_value(&mut self.s.theme, ThemeChoice::Dark, "Dark");
                    ui.selectable_value(&mut self.s.theme, ThemeChoice::Light, "Light");
                })
                .response
                .on_hover_text("Map and window colours (D switches dark/light)");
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

    /// Licence data: what's loaded, and the Download / Update button.
    fn licence_status(&mut self, ui: &mut egui::Ui) {
        let state = self.lic_state.lock().unwrap().clone();
        let start = |me: &mut MapApp, ctx: egui::Context| {
            *me.lic_state.lock().unwrap() = UpdateState::Running("Starting download…".into());
            licence::start_update(me.lic_path.clone(), me.lic_state.clone(), move || ctx.request_repaint());
        };
        match state {
            UpdateState::Running(text) => {
                ui.spinner();
                ui.label(RichText::new(text).small());
                ui.ctx().request_repaint_after(Duration::from_millis(500));
            }
            UpdateState::Failed(e) => {
                ui.label(RichText::new(format!("Licence update failed: {e}")).small().color(Color32::from_rgb(0xe8, 0x40, 0x60)));
                if ui.small_button("Try again").clicked() {
                    start(self, ui.ctx().clone());
                }
            }
            _ => match &self.lic {
                Some(l) => {
                    let i = &l.info;
                    ui.label(RichText::new(format!("Licences: FCC {} · ISED {}", i.fcc_date, i.ised_date)).small()).on_hover_text(format!(
                        "{} US and {} Canadian calls. Used only for stations that never sent a grid.\nThe FCC file is renewed every Sunday.",
                        i.fcc_count, i.ised_count
                    ));
                    if ui.small_button("Update").on_hover_text("Download the latest FCC and ISED licence files (about 200 MB)").clicked() {
                        start(self, ui.ctx().clone());
                    }
                }
                None => {
                    if ui
                        .small_button("Download licence data (≈200 MB)")
                        .on_hover_text("Places US and Canadian stations that never sent a grid at their licence address.\nDownloads the FCC and ISED amateur licence files once; updates only when you ask.")
                        .clicked()
                    {
                        start(self, ui.ctx().clone());
                    }
                }
            },
        }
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
        if response.dragged() || (response.hovered() && ui.input(|i| i.smooth_scroll_delta.y != 0.0)) {
            self.fit_pending = false;
        }
        if response.dragged() {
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

        // ── Names: countries, then towns ──
        let zoom = self.s.zoom as f32;
        let mut taken: Vec<Rect> = Vec::new();
        let free = |taken: &Vec<Rect>, r: Rect| !taken.iter().any(|t| t.intersects(r));
        if zoom < 7.0 {
            let font = FontId::proportional(if zoom < 4.0 { 11.0 } else { 13.0 });
            for l in self.base.countries.iter().filter(|l| l.min_zoom <= zoom + 0.5) {
                let p = tf(l.pos);
                if !rect.contains(p) {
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
        for l in self.base.places.iter().filter(|l| l.min_zoom <= zoom + 1.0) {
            if shown > 250 {
                break;
            }
            let p = tf(l.pos);
            if !rect.contains(p) {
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

        if self.s.lines
            && let Some(me) = me
        {
            for i in &order {
                let p = &self.stations[*i];
                if p.st.kind == Kind::Mutual {
                    let col = kind_color(Kind::Mutual, dark).gamma_multiply(0.45);
                    painter.line_segment([me, pos_of(p)], Stroke::new(1.2, col));
                }
            }
        }

        let find = self.find.trim().to_ascii_uppercase();
        let radius = (3.5 + (zoom - 3.0).max(0.0) * 0.5).min(8.0);
        let mut hits: Vec<(Pos2, String)> = Vec::new();
        // Callsign labels can be clicked too: (label box, dot position, call).
        let mut label_hits: Vec<(Rect, Pos2, String)> = Vec::new();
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
            if p.st.loc.from_station() {
                painter.circle_filled(pos, radius, col);
                painter.circle_stroke(pos, radius, Stroke::new(1.0, Color32::from_black_alpha(160)));
            } else {
                // Placed from a licence address: hollow, like Spotter.
                painter.circle_filled(pos, radius, kind_chip_bg(p.st.kind, dark));
                painter.circle_stroke(pos, radius - 0.5, Stroke::new(2.0, col));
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
                let r = Rect::from_min_size(pos + Vec2::new(radius + 4.0, -g.size().y / 2.0 - 1.0), g.size() + Vec2::new(8.0, 2.0));
                if !free(&taken, r) {
                    continue;
                }
                painter.rect_filled(r, CornerRadius::same(3), kind_chip_bg(p.st.kind, dark).gamma_multiply(0.92));
                painter.rect_stroke(r, CornerRadius::same(3), Stroke::new(1.0, kind_color(p.st.kind, dark)), egui::StrokeKind::Inside);
                painter.galley(r.min + Vec2::new(4.0, 1.0), g, pal.chip_text);
                taken.push(r);
                label_hits.push((r, pos, p.st.call.clone()));
            }
        }

        // Our own station.
        if let Some(m) = me {
            let d = 7.0;
            let pts = vec![m + Vec2::new(0.0, -d), m + Vec2::new(d, 0.0), m + Vec2::new(0.0, d), m + Vec2::new(-d, 0.0)];
            painter.add(Shape::convex_polygon(pts, MY_COLOR, Stroke::new(1.5, Color32::WHITE)));
            if self.s.labels {
                painter.text(m + Vec2::new(10.0, -10.0), Align2::LEFT_BOTTOM, &self.my_call, FontId::proportional(13.0), MY_COLOR);
            }
        }

        // Legend + scale, bottom-left.
        let lg = rect.left_bottom() + Vec2::new(10.0, -10.0);
        let items = [
            (kind_color(Kind::Heard, dark), "I hear"),
            (kind_color(Kind::Mutual, dark), "Mutual"),
        ];
        let mut y = lg.y - 60.0;
        for (col, name) in items {
            painter.circle_filled(Pos2::new(lg.x + 6.0, y), 5.0, col);
            painter.text(Pos2::new(lg.x + 16.0, y), Align2::LEFT_CENTER, name, FontId::proportional(12.0), pal.place_text);
            y += 16.0;
        }
        painter.circle_stroke(Pos2::new(lg.x + 6.0, y), 6.5, Stroke::new(1.5, HB_GOLD));
        painter.text(Pos2::new(lg.x + 16.0, y), Align2::LEFT_CENTER, "Heard via heartbeat", FontId::proportional(12.0), pal.place_text);
        y += 16.0;
        painter.circle_stroke(Pos2::new(lg.x + 6.0, y), 4.5, Stroke::new(2.0, pal.place_text));
        painter.text(Pos2::new(lg.x + 16.0, y), Align2::LEFT_CENTER, "Hollow = licence address (approx.)", FontId::proportional(12.0), pal.place_text);

        // ── Clicks and hover ──
        // A label is drawn over any dot beneath it, so it is checked first.
        let under = |p: Pos2| -> Option<(Pos2, String)> {
            label_hits
                .iter()
                .find(|(r, _, _)| r.expand(1.0).contains(p))
                .map(|(_, pos, c)| (*pos, c.clone()))
                .or_else(|| nearest(&hits, p, radius + 6.0))
        };
        if let Some(hp) = response.hover_pos()
            && let Some((_, call)) = under(hp)
        {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            response.clone().on_hover_text(call);
        }
        if response.clicked()
            && let Some(cp) = response.interact_pointer_pos()
        {
            match under(cp) {
                Some((pos, call)) => self.select(&call, pos),
                None => self.selected = None,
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
                egui::Grid::new("station_grid").num_columns(2).spacing([12.0, 3.0]).show(ui, |ui| {
                    ui.label("Location");
                    let day = |ts: i64| chrono::DateTime::from_timestamp_millis(ts).map(|d| d.format("%Y-%m-%d").to_string()).unwrap_or_default();
                    match st.loc {
                        Loc::Js8Call => ui.label(format!("{} (from JS8Call)", st.grid)),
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
                    ui.label(RichText::new("Recent").small().strong());
                    for (ts, text) in history {
                        ui.label(RichText::new(format!("{}  {}", chrono::DateTime::from_timestamp_millis(ts).map(|t| t.format("%H:%MZ").to_string()).unwrap_or_default(), text)).monospace().small());
                    }
                }
            });
        if !open {
            self.selected = None;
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
        self.apply_theme(ctx);
        self.rebuild_if_needed();
        self.keys(ctx);
        ctx.request_repaint_after(REBUILD_EVERY);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let frame = egui::Frame::side_top_panel(ui.style()).inner_margin(egui::Margin::symmetric(12, 8));
        egui::Panel::top("top").frame(frame).show(ui, |ui| self.top_bar(ui));
        egui::Panel::bottom("bottom").show(ui, |ui| self.bottom_bar(ui));
        egui::CentralPanel::no_frame().show(ui, |ui| self.draw_map(ui));
        let ctx = ui.ctx().clone();
        self.popup(&ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.client.stop();
        self.s.save();
    }
}
