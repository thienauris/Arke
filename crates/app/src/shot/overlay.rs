//! The full-screen selection overlay (Ctrl+Print): the screenshot of the monitor under the
//! cursor, dimmed outside the selection, drag to select, drag the edges/corners to resize
//! (Shift: symmetric), drag inside to move, arrows nudge, Enter / double click keeps it,
//! Esc closes (`capture.go`: `newCapture`, `paint`, `pointerDown/Drag/Up`, `key`).
//!
//! The screenshot is taken *before* the window exists (off the UI thread), so the overlay is
//! never in it. The window is placed with Win32 only after GPUI has released its borrow
//! (`place`, like `launcher/winpos.rs`) and sized with `Window::resize`.

use std::sync::Arc;
use std::time::Duration;

use gpui::{
    App, Bounds, Context, CursorStyle, FocusHandle, Focusable, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ObjectFit, Render, RenderImage, Rgba, Window, WindowKind, WindowOptions, div, img,
    point, prelude::*, px, rgba, size,
};

use super::sel::{self, Rect};
use super::{Capture, MonitorInfo, Region, Source};

/// How the overlay is put up.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Mode {
    /// Covers the monitor and takes the focus.
    Foreground,
    /// The self-test: a sliver at the screen's corner, no focus taken.
    Probe,
    /// Another monitor's overlay while the cursor's has the focus: covers it, takes nothing.
    Secondary,
}

const HANDLE: f32 = BUTTON_HANDLE;
const BUTTON_HANDLE: f32 = sel::BUTTON * 0.3;

/// What the overlay looks like, read from `flameshot.ini` when it opens
/// (`contrastOpacity`, `uiColor`, `showSelectionGeometry`, `showSelectionGeometryHideTime`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Look {
    /// Alpha of the dimming outside the selection, 0..=255.
    pub(crate) dim: u8,
    pub(crate) accent: [u8; 3],
    /// Where the size badge goes (0 none .. 5 centre).
    pub(crate) geometry: i32,
    /// How long the badge stays after a change, ms; 0 keeps it.
    pub(crate) hide_ms: i32,
}

impl Look {
    pub(crate) fn from_config() -> Self {
        super::config::with(|c| {
            let col = super::config::parse_color(&c.color("uiColor", super::config::DEFAULT_UI_COLOR))
                .unwrap_or([0x14, 0xb8, 0xa6, 255]);
            Self {
                dim: c.opacity().clamp(0, 255) as u8,
                accent: [col[0], col[1], col[2]],
                geometry: c.int("showSelectionGeometry", 4, 0, 5),
                hide_ms: c.int("showSelectionGeometryHideTime", 3000, 0, i32::MAX),
            }
        })
    }

    fn accent(&self, alpha: u8) -> Rgba {
        let [r, g, b] = self.accent;
        rgba((u32::from(r) << 24) | (u32::from(g) << 16) | (u32::from(b) << 8) | u32::from(alpha))
    }
}

/// What was grabbed, ready to be shown.
pub(crate) struct Shot {
    pub(crate) image: Arc<image::RgbaImage>,
    pub(crate) texture: Arc<RenderImage>,
    pub(crate) monitor: MonitorInfo,
    pub(crate) monitors: Vec<MonitorInfo>,
    pub(crate) source: Source,
}

/// Grabs the monitor under the cursor and makes its texture. Call it off the UI thread.
pub(crate) fn grab_monitor() -> Option<Shot> {
    let monitors = super::monitors();
    let monitor = super::monitor_at_cursor()?;
    let image = super::grab_region(monitor.bounds)?;
    let mut bgra = image.as_raw().clone();
    for p in bgra.as_chunks_mut::<4>().0 {
        p.swap(0, 2);
    }
    let buffer = image::RgbaImage::from_raw(image.width(), image.height(), bgra)?;
    let texture = Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]));
    Some(Shot { image: Arc::new(image), texture, monitor, monitors, source: Source::Region })
}

