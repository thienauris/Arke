//! "Scrolling window capture": the box that scrolls under a point of the screen, as FastStone's
//! "Capture Scrolling Window" highlights it. Arke's own windows (the overlay doing the asking) are
//! looked through. In order:
//!
//! 1. a Chromium browser (or Electron app): the page's own window, without tabs and toolbar;
//! 2. a window with a vertical scrollbar of its own (`WS_VSCROLL`);
//! 3. the innermost element UI Automation says scrolls vertically (`ScrollPattern`);
//! 4. else the window under the point.

use crate::shot::Region;

/// What was found under the point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Picked {
    /// Physical pixels on the desktop.
    pub(crate) region: Region,
    /// How it was found, for the log.
    pub(crate) how: &'static str,
}

/// Smaller than this is not worth scrolling (a scrollbar of a one-line field).
const SMALLEST: i32 = 60;

/// The scrollable box at (`x`, `y`). Asks other programs, so it can take a moment: not for the
/// UI thread.
pub(crate) fn at(x: i32, y: i32) -> Option<Picked> {
    #[cfg(windows)]
    return win::at(x, y);
    #[cfg(not(windows))]
    {
        let _ = (x, y);
        None
    }
}

#[cfg(windows)]
mod win {
    use std::ffi::c_void;

    use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
    use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
    use windows::Win32::Graphics::Gdi::ClientToScreen;
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
    };
    use windows::Win32::System::Threading::GetCurrentProcessId;
    use windows::Win32::UI::Accessibility::{
        CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationScrollPattern, UIA_ScrollPatternId,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumChildWindows, GW_CHILD, GW_HWNDNEXT, GWL_EXSTYLE, GWL_STYLE, GetClassNameW, GetClientRect,
        GetDesktopWindow, GetShellWindow, GetWindow, GetWindowLongW, GetWindowRect, GetWindowThreadProcessId,
        IsIconic, IsWindowVisible, WS_EX_TRANSPARENT, WS_VSCROLL,
    };
    use windows::core::BOOL;

    use super::{Picked, Region, SMALLEST};

    fn region(r: RECT) -> Region {
        Region::new(r.left, r.top, r.right - r.left, r.bottom - r.top)
    }

    fn big_enough(r: &Region) -> bool {
        r.w >= SMALLEST && r.h >= SMALLEST
    }

    fn class(hwnd: HWND) -> String {
        let mut name = [0u16; 64];
        // SAFETY: a buffer on the stack.
        let n = unsafe { GetClassNameW(hwnd, &mut name) }.max(0) as usize;
        String::from_utf16_lossy(&name[..n.min(64)])
    }

    fn rect_of(hwnd: HWND) -> Option<Region> {
        let mut r = RECT::default();
        // SAFETY: a stack out-parameter; a stale handle only fails.
        unsafe { GetWindowRect(hwnd, &mut r) }.ok()?;
        Some(region(r))
    }

    /// The window's inside, without its frame and scrollbars.
    fn client_of(hwnd: HWND) -> Option<Region> {
        let mut r = RECT::default();
        let mut corner = POINT::default();
        // SAFETY: stack out-parameters; a stale handle only fails.
        unsafe {
            GetClientRect(hwnd, &mut r).ok()?;
            if !ClientToScreen(hwnd, &mut corner).as_bool() {
                return None;
            }
        }
        Some(Region::new(corner.x, corner.y, r.right - r.left, r.bottom - r.top))
    }

    /// The topmost window of another program at the point.
    fn top_window(x: i32, y: i32) -> Option<HWND> {
        // SAFETY: plain Win32 queries on handles just read, out-parameters on the stack.
        unsafe {
            let mut next = GetWindow(GetDesktopWindow(), GW_CHILD).ok();
            for _ in 0..2000 {
                let hwnd = next?;
                next = GetWindow(hwnd, GW_HWNDNEXT).ok();
                if hwnd == GetShellWindow() || !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
                    continue;
                }
                if GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TRANSPARENT.0 != 0 {
                    continue;
                }
                let mut pid = 0u32;
                GetWindowThreadProcessId(hwnd, Some(&mut pid));
                if pid == GetCurrentProcessId() {
                    continue;
                }
                let mut cloaked = 0u32;
                if DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, (&raw mut cloaked).cast::<c_void>(), 4).is_ok() && cloaked != 0 {
                    continue;
                }
                if rect_of(hwnd).is_some_and(|r| r.contains(x, y)) {
                    return Some(hwnd);
                }
            }
            None
        }
    }

    unsafe extern "system" fn collect(hwnd: HWND, out: LPARAM) -> BOOL {
        // SAFETY: `out` is the vector `children` passed, alive during the enumeration.
        let out = unsafe { &mut *(out.0 as *mut Vec<HWND>) };
        out.push(hwnd);
        BOOL(1)
    }

    /// The shown windows inside `top` that hold the point, the smallest first.
    fn children(top: HWND, x: i32, y: i32) -> Vec<(HWND, Region)> {
        let mut all: Vec<HWND> = Vec::new();
        // SAFETY: the callback only touches `all`, which outlives the call.
        let _ = unsafe { EnumChildWindows(Some(top), Some(collect), LPARAM(&mut all as *mut _ as isize)) };
        let mut inside: Vec<(HWND, Region)> = all
            .into_iter()
            // SAFETY: a plain query.
            .filter(|h| unsafe { IsWindowVisible(*h) }.as_bool())
            .filter_map(|h| rect_of(h).map(|r| (h, r)))
            .filter(|(_, r)| r.contains(x, y))
            .collect();
        inside.sort_by_key(|(_, r)| i64::from(r.w) * i64::from(r.h));
        inside
    }

    /// The innermost element at the point that scrolls vertically.
    fn automation(top: HWND, x: i32, y: i32) -> Option<Region> {
        // SAFETY: COM calls on this thread, between CoInitializeEx and CoUninitialize.
        unsafe {
            let initialised = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
            let found = walk(top, x, y);
            if initialised {
                CoUninitialize();
            }
            found
        }
    }

    /// # Safety
    /// COM must be initialised on this thread.
    unsafe fn walk(top: HWND, x: i32, y: i32) -> Option<Region> {
        let bounds = |el: &IUIAutomationElement| {
            // SAFETY: a property of a live element.
            unsafe { el.CurrentBoundingRectangle() }.ok().map(region)
        };
        // SAFETY: the caller initialised COM; every pointer is an interface just returned.
        unsafe {
            let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?;
            let walker = uia.ControlViewWalker().ok()?;
            let mut element = uia.ElementFromHandle(top).ok()?;
            let mut found = None;
            for _ in 0..40 {
                let scrolls = element
                    .GetCurrentPatternAs::<IUIAutomationScrollPattern>(UIA_ScrollPatternId)
                    .and_then(|p| p.CurrentVerticallyScrollable())
                    .is_ok_and(|b| b.as_bool());
                if scrolls && let Some(r) = bounds(&element).filter(big_enough) {
                    found = Some(r);
                }
                let mut child = walker.GetFirstChildElement(&element).ok();
                let mut deeper = None;
                for _ in 0..500 {
                    let Some(c) = child else { break };
                    if bounds(&c).is_some_and(|r| r.contains(x, y)) {
                        deeper = Some(c);
                        break;
                    }
                    child = walker.GetNextSiblingElement(&c).ok();
                }
                let Some(d) = deeper else { break };
                element = d;
            }
            found
        }
    }

    pub(super) fn at(x: i32, y: i32) -> Option<Picked> {
        let top = top_window(x, y)?;
        if matches!(class(top).as_str(), "Progman" | "WorkerW") {
            return None;
        }
        let children = children(top, x, y);
        // Never past the window itself: an element can reach beyond what shows.
        let picked = |found: Region, how: &'static str| -> Option<Picked> {
            Some(Picked { region: found.intersect(&rect_of(top)?), how })
        };
        if let Some((_, r)) = children.iter().find(|(h, r)| class(*h) == "Chrome_RenderWidgetHostHWND" && big_enough(r)) {
            return picked(*r, "browser page");
        }
        let with_bar = children
            .iter()
            .map(|c| c.0)
            .chain([top])
            // SAFETY: a plain query.
            .filter(|h| unsafe { GetWindowLongW(*h, GWL_STYLE) } as u32 & WS_VSCROLL.0 != 0)
            .find_map(|h| client_of(h).filter(big_enough));
        if let Some(r) = with_bar {
            return picked(r, "window with a scrollbar");
        }
        if let Some(r) = automation(top, x, y) {
            return picked(r, "scrollable element");
        }
        match children.iter().find(|(_, r)| big_enough(r)) {
            Some((_, r)) => picked(*r, "child window"),
            None => picked(rect_of(top)?, "window"),
        }
    }
}
