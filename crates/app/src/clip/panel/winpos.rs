//! Where the panel's window is and whether it shows: against a screen edge, on top, taking the
//! focus only when asked. Ported from Tinycast EdgeDrop (owner's own project): `reposition` in
//! `core.go`, the window styles of `native.go`.
//!
//! As in the palette (`launcher/winpos.rs`) every Win32 call that sends messages back to the
//! window is deferred to the foreground executor, after GPUI lets go of the app.

use gpui::{App, Window};

use crate::clip::format::{self, Monitor};
use crate::clip::model::{RectI, Settings};

/// The panel's place: logical size for GPUI, physical rectangle for the system.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Place {
    pub(super) width: f32,
    pub(super) height: f32,
    pub(super) rect: (i32, i32, i32, i32),
}

/// Against the chosen edge of the work area `work`, as tall and as far down as the settings say.
pub(super) fn place_in(work: RectI, scale: f32, width: f32, s: &Settings) -> Place {
    let pw = ((width * scale).round() as i32).min(work.width);
    let blade = format::blade_layout(
        f64::from(work.height),
        s.panel_height,
        s.vertical_offset,
        s.hot_zone_height,
        &s.trigger_alignment,
    );
    let ph = blade.panel_h.round() as i32;
    let top = work.y + blade.panel_top.round() as i32;
    let left = if s.is_right() {
        work.x + work.width - pw
    } else {
        work.x
    };
    Place {
        width: pw as f32 / scale,
        height: ph as f32 / scale,
        rect: (left, top, pw, ph),
    }
}

/// The screens, in Settings' order (the primary one first), with the ids EdgeDrop saved.
pub(crate) fn monitors() -> Vec<Monitor> {
    crate::clip::native::monitors()
}

/// The screen the settings ask for.
pub(crate) fn chosen<'a>(monitors: &'a [Monitor], s: &Settings) -> Option<&'a Monitor> {
    format::resolve_display(
        monitors,
        s.stick_display_id,
        s.stick_display_work_area,
        s.stick_display_scale_factor,
        None,
    )
}

pub(super) fn place(width: f32, s: &Settings) -> Place {
    let monitors = monitors();
    let fallback = RectI {
        x: 0,
        y: 0,
        width: 1920,
        height: 1040,
    };
    let (work, scale) =
        chosen(&monitors, s).map_or((fallback, 1.), |m| (m.work_area, m.scale as f32));
    place_in(work, scale, width, s)
}

pub(super) fn hwnd(window: &Window) -> Option<isize> {
    #[cfg(windows)]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        match HasWindowHandle::window_handle(window).ok()?.as_raw() {
            RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
            _ => None,
        }
    }
    #[cfg(not(windows))]
    {
        let _ = window;
        None
    }
}

/// The next window opened is a bare `WS_POPUP`: no frame for the system to reserve or draw, so
/// its drawn area is the window, down to the very first row (an ordinary popup keeps the
/// frame style 0 gets, and Windows 11 draws a line along its top edge).
pub(crate) fn frameless_next() {
    #[cfg(windows)]
    gpui_windows::frameless_next_window();
}

/// Puts the window up at `rect`; `focus` also gives it the keyboard.
pub(super) fn show(cx: &App, hwnd: isize, rect: (i32, i32, i32, i32), focus: bool) {
    cx.foreground_executor()
        .spawn(async move { imp::show(hwnd, rect, focus) })
        .detach();
}

pub(super) fn focus(cx: &App, hwnd: isize) {
    cx.foreground_executor()
        .spawn(async move { imp::focus(hwnd) })
        .detach();
}

/// Hides the window; when it had the keyboard, `previous` gets it back.
pub(super) fn hide(cx: &App, hwnd: isize, previous: isize) {
    cx.foreground_executor()
        .spawn(async move { imp::hide(hwnd, previous) })
        .detach();
}

pub(super) fn foreground() -> isize {
    imp::foreground()
}

/// Whether the window is on screen.
pub(super) fn visible(hwnd: isize) -> bool {
    imp::visible(hwnd)
}

/// Whether a mouse button is held.
pub(super) fn button_down() -> bool {
    imp::button_down()
}

