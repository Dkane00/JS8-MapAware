//! Pop-out windows (message log, forms, station info, Settings): each is a
//! desktop window of its own, so it can be moved off the map window and
//! onto another screen. They are drawn apart from the map window (egui's
//! "deferred" windows), so moving the map stays quick with several open.

use super::MapApp;
use eframe::egui::{self, Pos2, Vec2, ViewportBuilder, ViewportCommand, ViewportId};
use std::collections::HashMap;
use std::time::Duration;

/// Space between a pop-out's edge and what is in it.
const MARGIN: f32 = 12.0;

#[derive(Clone, Copy)]
pub(super) enum PopSize {
    /// As big as what is in it: at least this wide and high inside.
    Fit { width: f32, min_height: f32 },
    /// The user sizes it; this is the size it first opens at.
    Free(Vec2),
}

#[derive(Default)]
struct Pop {
    /// It was on screen last frame / has been drawn this frame.
    open: bool,
    shown: bool,
    /// Where it was opened, and its size, as asked of the window manager.
    /// The spot must not change while it is open: a new one moves the window.
    at: Option<Pos2>,
    size: Vec2,
    /// Where the user has it now, to open it there again.
    last_at: Option<Pos2>,
    last_size: Option<Vec2>,
    title: String,
    /// The user closed it; the map window has yet to take note.
    closed: bool,
}

#[derive(Default)]
pub(super) struct PopOuts {
    pops: HashMap<&'static str, Pop>,
    /// Frames left in which to look for new windows to tie to the map window.
    tie_tries: u8,
}

impl PopOuts {
    /// After all pop-outs of a frame: the ones not drawn have closed.
    /// The open ones are redrawn along with the map, except while the mouse is
    /// busy there (then just after), unless `always` (one shows the map area).
    pub(super) fn end_frame(&mut self, ctx: &egui::Context, frame: &eframe::Frame, always: bool) {
        for p in self.pops.values_mut() {
            p.open = p.shown;
            p.shown = false;
        }
        let busy = ctx.input(|i| i.pointer.is_moving() || i.pointer.any_down() || i.smooth_scroll_delta() != Vec2::ZERO);
        if busy && !always {
            ctx.request_repaint_after(Duration::from_millis(150));
        } else {
            self.redraw(ctx);
        }
        if self.tie_tries > 0 {
            self.tie_tries -= 1;
            let open = self.pops.values().filter(|p| p.open).count();
            if crate::owner::tie_to_main(frame) >= open {
                self.tie_tries = 0;
            } else {
                // Not on the desktop yet: look again shortly.
                ctx.request_repaint_after(Duration::from_millis(50));
            }
        }
    }

    fn redraw(&self, ctx: &egui::Context) {
        for id in self.pops.iter().filter(|(_, p)| p.open).map(|(id, _)| id) {
            ctx.request_repaint_of(ViewportId::from_hash_of(id));
        }
    }
}

