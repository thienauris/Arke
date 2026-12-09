//! Pinned screenshots: a borderless always-on-top window showing one image (FlameSharp's
//! `pin.go`, Flameshot's PinWidget). Drag to move, scroll to zoom, digits 0-9 for opacity,
//! double-click / Esc / Ctrl+Q to close, right-click for the menu (copy, save, rotate,
//! opacity, close). Any number of pins can be open at once; each is its own window.
//!
//! Window rules learned from the launcher (`launcher/winpos.rs`): size changes go through GPUI's
//! `Window::resize`; the only Win32 calls (moving by dragging) are deferred to the foreground
//! executor so they never run while GPUI holds the app borrowed. A pin is made at the right
//! place and size from the start, so showing it needs no Win32 at all. PopUp windows are
//! already topmost and out of the taskbar. The heavy parts (PNG encoding, file writing) run on
//! the background executor.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{
    App, Bounds, BoxShadow, Context, FocusHandle, Focusable, Hsla, ImageFormat, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ObjectFit, Pixels, Point, Render, RenderImage, ScrollDelta, ScrollEvent, SharedString,
    Window, WindowBounds, WindowHandle, WindowKind, WindowOptions, div, img, point, prelude::*, px, rgb, size,
};
use image::{Frame, RgbaImage};

/// Room around the image for the glow (`pinMargin`).
pub(crate) const MARGIN: f32 = 7.;
const MIN_SIDE: f32 = 100.;
const MENU_W: f32 = 190.;
const ROW_H: f32 = 28.;
const SEP_H: f32 = 9.;
const MENU_PAD: f32 = 4.;
/// Idle glow: the default `uiColor` (#14b8a6); under the pointer: `contrastUiColor` (#0d5c54).
const GLOW: u32 = 0x14b8a6;
const GLOW_HOVER: u32 = 0x0d5c54;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Entry {
    Copy,
    Save,
    Sep,
    RotateRight,
    RotateLeft,
    OpacityUp,
    OpacityDown,
    Close,
}

const MENU: [(Entry, &str); 9] = [
    (Entry::Copy, "Copy to clipboard"),
    (Entry::Save, "Save to file"),
    (Entry::Sep, ""),
    (Entry::RotateRight, "Rotate Right"),
    (Entry::RotateLeft, "Rotate Left"),
    (Entry::OpacityUp, "Increase Opacity"),
    (Entry::OpacityDown, "Decrease Opacity"),
    (Entry::Sep, ""),
    (Entry::Close, "Close"),
];

fn menu_height() -> f32 {
    MENU.iter().map(|(e, _)| if *e == Entry::Sep { SEP_H } else { ROW_H }).sum::<f32>() + 2. * MENU_PAD
}

/// Where a pin appears.
#[derive(Clone, Copy)]
pub(crate) enum Place {
    /// Over the captured region: the physical screen position of its top-left corner.
    Over { x: i32, y: i32 },
    /// The self-test: a sliver in the primary display's bottom-right corner, no focus taken.
    Probe,
}

/// What a test can see of a pin.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Snapshot {
    pub image: (u32, u32),
    pub scale: f32,
    pub opacity: f32,
    pub menu_open: bool,
    /// The window's content size now, in logical pixels.
    pub viewport: (f32, f32),
    /// The size the pin wants to be.
    pub wanted: (f32, f32),
    /// The window's top-left on the screen, in physical pixels.
    pub origin: Option<(i32, i32)>,
}

pub(crate) struct PinView {
    img: Arc<RgbaImage>,
    render: Arc<RenderImage>,
    /// Physical pixels per logical pixel of the display the pin is on.
    dpr: f32,
    scale: f32,
    opacity: f32,
    hovered: bool,
    /// Where the menu was opened, while it is open.
    menu: Option<Point<Pixels>>,
    dragging: bool,
    focus: FocusHandle,
    win: Option<win::Target>,
}

