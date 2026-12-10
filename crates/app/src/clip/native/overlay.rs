//! The overlay window: never takes the focus, no DWM border or rounding, lets clicks through
//! until the pointer is on the panel. ported from Tinycast EdgeDrop (owner's own project):
//! `native.go` (`styleOverlay`, `setBounds`, `showOverlay`).
//!
//! Every call is deferred to the foreground executor: `SetWindowPos`/`ShowWindow` send messages
//! at once, and GPUI handles them by borrowing the app (see `launcher/winpos.rs`). The tasks
//! run in the order they were asked for.

use gpui::{App, Window};

use super::geometry::RectI;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Target(pub(super) isize);

pub(super) fn target(window: &Window) -> Option<Target> {
    #[cfg(windows)]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        match HasWindowHandle::window_handle(window).ok()?.as_raw() {
            RawWindowHandle::Win32(h) => Some(Target(h.hwnd.get())),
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
    fn later(self, cx: &App, f: impl FnOnce(isize) + 'static) {
        cx.foreground_executor().spawn(async move { f(self.0) }).detach();
    }

    /// Sets the styles once, puts the window at `at` and shows it without activating.
    pub(super) fn present(self, at: RectI, click_through: bool, cx: &App) {
        self.later(cx, move |hwnd| {
            imp::style(hwnd, click_through);
            imp::place(hwnd, at);
            imp::show(hwnd, true);
        });
    }

    /// Moves it. Moving to a screen with another scale makes GPUI resize the window to what
    /// Windows suggests, so it is put in place once more shortly after.
    pub(super) fn place(self, at: RectI, cx: &App) {
        self.later(cx, move |hwnd| imp::place(hwnd, at));
        let executor = cx.background_executor().clone();
        cx.foreground_executor()
            .spawn(async move {
                executor.timer(std::time::Duration::from_millis(200)).await;
                imp::place(self.0, at);
            })
            .detach();
    }

    pub(super) fn set_click_through(self, on: bool, cx: &App) {
        self.later(cx, move |hwnd| imp::click_through(hwnd, on));
    }

    pub(super) fn set_visible(self, on: bool, cx: &App) {
        self.later(cx, move |hwnd| imp::show(hwnd, on));
    }
}

/// What the self-test reads back.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Facts {
    pub(super) visible: bool,
    pub(super) no_activate: bool,
    pub(super) topmost: bool,
    pub(super) click_through: bool,
    /// The client area, in screen pixels.
    pub(super) client: RectI,
}

pub(super) fn facts(target: Target) -> Facts {
    imp::facts(target.0)
}

