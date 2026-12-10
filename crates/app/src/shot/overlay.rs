//! The full-screen selection overlay (Ctrl+Print): the screenshot of the monitor under the
//! cursor, dimmed outside the selection, drag to select, drag the edges/corners to resize
//! (Shift: symmetric), drag inside to move, arrows nudge, Enter / double click keeps it,
//! Esc closes (`capture.go`: `newCapture`, `paint`, `pointerDown/Drag/Up`, `key`).
//!
//! The "Scrolling capture" button, or Enter on an overlay opened for a scrolling capture, closes the
//! overlay and hands the region to `scroll_ui`.
//!
//! Opened to pick a window ("Scrolling window capture"), there is nothing to drag: the box that scrolls
//! under the pointer is highlighted (`scroll/pick.rs`) and a click scrolls it.
//!
//! The screenshot is taken *before* the window exists (off the UI thread), so the overlay is
//! never in it. The window is placed with Win32 only after GPUI has released its borrow
//! (`place`, like `launcher/winpos.rs`) and sized with `Window::resize`.

use std::sync::Arc;
use std::time::Duration;

use gpui::{
    App, Bounds, SharedString, svg, Context, CursorStyle, FocusHandle, Focusable, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ObjectFit, Render, RenderImage, Rgba, Window, WindowKind, WindowOptions, div, img,
    point, prelude::*, px, rgba, size,
};

use super::annot::geom::Rc;
use super::annot::raster;
use super::annot::tool::{self, Rgb, Tool};
use super::annot::view::{AnnotEvent, AnnotView};
use super::annot::Doc;
use super::buttons;
use super::export;
use super::scroll::pick;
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

/// Grabs every monitor in the background, then covers each with an overlay. With `window` (a
/// rectangle on the desktop, the window key) the monitor holding most of it takes the focus and
/// starts with it selected.
pub(crate) fn start(window: Option<Region>, cx: &mut App) {
    start_for(window, Purpose::Capture, cx);
}

/// The overlay for a scrolling capture: the region is chosen the same way, Enter scrolls it.
pub(crate) fn start_scroll(cx: &mut App) {
    start_for(None, Purpose::Scroll, cx);
}

/// The overlay of "Scrolling window capture": point at what to scroll and click.
pub(crate) fn start_pick(cx: &mut App) {
    start_for(None, Purpose::Pick, cx);
}

/// What an overlay is opened for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Purpose {
    Capture,
    Scroll,
    Pick,
}

