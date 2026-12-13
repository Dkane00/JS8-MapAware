//! The screens attached right now, so a window saved on a screen that has
//! since been unplugged can be brought back onto one that is still there.
//!
//! Linux/X11 asks the X server (RandR); Windows asks the system for its
//! monitors. Elsewhere (Wayland, macOS) no list is returned and the saved
//! spot is used as it is; those systems place windows themselves anyway.

/// One screen, in physical pixels on the whole desktop.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Screen {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub primary: bool,
}

/// The attached screens, or an empty list if they can't be read here.
pub fn list() -> Vec<Screen> {
    imp::list()
}

/// Where to open a window saved at top-left (`x`, `y`) with inside size
/// (`w`, `h`), all in physical pixels. If enough of its top strip (where
/// the title bar is) is on an attached screen, it opens where it was.
/// Otherwise it is centered on the main screen, shrunk to fit if needed.
/// Returns (x, y, w, h); with no screen list the saved spot is kept.
pub fn place(x: f32, y: f32, w: f32, h: f32, screens: &[Screen]) -> (f32, f32, f32, f32) {
    if screens.is_empty() {
        return (x, y, w, h);
    }
    // The top strip: the title bar and a bit below it.
    let (sx0, sy0, sx1, sy1) = (x, y, x + w, y + 60.0);
    let shown: f32 = screens
        .iter()
        .map(|s| {
            let ox = (sx1.min(s.x + s.w) - sx0.max(s.x)).max(0.0);
            let oy = (sy1.min(s.y + s.h) - sy0.max(s.y)).max(0.0);
            ox * oy
        })
        .sum();
    // At least 120 px of the strip's width (all of it on a narrow window).
    if shown >= 60.0 * w.min(120.0) {
        return (x, y, w, h);
    }
    let s = screens.iter().find(|s| s.primary).unwrap_or(&screens[0]);
    let w = w.min(s.w * 0.9);
    let h = h.min(s.h * 0.85);
    (s.x + (s.w - w) / 2.0, s.y + (s.h - h) / 2.0, w, h)
}

#[cfg(all(unix, not(target_os = "macos")))]
mod imp {
    use super::Screen;
    use x11rb::connection::Connection;
    use x11rb::protocol::randr::ConnectionExt;

    pub fn list() -> Vec<Screen> {
        // No X server (Wayland without XWayland, a console): no list.
        let Ok((conn, n)) = x11rb::connect(None) else { return Vec::new() };
        let root = conn.setup().roots[n].root;
        let Ok(reply) = conn.randr_get_monitors(root, true).map(|c| c.reply()) else { return Vec::new() };
        let Ok(m) = reply else { return Vec::new() };
        m.monitors
            .iter()
            .filter(|m| m.width > 0 && m.height > 0)
            .map(|m| Screen { x: m.x as f32, y: m.y as f32, w: m.width as f32, h: m.height as f32, primary: m.primary })
            .collect()
    }
}

#[cfg(windows)]
mod imp {
    use super::Screen;
    use windows_sys::Win32::Foundation::{BOOL, LPARAM, RECT};
    use windows_sys::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO};

    const MONITORINFOF_PRIMARY: u32 = 1;

    unsafe extern "system" fn add(mon: HMONITOR, _dc: HDC, _r: *mut RECT, data: LPARAM) -> BOOL {
        let out = unsafe { &mut *(data as *mut Vec<Screen>) };
        let mut info: MONITORINFO = unsafe { std::mem::zeroed() };
        info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if unsafe { GetMonitorInfoW(mon, &mut info) } != 0 {
            // The work area: the screen minus the taskbar.
            let r = info.rcWork;
            out.push(Screen {
                x: r.left as f32,
                y: r.top as f32,
                w: (r.right - r.left) as f32,
                h: (r.bottom - r.top) as f32,
                primary: info.dwFlags & MONITORINFOF_PRIMARY != 0,
            });
        }
        1
    }

    pub fn list() -> Vec<Screen> {
        let mut out: Vec<Screen> = Vec::new();
        unsafe {
            EnumDisplayMonitors(std::ptr::null_mut(), std::ptr::null(), Some(add), &mut out as *mut Vec<Screen> as LPARAM);
        }
        out
    }
}

#[cfg(not(any(windows, all(unix, not(target_os = "macos")))))]
mod imp {
    pub fn list() -> Vec<super::Screen> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn two() -> Vec<Screen> {
        vec![
            Screen { x: 0.0, y: 0.0, w: 1920.0, h: 1080.0, primary: true },
            Screen { x: 1920.0, y: 0.0, w: 1920.0, h: 1080.0, primary: false },
        ]
    }

    #[test]
    fn keeps_a_spot_on_either_screen() {
        assert_eq!(place(300.0, 200.0, 1000.0, 700.0, &two()), (300.0, 200.0, 1000.0, 700.0));
        assert_eq!(place(2200.0, 100.0, 1000.0, 700.0, &two()), (2200.0, 100.0, 1000.0, 700.0));
        // Hanging off the right edge, but the title bar's left end shows.
        assert_eq!(place(3700.0, 100.0, 1000.0, 700.0, &two()), (3700.0, 100.0, 1000.0, 700.0));
    }

    #[test]
    fn moves_off_screen_window_to_the_main_screen() {
        // Was on the right-hand screen, which is now unplugged.
        let one = &two()[..1];
        assert_eq!(place(2200.0, 100.0, 1000.0, 700.0, one), (460.0, 190.0, 1000.0, 700.0));
        // Title bar above the top of every screen.
        assert_eq!(place(300.0, -500.0, 1000.0, 700.0, &two()), (460.0, 190.0, 1000.0, 700.0));
    }

    #[test]
    fn shrinks_a_window_too_big_for_the_main_screen() {
        let small = [Screen { x: 0.0, y: 0.0, w: 1280.0, h: 720.0, primary: true }];
        let (x, y, w, h) = place(5000.0, 0.0, 2500.0, 1400.0, &small);
        assert_eq!((w, h), (1152.0, 612.0));
        assert_eq!((x, y), (64.0, 54.0));
    }

    #[test]
    fn no_screen_list_keeps_the_saved_spot() {
        assert_eq!(place(9000.0, 9000.0, 800.0, 600.0, &[]), (9000.0, 9000.0, 800.0, 600.0));
    }
}