/// Grabs every monitor (the one under the cursor first) with its texture. Off the UI thread.
pub(crate) fn grab_all() -> Vec<Shot> {
    let monitors = super::monitors();
    let cursor = super::monitor_at_cursor();
    let mut out: Vec<Shot> = monitors
        .iter()
        .filter_map(|m| {
            let image = super::grab_region(m.bounds)?;
            let mut bgra = image.as_raw().clone();
            for p in bgra.as_chunks_mut::<4>().0 {
                p.swap(0, 2);
            }
            let buffer = image::RgbaImage::from_raw(image.width(), image.height(), bgra)?;
            let texture = Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]));
            Some(Shot { image: Arc::new(image), texture, monitor: m.clone(), monitors: monitors.clone(), source: Source::Region })
        })
        .collect();
    if let Some(c) = cursor {
        out.sort_by_key(|s| s.monitor.bounds != c.bounds);
    }
    out
}

/// Windows of one capture: closing one closes them all.
pub(crate) type Group = Arc<std::sync::Mutex<Vec<gpui::AnyWindowHandle>>>;

/// Ctrl+Print: grabs every monitor in the background, then covers each with an overlay.
pub(crate) fn start(cx: &mut App) {
    cx.spawn(async move |cx| {
        let shots = cx.background_executor().spawn(async { grab_all() }).await;
        if shots.is_empty() {
            log::warn!("shot: the screen could not be grabbed");
            return;
        }
        cx.update(|cx| {
            let group = Group::default();
            for (i, shot) in shots.into_iter().enumerate() {
                let mode = if i == 0 { Mode::Foreground } else { Mode::Secondary };
                if let Some(handle) = open_in(shot, mode, Some(group.clone()), cx) {
                    if let Ok(mut g) = group.lock() {
                        g.push(handle.into());
                    }
                }
            }
        });
    })
    .detach();
}

/// Makes the overlay window for `shot` and puts it up.
pub(crate) fn open(shot: Shot, mode: Mode, cx: &mut App) -> Option<gpui::WindowHandle<Overlay>> {
    open_in(shot, mode, None, cx)
}