/// GPUI draws BGRA.
fn render_image(img: &RgbaImage) -> Arc<RenderImage> {
    let mut bgra = img.clone();
    for p in bgra.chunks_exact_mut(4) {
        p.swap(0, 2);
    }
    Arc::new(RenderImage::new(vec![Frame::new(bgra)]))
}

/// Opens a pin; the error says why the window could not be made.
pub(crate) fn open(img: RgbaImage, place: Place, cx: &mut App) -> Result<WindowHandle<PinView>, String> {
    if img.width() == 0 || img.height() == 0 {
        return Err("empty image".into());
    }
    let probe = matches!(place, Place::Probe);
    let (origin, display_id, dpr) = match place {
        Place::Over { x, y } => {
            let (id, dpr) = win::monitor_at(x, y);
            (point(px(x as f32 / dpr - MARGIN), px(y as f32 / dpr - MARGIN)), id, dpr)
        }
        Place::Probe => {
            let d = cx.primary_display();
            let b = d.as_ref().map(|d| d.bounds()).unwrap_or_default();
            // GPUI refuses bounds whose centre is off the display, so the window is made with
            // its centre in the corner and then moved to leave only a sliver showing.
            let (_, dpr) = win::monitor_at(0, 0); // the primary display holds the origin
            let (w, h) = wanted_size(&img, dpr, 1.);
            let o = point(b.origin.x + b.size.width - px(w / 2. + 8.), b.origin.y + b.size.height - px(h / 2. + 8.));
            (o, d.map(|d| d.id()), dpr)
        }
    };
    let (w, h) = wanted_size(&img, dpr, 1.);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(origin, size(px(w), px(h))))),
        titlebar: None,
        focus: !probe,
        show: true,
        kind: WindowKind::PopUp,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        display_id,
        // The glow and the transparent pixels show what is behind.
        window_background: gpui::WindowBackgroundAppearance::Transparent,
        ..Default::default()
    };
    cx.open_window(options, move |window, cx| {
        let win = win::target(window);
        let view = cx.new(|cx| PinView {
            render: render_image(&img),
            img: Arc::new(img),
            dpr: window.scale_factor(),
            scale: 1.,
            opacity: 1.,
            hovered: false,
            menu: None,
            dragging: false,
            focus: cx.focus_handle(),
            win,
        });
        if probe {
            if let (Some(t), Some(d)) = (win, cx.primary_display()) {
                let (b, scale) = (d.bounds(), window.scale_factor());
                let right = ((b.origin.x + b.size.width).as_f32() * scale) as i32;
                let bottom = ((b.origin.y + b.size.height).as_f32() * scale) as i32;
                t.move_to(cx, right - 24, bottom - 24);
            }
        } else {
            let focus = view.read(cx).focus.clone();
            window.focus(&focus, cx);
        }
        view
    })
    .map_err(|err| {
        log::warn!("shot: cannot make the pin window: {err:#}");
        format!("{err:#}")
    })
}

/// The pin's window size in logical pixels: the image at `scale`, at least 100 on a side,
/// with the aspect ratio kept, plus the margin all round.
fn wanted_size(img: &RgbaImage, dpr: f32, scale: f32) -> (f32, f32) {
    let (iw, ih) = (img.width() as f32, img.height() as f32);
    let mut w = (iw / dpr * scale).max(MIN_SIDE);
    let mut h = (ih / dpr * scale).max(MIN_SIDE);
    let ratio = ih / iw;
    if h / w < ratio {
        h = w * ratio;
    } else {
        w = h / ratio;
    }
    (w.trunc() + 2. * MARGIN, h.trunc() + 2. * MARGIN)
}

impl PinView {
    fn wanted(&self) -> (f32, f32) {
        let (w, h) = wanted_size(&self.img, self.dpr, self.scale);
        if self.menu.is_some() {
            // The menu lives inside the window, so a small pin grows while it is open.
            (w.max(MENU_W + 2. * MENU_PAD), h.max(menu_height() + 2. * MENU_PAD))
        } else {
            (w, h)
        }
    }

