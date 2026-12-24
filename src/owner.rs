//! Ties the pop-out windows to the map window, so that they stay above it
//! (a click on the map doesn't hide them) and are minimized with it. egui
//! has no setting for this, so the window system is asked directly.
//!
//! Linux/X11 and Windows. Elsewhere (Wayland, macOS) nothing is done and
//! the pop-outs are ordinary separate windows.

/// Tie all of this program's other windows to the map window. Returns how
/// many are tied; where that can't be done, `usize::MAX` (don't try again).
pub fn tie_to_main(frame: &eframe::Frame) -> usize {
    use raw_window_handle::HasWindowHandle;
    match frame.window_handle() {
        Ok(h) => imp::tie(h.as_raw()).unwrap_or(usize::MAX),
        Err(_) => usize::MAX,
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod imp {
    use raw_window_handle::RawWindowHandle;
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt, PropMode, Window};
    use x11rb::wrapper::ConnectionExt as _;

    pub fn tie(main: RawWindowHandle) -> Option<usize> {
        let main: Window = match main {
            RawWindowHandle::Xlib(h) => h.window as Window,
            RawWindowHandle::Xcb(h) => h.window.get(),
            _ => return None,
        };
        let (conn, n) = x11rb::connect(None).ok()?;
        let root = conn.setup().roots[n].root;
        let atom = |name: &str| Some(conn.intern_atom(false, name.as_bytes()).ok()?.reply().ok()?.atom);
        let numbers = |w: Window, prop: u32, kind: AtomEnum| -> Vec<u32> {
            conn.get_property(false, w, prop, kind, 0, 4096)
                .ok()
                .and_then(|c| c.reply().ok())
                .and_then(|r| r.value32().map(|v| v.collect()))
                .unwrap_or_default()
        };
        let pid_atom = atom("_NET_WM_PID")?;
        let list = atom("_NET_CLIENT_LIST")?;
        let me = std::process::id();
        let mut tied = 0;
        for w in numbers(root, list, AtomEnum::WINDOW) {
            if w == main || numbers(w, pid_atom, AtomEnum::CARDINAL).first() != Some(&me) {
                continue;
            }
            let prop = u32::from(AtomEnum::WM_TRANSIENT_FOR);
            if numbers(w, prop, AtomEnum::WINDOW).first() != Some(&main) {
                conn.change_property32(PropMode::REPLACE, w, prop, AtomEnum::WINDOW, &[main]).ok()?.check().ok()?;
            }
            tied += 1;
        }
        Some(tied)
    }
}

#[cfg(windows)]
mod imp {
    use raw_window_handle::RawWindowHandle;
    use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM};
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{EnumThreadWindows, GWLP_HWNDPARENT, GetClassNameW, IsWindowVisible, SetWindowLongPtrW};

    struct Found {
        main: HWND,
        class: Vec<u16>,
        tied: usize,
    }

    fn class(w: HWND) -> Vec<u16> {
        let mut name = [0u16; 256];
        let n = unsafe { GetClassNameW(w, name.as_mut_ptr(), name.len() as i32) };
        name[..n.max(0) as usize].to_vec()
    }

    unsafe extern "system" fn each(w: HWND, data: LPARAM) -> BOOL {
        let f = unsafe { &mut *(data as *mut Found) };
        // The window library has helper windows on this thread too, some of
        // them marked visible; only the pop-outs share the map's class.
        if w != f.main && unsafe { IsWindowVisible(w) } != 0 && class(w) == f.class {
            // On a top-level window this sets its owner, not its parent.
            unsafe { SetWindowLongPtrW(w, GWLP_HWNDPARENT, f.main as isize) };
            f.tied += 1;
        }
        1
    }

    pub fn tie(main: RawWindowHandle) -> Option<usize> {
        let RawWindowHandle::Win32(h) = main else { return None };
        let mut f = Found { main: h.hwnd.get() as HWND, class: class(h.hwnd.get() as HWND), tied: 0 };
        unsafe { EnumThreadWindows(GetCurrentThreadId(), Some(each), &mut f as *mut Found as LPARAM) };
        Some(f.tied)
    }
}

#[cfg(not(any(windows, all(unix, not(target_os = "macos")))))]
mod imp {
    pub fn tie(_main: raw_window_handle::RawWindowHandle) -> Option<usize> {
        None
    }
}