impl MapApp {
    /// Keep one pop-out window open; `body` draws what is in it. `near` is where it first opens, as a spot in
    /// the map window; after that it opens where the user last had it, unless
    /// `always_near`. Returns false when the user closed it.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn pop_out(
        &mut self,
        ctx: &egui::Context,
        id: &'static str,
        title: &str,
        near: Pos2,
        always_near: bool,
        size: PopSize,
        body: fn(&mut MapApp, &mut egui::Ui),
    ) -> bool {
        let main = ctx.input(|i| i.viewport().clone());
        let mut p = self.pop_outs.pops.remove(id).unwrap_or_default();
        if std::mem::take(&mut p.closed) {
            p.open = false;
            self.pop_outs.pops.insert(id, p);
            return false;
        }
        if !p.open {
            p.size = match size {
                PopSize::Fit { width, min_height } => Vec2::new(width + 2.0 * MARGIN, p.size.y.max(min_height)),
                PopSize::Free(s) => p.last_size.unwrap_or(s),
            };
            p.at = p.last_at.filter(|_| !always_near).or(main.inner_rect.map(|r| r.min + near.to_vec2()));
            if let Some(at) = p.at {
                // Screens are listed in pixels.
                let k = ctx.pixels_per_point();
                let (x, y, w, h) = crate::screens::place(at.x * k, at.y * k, p.size.x * k, p.size.y * k, &crate::screens::list());
                p.at = Some(Pos2::new(x / k, y / k));
                p.size = Vec2::new(w / k, h / k);
            }
            self.pop_outs.tie_tries = 40;
        }
        if p.title != title {
            // Showing something else: fit the width afresh.
            p.title = title.to_string();
            if let PopSize::Fit { width, .. } = size {
                p.size.x = width + 2.0 * MARGIN;
            }
        }

        let mut b = ViewportBuilder::default()
            .with_title(title)
            .with_app_id("js8-mapaware")
            .with_inner_size(p.size)
            .with_minimize_button(false);
        b = match size {
            PopSize::Fit { .. } => b.with_resizable(false).with_maximize_button(false),
            PopSize::Free(_) => b.with_resizable(true).with_min_inner_size([360.0, 200.0]),
        };
        if let Some(at) = p.at {
            b = b.with_position(at);
        }
        // Some screens report no usable size.
        let max_height = main.monitor_size.filter(|m| m.y > 400.0).map_or(900.0, |m| m.y * 0.85);

        p.shown = true;
        self.pop_outs.pops.insert(id, p);
        let shared = self.shared.clone();
        ctx.show_viewport_deferred(ViewportId::from_hash_of(id), b, move |ui, _class| {
            if let Some(app) = shared.upgrade()
                && let Ok(mut app) = app.try_lock()
            {
                app.draw_pop_out(ui, id, size, max_height, body);
            }
        });
        true
    }

    /// Draw a pop-out in its own window.
    fn draw_pop_out(&mut self, ui: &mut egui::Ui, id: &'static str, size: PopSize, max_height: f32, body: fn(&mut MapApp, &mut egui::Ui)) {
        let ctx = ui.ctx().clone();
        let Some(p) = self.pop_outs.pops.get_mut(id) else { return };
        let v = ctx.input(|i| i.viewport().clone());
        if v.close_requested() {
            p.closed = true;
            ctx.request_repaint_of(ViewportId::ROOT);
        }
        if v.maximized != Some(true) && v.minimized != Some(true) {
            p.last_at = v.outer_rect.map(|r| r.min).or(p.last_at);
            p.last_size = v.inner_rect.map(|r| r.size()).or(p.last_size);
        }
        let inner = p.size.x - 2.0 * MARGIN;
        // The map's shortcut keys work from the pop-outs too.
        self.keys(&ctx);
        if self.focus_find {
            ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Focus);
        }
        let frame = egui::Frame::central_panel(ui.style()).inner_margin(MARGIN);
        egui::CentralPanel::default().frame(frame).show(ui, |ui| match size {
            PopSize::Free(_) => body(self, ui),
            PopSize::Fit { width, min_height } => {
                let out = egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    ui.set_width(inner);
                    body(self, ui);
                });
                let c = out.content_size;
                let want = Vec2::new(c.x.max(width).ceil() + 2.0 * MARGIN, (c.y.ceil() + 2.0 * MARGIN).clamp(min_height, max_height.max(min_height)));
                if let Some(p) = self.pop_outs.pops.get_mut(id)
                    && want != p.size
                {
                    p.size = want;
                    ctx.request_repaint_of(ViewportId::ROOT);
                }
            }
        });
        // A click or key here can change the map and the other pop-outs.
        let used = ctx.input(|i| {
            i.pointer.any_down() || i.pointer.any_released() || i.events.iter().any(|e| matches!(e, egui::Event::Key { .. } | egui::Event::Text(_) | egui::Event::Paste(_)))
        });
        if used {
            ctx.request_repaint_of(ViewportId::ROOT);
        }
    }
}
