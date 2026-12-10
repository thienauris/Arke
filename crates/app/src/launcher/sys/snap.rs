//! Window snapping like Rectangle on macOS (Cmd becomes Ctrl+Alt): halves, quarters, thirds,
//! maximize, center, next display. Ported from Tinycast (owner's own project) `windows.go`,
//! including the open-windows list for the switcher (Alt+Tab with search).

/// A rectangle in screen pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Rect {
    /// Left.
    pub(crate) x: i32,
    /// Top.
    pub(crate) y: i32,
    /// Width.
    pub(crate) w: i32,
    /// Height.
    pub(crate) h: i32,
}

const fn rect(x: i32, y: i32, w: i32, h: i32) -> Rect {
    Rect { x, y, w, h }
}

/// One way to place a window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SnapAction {
    /// Left half.
    LeftHalf,
    /// Right half.
    RightHalf,
    /// Top half.
    TopHalf,
    /// Bottom half.
    BottomHalf,
    /// Top-left quarter.
    TopLeft,
    /// Top-right quarter.
    TopRight,
    /// Bottom-left quarter.
    BottomLeft,
    /// Bottom-right quarter.
    BottomRight,
    /// Left third.
    LeftThird,
    /// Middle third.
    CenterThird,
    /// Right third.
    RightThird,
    /// Left two thirds.
    LeftTwoThirds,
    /// Right two thirds.
    RightTwoThirds,
    /// Fill the work area.
    Maximize,
    /// 90% of the work area, centered.
    AlmostMaximize,
    /// Keep the size, center it.
    Center,
    /// Same relative place on the next display.
    NextDisplay,
}

impl SnapAction {
    /// In the order Tinycast lists them.
    pub(crate) const ALL: &'static [Self] = &[
        Self::LeftHalf,
        Self::RightHalf,
        Self::TopHalf,
        Self::BottomHalf,
        Self::TopLeft,
        Self::TopRight,
        Self::BottomLeft,
        Self::BottomRight,
        Self::LeftThird,
        Self::CenterThird,
        Self::RightThird,
        Self::LeftTwoThirds,
        Self::RightTwoThirds,
        Self::Maximize,
        Self::AlmostMaximize,
        Self::Center,
        Self::NextDisplay,
    ];

    /// The name Tinycast stores (`LeftHalf`...).
    pub(crate) const fn id(self) -> &'static str {
        match self {
            Self::LeftHalf => "LeftHalf",
            Self::RightHalf => "RightHalf",
            Self::TopHalf => "TopHalf",
            Self::BottomHalf => "BottomHalf",
            Self::TopLeft => "TopLeft",
            Self::TopRight => "TopRight",
            Self::BottomLeft => "BottomLeft",
            Self::BottomRight => "BottomRight",
            Self::LeftThird => "LeftThird",
            Self::CenterThird => "CenterThird",
            Self::RightThird => "RightThird",
            Self::LeftTwoThirds => "LeftTwoThirds",
            Self::RightTwoThirds => "RightTwoThirds",
            Self::Maximize => "Maximize",
            Self::AlmostMaximize => "AlmostMaximize",
            Self::Center => "Center",
            Self::NextDisplay => "NextDisplay",
        }
    }

    /// Shown title.
    pub(crate) const fn title(self) -> &'static str {
        match self {
            Self::LeftHalf => "Left half",
            Self::RightHalf => "Right half",
            Self::TopHalf => "Top half",
            Self::BottomHalf => "Bottom half",
            Self::TopLeft => "Top left quarter",
            Self::TopRight => "Top right quarter",
            Self::BottomLeft => "Bottom left quarter",
            Self::BottomRight => "Bottom right quarter",
            Self::LeftThird => "Left third",
            Self::CenterThird => "Center third",
            Self::RightThird => "Right third",
            Self::LeftTwoThirds => "Left two thirds",
            Self::RightTwoThirds => "Right two thirds",
            Self::Maximize => "Maximize",
            Self::AlmostMaximize => "Almost maximize",
            Self::Center => "Center window",
            Self::NextDisplay => "Move to next display",
        }
    }

    /// Search words.
    pub(crate) const fn keywords(self) -> &'static str {
        match self {
            Self::LeftHalf => "left half nua trai",
            Self::RightHalf => "right half nua phai",
            Self::TopHalf => "top half nua tren",
            Self::BottomHalf => "bottom half nua duoi",
            Self::TopLeft => "top left quarter goc tren trai",
            Self::TopRight => "top right quarter goc tren phai",
            Self::BottomLeft => "bottom left quarter goc duoi trai",
            Self::BottomRight => "bottom right quarter goc duoi phai",
            Self::LeftThird => "left third 1/3 trai",
            Self::CenterThird => "center third 1/3 giua",
            Self::RightThird => "right third 1/3 phai",
            Self::LeftTwoThirds => "left two thirds 2/3 trai",
            Self::RightTwoThirds => "right two thirds 2/3 phai",
            Self::Maximize => "maximize fill phong to",
            Self::AlmostMaximize => "almost maximize gan phong to",
            Self::Center => "center can giua",
            Self::NextDisplay => "next display monitor screen sang man hinh ke tiep",
        }
    }

    /// Default global key, in Tinycast's spelling (Rectangle's, with Ctrl+Alt for Cmd).
    pub(crate) const fn default_hotkey(self) -> Option<&'static str> {
        Some(match self {
            Self::LeftHalf => "Ctrl+Alt+Left",
            Self::RightHalf => "Ctrl+Alt+Right",
            Self::TopHalf => "Ctrl+Alt+Up",
            Self::BottomHalf => "Ctrl+Alt+Down",
            Self::TopLeft => "Ctrl+Alt+U",
            Self::TopRight => "Ctrl+Alt+I",
            Self::BottomLeft => "Ctrl+Alt+J",
            Self::BottomRight => "Ctrl+Alt+K",
            Self::LeftThird => "Ctrl+Alt+D",
            Self::CenterThird => "Ctrl+Alt+F",
            Self::RightThird => "Ctrl+Alt+G",
            Self::LeftTwoThirds => "Ctrl+Alt+E",
            Self::RightTwoThirds => "Ctrl+Alt+T",
            Self::Maximize => "Ctrl+Alt+Enter",
            Self::AlmostMaximize => return None,
            Self::Center => "Ctrl+Alt+C",
            Self::NextDisplay => "Ctrl+Alt+Win+Right",
        })
    }
}

