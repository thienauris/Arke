//! Where the palette window is and whether it shows. The window is made once at startup and
//! only hidden/shown after that (making a GPUI window takes far longer than the 50 ms the key
//! may take); GPUI has no hide, so this goes to Win32 directly.
//! Ported from Tinycast (owner's own project): top fifth of the work area of the screen the
//! cursor is on, centred (`open` in `palette.go`).
//!
//! Every call here is *deferred*: Win32 answers `SetWindowPos`/`ShowWindow` by sending
//! `WM_SIZE`/`WM_MOVE` to the window at once, and GPUI handles those by borrowing the app
//! mutably. Called while the app is already borrowed (from an update, a render or an async
//! callback) the handler is refused ("RefCell already borrowed"): the viewport never changes
//! size and the input is dropped. GPUI's own `Window::resize` avoids that by running the call
//! on the foreground executor, after the borrow is released; so does this.

use gpui::{App, Window};

/// How [`Target::show`] puts the window up.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    /// The real thing: top fifth of the screen with the cursor, takes the focus.
    Foreground,
    /// The self-test: a sliver at the screen's bottom-right corner, no focus taken from whatever the user is doing.
    Probe,
}

/// The window's system handle and its scale, read while the window is at hand.
#[derive(Clone, Copy)]
pub(super) struct Target {
    #[cfg_attr(not(windows), allow(dead_code))]
    hwnd: isize,
    scale: f32,
}

pub(super) fn target(window: &Window) -> Option<Target> {
    #[cfg(windows)]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        match HasWindowHandle::window_handle(window).ok()?.as_raw() {
            RawWindowHandle::Win32(h) => Some(Target {
                hwnd: h.hwnd.get(),
                scale: window.scale_factor(),
            }),
            _ => None,
        }
    }
    #[cfg(not(windows))]
    {
        let _ = window;
        None
    }
}

impl Target {
    /// Puts the window (logical size `width` x `height`) up, on top.
    pub(super) fn show(self, cx: &App, width: f32, height: f32, mode: Mode) {
        cx.foreground_executor()
            .spawn(async move { imp::show(self.hwnd, self.scale, width, height, mode) })
            .detach();
    }

    /// Changes the size, keeping the top-left corner.
    pub(super) fn resize(self, cx: &App, width: f32, height: f32) {
        cx.foreground_executor()
            .spawn(async move { imp::resize(self.hwnd, self.scale, width, height) })
            .detach();
    }

    pub(super) fn hide(self, cx: &App) {
        cx.foreground_executor()
            .spawn(async move { imp::hide(self.hwnd) })
            .detach();
    }
}

#[cfg(windows)]
mod imp {
    use windows::Win32::Foundation::{HWND, POINT};
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetCursorPos, HWND_TOPMOST, SW_HIDE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER,
        SWP_SHOWWINDOW, SetForegroundWindow, SetWindowPos, ShowWindow,
    };

    use super::Mode;

    fn handle(hwnd: isize) -> HWND {
        HWND(hwnd as *mut _)
    }

    fn device(scale: f32, logical: f32) -> i32 {
        (logical * scale).round() as i32
    }

    pub(super) fn show(hwnd: isize, scale: f32, width: f32, height: f32, mode: Mode) {
        let hwnd = handle(hwnd);
        let (w, h) = (device(scale, width), device(scale, height));
        let mut cursor = POINT::default();
        // SAFETY: plain Win32 calls on Arke's own window and out-parameters on the stack.
        unsafe {
            let _ = GetCursorPos(&mut cursor);
            let monitor = MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST);
            let mut info = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let (x, y) = if GetMonitorInfoW(monitor, &mut info).as_bool() {
                let area = info.rcWork;
                if mode == Mode::Probe {
                    // Almost all of it off the bottom-right corner: a window wholly off the
                    // screen is treated as hidden and never drawn, and a sliver is enough.
                    (area.right - 24, area.bottom - 24)
                } else {
                    (
                        area.left + (area.right - area.left - w) / 2,
                        area.top + (area.bottom - area.top) / 5,
                    )
                }
            } else {
                (100, 100)
            };
            if mode == Mode::Probe {
                let _ = SetWindowPos(
                    hwnd,
                    Some(HWND_TOPMOST),
                    x,
                    y,
                    w,
                    h,
                    SWP_SHOWWINDOW | SWP_NOACTIVATE,
                );
                return;
            }
            let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, w, h, SWP_SHOWWINDOW);
            let _ = SetForegroundWindow(hwnd);
        }
    }

    pub(super) fn resize(hwnd: isize, scale: f32, width: f32, height: f32) {
        let (w, h) = (device(scale, width), device(scale, height));
        // SAFETY: a plain Win32 call on Arke's own window.
        let _ = unsafe {
            SetWindowPos(
                handle(hwnd),
                None,
                0,
                0,
                w,
                h,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            )
        };
    }

    pub(super) fn hide(hwnd: isize) {
        // SAFETY: a plain Win32 call on Arke's own window.
        let _ = unsafe { ShowWindow(handle(hwnd), SW_HIDE) };
    }
}

#[cfg(not(windows))]
mod imp {
    use super::Mode;
    pub(super) fn show(_: isize, _: f32, _: f32, _: f32, _: Mode) {}
    pub(super) fn resize(_: isize, _: f32, _: f32, _: f32) {}
    pub(super) fn hide(_: isize) {}
}