    fn apply_size(&self, window: &mut Window) {
        let (w, h) = self.wanted();
        window.resize(size(px(w), px(h)));
    }

    pub(crate) fn snapshot(&self, window: &Window) -> Snapshot {
        let v = window.viewport_size();
        let (w, h) = self.wanted();
        Snapshot {
            image: (self.img.width(), self.img.height()),
            scale: self.scale,
            opacity: self.opacity,
            menu_open: self.menu.is_some(),
            viewport: (v.width.as_f32(), v.height.as_f32()),
            wanted: (w, h),
            origin: self.win.and_then(win::origin),
        }
    }

    pub(crate) fn zoom(&mut self, up: bool, window: &mut Window, cx: &mut Context<Self>) {
        let factor = if up { 1.03 } else { 0.97 };
        self.scale = (self.scale * factor).clamp(0.05, 16.);
        self.apply_size(window);
        cx.notify();
    }

    pub(crate) fn set_opacity(&mut self, opacity: f32, cx: &mut Context<Self>) {
        self.opacity = opacity.clamp(0., 1.);
        cx.notify();
    }

    pub(crate) fn rotate(&mut self, clockwise: bool, window: &mut Window, cx: &mut Context<Self>) {
        let rotated = if clockwise {
            image::imageops::rotate90(&*self.img)
        } else {
            image::imageops::rotate270(&*self.img)
        };
        self.render = render_image(&rotated);
        self.img = Arc::new(rotated);
        self.apply_size(window);
        cx.notify();
    }

    pub(crate) fn set_menu(&mut self, at: Option<Point<Pixels>>, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = at;
        self.apply_size(window);
        cx.notify();
    }

    /// Moves the window to a screen position (physical pixels); the drag uses the same call.
    pub(crate) fn move_to(&self, x: i32, y: i32, cx: &App) {
        if let Some(t) = self.win {
            t.move_to(cx, x, y);
        }
    }

    pub(crate) fn image(&self) -> Arc<RgbaImage> {
        Arc::clone(&self.img)
    }

    fn copy(&self, cx: &mut Context<Self>) {
        let img = self.image();
        cx.spawn(async move |_, cx| {
            let png = cx.background_executor().spawn(async move { encode_png(&img) }).await;
            match png {
                Ok(bytes) => {
                    let image = gpui::Image::from_bytes(ImageFormat::Png, bytes);
                    cx.update(|cx| cx.write_to_clipboard(gpui::ClipboardItem::new_image(&image)));
                }
                Err(err) => log::warn!("shot: pin copy failed: {err}"),
            }
        })
        .detach();
    }

    fn save(&self, cx: &mut Context<Self>) {
        let img = self.image();
        let (dir, name) = default_target();
        let chosen = cx.prompt_for_new_path(&dir, Some(&name));
        cx.spawn(async move |_, cx| {
            let Ok(Ok(Some(mut path))) = chosen.await else { return };
            if path.extension().is_none() {
                path.set_extension("png");
            }
            let shown = path.clone();
            let done = cx.background_executor().spawn(async move { save_image(&img, &path) }).await;
            if let Err(err) = done {
                log::warn!("shot: pin save to {} failed: {err}", shown.display());
            }
        })
        .detach();
    }

    fn act(&mut self, entry: Entry, window: &mut Window, cx: &mut Context<Self>) {
        self.set_menu(None, window, cx);
        match entry {
            Entry::Copy => self.copy(cx),
            Entry::Save => self.save(cx),
            Entry::Sep => {}
            Entry::RotateRight => self.rotate(true, window, cx),
            Entry::RotateLeft => self.rotate(false, window, cx),
            Entry::OpacityUp => self.set_opacity(self.opacity + 0.1, cx),
            Entry::OpacityDown => self.set_opacity(self.opacity - 0.1, cx),
            Entry::Close => window.remove_window(),
        }
    }

