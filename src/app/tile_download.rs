//! Settings ▸ Download Map Tiles: pick a map, an area and zoom levels,
//! and download the tiles into an .mbtiles file in the tile folder.

use super::*;
use crate::tiledl::{self, Download, USGS_MAPS};

/// The download window's state (not saved between runs).
#[derive(Default)]
pub(super) struct DlUi {
    /// [x0, y0, x1, y1] in world units.
    pub area: Option<[f64; 4]>,
    /// The next drag on the map draws the area instead of moving the map.
    pub drawing: bool,
    pub file_name: String,
    pub running: Option<Download>,
    pub result: Option<Result<String, String>>,
    pub confirm_big: bool,
    pub picked: Arc<Mutex<Option<Option<PathBuf>>>>,
    pub picking: bool,
    pub folder_error: String,
}

/// 12345 → "12,345".
fn commas(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn size_text(bytes: u64) -> String {
    if bytes >= 1_000_000_000 { format!("{:.1} GB", bytes as f64 / 1e9) } else { format!("{:.0} MB", (bytes as f64 / 1e6).max(1.0)) }
}

fn duration_text(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    if s >= 3600 {
        format!("{} h {} min", s / 3600, (s % 3600) / 60)
    } else if s >= 60 {
        format!("{} min", s / 60)
    } else {
        format!("{s} s")
    }
}

/// "37.50°N – 38.00°N, 78.00°W – 77.50°W" for an area.
fn area_text(a: [f64; 4]) -> String {
    let (n, w) = geo::from_world(a[0], a[1]);
    let (s, e) = geo::from_world(a[2], a[3]);
    let lat = |v: f64| format!("{:.2}°{}", v.abs(), if v >= 0.0 { "N" } else { "S" });
    let lon = |v: f64| format!("{:.2}°{}", v.abs(), if v >= 0.0 { "E" } else { "W" });
    format!("{} – {},  {} – {}", lat(s), lat(n), lon(w), lon(e))
}

/// A folder of z/x/y tiles (numbered sub-folders and no .mbtiles files):
/// an .mbtiles file saved there would hide those tiles.
fn is_zxy_folder(dir: &std::path::Path) -> bool {
    let Ok(rd) = std::fs::read_dir(dir) else { return false };
    let mut numbered = false;
    for e in rd.flatten() {
        let p = e.path();
        if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("mbtiles")) {
            return false;
        }
        if p.is_dir() && e.file_name().to_str().is_some_and(|n| n.parse::<u8>().is_ok()) {
            numbered = true;
        }
    }
    numbered
}

/// Where downloads go when no folder was chosen yet.
fn default_folder() -> PathBuf {
    dirs::data_dir().unwrap_or_else(|| PathBuf::from(".")).join("JS8-MapAware").join("tiles")
}

impl MapApp {
    pub(super) fn open_tile_download(&mut self) {
        self.win_dl = true;
        if self.dl.area.is_none() && self.map_rect.width() > 10.0 {
            self.dl.area = Some(self.view_area());
        }
    }

    /// The map view as an area to download.
    fn view_area(&self) -> [f64; 4] {
        let (x0, y0) = self.to_world(self.map_rect.min);
        let (x1, y1) = self.to_world(self.map_rect.max);
        [x0.clamp(0.0, 1.0), y0.clamp(0.0, 1.0), x1.clamp(0.0, 1.0), y1.clamp(0.0, 1.0)]
    }

    /// The folder downloads are saved in: the one chosen for downloads, else
    /// the tile folder if it holds .mbtiles files, else a folder of our own.
    fn dl_folder(&self) -> PathBuf {
        if let Some(f) = &self.s.dl_folder {
            return f.clone();
        }
        match (&self.s.tile_folder, &self.tiles) {
            (Some(f), Some(t)) if t.info.what.contains("MBTiles") => f.clone(),
            _ => default_folder(),
        }
    }

    fn dl_template(&self) -> String {
        if self.s.dl_custom { self.s.dl_url.trim().to_string() } else { USGS_MAPS[self.s.dl_usgs_map.min(USGS_MAPS.len() - 1)].url.to_string() }
    }

    fn dl_max_zoom(&self) -> u8 {
        if self.s.dl_custom { tiledl::OTHER_MAX_ZOOM } else { tiledl::USGS_MAX_ZOOM }
    }

    fn default_file_name(&self) -> String {
        let date = chrono::Local::now().format("%Y-%m-%d");
        if self.s.dl_custom {
            format!("tiles-{date}.mbtiles")
        } else {
            format!("{}-{date}.mbtiles", USGS_MAPS[self.s.dl_usgs_map.min(USGS_MAPS.len() - 1)].short)
        }
    }

