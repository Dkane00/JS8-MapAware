//! Settings ▸ Update: the once-a-day check for a new version, the offer to
//! update, and doing it.

use super::{MapApp, open_folder, utc};
use crate::update::{self, Release};
use eframe::egui::{self, Color32, RichText};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The check at start waits this long, for the map to be up first.
const START_DELAY: Duration = Duration::from_secs(4);
/// And is made at most this often.
const CHECK_EVERY_MS: i64 = 20 * 3600 * 1000;

/// What a background job has to tell.
enum News {
    Progress(String),
    /// `quiet`: the check made at start.
    Checked { quiet: bool, result: Result<Release, String> },
    /// The new program is in place at this path.
    Installed(Result<PathBuf, String>),
}

#[derive(Default)]
pub(super) struct UpdateUi {
    news: Arc<Mutex<Vec<News>>>,
    /// The start-up check is still to come, once this time is reached.
    start_at: Option<Instant>,
    checking: bool,
    installing: bool,
    /// A newer version to offer.
    offer: Option<Release>,
    status: String,
    failed: bool,
}

impl UpdateUi {
    pub(super) fn at_start() -> UpdateUi {
        update::clean_up();
        UpdateUi { start_at: Some(Instant::now() + START_DELAY), ..Default::default() }
    }
}

impl MapApp {
    pub(super) fn update_logic(&mut self, ctx: &egui::Context) {
        if let Some(at) = self.up.start_at {
            let wait = at.saturating_duration_since(Instant::now());
            if wait.is_zero() {
                self.up.start_at = None;
                let due = crate::model::now_ms() - self.s.last_update_check >= CHECK_EVERY_MS;
                if self.s.check_updates && due {
                    self.check_for_updates(true);
                }
            } else {
                ctx.request_repaint_after(wait);
            }
        }
        let news = std::mem::take(&mut *self.up.news.lock().unwrap());
        for n in news {
            match n {
                News::Progress(text) => self.up.status = text,
                News::Checked { quiet, result } => self.check_done(quiet, result),
                News::Installed(Ok(exe)) => {
                    *update::RESTART.lock().unwrap() = Some(exe);
                    // Close (saving the settings); main starts the new program.
                    ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Close);
                }
                News::Installed(Err(e)) => {
                    self.up.installing = false;
                    self.up.failed = true;
                    self.up.status = format!("Couldn't update; nothing was changed: {e}");
                }
            }
        }
    }

    fn check_for_updates(&mut self, quiet: bool) {
        if self.up.checking || self.up.installing {
            return;
        }
        self.up.checking = true;
        self.up.failed = false;
        self.up.status = if quiet { String::new() } else { "Checking…".into() };
        let (news, ctx) = (self.up.news.clone(), self.repaint_ctx.clone());
        std::thread::spawn(move || {
            let result = update::fetch_latest();
            news.lock().unwrap().push(News::Checked { quiet, result });
            ctx.request_repaint();
        });
    }

    fn check_done(&mut self, quiet: bool, result: Result<Release, String>) {
        self.up.checking = false;
        let release = match result {
            Ok(r) => r,
            Err(e) => {
                eprintln!("Update check failed: {e}");
                if !quiet {
                    self.up.failed = true;
                    self.up.status = format!("Couldn't reach GitHub: {e}");
                }
                return;
            }
        };
        self.s.last_update_check = crate::model::now_ms();
        self.s.save();
        self.up.status.clear();
        if !update::is_newer(&release.version, update::CURRENT) {
            self.up.offer = None;
            self.up.status = "You have the latest version.".into();
        } else if !(quiet && self.s.skipped_version == release.version) {
            self.up.offer = Some(release);
            self.win_update = true;
        }
    }

    fn install_update(&mut self, release: Release, exe: &Path) {
        self.up.installing = true;
        self.up.failed = false;
        self.up.status = "Downloading…".into();
        let (news, ctx, exe) = (self.up.news.clone(), self.repaint_ctx.clone(), exe.to_path_buf());
        std::thread::spawn(move || {
            let tell = |n| {
                news.lock().unwrap().push(n);
                ctx.request_repaint();
            };
            let result = update::install(&release, &exe, &mut |text| tell(News::Progress(text)));
            tell(News::Installed(result.map(|()| exe.clone())));
        });
    }

    pub(super) fn update_section(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new(format!("JS8-MapAware {}", update::CURRENT)).strong().size(16.0));
        let last = match self.s.last_update_check {
            0 => "never".to_string(),
            t => utc(t),
        };
        ui.label(RichText::new(format!("Last checked: {last}")).weak());
        ui.add_space(4.0);

        if let Some(r) = self.up.offer.clone() {
            ui.separator();
            ui.label(RichText::new(format!("JS8-MapAware {} is available.", r.version)).strong());
            if !r.notes.is_empty() {
                egui::CollapsingHeader::new("What's new").id_salt("update_notes").show(ui, |ui| {
                    egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| ui.label(&r.notes));
                });
            }
            let exe = update::self_update_target().filter(|_| r.asset.is_some());
            ui.label(if exe.is_some() {
                "MapAware restarts when the update is done. Your settings and data are kept."
            } else {
                "This copy can't update itself. Get the new version from the download page."
            });
            ui.add_enabled_ui(!self.up.installing, |ui| {
                ui.horizontal(|ui| {
                    if let Some(exe) = &exe {
                        if ui.button("Update Now").clicked() {
                            self.install_update(r.clone(), exe);
                        }
                    } else if ui.button("Open Download Page").clicked() {
                        open_folder(Path::new(&r.url));
                    }
                    if ui.button("Skip This Version").on_hover_text("Don't offer this one again at start").clicked() {
                        self.s.skipped_version = r.version.clone();
                        self.s.save();
                        self.up.offer = None;
                        self.up.failed = false;
                        self.up.status = format!("Version {} skipped. Check for Updates still offers it.", r.version);
                    }
                    if ui.button("Later").clicked() {
                        self.up.offer = None;
                        self.win_update = false;
                    }
                });
            });
        }
        if !self.up.status.is_empty() {
            let text = RichText::new(&self.up.status);
            ui.label(if self.up.failed { text.color(Color32::from_rgb(0xe8, 0x40, 0x60)) } else { text });
        }
        ui.separator();
        if ui.add_enabled(!self.up.checking && !self.up.installing, egui::Button::new("Check for Updates")).clicked() {
            self.check_for_updates(false);
        }
        ui.checkbox(&mut self.s.check_updates, "Check for updates at startup")
            .on_hover_text("Once a day, ask GitHub whether a new version is out");
    }
}