    fn key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = ev.keystroke.key.as_str();
        match key {
            "escape" => window.remove_window(),
            "q" if ev.keystroke.modifiers.control => window.remove_window(),
            _ => {
                if let [digit @ b'0'..=b'9'] = key.as_bytes() {
                    let d = f32::from(digit - b'0');
                    self.set_opacity(if d == 0. { 1. } else { d / 10. }, cx);
                }
            }
        }
    }

    fn scroll(&mut self, ev: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        let dy = match ev.delta {
            ScrollDelta::Pixels(p) => p.y.as_f32(),
            ScrollDelta::Lines(l) => l.y,
        };
        if dy != 0. {
            self.zoom(dy > 0., window, cx);
        }
    }

    fn left_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu.is_some() {
            self.set_menu(None, window, cx);
            return;
        }
        if ev.click_count >= 2 {
            window.remove_window();
            return;
        }
        window.focus(&self.focus, cx);
        if let Some(t) = self.win {
            self.dragging = true;
            t.drag_begin(cx);
        }
    }

    fn moved(&mut self, ev: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.dragging && ev.pressed_button == Some(MouseButton::Left) {
            if let Some(t) = self.win {
                t.drag_move(cx);
            }
        }
    }

    fn left_up(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.dragging {
            self.dragging = false;
            if let Some(t) = self.win {
                t.drag_end(cx);
            }
        }
    }

    fn menu_element(&self, at: Point<Pixels>, cx: &mut Context<Self>) -> impl IntoElement {
        let (w, h) = self.wanted();
        let left = at.x.as_f32().min(w - MENU_W).max(0.);
        let top = at.y.as_f32().min(h - menu_height()).max(0.);
        let mut menu = div()
            .id("pin-menu")
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(MENU_W))
            .p(px(MENU_PAD))
            .rounded_md()
            .bg(rgb(0x2b2b2b))
            .border_1()
            .border_color(rgb(0x4a4a4a))
            .text_color(rgb(0xf0f0f0))
            .text_sm()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation());
        for (i, (entry, label)) in MENU.iter().enumerate() {
            let entry = *entry;
            if entry == Entry::Sep {
                menu = menu.child(div().h(px(SEP_H)).flex().items_center().child(div().h(px(1.)).w_full().bg(rgb(0x4a4a4a))));
                continue;
            }
            menu = menu.child(
                div()
                    .id(("pin-menu-item", i))
                    .h(px(ROW_H))
                    .px_2()
                    .flex()
                    .items_center()
                    .rounded_sm()
                    .hover(|s| s.bg(rgb(0x3d3d3d)))
                    .child(SharedString::from(*label))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.act(entry, window, cx);
                        }),
                    ),
            );
        }
        menu
    }
}

impl Focusable for PinView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for PinView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (iw, ih) = wanted_size(&self.img, self.dpr, self.scale);
        let (iw, ih) = (iw - 2. * MARGIN, ih - 2. * MARGIN);
        let glow: Hsla = rgb(if self.hovered { GLOW_HOVER } else { GLOW }).into();
        let mut root = div()
            .id("pin")
            .size_full()
            .relative()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, ev, window, cx| this.key(ev, window, cx)))
            .on_scroll_wheel(cx.listener(|this, ev, window, cx| this.scroll(ev, window, cx)))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, ev, window, cx| this.left_down(ev, window, cx)))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, ev: &MouseDownEvent, window, cx| this.set_menu(Some(ev.position), window, cx)),
            )
            .on_mouse_move(cx.listener(|this, ev, window, cx| this.moved(ev, window, cx)))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, ev, window, cx| this.left_up(ev, window, cx)))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                this.hovered = *hovered;
                cx.notify();
            }))
            .child(
                div()
                    .absolute()
                    .left(px(MARGIN))
                    .top(px(MARGIN))
                    .w(px(iw))
                    .h(px(ih))
                    .opacity(self.opacity)
                    .shadow(vec![BoxShadow {
                        color: glow,
                        offset: point(px(0.), px(0.)),
                        blur_radius: px(2. * MARGIN),
                        spread_radius: px(0.),
                        inset: false,
                    }])
                    .child(img(Arc::clone(&self.render)).size_full().object_fit(ObjectFit::Fill)),
            );
        if let Some(at) = self.menu {
            root = root.child(self.menu_element(at, cx));
        }
        root
    }
}