fn start_for(window: Option<Region>, purpose: Purpose, cx: &mut App) {
    cx.spawn(async move |cx| {
        let mut shots = cx.background_executor().spawn(async { grab_all() }).await;
        if shots.is_empty() {
            log::warn!("shot: the screen could not be grabbed");
            return;
        }
        if let Some(w) = window {
            shots.sort_by_key(|s| {
                let i = s.monitor.bounds.intersect(&w);
                std::cmp::Reverse(i64::from(i.w) * i64::from(i.h))
            });
            if let Some(first) = shots.first_mut() {
                first.source = Source::ActiveWindow;
            }
        }
        cx.update(|cx| {
            let group = Group::default();
            for (i, shot) in shots.into_iter().enumerate() {
                let mode = if i == 0 { Mode::Foreground } else { Mode::Secondary };
                if let Some(handle) = open_in(shot, mode, Some(group.clone()), cx) {
                    match purpose {
                        Purpose::Capture => {}
                        Purpose::Scroll => {
                            let _ = handle.update(cx, |view, _, cx| view.set_scrolling(cx));
                        }
                        Purpose::Pick => {
                            let _ = handle.update(cx, |view, _, cx| view.set_picking(cx));
                        }
                    }
                    if let (0, Some(w)) = (i, window) {
                        let _ = handle.update(cx, |view, _, cx| view.preselect(w, cx));
                    }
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
    /// Logged once, at the first frame at the final size.
    logged: bool,
    /// A selection to make once the window has its final size (monitor's physical pixels).
    preselect: Option<Region>,
    /// The native window, for the self-test and the log.
    native: Option<place::Target>,
    done: bool,
    /// Opened for a scrolling capture: accepting the selection scrolls it.
    scrolling: bool,
    /// Pointing at what to scroll instead of dragging a region.
    picking: bool,
    /// The box under the pointer, physical pixels on the desktop.
    picked: Option<Region>,
    /// A question about the point is out; the pointer's newest place waits for its answer.
    asking: bool,
    ask_next: Option<(i32, i32)>,
    /// The editor over the screenshot: made when the first selection is done.
    annot: Option<gpui::Entity<AnnotView>>,
    /// The visible toolbar buttons, in order.
    buttons: Vec<Tool>,
    /// Where the bar's buttons were drawn last.
    bar: Vec<buttons::Placed>,
}

/// How a click on a button that leaves the editor was made: Shift saves without asking, Ctrl
/// opens the picture in its app.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Variant {
    /// A plain click or shortcut.
    Plain,
    /// Shift: save straight into the quick-save folder.
    Quick,
    /// Ctrl: open the picture in the app Windows associates with it.
    OpenWith,
}

/// What the capture ends in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Finish {
    /// Whatever the request asks (`wire.rs`): copy by default.
    Accept,
    Copy,
    Save(Variant),
    Pin,
    /// Scroll what is under the selection into one tall picture; the drawings are not kept.
    Scroll,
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
            logged: false,
            preselect: None,
            native: None,
            done: false,
            scrolling: false,
            picking: false,
            picked: None,
            asking: false,
            ask_next: None,
            annot: None,
            buttons: Vec::new(),
            bar: Vec::new(),
        }
    }

    /// Sizes the window (GPUI's resize), then places and shows it with Win32 once GPUI has
    /// released the app.
    fn present(&mut self, lw: f32, lh: f32, window: &mut Window, cx: &mut Context<Self>) {
        let _ = (lw, lh);
        // The window is put on the monitor in physical pixels, size included (`place::show`), so
        // that it covers it exactly whatever scale GPUI believes the window has.
        if let Some(target) = place::target(window) {
            self.native = Some(target);
            target.show(cx, self.shot.monitor.bounds, self.mode);
        }
        // The keys (Esc, Enter, the tools) must come here at once. A plain SetForegroundWindow is
        // refused when the program in front keeps the foreground, as happens after a global key:
        // the overlay was up and Esc went to the window under it. Queued after `show`.
        if self.mode == Mode::Foreground {
            if let Some(owner) = crate::explorer::Explorer::owner_from(window) {
                cx.foreground_executor()
                    .spawn(async move { crate::platform::sys::bring_to_front(owner, None) })
                    .detach();
            }
        }
        if self.mode != Mode::Probe {
            window.focus(&self.focus, cx);
        }
        cx.notify();
    }

    /// Starts with `window` (a rectangle on the desktop, physical pixels) selected, as far as it
    /// is on this monitor.
    pub(crate) fn preselect(&mut self, window: Region, cx: &mut Context<Self>) {
        let m = self.shot.monitor.bounds;
        let on = window.intersect(&m).translate(-m.x, -m.y);
        if !on.is_empty() {
            self.preselect = Some(on);
            cx.notify();
        }
    }

    /// Enter and double click start a scrolling capture of the selection.
    pub(crate) fn set_scrolling(&mut self, cx: &mut Context<Self>) {
        self.scrolling = true;
        cx.notify();
    }

    /// The pointer chooses a window or a box in it to scroll.
    pub(crate) fn set_picking(&mut self, cx: &mut Context<Self>) {
        self.scrolling = true;
        self.picking = true;
        self.has_sel = false;
        cx.notify();
    }

    /// The box highlighted now, physical pixels on the desktop (self-test).
    pub(crate) fn picked(&self) -> Option<Region> {
        self.picked
    }

    /// The pointer is at (`x`, `y`) of the viewport: find what scrolls there, off the UI thread,
    /// one question at a time.
    fn point_at(&mut self, x: f32, y: f32, cx: &mut Context<Self>) {
        let k = self.k();
        let origin = self.shot.monitor.bounds;
        let at = (origin.x + (x * k) as i32, origin.y + (y * k) as i32);
        if self.asking {
            self.ask_next = Some(at);
        } else {
            self.ask(at, cx);
        }
    }

    fn ask(&mut self, at: (i32, i32), cx: &mut Context<Self>) {
        self.asking = true;
        cx.spawn(async move |this, cx| {
            let found = cx.background_executor().spawn(async move { pick::at(at.0, at.1) }).await;
            let _ = this.update(cx, |this, cx| {
                this.asking = false;
                this.highlight(found, cx);
                if let Some(next) = this.ask_next.take() {
                    this.ask(next, cx);
                }
            });
        })
        .detach();
    }

    fn highlight(&mut self, found: Option<pick::Picked>, cx: &mut Context<Self>) {
        if !self.picking || self.done {
            return;
        }
        let m = self.shot.monitor.bounds;
        let region = found.map(|f| f.region.intersect(&m)).filter(|r| !r.is_empty());
        if region == self.picked {
            return;
        }
        if let Some(f) = found {
            log::debug!("shot: under the pointer: {:?} ({})", f.region, f.how);
        }
        self.picked = region;
        self.has_sel = region.is_some();
        if let Some(r) = region.map(|r| r.translate(-m.x, -m.y)) {
            let k = self.k();
            self.sel = Rect::new(r.x as f32 / k, r.y as f32 / k, r.w as f32 / k, r.h as f32 / k);
            self.touch_badge();
        }
        cx.notify();
    }

    /// Makes the waiting selection, once the viewport is the monitor's size: before that the
    /// logical size, and so the scale, is not the final one.
    fn apply_preselect(&mut self, scale_factor: f32) {
        let Some(r) = self.preselect else { return };
        let m = self.shot.monitor.bounds;
        if (self.view.0 * scale_factor - m.w as f32).abs() >= 2.0 || (self.view.1 * scale_factor - m.h as f32).abs() >= 2.0 {
            return;
        }
        self.preselect = None;
        let k = self.k();
        self.sel = Rect::new(r.x as f32 / k, r.y as f32 / k, r.w as f32 / k, r.h as f32 / k);
        self.has_sel = true;
        self.touch_badge();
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
        // With the editor up it hears the keys (its shortcuts, Enter, Esc, arrows) and tells us.
        if self.annot.is_some() {
            return;
        }
        let m = e.keystroke.modifiers;
        // Shift resizes, plain moves, one pixel (ten with Ctrl).
        let step = if m.control { 10.0 } else { 1.0 };
        match e.keystroke.key.as_str() {
            "escape" => self.close(window, cx),
            "enter" => self.accept(window, cx),
            "w" if self.scrolling && !self.picking => self.set_picking(cx),
            _ if self.picking => return,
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
        if self.done {
            return;
        }
        self.done = true;
        // Every overlay of this capture goes. Each is hidden with Win32 first, then removed from
        // GPUI: a window that is only removed lives on until GPUI is done with its callback, and
        // the mouse and activation messages that arrive meanwhile are "dispatched" to a window
        // GPUI no longer has ("window not found"). Both steps wait until GPUI has released this
        // window, as `place` does.
        let mut handles = self.group.take().map(|g| g.lock().map(|g| g.clone()).unwrap_or_default()).unwrap_or_default();
        let me = window.window_handle();
        if !handles.iter().any(|h| h.window_id() == me.window_id()) {
            handles.push(me);
        }
        cx.spawn(async move |_, cx| {
            let targets: Vec<place::Target> = cx.update(|cx| {
                handles
                    .iter()
                    .filter_map(|h| h.update(cx, |_, window, _| place::target(window)).ok().flatten())
                    .collect()
            });
            for t in targets {
                t.hide();
            }
            cx.update(|cx| {
                for h in handles {
                    let _ = h.update(cx, |_, window, _| window.remove_window());
                }
            });
        })
        .detach();
    }

    /// Keeps the selection (or the whole monitor): crops in the background and hands the
    /// capture to the editor.
    pub(crate) fn accept(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.finish(Finish::Accept, window, cx);
    }

    // ------------------------------------------------------------- the bar

    fn bar_visible(&self) -> bool {
        self.annot.is_some() && self.has_sel && self.drag == Drag::None && !self.done
    }

    /// Where the bar's buttons are (as last drawn), for the self-test.
    pub(crate) fn bar_layout(&self) -> Vec<buttons::Placed> {
        self.bar.clone()
    }

    pub(crate) fn has_editor(&self) -> bool {
        self.annot.is_some()
    }

    /// The editor's active tool, for the self-test.
    pub(crate) fn editor_tool(&self, cx: &App) -> Option<Tool> {
        self.annot.as_ref().map(|a| a.read(cx).doc.tool)
    }

    pub(crate) fn is_done(&self) -> bool {
        self.done
    }

    /// The editor takes the keys; the overlay's own focus when there is none yet.
    fn refocus(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode == Mode::Probe {
            return;
        }
        match &self.annot {
            Some(a) => window.focus(&a.focus_handle(cx), cx),
            None => window.focus(&self.focus, cx),
        }
    }

    /// Makes the editor once a selection is done (the screenshot is copied into it once).
    fn ensure_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.picking || self.annot.is_some() || !self.has_sel || self.drag != Drag::None || self.view.0 <= 0.0 {
            return;
        }
        let scale = self.k();
        let shot = Arc::clone(&self.shot.image);
        let (color, codes) = super::config::with(|c| (c.color("drawColor", "#ff0000"), c.buttons()));
        let color = tool::parse_color(&color).unwrap_or(Rgb(255, 0, 0));
        let buttons = with_scroll(codes.into_iter().filter_map(Tool::from_code).collect());
        let lookup: Box<dyn Fn(&str) -> String> = Box::new(|name| super::config::with(|c| c.shortcut(name)));
        let view = cx.new(|cx| AnnotView::new(shot, scale, Doc::new(color), buttons.clone(), lookup, cx));
        cx.subscribe_in(&view, window, |this, _, ev: &AnnotEvent, window, cx| this.on_editor(ev, window, cx))
            .detach();
        self.buttons = buttons;
        self.annot = Some(view);
        self.refocus(window, cx);
    }

    fn on_editor(&mut self, ev: &AnnotEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            AnnotEvent::Leave(t) => self.leave(*t, Variant::Plain, window, cx),
            AnnotEvent::Action(name) => {
                match *name {
                    "TAKE_SCROLL_SCREENSHOT" => self.finish(Finish::Scroll, window, cx),
                    "TYPE_SELECT_ALL" => self.select_all(),
                    "TYPE_MOVE_LEFT" => self.nudge(-1.0, 0.0, -1.0, 0.0),
                    "TYPE_MOVE_RIGHT" => self.nudge(1.0, 0.0, 1.0, 0.0),
                    "TYPE_MOVE_UP" => self.nudge(0.0, -1.0, 0.0, -1.0),
                    "TYPE_MOVE_DOWN" => self.nudge(0.0, 1.0, 0.0, 1.0),
                    "TYPE_RESIZE_LEFT" => self.nudge(0.0, 0.0, -1.0, 0.0),
                    "TYPE_RESIZE_RIGHT" => self.nudge(0.0, 0.0, 1.0, 0.0),
                    "TYPE_RESIZE_UP" => self.nudge(0.0, 0.0, 0.0, -1.0),
                    "TYPE_RESIZE_DOWN" => self.nudge(0.0, 0.0, 0.0, 1.0),
                    _ => {}
                }
                cx.notify();
            }
            AnnotEvent::Unhandled(_) | AnnotEvent::PrefsChanged => {}
        }
    }

    /// A click on a bar button (also what the self-test does): the editor's tools go to the
    /// editor, the others end the capture.
    pub(crate) fn press_button(&mut self, tool: Tool, variant: Variant, window: &mut Window, cx: &mut Context<Self>) {
        match tool {
            Tool::Copy | Tool::Save | Tool::Pin | Tool::Accept | Tool::Exit | Tool::Scroll => {
                self.leave(tool, variant, window, cx);
            }
            t => {
                if let Some(a) = self.annot.clone() {
                    a.update(cx, |v, cx| v.press_tool(t, cx));
                }
            }
        }
        cx.notify();
    }

    fn leave(&mut self, tool: Tool, variant: Variant, window: &mut Window, cx: &mut Context<Self>) {
        match tool {
            Tool::Exit => self.close(window, cx),
            Tool::Accept => self.finish(Finish::Accept, window, cx),
            Tool::Copy => self.finish(Finish::Copy, window, cx),
            Tool::Save => self.finish(Finish::Save(variant), window, cx),
            Tool::Pin => self.finish(Finish::Pin, window, cx),
            Tool::Scroll => self.finish(Finish::Scroll, window, cx),
            _ => {}
        }
    }

    /// Closes the overlay, then makes the picture (the selection with its drawings) and does
    /// `what` with it, all off the UI thread but the pin window and the save dialog.
    fn finish(&mut self, what: Finish, window: &mut Window, cx: &mut Context<Self>) {
        if self.done || (self.picking && self.picked.is_none()) {
            return;
        }
        let what = if self.scrolling && what == Finish::Accept { Finish::Scroll } else { what };
        let origin = self.shot.monitor.bounds;
        // A picked box is taken to the pixel, not through the logical selection.
        let local = match self.picked {
            Some(r) if self.picking => r.translate(-origin.x, -origin.y),
            _ => self.selection(),
        };
        let shot = Arc::clone(&self.shot.image);
        let (objs, opts) = match &self.annot {
            Some(a) => {
                let v = a.read(cx);
                (v.doc.objs.clone(), v.opts)
            }
            None => (Vec::new(), raster::Options::default()),
        };
        let crop = if self.has_sel { self.sel } else { self.bounds() };
        let crop = Rc { x: crop.x, y: crop.y, w: crop.w, h: crop.h };
        let scale = self.k();
        let monitors = self.shot.monitors.clone();
        let source = self.shot.source;
        log::info!("shot: {what:?} {}x{} at +{}+{} ({source:?})", local.w, local.h, local.x, local.y);
        self.close(window, cx);
        if what == Finish::Scroll {
            super::scroll_ui::start(local.translate(origin.x, origin.y), &monitors, cx);
            return;
        }
        cx.spawn(async move |_, cx| {
            let image = cx
                .background_executor()
                .spawn(async move {
                    if objs.is_empty() {
                        image::imageops::crop_imm(&*shot, local.x as u32, local.y as u32, local.w as u32, local.h as u32)
                            .to_image()
                    } else {
                        raster::render_crop(&shot, crop, scale, &objs, opts)
                    }
                })
                .await;
            let region = local.translate(origin.x, origin.y);
            let image = Arc::new(image);
            match what {
                Finish::Accept => {
                    let capture = Capture { image, region, monitors, source };
                    if let Some(path) = super::open_editor(capture) {
                        log::info!("shot: saved to {}", path.display());
                    }
                }
                Finish::Copy => {
                    let req = export::Request { copy: true, save: export::SaveTo::Nothing };
                    export::spawn(image, req, super::wire::export_settings(), |o| log_outcomes(&o));
                }
                Finish::Pin => {
                    let place = super::pin::Place::Over { x: region.x, y: region.y };
                    let pinned = cx.update(|cx| super::pin::open((*image).clone(), place, cx).is_ok());
                    if !pinned {
                        log::warn!("shot: the pin window could not be made");
                    }
                }
                Finish::Save(Variant::OpenWith) => {
                    export::spawn_open_in_app(image, super::wire::export_settings(), |r| match r {
                        Ok(p) => log::info!("shot: opened {}", p.display()),
                        Err(e) => log::warn!("shot: could not open the picture: {e}"),
                    });
                }
                Finish::Save(Variant::Quick) => quick_save(image),
                // Handled before the crop.
                Finish::Scroll => {}
                Finish::Save(Variant::Plain) => {
                    if super::config::with(|c| c.flag("savePathFixed", false)) {
                        quick_save(image);
                    } else {
                        save_with_dialog(image, cx).await;
                    }
                }
            }
        })
        .detach();
    }

    fn cursor(&self) -> CursorStyle {
        if self.picking {
            return CursorStyle::PointingHand;
        }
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

    /// The native window's rectangle on the desktop, in physical pixels (self-test).
    pub(crate) fn native_rect(&self) -> Option<Region> {
        self.native.and_then(place::Target::rect)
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

/// The bar with "Scrolling capture" before Copy (or at its end). It is not one of flameshot.ini's
/// buttons, so it is there whatever `buttons=` says.
fn with_scroll(mut buttons: Vec<Tool>) -> Vec<Tool> {
    let at = buttons.iter().position(|t| *t == Tool::Copy).unwrap_or(buttons.len());
    buttons.insert(at, Tool::Scroll);
    buttons
}

fn log_outcomes(outcomes: &[export::Outcome]) {
    for o in outcomes {
        log::info!("shot: {}", o.message());
    }
}

/// Saves into the quick-save folder under a name from the pattern, in the background.
pub(super) fn quick_save(image: Arc<image::RgbaImage>) {
    let req = export::Request { copy: false, save: export::SaveTo::Folder };
    export::spawn(image, req, super::wire::export_settings(), |o| log_outcomes(&o));
}

/// Asks where to save (after the overlay is gone, so the dialog is not behind it), writes the
/// file in the background and shows it selected in Arke.
pub(super) async fn save_with_dialog(image: Arc<image::RgbaImage>, cx: &mut gpui::AsyncApp) {
    let settings = super::wire::export_settings();
    let suggested = export::dialog_default_path(&settings);
    let name = suggested.file_name().map(|n| n.to_string_lossy().into_owned());
    let dir = settings.save_path.clone();
    let rx = cx.update(|cx| cx.prompt_for_new_path(&dir, name.as_deref()));
    let Ok(Ok(Some(mut path))) = rx.await else {
        return;
    };
    if path.extension().is_none() {
        path.set_extension(&settings.ext);
    }
    let target = path.clone();
    let quality = settings.jpeg_quality;
    let copy_path = settings.copy_path_after_save;
    let result = cx
        .background_executor()
        .spawn(async move {
            export::save_image(&image, &target, quality)?;
            if copy_path {
                let _ = super::clip::set_text(&target.to_string_lossy());
            }
            Ok::<(), String>(())
        })
        .await;
    match result {
        Ok(()) => {
            log::info!("shot: Capture saved as {}", path.display());
            if let Some(folder) = path.parent() {
                let folder = folder.to_string_lossy().into_owned();
                super::config::with(|c| c.set("savePath", &folder));
            }
            cx.update(|cx| {
                if let Some(services) = super::services() {
                    export::reveal_in_arke(cx, services, &path);
                }
            });
        }
        Err(e) => log::warn!("shot: Error trying to save as {}: {e}", path.display()),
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
        if !self.logged && self.mode != Mode::Probe && self.view.0 > 0.0 {
            let native = self.native.and_then(place::Target::rect);
            let want = self.shot.monitor.bounds;
            // The window covers the monitor: from then on the numbers are final.
            if native.is_some_and(|r| r == want) {
                self.logged = true;
                log::info!(
                    "shot: overlay {}x{} logical, scale {}, window {:?}, monitor {:?} (dpi {}), picture {}x{}",
                    self.view.0, self.view.1, window.scale_factor(), native, want, self.shot.monitor.dpi,
                    self.shot.image.width(), self.shot.image.height()
                );
            }
        }
        self.apply_preselect(window.scale_factor());
        self.ensure_editor(window, cx);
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
                    this.refocus(window, cx);
                    let (x, y) = (f32::from(e.position.x), f32::from(e.position.y));
                    if this.picking {
                        if this.has_sel && this.sel.contains(x, y) {
                            this.accept(window, cx);
                        } else {
                            this.point_at(x, y, cx);
                        }
                        return;
                    }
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
                    if this.picking {
                        this.point_at(x, y, cx);
                    }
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
        if let Some(a) = &self.annot {
            // The editor fills the window over the screenshot; the dimming and the bar go over it.
            root = root.child(div().absolute().top_0().left_0().size_full().child(a.clone()));
        }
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
            // Nothing to drag on a picked box: a thicker frame instead of handles.
            if self.picking {
                root = root.child(
                    div()
                        .absolute()
                        .left(px(s.x))
                        .top(px(s.y))
                        .w(px(s.w))
                        .h(px(s.h))
                        .border_3()
                        .border_color(accent)
                        .bg(look.accent(0x30)),
                );
            }
            let handles = [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0), (0.0, 0.5), (0.5, 0.0), (1.0, 0.5), (0.5, 1.0)];
            for (fx, fy) in handles.into_iter().filter(|_| !self.picking) {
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
        if self.scrolling && !self.done {
            let hint = if self.picking {
                "Scrolling window capture: point at the area to scroll and click · Esc to cancel"
            } else {
                "Scrolling capture: drag over a scrollable area, then press Enter · W: pick a whole pane · Esc to exit"
            };
            root = root.child(
                div().absolute().top(px(12.)).left_0().w(px(w)).flex().justify_center().child(
                    div()
                        .px(px(14.))
                        .py(px(6.))
                        .rounded(px(6.))
                        .bg(look.accent(0xF0))
                        .text_size(px(14.))
                        .text_color(rgba(0xFFFFFFFF))
                        .child(hint),
                ),
            );
        }
        if self.bar_visible() {
            let s = self.sel;
            let (placed, _inside) = buttons::layout(
                buttons::Rect::new(s.x, s.y, s.w, s.h),
                buttons::Rect::new(0.0, 0.0, w, h),
                &self.buttons,
            );
            self.bar.clone_from(&placed);
            let active = self.annot.as_ref().map_or(Tool::None, |a| a.read(cx).doc.tool);
            let [r, g, bl] = look.accent;
            let dark = tool::is_dark(Rgb(r, g, bl));
            let icon_color = if dark { rgba(0xFFFFFFFF) } else { rgba(0x000000FF) };
            for p in placed {
                let info = p.tool.info();
                let on = p.tool == active && info.drawing;
                let this_tool = p.tool;
                root = root.child(
                    div()
                        .absolute()
                        .left(px(p.rect.x))
                        .top(px(p.rect.y))
                        .w(px(buttons::BUTTON_SIZE))
                        .h(px(buttons::BUTTON_SIZE))
                        .rounded(px(4.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .border_1()
                        .border_color(if on { rgba(0xFFFFFFFF) } else { look.accent(0xFF) })
                        .bg(if on { rgba(0x1F2937FF) } else { look.accent(0xFF) })
                        .cursor(CursorStyle::PointingHand)
                        .occlude()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                                let variant = if e.modifiers.control {
                                    Variant::OpenWith
                                } else if e.modifiers.shift {
                                    Variant::Quick
                                } else {
                                    Variant::Plain
                                };
                                this.press_button(this_tool, variant, window, cx);
                                cx.stop_propagation();
                            }),
                        )
                        .child(
                            svg()
                                .path(SharedString::from(format!("shot/{}.svg", info.icon)))
                                .size(px(20.))
                                .flex_none()
                                .text_color(if on { rgba(0xFFFFFFFF) } else { icon_color }),
                        ),
                );
            }
        } else {
            self.bar.clear();
        }
        root
    }
}

mod place {
    //! Win32 placement, deferred past GPUI's borrow (see `launcher/winpos.rs`).
    use gpui::{App, Window};

    use super::Mode;
    use crate::shot::Region;

    #[derive(Clone, Copy, Debug)]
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
        /// Puts the window over the monitor (physical pixels, position and size; a sliver at its
        /// bottom-right corner in the self-test), on top.
        pub(super) fn show(self, cx: &App, monitor: Region, mode: Mode) {
            cx.foreground_executor()
                .spawn(async move { imp::show(self.hwnd, monitor, mode) })
                .detach();
        }

        /// Hides the window. Not while GPUI holds it: call it from an async task.
        pub(super) fn hide(self) {
            imp::hide(self.hwnd);
        }

        /// Where the window is on the desktop, in physical pixels.
        pub(super) fn rect(self) -> Option<Region> {
            imp::rect(self.hwnd)
        }
    }

    #[cfg(windows)]
    mod imp {
        use windows::Win32::Foundation::{HWND, POINT, RECT};
        use windows::Win32::Graphics::Gdi::ClientToScreen;
        use windows::Win32::UI::Input::KeyboardAndMouse::{INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_MOVE, MOUSEINPUT, SendInput};
        use windows::Win32::UI::WindowsAndMessaging::{
            GetClientRect, GetWindowRect, HWND_TOPMOST, SW_HIDE, SWP_NOACTIVATE, SWP_NOZORDER, SWP_SHOWWINDOW,
            SetForegroundWindow, SetWindowPos, ShowWindow,
        };

        use super::{Mode, Region};

        pub(super) fn hide(hwnd: isize) {
            // SAFETY: plain Win32 call on Arke's own window (a stale handle only fails).
            unsafe {
                let _ = ShowWindow(HWND(hwnd as *mut _), SW_HIDE);
            }
        }

        /// The window's client area (what GPUI draws in) on the desktop, in physical pixels.
        pub(super) fn rect(hwnd: isize) -> Option<Region> {
            let hwnd = HWND(hwnd as *mut _);
            let mut c = RECT::default();
            let mut origin = POINT::default();
            // SAFETY: stack out-parameters.
            unsafe {
                GetClientRect(hwnd, &mut c).ok()?;
                if !ClientToScreen(hwnd, &mut origin).as_bool() {
                    return None;
                }
            }
            Some(Region::new(origin.x, origin.y, c.right - c.left, c.bottom - c.top))
        }

        /// Makes the client area exactly `target`: the window's frame (the invisible border GPUI
        /// keeps) makes the outer rectangle bigger, and a client smaller than the monitor would
        /// stretch the picture and shift every pointer position.
        fn fit(hwnd: HWND, target: Region) {
            for _ in 0..4 {
                let Some(c) = rect(hwnd.0 as isize) else { return };
                if c == target {
                    return;
                }
                let mut o = RECT::default();
                // SAFETY: a stack out-parameter, and a plain call on Arke's own window.
                unsafe {
                    if GetWindowRect(hwnd, &mut o).is_err() {
                        return;
                    }
                    let (left, top) = (c.x - o.left, c.y - o.top);
                    let (w, h) = (o.right - o.left + target.w - c.w, o.bottom - o.top + target.h - c.h);
                    let _ = SetWindowPos(hwnd, None, target.x - left, target.y - top, w, h, SWP_NOACTIVATE | SWP_NOZORDER);
                }
            }
        }

        pub(super) fn show(hwnd: isize, monitor: Region, mode: Mode) {
            let hwnd = HWND(hwnd as *mut _);
            // Where the client area goes: the monitor, or (self-test) all but a sliver of it off
            // the monitor's corner: a window wholly off screen is treated as hidden and never
            // drawn, a sliver is enough.
            let target = if mode == Mode::Probe {
                Region::new(monitor.right() - 24, monitor.bottom() - 24, monitor.w, monitor.h)
            } else {
                monitor
            };
            // SAFETY: plain Win32 calls on Arke's own window.
            unsafe {
                let flags = if mode == Mode::Foreground { SWP_SHOWWINDOW } else { SWP_SHOWWINDOW | SWP_NOACTIVATE };
                let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), target.x, target.y, target.w, target.h, flags);
                fit(hwnd, target);
                if mode == Mode::Foreground {
                    // Windows lets the process that sent the last input take the foreground. The
                    // right the global key gave is gone once the keys are released (before the
                    // overlay is up), so send an input of our own: a mouse move of nothing.
                    let nothing = INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi: MOUSEINPUT { dwFlags: MOUSEEVENTF_MOVE, ..Default::default() } } };
                    SendInput(&[nothing], std::mem::size_of::<INPUT>() as i32);
                    let _ = SetForegroundWindow(hwnd);
                }
            }
        }
    }

    #[cfg(not(windows))]
    mod imp {
        use super::{Mode, Region};
        pub(super) fn show(_: isize, _: Region, _: Mode) {}
        pub(super) fn hide(_: isize) {}
        pub(super) fn rect(_: isize) -> Option<Region> {
            None
        }
    }
}