/// The pointer, in physical screen pixels.
pub(super) fn cursor() -> Option<(i32, i32)> {
    #[cfg(windows)]
    {
        let mut at = windows::Win32::Foundation::POINT::default();
        // SAFETY: a valid out pointer.
        unsafe { windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&raw mut at) }
            .ok()
            .map(|()| (at.x, at.y))
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Whether the pointer at (`x`, `y`) is still with the panel at `rect`: on it, just past its
/// free sides, or between it and the screen edge (where a taskbar may be).
pub(super) fn keeps_open(rect: (i32, i32, i32, i32), right: bool, (x, y): (i32, i32)) -> bool {
    let (left, top, width, height) = rect;
    let slack = width / 16;
    let edge = width / 3;
    let (from, to) = if right {
        (left - slack, left + width + edge)
    } else {
        (left - edge, left + width + slack)
    };
    x >= from && x <= to && y >= top - slack && y <= top + height + slack
}

/// A screen point as physical pixels inside the window's drawn area.
pub(super) fn to_client(hwnd: isize, screen: (i32, i32)) -> Option<(i32, i32)> {
    let origin = imp::client_origin(hwnd)?;
    Some((screen.0.saturating_sub(origin.0), screen.1.saturating_sub(origin.1)))
}

/// The opposite of [`to_client`].
pub(super) fn to_screen(hwnd: isize, client: (i32, i32)) -> Option<(i32, i32)> {
    let origin = imp::client_origin(hwnd)?;
    Some((client.0 + origin.0, client.1 + origin.1))
}

#[cfg(windows)]
mod imp {
    use windows::Win32::Foundation::{HANDLE, HWND, POINT, RECT};
    use windows::core::w;
    use windows::Win32::Graphics::Dwm::{
        DWMWA_BORDER_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE, DwmSetWindowAttribute,
    };
    use windows::Win32::Graphics::Gdi::ClientToScreen;
    use windows::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GetForegroundWindow, GetWindowLongPtrW, GetWindowRect, HWND_TOPMOST, SW_HIDE, SWP_NOACTIVATE,
        SWP_FRAMECHANGED, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_SHOWWINDOW, SetForegroundWindow,
        SetPropW, SetWindowLongPtrW, SetWindowPos,
        ShowWindow, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    };

    fn handle(hwnd: isize) -> HWND {
        HWND(hwnd as *mut _)
    }

    /// How far the drawn area starts inside the window: even a frameless window keeps an
    /// invisible border, which would leave a gap between the panel and the screen edge.
    fn border(window: HWND) -> (i32, i32) {
        let mut client = POINT::default();
        let mut outer = RECT::default();
        // SAFETY: Arke's own window and an out-parameter on the stack.
        let mapped = unsafe { ClientToScreen(window, &mut client) }.as_bool();
        // SAFETY: Arke's own window and an out-parameter on the stack.
        let found = unsafe { GetWindowRect(window, &mut outer) }.is_ok();
        if mapped && found {
            (client.x - outer.left, client.y - outer.top)
        } else {
            (0, 0)
        }
    }

    pub(super) fn visible(hwnd: isize) -> bool {
        // SAFETY: a plain query.
        unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindowVisible(handle(hwnd)) }.as_bool()
    }

    pub(super) fn button_down() -> bool {
        use windows::Win32::UI::Input::KeyboardAndMouse::{
            GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON,
        };
        [VK_LBUTTON, VK_RBUTTON].iter().any(|key| {
            // SAFETY: a plain query.
            let state = unsafe { GetAsyncKeyState(i32::from(key.0)) };
            state < 0
        })
    }

    /// Where the drawn area starts on the screen.
    pub(super) fn client_origin(hwnd: isize) -> Option<(i32, i32)> {
        let mut origin = POINT::default();
        // SAFETY: Arke's own window and an out-parameter on the stack.
        unsafe { ClientToScreen(handle(hwnd), &mut origin) }
            .as_bool()
            .then_some((origin.x, origin.y))
    }

    /// Windows 11 draws a 1 px line and rounds the corners of every top-level window, a
    /// frameless one too. The panel draws its own corners and wants no line.
    fn no_dwm_border(window: HWND) {
        let no_border = 0xFFFF_FFFE_u32; // DWMWA_COLOR_NONE
        let no_rounding = 1_u32; // DWMWCP_DONOTROUND
        // SAFETY: Arke's own window; each attribute is a 4-byte value that outlives its call.
        // They fail harmlessly before Windows 11.
        unsafe {
            let _ = DwmSetWindowAttribute(window, DWMWA_BORDER_COLOR, (&raw const no_border).cast(), 4);
            let _ = DwmSetWindowAttribute(
                window,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                (&raw const no_rounding).cast(),
                4,
            );
        }
    }

    /// What EdgeDrop's `styleOverlay` does: the full-screen programs' topmost strip is not taken
    /// for this window, and the (now empty) frame is worked out again.
    fn no_frame(window: HWND) {
        // SAFETY: Arke's own window; the property is a plain flag.
        let _ = unsafe {
            SetPropW(window, w!("NonRudeHWND"), Some(HANDLE(std::ptr::without_provenance_mut(1))))
        };
        // SAFETY: Arke's own window.
        let _ = unsafe {
            SetWindowPos(
                window,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED | SWP_NOOWNERZORDER,
            )
        };
    }

    pub(super) fn show(hwnd: isize, rect: (i32, i32, i32, i32), take_focus: bool) {
        let window = handle(hwnd);
        // A click on the panel must not take the focus from the program being pasted into.
        // SAFETY: reads a style of Arke's own window.
        let style = unsafe { GetWindowLongPtrW(window, GWL_EXSTYLE) };
        let wanted = style | (WS_EX_NOACTIVATE.0 | WS_EX_TOOLWINDOW.0) as isize;
        // SAFETY: sets a style of Arke's own window.
        unsafe { SetWindowLongPtrW(window, GWL_EXSTYLE, wanted) };
        no_dwm_border(window);
        no_frame(window);
        let (dx, dy) = border(window);
        // SAFETY: moves and shows Arke's own window.
        let _ = unsafe {
            SetWindowPos(
                window,
                Some(HWND_TOPMOST),
                rect.0 - dx,
                rect.1 - dy,
                rect.2,
                rect.3,
                SWP_SHOWWINDOW | SWP_NOACTIVATE | SWP_NOSIZE,
            )
        };
        if take_focus {
            focus(hwnd);
        }
    }

    pub(super) fn focus(hwnd: isize) {
        // SAFETY: a plain call on Arke's own window.
        let _ = unsafe { SetForegroundWindow(handle(hwnd)) };
    }

    pub(super) fn hide(hwnd: isize, previous: isize) {
        let had_focus = foreground() == hwnd;
        // SAFETY: a plain call on Arke's own window.
        let _ = unsafe { ShowWindow(handle(hwnd), SW_HIDE) };
        if had_focus && previous != 0 && previous != hwnd {
            focus(previous);
        }
    }

    pub(super) fn foreground() -> isize {
        // SAFETY: no arguments.
        unsafe { GetForegroundWindow() }.0 as isize
    }
}