/// PNG bytes of the image (clipboard, "Save" to a .png).
pub(crate) fn encode_png(img: &RgbaImage) -> Result<Vec<u8>, String> {
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).map_err(|e| e.to_string())?;
    Ok(out.into_inner())
}

/// Writes the image in the format the extension names (png, jpg, bmp).
pub(crate) fn save_image(img: &RgbaImage, path: &Path) -> Result<(), String> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("png").to_ascii_lowercase();
    match ext.as_str() {
        // JPEG has no alpha.
        "jpg" | "jpeg" => image::DynamicImage::ImageRgba8(img.clone()).into_rgb8().save(path),
        _ => img.save(path),
    }
    .map_err(|e| e.to_string())
}

/// The folder and file name the save dialog starts with: Pictures, `%F_%H-%M.png`.
fn default_target() -> (PathBuf, String) {
    let dir = std::env::var_os("USERPROFILE")
        .map(|p| PathBuf::from(p).join("Pictures"))
        .filter(|p| p.is_dir())
        .unwrap_or_else(std::env::temp_dir);
    let offset = crate::platform::sys::clock().utc_offset;
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0))
        + offset;
    let (y, m, d) = arke_core::time::civil_from_days(secs.div_euclid(86_400));
    let t = secs.rem_euclid(86_400);
    (dir, format!("{y:04}-{m:02}-{d:02}_{:02}-{:02}.png", t / 3600, t / 60 % 60))
}

/// Win32, only for what GPUI has no call for: reading the screen position and moving the window
/// while it is dragged. Every call that can send the window a message is deferred to the
/// foreground executor, after GPUI has released the app (see `launcher/winpos.rs`).
mod win {
    use gpui::{App, Window};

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

    /// The display id GPUI uses for the monitor under a physical screen point, and its scale.
    pub(super) fn monitor_at(x: i32, y: i32) -> (Option<gpui::DisplayId>, f32) {
        imp::monitor_at(x, y)
    }

    /// The window's top-left on the screen. A read, no message is sent.
    pub(super) fn origin(t: Target) -> Option<(i32, i32)> {
        imp::origin(t.hwnd)
    }

    impl Target {
        pub(super) fn drag_begin(self, cx: &App) {
            let hwnd = self.hwnd;
            cx.foreground_executor().spawn(async move { imp::drag_begin(hwnd) }).detach();
        }
        pub(super) fn drag_move(self, cx: &App) {
            // One queued move is enough: it reads the cursor when it runs.
            if imp::claim_move() {
                let hwnd = self.hwnd;
                cx.foreground_executor().spawn(async move { imp::drag_move(hwnd) }).detach();
            }
        }
        pub(super) fn drag_end(self, cx: &App) {
            cx.foreground_executor().spawn(async move { imp::drag_end() }).detach();
        }
        pub(super) fn move_to(self, cx: &App, x: i32, y: i32) {
            let hwnd = self.hwnd;
            cx.foreground_executor().spawn(async move { imp::move_to(hwnd, x, y) }).detach();
        }
    }

    #[cfg(windows)]
    mod imp {
        use std::sync::Mutex;
        use std::sync::atomic::{AtomicBool, Ordering};

        use windows::Win32::Foundation::{HWND, POINT, RECT};
        use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromPoint};
        use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
        use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
        use windows::Win32::UI::WindowsAndMessaging::{
            GetCursorPos, GetWindowRect, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos,
        };