fn open_in(shot: Shot, mode: Mode, group: Option<Group>, cx: &mut App) -> Option<gpui::WindowHandle<Overlay>> {
    let scale = shot.monitor.scale();
    let b = shot.monitor.bounds;
    let (lw, lh) = (b.w as f32 / scale, b.h as f32 / scale);
    let options = WindowOptions {
        window_bounds: Some(gpui::WindowBounds::Windowed(Bounds::new(
            point(px(b.x as f32 / scale), px(b.y as f32 / scale)),
            size(px(lw), px(lh)),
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
        .open_window(options, move |_, cx| cx.new(|cx| Overlay::new(shot, mode, group, cx)))
        .inspect_err(|err| log::warn!("shot: cannot make the overlay window: {err:#}"))
        .ok()?;
    let _ = handle.update(cx, |view, window, cx| view.present(lw, lh, window, cx));
    Some(handle)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Drag {
    None,
    NewSel,
    Sel,
}

pub(crate) struct Overlay {
    shot: Shot,
    mode: Mode,
    focus: FocusHandle,
    group: Option<Group>,
    sel: Rect,
    has_sel: bool,
    drag: Drag,
    side: u8,
    from: (f32, f32),
    start: Rect,
    moved: bool,
    look: Look,
    /// The badge shows until then (always when `hide_ms` is 0).
    badge_until: Option<std::time::Instant>,
    timer_armed: bool,
    mouse: (f32, f32),
    /// Logical size of the viewport, as last laid out.
    view: (f32, f32),
    renders: usize,
    done: bool,
}

impl Overlay {
    fn new(shot: Shot, mode: Mode, group: Option<Group>, cx: &mut Context<Self>) -> Self {
        Self {
            shot,
            mode,
            focus: cx.focus_handle(),
            group,
            sel: Rect::default(),
            has_sel: false,
            drag: Drag::None,
            side: sel::SIDE_NONE,
            from: (0.0, 0.0),
            start: Rect::default(),
            moved: false,
            look: Look::from_config(),
            badge_until: None,
            timer_armed: false,
            mouse: (0.0, 0.0),
            view: (0.0, 0.0),
            renders: 0,
            done: false,
        }
    }

    /// Sizes the window (GPUI's resize), then places and shows it with Win32 once GPUI has
    /// released the app.
    fn present(&mut self, lw: f32, lh: f32, window: &mut Window, cx: &mut Context<Self>) {
        window.resize(size(px(lw), px(lh)));
        if let Some(target) = place::target(window) {
            target.show(cx, self.shot.monitor.bounds, self.mode);
        }
        if self.mode != Mode::Probe {
            window.focus(&self.focus, cx);
        }
        cx.notify();
    }

    fn touch_badge(&mut self) {
        self.badge_until = Some(std::time::Instant::now() + Duration::from_millis(self.look.hide_ms as u64));
    }

    pub(crate) fn look(&self) -> Look {
        self.look
    }

    /// Whether the size badge is up now.
    pub(crate) fn badge_visible(&self) -> bool {
        self.has_sel
            && self.look.geometry != 0
            && (self.look.hide_ms == 0 || self.badge_until.is_some_and(|t| std::time::Instant::now() < t))
    }

    fn bounds(&self) -> Rect {
        Rect::new(0.0, 0.0, self.view.0, self.view.1)
    }

    /// Physical pixels per logical pixel of the viewport (what really maps the selection).
    fn k(&self) -> f32 {
        if self.view.0 > 0.0 { self.shot.image.width() as f32 / self.view.0 } else { 1.0 }
    }

    /// The selection in physical pixels of the monitor.
    pub(crate) fn selection(&self) -> Region {
        let full = Region::new(0, 0, self.shot.image.width() as i32, self.shot.image.height() as i32);
        if !self.has_sel || self.sel.w < 1.0 || self.sel.h < 1.0 {
            return full;
        }
        sel::to_physical(self.sel, self.k()).intersect(&full)
    }

    /// Viewport (logical), its scale, the monitor's physical size: for the self-test.
    pub(crate) fn diagnostics(&self) -> (f32, f32, f32, i32, i32, usize) {
        (self.view.0, self.view.1, self.k(), self.shot.monitor.bounds.w, self.shot.monitor.bounds.h, self.renders)
    }

    // ------------------------------------------------------------ pointer

    pub(crate) fn pointer_down(&mut self, x: f32, y: f32) {
        self.from = (x, y);
        self.moved = false;
        let side = sel::mouse_side(self.sel, self.has_sel, x, y);
        if side != sel::SIDE_NONE {
            self.drag = Drag::Sel;
            self.side = side;
            self.start = self.sel;
        } else {
            self.drag = Drag::NewSel;
            self.side = sel::SIDE_BOTTOM | sel::SIDE_RIGHT;
        }
    }

    pub(crate) fn pointer_move(&mut self, x: f32, y: f32, shift: bool) {
        self.mouse = (x, y);
        let d = (x - self.from.0, y - self.from.1);
        if !self.moved && d.0.abs() + d.1.abs() > 3.0 {
            self.moved = true;
        }
        match self.drag {
            Drag::None => {}
            Drag::NewSel => {
                if !self.moved {
                    return;
                }
                self.has_sel = true;
                self.start = Rect::new(self.from.0, self.from.1, 0.0, 0.0);
                self.drag = Drag::Sel;
                self.sel = sel::resize(self.start, self.side, self.from, (x, y), shift, self.bounds());
                self.touch_badge();
            }
            Drag::Sel => {
                self.sel = if self.side == sel::SIDE_CENTER {
                    sel::translate(self.start, d, self.bounds())
                } else {
                    sel::resize(self.start, self.side, self.from, (x, y), shift, self.bounds())
                };
                self.touch_badge();
            }
        }
    }

    pub(crate) fn pointer_up(&mut self) {
        match self.drag {
            Drag::NewSel => {
                if !self.moved && self.has_sel && sel::mouse_side(self.sel, true, self.from.0, self.from.1) == sel::SIDE_NONE {
                    self.has_sel = false; // a click outside hides the selection, like Flameshot
                }
            }
            Drag::Sel => {
                if self.sel.w < 1.0 || self.sel.h < 1.0 {
                    self.has_sel = false;
                }
            }
            Drag::None => {}
        }
        self.drag = Drag::None;
    }

    fn select_all(&mut self) {
        self.has_sel = true;
        self.sel = self.bounds();
        self.touch_badge();
    }

    fn nudge(&mut self, l: f32, t: f32, r: f32, b: f32) {
        if self.has_sel {
            self.sel = sel::nudge(self.sel, l, t, r, b, self.bounds());
            self.touch_badge();
        }
    }

    fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let m = e.keystroke.modifiers;
        // Shift resizes, plain moves, one pixel (ten with Ctrl).
        let step = if m.control { 10.0 } else { 1.0 };
        match e.keystroke.key.as_str() {
            "escape" => self.close(window, cx),
            "enter" => self.accept(window, cx),
            "a" if m.control => self.select_all(),
            "left" if m.shift => self.nudge(0.0, 0.0, -step, 0.0),
            "right" if m.shift => self.nudge(0.0, 0.0, step, 0.0),
            "up" if m.shift => self.nudge(0.0, 0.0, 0.0, -step),
            "down" if m.shift => self.nudge(0.0, 0.0, 0.0, step),
            "left" => self.nudge(-step, 0.0, -step, 0.0),
            "right" => self.nudge(step, 0.0, step, 0.0),
            "up" => self.nudge(0.0, -step, 0.0, -step),
            "down" => self.nudge(0.0, step, 0.0, step),
            _ => return,
        }
        cx.notify();
    }

    // ------------------------------------------------------------- ending

    pub(crate) fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.done = true;
        window.remove_window();
        // The other monitors' overlays go too, once GPUI has released this window.
        if let Some(group) = self.group.take() {
            cx.defer(move |cx| {
                let handles = group.lock().map(|g| g.clone()).unwrap_or_default();
                for h in handles {
                    let _ = h.update(cx, |_, window, _| window.remove_window());
                }
            });
        }
    }

    /// Keeps the selection (or the whole monitor): crops in the background and hands the
    /// capture to the editor.
    pub(crate) fn accept(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.done {
            return;
        }
        let local = self.selection();
        let image = Arc::clone(&self.shot.image);
        let monitors = self.shot.monitors.clone();
        let origin = self.shot.monitor.bounds;
        let source = self.shot.source;
        self.close(window, cx);
        cx.background_executor()
            .spawn(async move {
                let cropped = image::imageops::crop_imm(&*image, local.x as u32, local.y as u32, local.w as u32, local.h as u32)
                    .to_image();
                let capture = Capture {
                    image: Arc::new(cropped),
                    region: local.translate(origin.x, origin.y),
                    monitors,
                    source,
                };
                if let Some(path) = super::open_editor(capture) {
                    log::info!("shot: saved to {}", path.display());
                }
            })
            .detach();
    }

    fn cursor(&self) -> CursorStyle {
        let side = if self.drag == Drag::None {
            sel::mouse_side(self.sel, self.has_sel, self.mouse.0, self.mouse.1)
        } else {
            self.side
        };
        match side {
            s if s == sel::SIDE_TOP | sel::SIDE_LEFT || s == sel::SIDE_BOTTOM | sel::SIDE_RIGHT => {
                CursorStyle::ResizeUpLeftDownRight
            }
            s if s == sel::SIDE_TOP | sel::SIDE_RIGHT || s == sel::SIDE_BOTTOM | sel::SIDE_LEFT => {
                CursorStyle::ResizeUpRightDownLeft
            }
            sel::SIDE_LEFT | sel::SIDE_RIGHT => CursorStyle::ResizeLeftRight,
            sel::SIDE_TOP | sel::SIDE_BOTTOM => CursorStyle::ResizeUpDown,
            sel::SIDE_CENTER => CursorStyle::ClosedHand,
            _ => CursorStyle::Crosshair,
        }
    }

    // --------------------------------------------------- self-test helpers

    /// The self-test drags from `a` to `b` (fractions of the viewport) as the mouse would.
    pub(crate) fn sim_drag(&mut self, a: (f32, f32), b: (f32, f32), cx: &mut Context<Self>) {
        let (w, h) = self.view;
        self.pointer_down(a.0 * w, a.1 * h);
        self.pointer_move((a.0 + (b.0 - a.0) / 2.0) * w, (a.1 + (b.1 - a.1) / 2.0) * h, false);
        self.pointer_move(b.0 * w, b.1 * h, false);
        self.pointer_up();
        cx.notify();
    }

    pub(crate) fn has_selection(&self) -> bool {
        self.has_sel
    }
}

impl Focusable for Overlay {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn fill(x: f32, y: f32, w: f32, h: f32, color: Rgba) -> gpui::Div {
    div().absolute().left(px(x)).top(px(y)).w(px(w.max(0.0))).h(px(h.max(0.0))).bg(color)
}

impl Render for Overlay {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let vp = window.viewport_size();
        self.view = (f32::from(vp.width), f32::from(vp.height));
        self.renders += 1;
        let (w, h) = self.view;
        let look = self.look;
        let dim = rgba(u32::from(look.dim));
        let accent = look.accent(0xFF);
        if self.badge_visible() && look.hide_ms > 0 && !self.timer_armed {
            if let Some(until) = self.badge_until {
                self.timer_armed = true;
                let wait = until.saturating_duration_since(std::time::Instant::now());
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(wait).await;
                    let _ = this.update(cx, |this, cx| {
                        this.timer_armed = false;
                        cx.notify();
                    });
                })
                .detach();
            }
        }
        let mut root = div()
            .id("shot-overlay")
            .key_context("ShotOverlay")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(rgba(0x000000FF))
            .cursor(self.cursor())
            .child(img(Arc::clone(&self.shot.texture)).absolute().left(px(0.)).top(px(0.)).size_full().object_fit(ObjectFit::Fill))
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| this.on_key(e, window, cx)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, window, cx| {
                    window.focus(&this.focus, cx);
                    let (x, y) = (f32::from(e.position.x), f32::from(e.position.y));
                    if e.click_count >= 2 && this.has_sel && this.sel.contains(x, y) {
                        this.accept(window, cx);
                        return;
                    }
                    this.pointer_down(x, y);
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                let (x, y) = (f32::from(e.position.x), f32::from(e.position.y));
                if e.pressed_button == Some(MouseButton::Left) {
                    this.pointer_move(x, y, e.modifiers.shift);
                } else {
                    this.mouse = (x, y);
                }
                cx.notify();
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    this.pointer_up();
                    cx.notify();
                }),
            );
        if self.has_sel {
            let s = self.sel;
            root = root
                .child(fill(0.0, 0.0, w, s.y, dim))
                .child(fill(0.0, s.y + s.h, w, h - s.y - s.h, dim))
                .child(fill(0.0, s.y, s.x, s.h, dim))
                .child(fill(s.x + s.w, s.y, w - s.x - s.w, s.h, dim))
                .child(
                    div()
                        .absolute()
                        .left(px(s.x))
                        .top(px(s.y))
                        .w(px(s.w))
                        .h(px(s.h))
                        .border_1()
                        .border_color(accent),
                );
            for (fx, fy) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0), (0.0, 0.5), (0.5, 0.0), (1.0, 0.5), (0.5, 1.0)] {
                root = root.child(
                    div()
                        .absolute()
                        .left(px(s.x + s.w * fx - HANDLE / 2.0))
                        .top(px(s.y + s.h * fy - HANDLE / 2.0))
                        .w(px(HANDLE))
                        .h(px(HANDLE))
                        .rounded_full()
                        .bg(accent),
                );
            }
            // "WxH+X+Y" in physical pixels, where `showSelectionGeometry` says (default: bottom-right).
            let text = sel::geometry_text(s, self.k());
            let (bw, bh) = (text.len() as f32 * 7.0 + 12.0, 22.0);
            if let Some((bx, by)) = sel::badge_origin(look.geometry, s, bw, bh).filter(|_| self.badge_visible()) {
                root = root.child(
                    div()
                        .absolute()
                        .left(px(bx.max(0.0)))
                        .top(px(by.max(0.0)))
                        .w(px(bw))
                        .h(px(bh))
                        .px(px(6.))
                        .flex()
                        .items_center()
                        .bg(look.accent(0xC8))
                        .text_size(px(12.))
                        .text_color(rgba(0xFFFFFFFF))
                        .child(text),
                );
            }
        } else {
            root = root.child(fill(0.0, 0.0, w, h, dim));
        }
        root
    }
}