/// Pure: the new visible rectangle inside the work area `wa`; `cur` is the window now.
pub(crate) fn place(action: SnapAction, wa: Rect, cur: Rect) -> Rect {
    let (hw, hh, t) = (wa.w / 2, wa.h / 2, wa.w / 3);
    let centered = |w: i32, h: i32| rect(wa.x + (wa.w - w) / 2, wa.y + (wa.h - h) / 2, w, h);
    match action {
        SnapAction::LeftHalf => rect(wa.x, wa.y, hw, wa.h),
        SnapAction::RightHalf => rect(wa.x + hw, wa.y, wa.w - hw, wa.h),
        SnapAction::TopHalf => rect(wa.x, wa.y, wa.w, hh),
        SnapAction::BottomHalf => rect(wa.x, wa.y + hh, wa.w, wa.h - hh),
        SnapAction::TopLeft => rect(wa.x, wa.y, hw, hh),
        SnapAction::TopRight => rect(wa.x + hw, wa.y, wa.w - hw, hh),
        SnapAction::BottomLeft => rect(wa.x, wa.y + hh, hw, wa.h - hh),
        SnapAction::BottomRight => rect(wa.x + hw, wa.y + hh, wa.w - hw, wa.h - hh),
        SnapAction::LeftThird => rect(wa.x, wa.y, t, wa.h),
        SnapAction::CenterThird => rect(wa.x + t, wa.y, t, wa.h),
        SnapAction::RightThird => rect(wa.x + 2 * t, wa.y, wa.w - 2 * t, wa.h),
        SnapAction::LeftTwoThirds => rect(wa.x, wa.y, 2 * t, wa.h),
        SnapAction::RightTwoThirds => rect(wa.x + t, wa.y, wa.w - t, wa.h),
        SnapAction::Maximize => wa,
        SnapAction::AlmostMaximize => centered(wa.w * 9 / 10, wa.h * 9 / 10),
        SnapAction::Center => centered(cur.w.min(wa.w), cur.h.min(wa.h)),
        SnapAction::NextDisplay => cur,
    }
}

/// Pure: keeps the relative position and size moving from area `from` to area `to`.
pub(crate) fn map_to(r: Rect, from: Rect, to: Rect) -> Rect {
    let sx = f64::from(to.w) / f64::from(from.w.max(1));
    let sy = f64::from(to.h) / f64::from(from.h.max(1));
    rect(
        to.x + (f64::from(r.x - from.x) * sx) as i32,
        to.y + (f64::from(r.y - from.y) * sy) as i32,
        (f64::from(r.w) * sx) as i32,
        (f64::from(r.h) * sy) as i32,
    )
}