        /// Cursor and window top-left (physical) when the drag started.
        static DRAG: Mutex<Option<(POINT, POINT)>> = Mutex::new(None);
        static MOVE_QUEUED: AtomicBool = AtomicBool::new(false);

        fn handle(hwnd: isize) -> HWND {
            HWND(hwnd as *mut _)
        }

        pub(super) fn monitor_at(x: i32, y: i32) -> (Option<gpui::DisplayId>, f32) {
            // SAFETY: plain Win32 queries with out-parameters on the stack.
            unsafe {
                let monitor = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
                if monitor.is_invalid() {
                    return (None, 1.);
                }
                let (mut dx, mut dy) = (0u32, 0u32);
                let dpr = match GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) {
                    Ok(()) if dx > 0 => dx as f32 / 96.,
                    _ => 1.,
                };
                // GPUI's display id on Windows is the monitor handle.
                (Some(gpui::DisplayId::new(monitor.0 as u64)), dpr)
            }
        }

        pub(super) fn origin(hwnd: isize) -> Option<(i32, i32)> {
            let mut rect = RECT::default();
            // SAFETY: a plain read on Arke's own window.
            unsafe { GetWindowRect(handle(hwnd), &mut rect).ok()? };
            Some((rect.left, rect.top))
        }

        pub(super) fn drag_begin(hwnd: isize) {
            let (mut cursor, mut rect) = (POINT::default(), RECT::default());
            // SAFETY: plain Win32 calls on Arke's own window.
            unsafe {
                if GetCursorPos(&mut cursor).is_err() || GetWindowRect(handle(hwnd), &mut rect).is_err() {
                    return;
                }
                // So the moves keep coming even when the cursor outruns the window.
                let _ = SetCapture(handle(hwnd));
            }
            *DRAG.lock().unwrap_or_else(|e| e.into_inner()) = Some((cursor, POINT { x: rect.left, y: rect.top }));
        }

        pub(super) fn claim_move() -> bool {
            !MOVE_QUEUED.swap(true, Ordering::AcqRel)
        }

        pub(super) fn drag_move(hwnd: isize) {
            MOVE_QUEUED.store(false, Ordering::Release);
            let Some((start_cursor, start_origin)) = *DRAG.lock().unwrap_or_else(|e| e.into_inner()) else {
                return;
            };
            let mut cursor = POINT::default();
            // SAFETY: plain Win32 calls on Arke's own window.
            unsafe {
                if GetCursorPos(&mut cursor).is_err() {
                    return;
                }
                let _ = SetWindowPos(
                    handle(hwnd),
                    None,
                    start_origin.x + cursor.x - start_cursor.x,
                    start_origin.y + cursor.y - start_cursor.y,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
        }

        pub(super) fn drag_end() {
            *DRAG.lock().unwrap_or_else(|e| e.into_inner()) = None;
            // SAFETY: a plain Win32 call.
            let _ = unsafe { ReleaseCapture() };
        }

        pub(super) fn move_to(hwnd: isize, x: i32, y: i32) {
            // SAFETY: a plain Win32 call on Arke's own window.
            let _ = unsafe { SetWindowPos(handle(hwnd), None, x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE) };
        }
    }

    #[cfg(not(windows))]
    mod imp {
        pub(super) fn monitor_at(_: i32, _: i32) -> (Option<gpui::DisplayId>, f32) {
            (None, 1.)
        }
        pub(super) fn origin(_: isize) -> Option<(i32, i32)> {
            None
        }
        pub(super) fn drag_begin(_: isize) {}
        pub(super) fn claim_move() -> bool {
            false
        }
        pub(super) fn drag_move(_: isize) {}
        pub(super) fn drag_end() {}
        pub(super) fn move_to(_: isize, _: i32, _: i32) {}
    }
}