    /// Mouse handling on the map while drawing the area. Returns true when
    /// the map should not pan or take clicks this frame.
    pub(super) fn dl_draw_input(&mut self, ui: &egui::Ui, response: &egui::Response) -> bool {
        if !(self.win_dl && self.dl.drawing) {
            return false;
        }
        if ui.input(|i| i.key_pressed(Key::Escape)) {
            self.dl.drawing = false;
            return true;
        }
        if response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
        }
        if response.dragged()
            && let (Some(from), Some(now)) = (ui.input(|i| i.pointer.press_origin()), response.interact_pointer_pos())
        {
            let (ax, ay) = self.to_world(from);
            let (bx, by) = self.to_world(now);
            let c = |v: f64| v.clamp(0.0, 1.0);
            self.dl.area = Some([c(ax.min(bx)), c(ay.min(by)), c(ax.max(bx)), c(ay.max(by))]);
        }
        if response.drag_stopped() {
            self.dl.drawing = false;
        }
        true
    }

    /// Outline the area on the map while the download window is open.
    pub(super) fn dl_draw_area(&self, painter: &egui::Painter) {
        if !self.win_dl {
            return;
        }
        let Some(a) = self.dl.area else { return };
        let r = Rect::from_min_max(self.to_screen(a[0], a[1]), self.to_screen(a[2], a[3]));
        let col = Color32::from_rgb(0xff, 0xb0, 0x20);
        painter.rect_filled(r, CornerRadius::ZERO, col.gamma_multiply(0.10));
        painter.rect_stroke(r, CornerRadius::ZERO, Stroke::new(2.0, col), egui::StrokeKind::Middle);
    }

    fn dl_pick_folder(&mut self, ctx: egui::Context) {
        self.dl.picking = true;
        let start = self.dl_folder();
        let out = self.dl.picked.clone();
        std::thread::spawn(move || {
            let _ = std::fs::create_dir_all(&start);
            let r = rfd::FileDialog::new().set_title("Folder to save downloaded map tiles in").set_directory(start).pick_folder();
            *out.lock().unwrap() = Some(r);
            ctx.request_repaint();
        });
    }

    /// Each frame: take in a chosen folder, and use the tiles when a
    /// download ends.
    pub(super) fn dl_logic(&mut self, ctx: &egui::Context) {
        if let Some(r) = self.dl.picked.lock().unwrap().take() {
            self.dl.picking = false;
            if let Some(dir) = r {
                if is_zxy_folder(&dir) {
                    self.dl.folder_error =
                        format!("{} holds z/x/y tile folders. A tile file saved there would hide them: choose another folder.", home_short(&dir));
                } else {
                    self.dl.folder_error.clear();
                    self.s.dl_folder = Some(dir);
                    self.s.save();
                }
            }
        }
        let Some(d) = &self.dl.running else { return };
        if !d.finished() {
            return;
        }
        let d = self.dl.running.take().unwrap();
        let p = d.progress.lock().unwrap().clone();
        let folder = d.job.file.parent().map(|p| p.to_path_buf()).unwrap_or_default();
        // Show what was saved, even after a stop.
        if p.saved > 0 || p.had > 0 {
            match TileLayer::open(&folder, ctx) {
                Ok(t) => {
                    self.tiles = Some(t);
                    self.tile_error.clear();
                    self.s.tile_folder = Some(folder);
                    self.s.use_tiles = true;
                    self.s.save();
                }
                Err(e) => self.tile_error = e,
            }
        }
        let r = p.finished.clone().unwrap_or(Ok(String::new()));
        self.model.lock().unwrap().status = match &r {
            Ok(m) => format!("Map tiles downloaded: {m}"),
            Err(e) => format!("Map tile download: {e}"),
        };
        self.dl.result = Some(r);
    }

    pub(super) fn tile_download_section(&mut self, ui: &mut egui::Ui) {
        let running = self.dl.running.is_some();
        ui.add_enabled_ui(!running, |ui| self.dl_settings(ui));
        ui.add_space(6.0);
        if let Some(d) = &self.dl.running {
            let p = d.progress.lock().unwrap().clone();
            let frac = if p.total > 0 { p.done as f32 / p.total as f32 } else { 0.0 };
            ui.add(egui::ProgressBar::new(frac).text(format!("{} of {} tiles", commas(p.done), commas(p.total))));
            let mut line = format!("{} saved ({})", commas(p.saved), size_text(p.bytes));
            if p.had > 0 {
                line += &format!(", {} already there", commas(p.had));
            }
            if p.none > 0 {
                line += &format!(", {} with no map", commas(p.none));
            }
            if p.failed > 0 {
                line += &format!(", {} failed", commas(p.failed));
            }
            if let Some(t) = p.started {
                let secs = t.elapsed().as_secs_f64();
                if p.done > 20 && secs > 3.0 {
                    let left = (p.total - p.done) as f64 * secs / p.done as f64;
                    line += &format!(" · about {} left", duration_text(left));
                }
            }
            ui.label(RichText::new(line).small());
            if p.failed > 0 && !p.last_error.is_empty() {
                ui.label(RichText::new(format!("Last problem: {}", p.last_error)).small().weak());
            }
            if ui.button("Stop").on_hover_text("Tiles saved so far are kept; download again to carry on").clicked() {
                d.cancel();
            }
        } else if let Some(r) = &self.dl.result {
            match r {
                Ok(m) => ui.label(RichText::new(format!("Done: {m}. The map now uses this tile folder.")).small().color(Color32::from_rgb(0x40, 0xb0, 0x60))),
                Err(e) => ui.label(RichText::new(e).small().color(Color32::from_rgb(0xe8, 0x40, 0x60))),
            };
        }
    }

    fn dl_settings(&mut self, ui: &mut egui::Ui) {
        Self::heading(ui, "Map");
        let before = (self.s.dl_custom, self.s.dl_usgs_map);
        ui.radio_value(&mut self.s.dl_custom, false, "USGS National Map (United States, public domain)");
        ui.add_enabled_ui(!self.s.dl_custom, |ui| {
            ui.horizontal(|ui| {
                ui.add_space(24.0);
                egui::ComboBox::from_id_salt("usgs_map").width(260.0).selected_text(USGS_MAPS[self.s.dl_usgs_map.min(USGS_MAPS.len() - 1)].label).show_ui(ui, |ui| {
                    for (i, m) in USGS_MAPS.iter().enumerate() {
                        ui.selectable_value(&mut self.s.dl_usgs_map, i, m.label);
                    }
                });
            });
        });
        ui.radio_value(&mut self.s.dl_custom, true, "Another tile server");
        let mut url_error = String::new();
        if self.s.dl_custom {
            ui.add(egui::TextEdit::singleline(&mut self.s.dl_url).desired_width(f32::INFINITY).hint_text("https://server/tiles/{z}/{x}/{y}.png"));
            ui.label(
                RichText::new("Put {z}, {x} and {y} where the zoom, column and row go ({-y} if the server counts rows from the bottom). Only use a server whose terms allow downloading tiles.")
                    .small()
                    .weak(),
            );
            if !self.s.dl_url.trim().is_empty()
                && let Err(e) = tiledl::check_template(&self.s.dl_url)
            {
                url_error = e;
                ui.label(RichText::new(&url_error).small().color(Color32::from_rgb(0xe8, 0x40, 0x60)));
            }
        }
        if (self.s.dl_custom, self.s.dl_usgs_map) != before {
            // A new map gets its own file name (unless the user typed one).
            self.dl.file_name.clear();
        }
        if self.dl.file_name.is_empty() {
            self.dl.file_name = self.default_file_name();
        }

        Self::heading(ui, "Area");
        ui.horizontal(|ui| {
            if ui.button("Use the map view").on_hover_text("The part of the map on screen now").clicked() {
                self.dl.area = Some(self.view_area());
                self.dl.drawing = false;
            }
            let draw = if self.dl.drawing { "Drag on the map…" } else { "Draw a box on the map" };
            if ui.selectable_label(self.dl.drawing, draw).on_hover_text("Then drag on the map to draw the area (Esc cancels)").clicked() {
                self.dl.drawing = !self.dl.drawing;
            }
        });
        ui.label(RichText::new(match self.dl.area {
            Some(a) => format!("{}  (orange box on the map)", area_text(a)),
            None => "No area chosen yet".into(),
        }).small());

        Self::heading(ui, "Zoom levels");
        let top = self.dl_max_zoom();
        self.s.dl_max_z = self.s.dl_max_z.min(top);
        self.s.dl_min_z = self.s.dl_min_z.min(self.s.dl_max_z);
        ui.horizontal(|ui| {
            ui.label("From");
            let hi = self.s.dl_max_z;
            ui.add(egui::DragValue::new(&mut self.s.dl_min_z).range(0..=hi));
            ui.label("to");
            let lo = self.s.dl_min_z;
            ui.add(egui::DragValue::new(&mut self.s.dl_max_z).range(lo..=top));
            ui.label(RichText::new(format!("(highest {top})")).small().weak());
        });
        ui.label(
            RichText::new(format!(
                "The map is at zoom {:.0} now. Each level up shows more detail and needs about 4 times as many tiles.",
                self.s.zoom
            ))
            .small()
            .weak(),
        );
        let count = self.dl.area.map(|a| tiledl::count_tiles(a, self.s.dl_min_z, self.s.dl_max_z)).unwrap_or(0);
        let too_many = count > tiledl::MAX_TILES;
        let big = count > tiledl::WARN_TILES;
        if self.dl.area.is_some() {
            let text = format!("{} tiles, about {}", commas(count), size_text(count * tiledl::AVG_TILE_BYTES));
            let col = if too_many {
                Color32::from_rgb(0xe8, 0x40, 0x60)
            } else if big {
                Color32::from_rgb(0xe0, 0x90, 0x20)
            } else {
                ui.visuals().text_color()
            };
            ui.label(RichText::new(text).strong().color(col));
            if too_many {
                ui.label(RichText::new(format!("That's over the {} tile limit: choose a smaller area or fewer zoom levels.", commas(tiledl::MAX_TILES))).small());
            }
        }

        Self::heading(ui, "Save to");
        let folder = self.dl_folder();
        ui.horizontal(|ui| {
            ui.label(RichText::new(home_short(&folder)).small());
            let choose = if self.dl.picking { "Choosing…" } else { "Choose folder…" };
            if ui.add_enabled(!self.dl.picking, egui::Button::new(choose)).clicked() {
                self.dl_pick_folder(ui.ctx().clone());
            }
        });
        if !self.dl.folder_error.is_empty() {
            ui.label(RichText::new(&self.dl.folder_error).small().color(Color32::from_rgb(0xe8, 0x40, 0x60)));
        }
        ui.horizontal(|ui| {
            ui.label("File name");
            ui.add(egui::TextEdit::singleline(&mut self.dl.file_name).desired_width(260.0));
        });
        let exists = folder.join(self.dl_file_name()).exists();
        ui.label(
            RichText::new(if exists {
                "This file already exists: new tiles are added to it, and tiles it already has are skipped."
            } else {
                "Tiles already in the file are skipped, so the same file can take more areas or zoom levels later."
            })
            .small()
            .weak(),
        );

        ui.add_space(6.0);
        if big && !too_many {
            ui.checkbox(&mut self.dl.confirm_big, format!("Yes, download {} tiles", commas(count)));
        }
        let ok = self.dl.area.is_some()
            && count > 0
            && !too_many
            && (!big || self.dl.confirm_big)
            && url_error.is_empty()
            && !(self.s.dl_custom && self.s.dl_url.trim().is_empty());
        if ui.add_enabled(ok, egui::Button::new("Download")).clicked() {
            self.start_tile_download(ui.ctx().clone());
        }
    }

    /// The file name typed, ending in .mbtiles.
    fn dl_file_name(&self) -> String {
        let n = self.dl.file_name.trim().replace(['/', '\\'], "-");
        let n = if n.is_empty() { self.default_file_name() } else { n };
        if n.to_ascii_lowercase().ends_with(".mbtiles") { n } else { format!("{n}.mbtiles") }
    }

    fn start_tile_download(&mut self, ctx: egui::Context) {
        let Some(area) = self.dl.area else { return };
        let (name, credit) = if self.s.dl_custom {
            ("Downloaded tiles".to_string(), String::new())
        } else {
            let m = &USGS_MAPS[self.s.dl_usgs_map.min(USGS_MAPS.len() - 1)];
            (format!("USGS {}", m.label), m.credit.to_string())
        };
        let job = tiledl::Job {
            template: self.dl_template(),
            area,
            min_z: self.s.dl_min_z,
            max_z: self.s.dl_max_z,
            file: self.dl_folder().join(self.dl_file_name()),
            name,
            credit,
        };
        self.dl.drawing = false;
        self.dl.result = None;
        self.dl.confirm_big = false;
        self.s.save();
        self.dl.running = Some(tiledl::start(job, move || ctx.request_repaint()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_and_areas_read_well() {
        assert_eq!(commas(1234567), "1,234,567");
        assert_eq!(commas(999), "999");
        let (x0, y0) = geo::to_world(38.0, -78.0);
        let (x1, y1) = geo::to_world(37.5, -77.5);
        assert_eq!(area_text([x0, y0, x1, y1]), "37.50°N – 38.00°N,  78.00°W – 77.50°W");
    }
}