#[cfg(not(windows))]
mod imp {
    pub(super) fn show(_: isize, _: (i32, i32, i32, i32), _: bool) {}
    pub(super) fn focus(_: isize) {}
    pub(super) fn visible(_: isize) -> bool {
        true
    }
    pub(super) fn button_down() -> bool {
        false
    }
    pub(super) fn client_origin(_: isize) -> Option<(i32, i32)> {
        None
    }
    pub(super) fn hide(_: isize, _: isize) {}
    pub(super) fn foreground() -> isize {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pointer_keeps_it_open_only_nearby() {
        // Right of a 72 px taskbar, at 150%.
        let rect = (72, 270, 576, 540);
        assert!(keeps_open(rect, false, (0, 500)), "on the taskbar, where it was opened");
        assert!(keeps_open(rect, false, (640, 500)));
        assert!(!keeps_open(rect, false, (900, 500)), "out in the screen");
        assert!(!keeps_open(rect, false, (300, 100)), "above it");
        let right = (1344, 270, 576, 540);
        assert!(keeps_open(right, true, (1919, 500)));
        assert!(!keeps_open(right, true, (1000, 500)));
    }

    #[test]
    fn sits_on_the_chosen_edge_at_150_percent() {
        let mut s = Settings::default();
        let work = RectI {
            x: 0,
            y: 0,
            width: 2560,
            height: 1500,
        };
        assert_eq!(place_in(work, 1.5, 384., &s).rect, (0, 375, 576, 750));
        s.stick_position = "right".to_owned();
        s.vertical_offset = 1.;
        assert_eq!(place_in(work, 1.5, 384., &s).rect, (1984, 750, 576, 750));
    }
}