/// Pure: a window whose minimum size beats the target (a browser with a sidebar) keeps the target
/// position but is pushed inside the work area rather than off screen.
pub(crate) fn fit_inside(target: Rect, w: i32, h: i32, wa: Rect) -> (i32, i32) {
    let clamp = |v: i32, lo: i32, hi: i32| v.min(hi).max(lo);
    (
        clamp(target.x, wa.x, wa.x.max(wa.x + wa.w - w)),
        clamp(target.y, wa.y, wa.y.max(wa.y + wa.h - h)),
    )
}

/// A window of the switcher list.
#[derive(Clone, Debug)]
pub(crate) struct OpenWindow {
    /// The handle, as the number Windows uses.
    pub(crate) hwnd: isize,
    /// Its title.
    pub(crate) title: String,
    /// The program's path ("" when unreadable).
    pub(crate) exe: String,
}

#[cfg(windows)]
pub(crate) use sys::{activate, apply, foreground, list_windows};

#[cfg(windows)]
mod sys {
    use std::ffi::c_void;
    use std::mem::size_of;

    use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT, TRUE};
    use windows::Win32::Graphics::Dwm::{
        DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
    };
    use windows::Win32::Graphics::Gdi::{
        EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTONEAREST,
        MONITORINFO, MonitorFromWindow,
    };
    use windows::Win32::System::Threading::{
        GetCurrentProcessId, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GW_OWNER, GWL_EXSTYLE, GetClassNameW, GetForegroundWindow, GetWindow,
        GetWindowLongW, GetWindowRect, GetWindowTextLengthW, GetWindowTextW,
        GetWindowThreadProcessId, IsIconic, IsWindowVisible, IsZoomed, SW_RESTORE,
        SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SetForegroundWindow, SetWindowPos, ShowWindow,
        WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
    };
    use windows::core::{BOOL, PWSTR};

    use super::{OpenWindow, Rect, SnapAction, fit_inside, map_to, place};

    fn handle(h: isize) -> HWND {
        HWND(h as *mut c_void)
    }

    /// The window that has the focus, as a number (0 for none). Take it before the palette opens.
    pub(crate) fn foreground() -> isize {
        // SAFETY: no arguments.
        unsafe { GetForegroundWindow() }.0 as isize
    }

    fn from_win(r: RECT) -> Rect {
        Rect {
            x: r.left,
            y: r.top,
            w: r.right - r.left,
            h: r.bottom - r.top,
        }
    }

    fn window_rect(hwnd: HWND) -> RECT {
        let mut r = RECT::default();
        // SAFETY: r is a valid out pointer.
        let _ = unsafe { GetWindowRect(hwnd, &raw mut r) };
        r
    }

    /// The frame you see, without the invisible resize borders of Windows 10/11.
    fn visible_frame(hwnd: HWND) -> RECT {
        let mut f = RECT::default();
        // SAFETY: f is a RECT-sized out buffer.
        let got = unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                (&raw mut f).cast::<c_void>(),
                size_of::<RECT>() as u32,
            )
        };
        if got.is_err() {
            return window_rect(hwnd);
        }
        f
    }

    fn class_name(hwnd: HWND) -> String {
        let mut buf = [0u16; 64];
        // SAFETY: buf is a writable buffer.
        let n = unsafe { GetClassNameW(hwnd, &mut buf) };
        String::from_utf16_lossy(&buf[..usize::try_from(n).unwrap_or(0)])
    }

    fn is_shell_window(hwnd: HWND) -> bool {
        matches!(
            class_name(hwnd).as_str(),
            "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
        )
    }

    struct Monitor {
        handle: HMONITOR,
        work: Rect,
    }

    unsafe extern "system" fn monitor_cb(h: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
        // SAFETY: data is the &mut Vec passed by `monitors`, valid until EnumDisplayMonitors returns.
        let list = unsafe { &mut *(data.0 as *mut Vec<Monitor>) };
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..MONITORINFO::default()
        };
        // SAFETY: mi is a valid out pointer with its size set.
        if unsafe { GetMonitorInfoW(h, &raw mut mi) }.as_bool() {
            list.push(Monitor {
                handle: h,
                work: from_win(mi.rcWork),
            });
        }
        TRUE
    }

    /// Displays, left to right (then top to bottom).
    fn monitors() -> Vec<Monitor> {
        let mut list: Vec<Monitor> = Vec::new();
        // SAFETY: the callback only uses the Vec while this call runs.
        let _ = unsafe {
            EnumDisplayMonitors(None, None, Some(monitor_cb), LPARAM((&raw mut list) as isize))
        };
        list.sort_by_key(|m| (m.work.x, m.work.y));
        list
    }

    /// Places the window `target` (a handle number). Does nothing for a hidden, minimized or
    /// desktop/taskbar window.
    pub(crate) fn apply(action: SnapAction, target: isize) {
        let hwnd = handle(target);
        // SAFETY: plain queries on a handle; a stale one just answers false.
        let usable = target != 0
            && unsafe { IsWindowVisible(hwnd) }.as_bool()
            && !unsafe { IsIconic(hwnd) }.as_bool()
            && !is_shell_window(hwnd);
        if !usable {
            return;
        }
        // SAFETY: plain query.
        if unsafe { IsZoomed(hwnd) }.as_bool() {
            // A maximized window can't be resized.
            // SAFETY: plain call.
            let _ = unsafe { ShowWindow(hwnd, SW_RESTORE) };
        }
        let frame = from_win(visible_frame(hwnd));
        let mons = monitors();
        // SAFETY: plain query.
        let current = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
        let Some(i) = mons.iter().position(|m| m.handle == current) else {
            return;
        };
        let mut wa = mons[i].work;
        let goal = if action == SnapAction::NextDisplay {
            if mons.len() < 2 {
                return;
            }
            wa = mons[(i + 1) % mons.len()].work;
            map_to(frame, mons[i].work, wa)
        } else {
            place(action, wa, frame)
        };
        // Windows 10/11 have ~7px invisible borders: compensate so the visible edges fit the goal.
        let wr = window_rect(hwnd);
        let (l, t) = (frame.x - wr.left, frame.y - wr.top);
        let (r, b) = (wr.right - (frame.x + frame.w), wr.bottom - (frame.y + frame.h));
        // Twice: a screen of another DPI makes the app rescale after the first.
        for _ in 0..2 {
            // SAFETY: plain call on a window of another process; it may refuse (elevated window).
            let _ = unsafe {
                SetWindowPos(
                    hwnd,
                    None,
                    goal.x - l,
                    goal.y - t,
                    goal.w + l + r,
                    goal.h + t + b,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                )
            };
        }
        let got = from_win(visible_frame(hwnd));
        if got.w > goal.w || got.h > goal.h {
            let (x, y) = fit_inside(goal, got.w, got.h, wa);
            // SAFETY: as above.
            let _ = unsafe {
                SetWindowPos(hwnd, None, x - l, y - t, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE)
            };
        }
    }

    /// Brings a window of the list forward (restoring it when minimized).
    pub(crate) fn activate(target: isize) {
        let hwnd = handle(target);
        // SAFETY: plain calls on a handle; a stale one just fails.
        unsafe {
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            }
            let _ = SetForegroundWindow(hwnd);
        }
    }

    fn process_path(pid: u32) -> String {
        // SAFETY: plain call.
        let Ok(process) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }) else {
            return String::new();
        };
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        // SAFETY: buf and len describe the same writable buffer.
        let ok = unsafe {
            QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &raw mut len)
        };
        // SAFETY: the handle opened above.
        let _ = unsafe { CloseHandle(process) };
        if ok.is_err() {
            return String::new();
        }
        String::from_utf16_lossy(&buf[..len as usize])
    }

    /// Alt+Tab's filter: visible, titled, not owned or tool windows, not cloaked by DWM (another
    /// virtual desktop, a suspended UWP app), not the app's own.
    fn alt_tab_window(h: HWND, own: u32) -> Option<OpenWindow> {
        // SAFETY: plain queries on a handle from EnumWindows.
        if !unsafe { IsWindowVisible(h) }.as_bool() {
            return None;
        }
        // SAFETY: as above.
        if unsafe { GetWindow(h, GW_OWNER) }.is_ok_and(|owner| !owner.0.is_null()) {
            return None;
        }
        // SAFETY: as above.
        let ex = unsafe { GetWindowLongW(h, GWL_EXSTYLE) } as u32;
        if ex & WS_EX_TOOLWINDOW.0 != 0 && ex & WS_EX_APPWINDOW.0 == 0 {
            return None;
        }
        let mut cloaked = 0i32;
        // SAFETY: cloaked is a 4-byte out buffer.
        let got = unsafe {
            DwmGetWindowAttribute(h, DWMWA_CLOAKED, (&raw mut cloaked).cast::<c_void>(), 4)
        };
        if got.is_ok() && cloaked != 0 {
            return None;
        }
        let mut pid = 0u32;
        // SAFETY: pid is a valid out pointer.
        let _ = unsafe { GetWindowThreadProcessId(h, Some(&raw mut pid)) };
        if pid == own {
            return None;
        }
        // SAFETY: plain query.
        let n = usize::try_from(unsafe { GetWindowTextLengthW(h) }).unwrap_or(0);
        if n == 0 {
            return None;
        }
        let mut buf = vec![0u16; n + 1];
        // SAFETY: buf is a writable buffer of n + 1.
        let copied = usize::try_from(unsafe { GetWindowTextW(h, &mut buf) }).unwrap_or(0);
        let title = String::from_utf16_lossy(&buf[..copied]);
        if title == "Program Manager" {
            return None; // the desktop
        }
        Some(OpenWindow {
            hwnd: h.0 as isize,
            title,
            exe: process_path(pid),
        })
    }

    unsafe extern "system" fn window_cb(h: HWND, data: LPARAM) -> BOOL {
        // SAFETY: data is the &mut Vec passed by `list_windows`, valid until EnumWindows returns.
        let list = unsafe { &mut *(data.0 as *mut Vec<OpenWindow>) };
        // SAFETY: no arguments.
        let own = unsafe { GetCurrentProcessId() };
        if let Some(w) = alt_tab_window(h, own) {
            list.push(w);
        }
        TRUE
    }

    /// The open windows, in z-order. A snapshot: take a new one each time the palette opens.
    pub(crate) fn list_windows() -> Vec<OpenWindow> {
        let mut list: Vec<OpenWindow> = Vec::new();
        // SAFETY: the callback only uses the Vec while this call runs.
        let _ = unsafe { EnumWindows(Some(window_cb), LPARAM((&raw mut list) as isize)) };
        list
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WA: Rect = rect(0, 40, 1920, 1000);
    const CUR: Rect = rect(100, 100, 800, 600);

    #[test]
    fn halves_and_quarters_tile_the_work_area() {
        assert_eq!(place(SnapAction::LeftHalf, WA, CUR), rect(0, 40, 960, 1000));
        assert_eq!(place(SnapAction::RightHalf, WA, CUR), rect(960, 40, 960, 1000));
        assert_eq!(place(SnapAction::TopHalf, WA, CUR), rect(0, 40, 1920, 500));
        assert_eq!(place(SnapAction::BottomRight, WA, CUR), rect(960, 540, 960, 500));
    }

    #[test]
    fn odd_widths_leave_no_gap() {
        let wa = rect(0, 0, 1921, 1001);
        let l = place(SnapAction::LeftHalf, wa, CUR);
        let r = place(SnapAction::RightHalf, wa, CUR);
        assert_eq!(l.x + l.w, r.x);
        assert_eq!(r.x + r.w, 1921);
        let third = place(SnapAction::RightThird, wa, CUR);
        assert_eq!(third.x + third.w, 1921);
    }

    #[test]
    fn thirds_and_two_thirds() {
        assert_eq!(place(SnapAction::CenterThird, WA, CUR), rect(640, 40, 640, 1000));
        assert_eq!(place(SnapAction::LeftTwoThirds, WA, CUR), rect(0, 40, 1280, 1000));
        assert_eq!(place(SnapAction::RightTwoThirds, WA, CUR), rect(640, 40, 1280, 1000));
    }

    #[test]
    fn center_keeps_size_but_never_exceeds_the_area() {
        assert_eq!(place(SnapAction::Center, WA, CUR), rect(560, 240, 800, 600));
        let huge = rect(0, 0, 5000, 5000);
        assert_eq!(place(SnapAction::Center, WA, huge), WA);
        assert_eq!(place(SnapAction::AlmostMaximize, WA, CUR), rect(96, 90, 1728, 900));
        assert_eq!(place(SnapAction::Maximize, WA, CUR), WA);
    }

    #[test]
    fn moving_to_another_display_keeps_relative_place() {
        let from = rect(0, 0, 1920, 1080);
        let to = rect(1920, 0, 960, 540);
        let r = map_to(rect(960, 540, 960, 540), from, to);
        assert_eq!(r, rect(2400, 270, 480, 270));
    }

    #[test]
    fn a_window_that_will_not_shrink_is_pushed_inside() {
        let target = rect(1500, 40, 420, 1000);
        assert_eq!(fit_inside(target, 600, 1000, WA), (1320, 40));
        assert_eq!(fit_inside(rect(0, 40, 10, 10), 5000, 5000, WA), (0, 40));
    }

    #[test]
    fn every_action_has_a_unique_id_and_key() {
        let mut ids: Vec<_> = SnapAction::ALL.iter().map(|a| a.id()).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), SnapAction::ALL.len());
        let mut keys: Vec<_> = SnapAction::ALL.iter().filter_map(|a| a.default_hotkey()).collect();
        let n = keys.len();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), n);
    }
}
