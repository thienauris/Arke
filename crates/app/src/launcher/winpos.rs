//! Where the palette window is and whether it shows. The window is made once at startup and
//! only hidden/shown after that (making a GPUI window takes far longer than the 50 ms the key
//! may take); GPUI has no hide, so this goes to Win32 directly.
//! Ported from Tinycast (owner's own project): top fifth of the work area of the screen the
//! cursor is on, centred (`open` in `palette.go`).

use gpui::Window;

#[cfg(windows)]
mod imp {
    use gpui::Window;
    use windows::Win32::Foundation::{HWND, POINT};
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetCursorPos, HWND_TOPMOST, SW_HIDE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER,
        SWP_SHOWWINDOW, SetForegroundWindow, SetWindowPos, ShowWindow,
    };

    fn hwnd(window: &Window) -> Option<HWND> {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        match HasWindowHandle::window_handle(window).ok()?.as_raw() {
            RawWindowHandle::Win32(h) => Some(HWND(h.hwnd.get() as *mut _)),
            _ => None,
        }
    }

    fn device(window: &Window, logical: f32) -> i32 {
        (logical * window.scale_factor()).round() as i32
    }

    pub(super) fn show(window: &Window, width: f32, height: f32) {
        let Some(hwnd) = hwnd(window) else { return };
        let (w, h) = (device(window, width), device(window, height));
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
                (
                    area.left + (area.right - area.left - w) / 2,
                    area.top + (area.bottom - area.top) / 5,
                )
            } else {
                (100, 100)
            };
            let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, w, h, SWP_SHOWWINDOW);
            let _ = SetForegroundWindow(hwnd);
        }
    }

    pub(super) fn resize(window: &Window, width: f32, height: f32) {
        let Some(hwnd) = hwnd(window) else { return };
        let (w, h) = (device(window, width), device(window, height));
        // SAFETY: a plain Win32 call on Arke's own window.
        let _ = unsafe {
            SetWindowPos(
                hwnd,
                None,
                0,
                0,
                w,
                h,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            )
        };
    }

    pub(super) fn hide(window: &Window) {
        if let Some(hwnd) = hwnd(window) {
            // SAFETY: a plain Win32 call on Arke's own window.
            let _ = unsafe { ShowWindow(hwnd, SW_HIDE) };
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use gpui::Window;
    pub(super) fn show(_: &Window, _: f32, _: f32) {}
    pub(super) fn resize(_: &Window, _: f32, _: f32) {}
    pub(super) fn hide(_: &Window) {}
}

/// Puts the window (logical size `width` x `height`) on the screen with the cursor and shows
/// it on top, taking the keyboard focus.
pub(super) fn show(window: &Window, width: f32, height: f32) {
    imp::show(window, width, height);
}

/// Changes the size, keeping the top-left corner.
pub(super) fn resize(window: &Window, width: f32, height: f32) {
    imp::resize(window, width, height);
}

pub(super) fn hide(window: &Window) {
    imp::hide(window);
}