mod place {
    //! Win32 placement, deferred past GPUI's borrow (see `launcher/winpos.rs`).
    use gpui::{App, Window};

    use super::Mode;
    use crate::shot::Region;

    #[derive(Clone, Copy)]
    pub(super) struct Target {
        #[cfg_attr(not(windows), allow(dead_code))]
        hwnd: isize,
    }

    pub(super) fn target(window: &Window) -> Option<Target> {
        #[cfg(windows)]
        {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            match HasWindowHandle::window_handle(window).ok()?.as_raw() {
                RawWindowHandle::Win32(h) => Some(Target { hwnd: h.hwnd.get() }),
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
        /// Puts the window at the monitor's top-left (a sliver at its bottom-right corner in
        /// the self-test), on top. Its size is GPUI's.
        pub(super) fn show(self, cx: &App, monitor: Region, mode: Mode) {
            cx.foreground_executor()
                .spawn(async move { imp::show(self.hwnd, monitor, mode) })
                .detach();
        }
    }

    #[cfg(windows)]
    mod imp {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{
            HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOSIZE, SWP_SHOWWINDOW, SetForegroundWindow, SetWindowPos,
        };

        use super::{Mode, Region};

        pub(super) fn show(hwnd: isize, monitor: Region, mode: Mode) {
            let hwnd = HWND(hwnd as *mut _);
            // SAFETY: plain Win32 calls on Arke's own window.
            unsafe {
                if mode == Mode::Secondary {
                    let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), monitor.x, monitor.y, 0, 0, SWP_SHOWWINDOW | SWP_NOACTIVATE | SWP_NOSIZE);
                    return;
                }
                if mode == Mode::Probe {
                    // Nearly all of it off the monitor's corner: a window wholly off screen is
                    // treated as hidden and never drawn, a sliver is enough.
                    let _ = SetWindowPos(
                        hwnd,
                        Some(HWND_TOPMOST),
                        monitor.right() - 24,
                        monitor.bottom() - 24,
                        0,
                        0,
                        SWP_SHOWWINDOW | SWP_NOACTIVATE | SWP_NOSIZE,
                    );
                    return;
                }
                let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), monitor.x, monitor.y, 0, 0, SWP_SHOWWINDOW | SWP_NOSIZE);
                let _ = SetForegroundWindow(hwnd);
            }
        }
    }

    #[cfg(not(windows))]
    mod imp {
        use super::{Mode, Region};
        pub(super) fn show(_: isize, _: Region, _: Mode) {}
    }
}
