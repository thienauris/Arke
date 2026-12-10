//! The small window shown while the page scrolls: frames, height, how to stop. It sits outside
//! the region, takes no focus (the page being scrolled keeps it) and asks Windows to leave it
//! out of screen captures, for a region that leaves no room beside it.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use gpui::{
    App, Bounds, Context, IntoElement, MouseButton, Render, SharedString, Window, WindowHandle, WindowKind,
    WindowOptions, div, point, prelude::*, px, rgb, size,
};

pub(crate) use super::backend::Progress;
use crate::shot::{MonitorInfo, Region};

/// Logical size.
const W: f32 = 440.0;
const H: f32 = 40.0;
/// Physical pixels between the region and the indicator.
const GAP: i32 = 8;
const REFRESH: Duration = Duration::from_millis(120);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Mode {
    Live,
    /// The self-test: a sliver at the monitor's corner.
    Probe,
}

/// Where a `w`×`h` window goes so that it covers nothing of `region`: below it, above it, right
/// or left of it, within `work`. When there is no room (the region is the whole screen) it goes
/// to the top right corner and the second value is `false`.
pub(crate) fn placement(region: Region, work: Region, w: i32, h: i32) -> (Region, bool) {
    let along_x = (region.x + (region.w - w) / 2).min(work.right() - w).max(work.x);
    let along_y = region.y.min(work.bottom() - h).max(work.y);
    let candidates = [
        Region::new(along_x, region.bottom() + GAP, w, h),
        Region::new(along_x, region.y - GAP - h, w, h),
        Region::new(region.right() + GAP, along_y, w, h),
        Region::new(region.x - GAP - w, along_y, w, h),
    ];
    for c in candidates {
        let inside = c.x >= work.x && c.y >= work.y && c.right() <= work.right() && c.bottom() <= work.bottom();
        if inside && c.intersect(&region).is_empty() {
            return (c, true);
        }
    }
    (Region::new(work.right() - w - GAP, work.y + GAP, w, h), false)
}

/// What the indicator says.
pub(crate) fn status_text(frames: u32, height: u32) -> String {
    format!("Đang chụp cuộn · {frames} khung · {height} px · Esc để dừng")
}

pub(crate) struct Indicator {
    progress: Arc<Progress>,
    stop: Arc<dyn Fn() + Send + Sync>,
    error: Option<String>,
}

impl Indicator {
    /// What is written now.
    pub(crate) fn text(&self) -> String {
        self.error.clone().unwrap_or_else(|| {
            status_text(self.progress.frames.load(Ordering::Relaxed), self.progress.height.load(Ordering::Relaxed))
        })
    }
}

impl Render for Indicator {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let stop = Arc::clone(&self.stop);
        div()
            .size_full()
            .flex()
            .items_center()
            .gap(px(10.0))
            .px(px(12.0))
            .bg(rgb(0x001c_1c1f))
            .border_1()
            .border_color(rgb(if self.error.is_some() { 0x00ef_4444 } else { 0x0014_b8a6 }))
            .text_size(px(13.0))
            .text_color(rgb(0x00ec_ecee))
            .child(div().flex_grow(1.0).overflow_hidden().child(SharedString::from(self.text())))
            .when(self.error.is_none(), |d| {
                d.child(
                    div()
                        .id("shot-scroll-stop")
                        .px(px(10.0))
                        .py(px(3.0))
                        .rounded_md()
                        .cursor_pointer()
                        .bg(rgb(0x0014_b8a6))
                        .text_color(rgb(0x0000_0000))
                        .child("Dừng")
                        .on_mouse_down(MouseButton::Left, move |_, _, _| stop()),
                )
            })
    }
}