#[cfg(windows)]
mod imp {
    use windows::Win32::Foundation::{COLORREF, HANDLE, HWND, POINT, RECT};
    use windows::Win32::Graphics::Dwm::{
        DWMWA_BORDER_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE, DwmSetWindowAttribute,
    };
    use windows::Win32::Graphics::Gdi::ClientToScreen;
    use windows::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GetClientRect, GetWindowLongPtrW, GetWindowRect, HWND_TOPMOST,
        IsWindowVisible, LWA_ALPHA, SW_HIDE, SW_SHOWNOACTIVATE, SWP_FRAMECHANGED, SWP_NOACTIVATE,
        SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SetLayeredWindowAttributes, SetPropW,
        SetWindowLongPtrW, SetWindowPos, ShowWindow, WS_EX_LAYERED, WS_EX_NOACTIVATE,
        WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
    };
    use windows::core::w;

    use super::{Facts, RectI};

    fn handle(hwnd: isize) -> HWND {
        HWND(hwnd as *mut _)
    }

    fn ex_style(hwnd: HWND) -> u32 {
        // SAFETY: a plain query; a stale handle gives 0.
        unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 }
    }

    fn set_ex_style(hwnd: HWND, style: u32) {
        // SAFETY: changes only the style bits of our own window.
        unsafe { SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style as isize) };
    }

    pub(super) fn style(hwnd: isize, through: bool) {
        let hwnd = handle(hwnd);
        // Layered is what makes WS_EX_TRANSPARENT pass clicks to other programs' windows.
        let mut ex = ex_style(hwnd)
            | WS_EX_NOACTIVATE.0
            | WS_EX_TOOLWINDOW.0
            | WS_EX_TOPMOST.0
            | WS_EX_LAYERED.0;
        if through {
            ex |= WS_EX_TRANSPARENT.0;
        }
        set_ex_style(hwnd, ex);
        let no_border = 0xFFFF_FFFE_u32; // DWMWA_COLOR_NONE
        let no_rounding = 1_u32; // DWMWCP_DONOTROUND
        // SAFETY: our own window; each attribute is a 4-byte value that outlives its call.
        // The DWM ones fail harmlessly before Windows 11.
        unsafe {
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR, (&raw const no_border).cast(), 4);
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                (&raw const no_rounding).cast(),
                4,
            );
            // Without it the shell takes a full-height topmost strip for a full-screen app.
            let _ = SetPropW(hwnd, w!("NonRudeHWND"), Some(HANDLE(std::ptr::without_provenance_mut(1))));
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED | SWP_NOOWNERZORDER,
            );
        }
    }

    pub(super) fn click_through(hwnd: isize, on: bool) {
        let hwnd = handle(hwnd);
        let ex = ex_style(hwnd);
        let wanted = if on {
            ex | WS_EX_TRANSPARENT.0
        } else {
            ex & !WS_EX_TRANSPARENT.0
        };
        if wanted != ex {
            set_ex_style(hwnd, wanted);
        }
        top(hwnd);
    }

    fn top(hwnd: HWND) {
        // SAFETY: our own window.
        let _ = unsafe {
            SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            )
        };
    }

    fn client_on_screen(hwnd: HWND) -> Option<RectI> {
        let mut client = RECT::default();
        let mut origin = POINT::default();
        // SAFETY: valid out pointers for our own window.
        unsafe {
            GetClientRect(hwnd, &raw mut client).ok()?;
            if !ClientToScreen(hwnd, &raw mut origin).as_bool() {
                return None;
            }
        }
        Some(RectI {
            x: origin.x,
            y: origin.y,
            width: client.right,
            height: client.bottom,
        })
    }

    /// Puts the window's client area exactly on `at` (physical pixels), whatever invisible
    /// frame the window has.
    pub(super) fn place(hwnd: isize, at: RectI) {
        let hwnd = handle(hwnd);
        let set = |x, y, w, h| {
            // SAFETY: our own window.
            let _ = unsafe {
                SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, w, h, SWP_NOACTIVATE | SWP_NOOWNERZORDER)
            };
        };
        set(at.x, at.y, at.width, at.height);
        let mut outer = RECT::default();
        // SAFETY: a valid out pointer.
        if unsafe { GetWindowRect(hwnd, &raw mut outer) }.is_err() {
            return;
        }
        let Some(inner) = client_on_screen(hwnd) else {
            return;
        };
        let left = inner.x - outer.left;
        let top = inner.y - outer.top;
        let right = outer.right - (inner.x + inner.width);
        let bottom = outer.bottom - (inner.y + inner.height);
        if (left, top, right, bottom) != (0, 0, 0, 0) {
            set(at.x - left, at.y - top, at.width + left + right, at.height + top + bottom);
        }
    }

    pub(super) fn show(hwnd: isize, on: bool) {
        let hwnd = handle(hwnd);
        // SAFETY: our own window.
        let _ = unsafe { ShowWindow(hwnd, if on { SW_SHOWNOACTIVATE } else { SW_HIDE }) };
        if on {
            top(hwnd);
        }
    }

    pub(super) fn facts(hwnd: isize) -> Facts {
        let hwnd = handle(hwnd);
        let ex = ex_style(hwnd);
        Facts {
            // SAFETY: a plain query.
            visible: unsafe { IsWindowVisible(hwnd) }.as_bool(),
            no_activate: ex & WS_EX_NOACTIVATE.0 != 0,
            topmost: ex & WS_EX_TOPMOST.0 != 0,
            click_through: ex & WS_EX_TRANSPARENT.0 != 0,
            client: client_on_screen(hwnd).unwrap_or_default(),
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::{Facts, RectI};
    pub(super) fn style(_: isize, _: bool) {}
    pub(super) fn click_through(_: isize, _: bool) {}
    pub(super) fn place(_: isize, _: RectI) {}
    pub(super) fn show(_: isize, _: bool) {}
    pub(super) fn facts(_: isize) -> Facts {
        Facts::default()
    }
}