/// Puts the indicator up beside `region`; `stop` is what its button does.
pub(crate) fn open(
    region: Region,
    monitor: &MonitorInfo,
    progress: Arc<Progress>,
    stop: Arc<dyn Fn() + Send + Sync>,
    mode: Mode,
    cx: &mut App,
) -> Option<WindowHandle<Indicator>> {
    let scale = monitor.scale();
    let (pw, ph) = ((W * scale).round() as i32, (H * scale).round() as i32);
    let (mut at, outside) = placement(region, monitor.work, pw, ph);
    if mode == Mode::Probe {
        at = Region::new(monitor.bounds.right() - 24, monitor.bounds.bottom() - 24, pw, ph);
    }
    let options = WindowOptions {
        window_bounds: Some(gpui::WindowBounds::Windowed(Bounds::new(
            point(px(at.x as f32 / scale), px(at.y as f32 / scale)),
            size(px(W), px(H)),
        ))),
        titlebar: None,
        focus: false,
        show: false,
        kind: WindowKind::PopUp,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        ..Default::default()
    };
    let handle = cx
        .open_window(options, move |_, cx| cx.new(|_| Indicator { progress, stop, error: None }))
        .inspect_err(|err| log::warn!("shot: cannot make the scrolling capture's indicator: {err:#}"))
        .ok()?;
    let _ = handle.update(cx, |_, window, cx| {
        if let Some(hwnd) = native(window) {
            // Win32 only after GPUI has released the window (`launcher/winpos.rs`).
            cx.foreground_executor().spawn(async move { show(hwnd, at, outside) }).detach();
        }
    });
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(REFRESH).await;
            if handle.update(cx, |_, _, cx| cx.notify()).is_err() {
                return;
            }
        }
    })
    .detach();
    Some(handle)
}

pub(crate) fn close(handle: Option<WindowHandle<Indicator>>, cx: &mut App) {
    if let Some(h) = handle {
        let _ = h.update(cx, |_, window, _| window.remove_window());
    }
}

/// Says why nothing was captured, then closes.
pub(crate) fn fail(handle: Option<WindowHandle<Indicator>>, message: String, after: Duration, cx: &mut App) {
    let Some(h) = handle else { return };
    let _ = h.update(cx, |view, _, cx| {
        view.error = Some(message);
        cx.notify();
    });
    cx.spawn(async move |cx| {
        cx.background_executor().timer(after).await;
        cx.update(|cx| close(Some(h), cx));
    })
    .detach();
}

fn native(window: &Window) -> Option<isize> {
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

#[cfg(windows)]
fn show(hwnd: isize, at: Region, outside: bool) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GetWindowLongPtrW, HWND_TOPMOST, SWP_NOACTIVATE, SWP_SHOWWINDOW, SetWindowDisplayAffinity,
        SetWindowLongPtrW, SetWindowPos, WDA_EXCLUDEFROMCAPTURE, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    };
    let hwnd = HWND(hwnd as *mut _);
    // SAFETY: plain Win32 calls on Arke's own window (a stale handle only fails).
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style | (WS_EX_NOACTIVATE.0 | WS_EX_TOOLWINDOW.0) as isize);
        let hidden = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE).is_ok();
        if !hidden && !outside {
            // It would end up in the picture: better none. Esc still stops.
            log::info!("shot: no room for the scrolling indicator outside the region");
            return;
        }
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), at.x, at.y, at.w, at.h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
    }
}

#[cfg(not(windows))]
fn show(_: isize, _: Region, _: bool) {}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK: Region = Region { x: 0, y: 0, w: 2880, h: 1740 };

    fn clear(region: Region) -> Region {
        let (at, outside) = placement(region, WORK, 660, 60);
        assert!(outside, "{region:?}");
        assert!(at.intersect(&region).is_empty(), "{at:?} covers {region:?}");
        assert!(at.x >= 0 && at.y >= 0 && at.right() <= WORK.w && at.bottom() <= WORK.h, "{at:?}");
        at
    }

    #[test]
    fn below_then_above_then_beside() {
        assert!(clear(Region::new(500, 200, 1000, 800)).y > 1000);
        assert!(clear(Region::new(500, 400, 1000, 1340)).bottom() < 400);
        assert!(clear(Region::new(100, 0, 1000, 1740)).x > 1100);
        assert!(clear(Region::new(1800, 0, 1080, 1740)).right() < 1800);
    }

    #[test]
    fn a_full_screen_region_has_no_room() {
        let (at, outside) = placement(WORK, WORK, 660, 60);
        assert!(!outside);
        assert!(at.right() <= WORK.w && at.y >= 0);
    }

    #[test]
    fn text_says_how_far_and_how_to_stop() {
        assert_eq!(status_text(3, 2400), "Đang chụp cuộn · 3 khung · 2400 px · Esc để dừng");
    }
}
