//! The GPUI view of the editor: the screenshot with the layers painted over it, the pointer and
//! key input that drives [`Doc`], and the side panel (Flameshot's UtilityPanel: the active tool's
//! options, size, color and the layer list). It fills its window; the capture agent's selection
//! and toolbar go around it and hear from it through [`AnnotEvent`].
//!
//! Layers are painted by GPUI from vector paths; the picture that is copied or saved is made by
//! `raster` from the same objects. Pixelate and invert read the screenshot, so their pictures
//! are made by `raster` for the area they cover and cached (`effects`) between frames.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    canvas, div, font, point, px, size, App, Bounds, ClickEvent, Context, Corners, EventEmitter, FocusHandle,
    Focusable, FontStyle, FontWeight, Hsla, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    PathBuilder, Pixels, Point, Render, RenderImage, ScrollEvent, SharedString, StrikethroughStyle, TextAlign,
    TextRun, UnderlineStyle, Window,
};
use image::RgbaImage;

use super::doc::Doc;
use super::geom::{pt, rect_of, seg_dist, Pt, Rc};
use super::object::{arrow_parts, rect_offset, Object, COUNTER_OFFSET, COUNTER_PADDING, TEXT_PAD};
use super::raster::{self, Options};
use super::tool::{self, color_hex, is_dark, parse_color, Rgb, Tool};
use super::viewport::Viewport;

mod long;
pub(crate) use long::{tiles, Tile};

/// What the view tells its host.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum AnnotEvent {
    /// A toolbar button or shortcut that leaves the editor: Copy, Save, Pin, Accept or Exit.
    Leave(Tool),
    /// A shortcut that is not the editor's (move/resize/select the selection, take a screenshot).
    Action(&'static str),
    /// A press no layer or tool took: the capture's selection handling takes it.
    Unhandled(Pt),
    /// The color or a size changed: the host stores them in flameshot.ini.
    PrefsChanged,
}

pub(crate) struct AnnotView {
    pub(crate) doc: Doc,
    shot: Arc<RgbaImage>,
    /// The screenshot's texture; empty for a long picture, which has [`long::Long`]'s tiles.
    bg: Vec<Tile>,
    /// A picture bigger than the window: zoomed, scrolled, with its own bar.
    long: Option<long::Long>,
    /// Pixels per DIP.
    scale: f32,
    pub(crate) opts: Options,
    /// The visible toolbar buttons, in order (for their shortcuts).
    pub(crate) buttons: Vec<Tool>,
    /// `[Shortcuts]` of flameshot.ini: name to text.
    lookup: Box<dyn Fn(&str) -> String>,
    mouse: Pt,
    focus: FocusHandle,
    pub(crate) panel: bool,
    key_size: i32,
    /// The right-click color wheel, while the button is down.
    wheel: Option<Wheel>,
    /// Colors on the wheel (`userColors` of flameshot.ini; "picker" opens the side panel).
    pub(crate) palette: Vec<String>,
    renders: usize,
    painted: Arc<AtomicUsize>,
    viewport: (f32, f32),
    effects: Vec<(EffectKey, Arc<RenderImage>)>,
}

#[derive(Clone, Copy)]
struct Wheel {
    at: Pt,
    idx: usize,
}

#[derive(Clone, PartialEq)]
struct EffectKey {
    tool: Tool,
    a: (i32, i32),
    b: (i32, i32),
    size: i32,
}

impl EventEmitter<AnnotEvent> for AnnotView {}

impl Focusable for AnnotView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn to_render_image(img: &RgbaImage) -> Arc<RenderImage> {
    let mut bgra = img.clone();
    for p in bgra.pixels_mut() {
        p.0.swap(0, 2);
    }
    Arc::new(RenderImage::new(vec![image::Frame::new(bgra)]))
}

fn hsla(c: Rgb, a: f32) -> Hsla {
    gpui::Rgba { r: c.0 as f32 / 255.0, g: c.1 as f32 / 255.0, b: c.2 as f32 / 255.0, a }.into()
}

/// Doc coordinates to the window: `origin + p * zoom`.
#[derive(Clone, Copy)]
struct Xf {
    origin: Point<Pixels>,
    zoom: f32,
}

fn gp(xf: Xf, p: Pt) -> Point<Pixels> {
    point(xf.origin.x + px(p.x * xf.zoom), xf.origin.y + px(p.y * xf.zoom))
}

fn gb(xf: Xf, r: Rc) -> Bounds<Pixels> {
    Bounds::new(gp(xf, pt(r.x, r.y)), size(px(r.w * xf.zoom), px(r.h * xf.zoom)))
}

impl AnnotView {
    /// `shot` is the monitor's picture in pixels, `scale` its pixels per DIP.
    pub(crate) fn new(
        shot: Arc<RgbaImage>,
        scale: f32,
        doc: Doc,
        buttons: Vec<Tool>,
        lookup: Box<dyn Fn(&str) -> String>,
        cx: &mut Context<Self>,
    ) -> AnnotView {
        let bg = vec![Tile { y: 0, w: shot.width(), h: shot.height(), image: to_render_image(&shot) }];
        Self::with_tiles(shot, bg, scale, doc, buttons, lookup, cx)
    }

    fn with_tiles(
        shot: Arc<RgbaImage>,
        bg: Vec<Tile>,
        scale: f32,
        doc: Doc,
        buttons: Vec<Tool>,
        lookup: Box<dyn Fn(&str) -> String>,
        cx: &mut Context<Self>,
    ) -> AnnotView {
        AnnotView {
            doc,
            shot,
            bg,
            long: None,
            scale,
            opts: Options::default(),
            buttons,
            lookup,
            mouse: pt(0.0, 0.0),
            focus: cx.focus_handle(),
            panel: false,
            key_size: 0,
            wheel: None,
            palette: tool::SMALL_PALETTE.iter().map(|c| c.to_string()).collect(),
            renders: 0,
            painted: Arc::new(AtomicUsize::new(0)),
            viewport: (0.0, 0.0),
            effects: Vec::new(),
        }
    }

    /// The picture of the area `crop` (DIPs) with the layers on it, for Copy / Save / Pin.
    pub(crate) fn export(&self, crop: Rc) -> RgbaImage {
        raster::render_crop(&self.shot, crop, self.scale, &self.doc.objs, self.opts)
    }

    pub(crate) fn screenshot(&self) -> Arc<RgbaImage> {
        self.shot.clone()
    }

    /// Pixels per DIP of the picture.
    pub(crate) fn scale(&self) -> f32 {
        self.scale
    }

    pub(crate) fn mouse(&self) -> Pt {
        self.mouse
    }

    // ----------------------------------------------------------------- input

    pub(crate) fn press_tool(&mut self, t: Tool, cx: &mut Context<Self>) {
        if !self.doc.press(t) {
            cx.emit(AnnotEvent::Leave(t));
        } else if matches!(t, Tool::SizeUp | Tool::SizeDown) {
            cx.emit(AnnotEvent::PrefsChanged);
        }
        cx.notify();
    }

    fn key_down(&mut self, e: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let ks = &e.keystroke;
        let (ctrl, shift, alt, meta) = (ks.modifiers.control, ks.modifiers.shift, ks.modifiers.alt, ks.modifiers.platform);
        let key = ks.key.as_str();
        if self.doc.editing.is_none() && self.long_key(key, ctrl, shift, alt, cx) {
            return;
        }
        // typing a text layer
        if self.doc.editing.is_some() {
            if key == "escape" && !ctrl {
                self.doc.commit_text();
            } else if key == "enter" && ctrl {
                self.doc.commit_text();
            } else if let Some(t) = self.doc.editing.as_mut() {
                if key == "backspace" {
                    t.text.pop();
                } else if key == "enter" {
                    t.text.push('\n');
                } else if let Some(c) = ks.key_char.as_ref().filter(|_| !ctrl && !alt) {
                    t.text.push_str(c);
                } else if key == "space" && !ctrl {
                    t.text.push(' ');
                }
            }
            cx.notify();
            return;
        }
        // digits type a tool size, as in Flameshot
        if !ctrl && !alt && !shift && !meta && key.len() == 1 && key.as_bytes()[0].is_ascii_digit() {
            let d = (key.as_bytes()[0] - b'0') as i32;
            self.key_size = self.key_size * 10 + d;
            if self.key_size > 999 {
                self.key_size = d;
            }
            self.doc.tool_size_changed(self.key_size);
            cx.emit(AnnotEvent::PrefsChanged);
            cx.notify();
            return;
        }
        self.key_size = 0;
        if key == "escape" && !ctrl && !shift && !alt {
            if self.doc.escape() {
                cx.notify();
            } else if self.panel {
                self.panel = false;
                cx.notify();
            } else {
                cx.emit(AnnotEvent::Leave(Tool::Exit));
            }
            return;
        }
        let found = tool::find_tool_shortcut(&self.buttons, &*self.lookup, key, ctrl, shift, alt, meta);
        if let Some(t) = found {
            self.press_tool(t, cx);
            return;
        }
        let extra = tool::find_extra_shortcut(&*self.lookup, key, ctrl, shift, alt, meta);
        if let Some(name) = extra {
            match name {
                "TYPE_TOGGLE_PANEL" => self.panel = !self.panel,
                "TYPE_DELETE_CURRENT_TOOL" => self.doc.delete_selected(),
                "TYPE_COMMIT_CURRENT_TOOL" => self.doc.commit_text(),
                "TYPE_CANCEL" => {
                    self.doc.tool = Tool::None;
                    self.doc.selected = None;
                    cx.emit(AnnotEvent::Action(name));
                }
                other => cx.emit(AnnotEvent::Action(other)),
            }
            cx.notify();
        }
    }

    fn mouse_down(&mut self, e: &MouseDownEvent, cx: &mut Context<Self>) {
        let p = self.doc_point(e.position);
        self.mouse = p;
        if e.button == MouseButton::Right {
            self.doc.commit_text();
            let cur = self.palette.iter().position(|c| parse_color(c) == Some(self.doc.color)).unwrap_or(0);
            self.wheel = Some(Wheel { at: p, idx: cur });
            cx.notify();
            return;
        }
        if e.click_count == 2 && self.doc.double_click(p) {
            cx.notify();
            return;
        }
        if self.doc.pointer_down(p) {
            // The editor took the press: the selection under it must not move too.
            cx.stop_propagation();
        } else {
            self.start_pan(e.position);
            cx.emit(AnnotEvent::Unhandled(p));
        }
        cx.notify();
    }

    fn mouse_move(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        if self.drag_long(e) {
            cx.notify();
            return;
        }
        let p = self.doc_point(e.position);
        self.mouse = p;
        if let Some(w) = self.wheel.as_mut() {
            w.idx = wheel_index(w.at, p, self.palette.len(), w.idx);
            cx.notify();
            return;
        }
        if e.pressed_button == Some(MouseButton::Left) {
            self.doc.pointer_move(p, e.modifiers.control);
        }
        cx.notify();
    }

    fn mouse_up(&mut self, e: &MouseUpEvent, cx: &mut Context<Self>) {
        if e.button == MouseButton::Right {
            if let Some(w) = self.wheel.take() {
                self.choose_wheel(w.idx, cx);
            }
            return;
        }
        self.end_pan();
        self.doc.pointer_up();
        cx.notify();
    }

    fn scroll(&mut self, e: &ScrollEvent, cx: &mut Context<Self>) {
        if self.long.is_some() {
            self.long_wheel(e, cx);
            return;
        }
        let dy = f32::from(e.delta.pixel_delta(px(20.0)).y);
        if dy != 0.0 {
            self.doc.scroll(dy > 0.0, e.modifiers.control);
            cx.emit(AnnotEvent::PrefsChanged);
            cx.notify();
        }
    }

    /// Applies slot `idx` of the color wheel: a color, or the panel for "picker".
    fn choose_wheel(&mut self, idx: usize, cx: &mut Context<Self>) {
        match self.palette.get(idx).map(String::as_str) {
            Some("picker") => self.panel = true,
            Some(c) => {
                if let Some(rgb) = parse_color(c) {
                    self.doc.set_color(rgb);
                    cx.emit(AnnotEvent::PrefsChanged);
                }
            }
            None => {}
        }
        cx.notify();
    }

    // ------------------------------------------------- hooks for the self-test

    /// Draws with `tool` from `a` to `b` the way the pointer would.
    pub(crate) fn sim_draw(&mut self, tool_: Tool, a: Pt, b: Pt, cx: &mut Context<Self>) {
        if self.doc.tool != tool_ {
            self.doc.press(tool_);
        }
        self.doc.pointer_down(a);
        self.doc.pointer_move(pt((a.x + b.x) / 2.0, (a.y + b.y) / 2.0), false);
        self.doc.pointer_move(b, false);
        self.doc.pointer_up();
        cx.notify();
    }

    /// A toolbar button (what its click or shortcut does).
    pub(crate) fn sim_press(&mut self, t: Tool, cx: &mut Context<Self>) {
        self.press_tool(t, cx);
    }

    /// Opens the wheel at `at` and moves to slot `idx` (what a right press and a move do).
    pub(crate) fn sim_wheel(&mut self, at: Pt, idx: usize, cx: &mut Context<Self>) {
        self.wheel = Some(Wheel { at, idx });
        cx.notify();
    }

    /// Releases the right button.
    pub(crate) fn sim_wheel_release(&mut self, cx: &mut Context<Self>) {
        if let Some(w) = self.wheel.take() {
            self.choose_wheel(w.idx, cx);
        }
    }

    /// (viewport w, h in DIPs, renders, objects, times the canvas was painted).
    pub(crate) fn diagnostics(&self) -> (f32, f32, usize, usize, usize) {
        (self.viewport.0, self.viewport.1, self.renders, self.doc.objs.len(), self.painted.load(Ordering::Relaxed))
    }

    // ----------------------------------------------------------- measuring

    /// Measures every text layer (hit testing and the selection frame need it).
    fn measure_texts(&mut self, window: &Window) {
        let sys = window.text_system().clone();
        let measure = |o: &Object| -> (f32, f32) {
            let px_size = o.font_px();
            let mut w = 0.0f32;
            let mut lines = 0usize;
            for l in o.text.split('\n') {
                let run = text_run(o, l.len(), Hsla::default(), o.bold);
                let line = sys.shape_line(SharedString::from(l.to_owned()), px(px_size), &[run], None);
                w = w.max(f32::from(line.width));
                lines += 1;
            }
            (w, lines.max(1) as f32 * px_size * 1.25)
        };
        let mut measured: Vec<(usize, f32, f32)> = Vec::new();
        for (i, o) in self.doc.objs.iter().enumerate() {
            if o.tool == Tool::Text && !o.text.is_empty() {
                let (w, h) = measure(o);
                measured.push((i, w, h));
            }
        }
        let editing = self.doc.editing.as_ref().map(|o| measure(o));
        for (i, w, h) in measured {
            self.doc.objs[i].text_w = w;
            self.doc.objs[i].text_h = h;
        }
        if let (Some(e), Some((w, h))) = (self.doc.editing.as_mut(), editing) {
            e.text_w = w;
            e.text_h = h;
        }
    }

    /// Pixelate / invert layers are pictures of the screenshot: made once per change.
    fn effect_for(&mut self, o: &Object) -> Option<(Rc, Arc<RenderImage>)> {
        let r = rect_of(o.a(), o.b());
        if r.w < 1.0 || r.h < 1.0 {
            return None;
        }
        let key = EffectKey {
            tool: o.tool,
            a: (o.a().x.round() as i32, o.a().y.round() as i32),
            b: (o.b().x.round() as i32, o.b().y.round() as i32),
            size: o.size,
        };
        if let Some((_, img)) = self.effects.iter().find(|(k, _)| *k == key) {
            return Some((r, img.clone()));
        }
        let pic = raster::render_crop(&self.shot, r, self.scale, std::slice::from_ref(o), self.opts);
        let img = to_render_image(&pic);
        self.effects.push((key, img.clone()));
        if self.effects.len() > 24 {
            self.effects.remove(0);
        }
        Some((r, img))
    }
}

fn text_run(o: &Object, len: usize, color: Hsla, bold: bool) -> TextRun {
    let mut f = font("Segoe UI");
    if bold {
        f.weight = FontWeight::BOLD;
    }
    if o.italic {
        f.style = FontStyle::Italic;
    }
    TextRun {
        len,
        font: f,
        color,
        background_color: None,
        underline: o.under.then(|| UnderlineStyle { thickness: px(1.0), color: None, wavy: false }),
        strikethrough: o.strike.then(|| StrikethroughStyle { thickness: px(1.0), color: None }),
    }
}

// ------------------------------------------------------------------- paint

struct Scene {
    /// Each piece of the picture and where it goes, in doc units.
    bg: Vec<(Rc, Arc<RenderImage>)>,
    /// Where doc (0, 0) is, from the element's corner, and the zoom.
    offset: Pt,
    zoom: f32,
    objs: Vec<Object>,
    cur: Option<Object>,
    editing: Option<Object>,
    selected: Option<usize>,
    effects: Vec<(Rc, Arc<RenderImage>)>,
    reverse_arrow: bool,
    counter_outline: bool,
    preview: Option<(Tool, Pt, Rgb, i32)>,
    wheel: Option<(Pt, Vec<Option<Rgb>>, usize)>,
    painted: Arc<AtomicUsize>,
}

fn poly(pts: &[Pt], origin: Xf) -> Vec<Point<Pixels>> {
    pts.iter().map(|p| gp(origin, *p)).collect()
}

fn circle_pts(c: Pt, r: f32) -> Vec<Pt> {
    (0..48)
        .map(|i| {
            let a = i as f32 / 48.0 * std::f32::consts::TAU;
            pt(c.x + r * a.cos(), c.y + r * a.sin())
        })
        .collect()
}

fn ellipse_pts(r: Rc) -> Vec<Pt> {
    let (cx, cy) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
    (0..96)
        .map(|i| {
            let a = i as f32 / 96.0 * std::f32::consts::TAU;
            pt(cx + r.w / 2.0 * a.cos(), cy + r.h / 2.0 * a.sin())
        })
        .collect()
}

fn round_rect_pts(r: Rc, rad: f32) -> Vec<Pt> {
    let rad = rad.min(r.w / 2.0).min(r.h / 2.0).max(0.0);
    let corners = [
        (r.x + r.w - rad, r.y + rad, -90.0f32),
        (r.x + r.w - rad, r.y + r.h - rad, 0.0),
        (r.x + rad, r.y + r.h - rad, 90.0),
        (r.x + rad, r.y + rad, 180.0),
    ];
    let mut out = Vec::new();
    for (cx, cy, start) in corners {
        for i in 0..=6 {
            let a = (start + 90.0 * i as f32 / 6.0).to_radians();
            out.push(pt(cx + rad * a.cos(), cy + rad * a.sin()));
        }
    }
    out
}

fn fill_poly(window: &mut Window, pts: &[Pt], origin: Xf, color: Hsla) {
    if pts.len() < 3 {
        return;
    }
    let mut b = PathBuilder::fill();
    b.add_polygon(&poly(pts, origin), true);
    if let Ok(path) = b.build() {
        window.paint_path(path, color);
    }
}

fn stroke_poly(window: &mut Window, pts: &[Pt], closed: bool, w: f32, origin: Xf, color: Hsla) {
    if pts.len() < 2 {
        return;
    }
    let mut b = PathBuilder::stroke(px((w * origin.zoom).max(0.5)));
    b.add_polygon(&poly(pts, origin), closed);
    if let Ok(path) = b.build() {
        window.paint_path(path, color);
    }
}

/// A line with round caps.
fn segment(window: &mut Window, a: Pt, b: Pt, w: f32, origin: Xf, color: Hsla) {
    stroke_poly(window, &[a, b], false, w, origin, color);
    fill_poly(window, &circle_pts(a, w / 2.0), origin, color);
    fill_poly(window, &circle_pts(b, w / 2.0), origin, color);
}

fn rect_frame(r: Rc) -> [Pt; 4] {
    [pt(r.x, r.y), pt(r.x + r.w, r.y), pt(r.x + r.w, r.y + r.h), pt(r.x, r.y + r.h)]
}

fn paint_text(window: &mut Window, cx: &mut App, o: &Object, at: Pt, origin: Xf, color: Hsla) {
    let size_px = o.font_px();
    let line_h = size_px * 1.25;
    for (i, l) in o.text.split('\n').enumerate() {
        if l.is_empty() {
            continue;
        }
        let run = text_run(o, l.len(), color, o.bold);
        let line = window.text_system().shape_line(SharedString::from(l.to_owned()), px(size_px * origin.zoom), &[run], None);
        let _ = line.paint(gp(origin, pt(at.x, at.y + i as f32 * line_h)), px(line_h * origin.zoom), TextAlign::Left, None, window, cx);
    }
}

fn paint_object(window: &mut Window, cx: &mut App, o: &Object, origin: Xf, scene: &Scene) {
    let w = o.size as f32;
    let col = hsla(o.color, 1.0);
    match o.tool {
        Tool::Pencil => {
            if o.pts.len() == 1 {
                fill_poly(window, &circle_pts(o.pts[0], w / 2.0), origin, col);
            } else {
                stroke_poly(window, &o.pts, false, w, origin, col);
                fill_poly(window, &circle_pts(o.pts[0], w / 2.0), origin, col);
                fill_poly(window, &circle_pts(o.b(), w / 2.0), origin, col);
            }
        }
        Tool::Line => segment(window, o.a(), o.b(), w, origin, col),
        Tool::Marker => segment(window, o.a(), o.b(), w, origin, hsla(o.color, 0.35)),
        Tool::Arrow => {
            let (head, tail) = if scene.reverse_arrow { (o.b(), o.a()) } else { (o.a(), o.b()) };
            let (end, tip) = arrow_parts(head, tail, o.size, o.arrow_curved);
            segment(window, head, end, w, origin, col);
            fill_poly(window, &tip, origin, col);
        }
        Tool::Selection => stroke_poly(window, &rect_frame(rect_of(o.a(), o.b())), true, w, origin, col),
        Tool::Rectangle => {
            let off = rect_offset(o.size);
            let r = rect_of(o.a(), o.b());
            let r = Rc { x: r.x - off, y: r.y - off, w: r.w + 2.0 * off, h: r.h + 2.0 * off };
            fill_poly(window, &round_rect_pts(r, w), origin, col);
        }
        Tool::Circle => stroke_poly(window, &ellipse_pts(rect_of(o.a(), o.b())), true, w, origin, col),
        Tool::Text => {
            if !o.text.is_empty() {
                paint_text(window, cx, o, pt(o.a().x + TEXT_PAD, o.a().y + TEXT_PAD), origin, col);
            }
        }
        Tool::Counter => {
            let bubble = w + COUNTER_OFFSET;
            let (a, b) = (o.a(), o.b());
            let l = seg_dist(b, a, a);
            if l > bubble {
                let (nx, ny) = ((b.y - a.y) / l * bubble, -(b.x - a.x) / l * bubble);
                fill_poly(window, &[a, pt(a.x + nx, a.y + ny), b, pt(a.x - nx, a.y - ny)], origin, col);
            }
            let (mut contrast, mut anti) = (Rgb(0, 0, 0), Rgb(255, 255, 255));
            if is_dark(o.color) {
                std::mem::swap(&mut contrast, &mut anti);
            }
            if scene.counter_outline {
                fill_poly(window, &circle_pts(a, bubble + COUNTER_PADDING), origin, hsla(anti, 1.0));
                stroke_poly(window, &circle_pts(a, bubble + COUNTER_PADDING), true, 1.0, origin, hsla(contrast, 1.0));
            }
            fill_poly(window, &circle_pts(a, bubble), origin, col);
            let label = o.count.to_string();
            let mut size_px = bubble;
            while size_px > 2.0 {
                let run = text_run(o, label.len(), hsla(contrast, 1.0), true);
                let line = window.text_system().shape_line(SharedString::from(label.clone()), px(size_px), &[run], None);
                if f32::from(line.width) <= bubble || size_px <= 3.0 {
                    let x = a.x - f32::from(line.width) / 2.0;
                    let y = a.y - size_px * 1.25 / 2.0;
                    let run = text_run(o, label.len(), hsla(contrast, 1.0), true);
                    let drawn = window.text_system().shape_line(SharedString::from(label.clone()), px(size_px * origin.zoom), &[run], None);
                    let _ = drawn.paint(gp(origin, pt(x, y)), px(size_px * 1.25 * origin.zoom), TextAlign::Left, None, window, cx);
                    break;
                }
                size_px -= 1.0;
            }
        }
        Tool::Pixelate | Tool::Invert => {
            let r = rect_of(o.a(), o.b());
            if let Some((_, img)) = scene.effects.iter().find(|(er, _)| *er == r) {
                let b = gb(origin, r);
                let _ = window.paint_image(b, b, Corners::default(), img.clone(), 0, false);
            }
        }
        _ => {}
    }
}

fn paint_scene(bounds: Bounds<Pixels>, scene: &Scene, window: &mut Window, cx: &mut App) {
    scene.painted.fetch_add(1, Ordering::Relaxed);
    let origin = Xf {
        origin: point(bounds.origin.x + px(scene.offset.x), bounds.origin.y + px(scene.offset.y)),
        zoom: scene.zoom,
    };
    for (r, image) in &scene.bg {
        let b = gb(origin, *r);
        // A long picture is mostly out of sight: what is not on screen is not sent to the GPU.
        if b.intersects(&bounds) {
            let _ = window.paint_image(b, b, Corners::default(), image.clone(), 0, false);
        }
    }
    let editing_pts = scene.editing.as_ref().map(|e| e.pts.clone());
    for (i, o) in scene.objs.iter().enumerate() {
        if editing_pts.as_ref() != Some(&o.pts) {
            paint_object(window, cx, o, origin, scene);
        }
        if scene.selected == Some(i) {
            let frame = rect_frame(o.bounds());
            stroke_poly(window, &frame, true, 3.0, origin, hsla(Rgb(0, 0, 0), 1.0));
            stroke_poly(window, &frame, true, 1.0, origin, hsla(Rgb(255, 255, 255), 1.0));
        }
    }
    if let Some(o) = &scene.cur {
        paint_object(window, cx, o, origin, scene);
    }
    if let Some(o) = &scene.editing {
        paint_object(window, cx, o, origin, scene);
        stroke_poly(window, &rect_frame(o.bounds()), true, 1.0, origin, hsla(Rgb(255, 255, 255), 0.8));
    }
    if let Some((center, slots, idx)) = &scene.wheel {
        paint_wheel(window, origin, *center, slots, *idx);
    }
    // the tool under the pointer
    if let Some((t, m, color, sz)) = scene.preview {
        match t {
            Tool::Counter => fill_poly(window, &circle_pts(m, (sz + 2) as f32 + COUNTER_OFFSET), origin, hsla(color, 0.35)),
            Tool::Marker => fill_poly(window, &circle_pts(m, (sz + 14) as f32 / 2.0), origin, hsla(color, 0.35)),
            Tool::Pixelate | Tool::Invert | Tool::Text => {}
            _ => {
                let h = sz as f32 / 2.0 + if t == Tool::Pencil { 1.0 } else { 0.0 };
                let r = Rc { x: m.x - h, y: m.y - h, w: 2.0 * h, h: 2.0 * h };
                fill_poly(window, &rect_frame(r), origin, hsla(color, 1.0));
            }
        }
    }
}

/// Flameshot's color wheel: slots on a ring, the first on top, going clockwise.
fn wheel_radius(n: usize) -> f32 {
    (3 * n) as f32 + 35.0
}

fn wheel_slot(center: Pt, n: usize, i: usize) -> Pt {
    let a = (90.0 + 360.0 * i as f32 / n as f32).to_radians();
    let r = wheel_radius(n);
    pt(center.x + r * a.cos(), center.y - r * a.sin())
}

/// The slot the pointer points at (the current one while it is near the middle).
fn wheel_index(center: Pt, p: Pt, n: usize, cur: usize) -> usize {
    let (dx, dy) = (p.x - center.x, p.y - center.y);
    if n == 0 || (dx * dx + dy * dy).sqrt() < (3 * n) as f32 * 0.4 + 14.0 {
        return cur;
    }
    let ang = (-dy).atan2(dx);
    let mut best = cur;
    let mut best_d = f32::MAX;
    for i in 0..n {
        let a = (90.0 + 360.0 * i as f32 / n as f32).to_radians();
        let mut d = (a - ang) % std::f32::consts::TAU;
        if d > std::f32::consts::PI {
            d -= std::f32::consts::TAU;
        } else if d < -std::f32::consts::PI {
            d += std::f32::consts::TAU;
        }
        if d.abs() < best_d {
            best_d = d.abs();
            best = i;
        }
    }
    best
}

fn paint_wheel(window: &mut Window, origin: Xf, center: Pt, slots: &[Option<Rgb>], idx: usize) {
    let n = slots.len();
    if n == 0 {
        return;
    }
    let r = wheel_radius(n);
    let sw = 21.7f32;
    let disc = r + sw / 2.0 + 14.0;
    fill_poly(window, &circle_pts(center, disc), origin, hsla(Rgb(0x2a, 0x2a, 0x2e), 0.92));
    stroke_poly(window, &circle_pts(center, disc - 0.5), true, 1.0, origin, hsla(Rgb(255, 255, 255), 0.15));
    for (i, slot) in slots.iter().enumerate() {
        let c = wheel_slot(center, n, i);
        let on = i == idx;
        let rad = if on { sw / 2.0 * 1.18 } else { sw / 2.0 };
        if on {
            stroke_poly(window, &circle_pts(c, rad + 4.0), true, 2.2, origin, hsla(Rgb(0x14, 0xb8, 0xa6), 1.0));
        }
        // the "picker" slot has no color: a gray disc with a plus
        let fill = slot.unwrap_or(Rgb(0x90, 0x90, 0x98));
        fill_poly(window, &circle_pts(c, rad), origin, hsla(fill, 1.0));
        stroke_poly(window, &circle_pts(c, rad), true, 1.2, origin, hsla(Rgb(255, 255, 255), 0.4));
    }
    if let Some(Some(c)) = slots.get(idx) {
        fill_poly(window, &circle_pts(center, sw * 0.85), origin, hsla(*c, 1.0));
        stroke_poly(window, &circle_pts(center, sw * 0.85), true, 1.5, origin, hsla(Rgb(255, 255, 255), 0.33));
    }
}

// ------------------------------------------------------------------ render

const PANEL_W: f32 = 290.0;
const PANEL_BG: u32 = 0x001c_1c1f;

fn rgb_u32(v: u32) -> Hsla {
    gpui::rgb(v).into()
}

impl AnnotView {
    fn small_button(&self, id: &'static str, label: &str, on: bool) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id)
            .px_2()
            .py_1()
            .rounded_md()
            .cursor_pointer()
            .border_1()
            .border_color(if on { rgb_u32(0x0014_b8a6) } else { rgb_u32(0x003a_3a40) })
            .bg(if on { rgb_u32(0x0014_b8a6).opacity(0.25) } else { rgb_u32(0x002a_2a2e) })
            .text_color(rgb_u32(0x00ec_ecee))
            .text_sm()
            .child(label.to_string())
    }

    fn render_panel(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let doc = &self.doc;
        let mut col = div()
            .absolute()
            .left_0()
            .top_0()
            .bottom_0()
            .w(px(PANEL_W))
            .p_3()
            .gap_2()
            .flex()
            .flex_col()
            .bg(rgb_u32(PANEL_BG))
            .text_color(rgb_u32(0x00ec_ecee))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        if doc.tool == Tool::Arrow {
            let label = if doc.arrow_curved { "Curved" } else { "Default" };
            let style = self.small_button("arrow-style", label, false).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.doc.arrow_curved = !this.doc.arrow_curved;
                cx.emit(AnnotEvent::PrefsChanged);
                cx.notify();
            }));
            col = col.child(div().flex().gap_2().items_center().child("Arrow style:").child(style));
        }
        if doc.tool == Tool::Text {
            let bold = self.small_button("t-bold", "Bold", doc.bold).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.doc.bold = !this.doc.bold;
                if let Some(e) = this.doc.editing.as_mut() {
                    e.bold = this.doc.bold;
                }
                cx.notify();
            }));
            let italic = self.small_button("t-italic", "Italic", doc.italic).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.doc.italic = !this.doc.italic;
                if let Some(e) = this.doc.editing.as_mut() {
                    e.italic = this.doc.italic;
                }
                cx.notify();
            }));
            let under = self.small_button("t-under", "Underline", doc.under).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.doc.under = !this.doc.under;
                if let Some(e) = this.doc.editing.as_mut() {
                    e.under = this.doc.under;
                }
                cx.notify();
            }));
            let strike = self.small_button("t-strike", "StrikeOut", doc.strike).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.doc.strike = !this.doc.strike;
                if let Some(e) = this.doc.editing.as_mut() {
                    e.strike = this.doc.strike;
                }
                cx.notify();
            }));
            col = col.child(div().flex().flex_wrap().gap_1().child(bold).child(italic).child(under).child(strike));
        }
        // size
        let down = self.small_button("size-down", "-", false).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
            this.doc.tool_size_changed(this.doc.size - 1);
            cx.emit(AnnotEvent::PrefsChanged);
            cx.notify();
        }));
        let up = self.small_button("size-up", "+", false).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
            this.doc.tool_size_changed(this.doc.size + 1);
            cx.emit(AnnotEvent::PrefsChanged);
            cx.notify();
        }));
        col = col.child(
            div()
                .flex()
                .gap_2()
                .items_center()
                .child(div().flex_grow(1.0).child("Active tool size: "))
                .child(down)
                .child(div().w(px(40.0)).flex().justify_center().child(doc.size.to_string()))
                .child(up),
        );
        // color
        let mut swatches = div().flex().flex_wrap().gap_1();
        for (i, c) in tool::LARGE_PALETTE.iter().enumerate() {
            let Some(rgb) = parse_color(c) else { continue };
            let on = rgb == doc.color;
            swatches = swatches.child(
                div()
                    .id(SharedString::from(format!("swatch{i}")))
                    .size(px(24.0))
                    .rounded_md()
                    .cursor_pointer()
                    .border_2()
                    .border_color(if on { rgb_u32(0x00ff_ffff) } else { rgb_u32(0x003a_3a40) })
                    .bg(hsla(rgb, 1.0))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.doc.set_color(rgb);
                        cx.emit(AnnotEvent::PrefsChanged);
                        cx.notify();
                    })),
            );
        }
        col = col
            .child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child("Active Color: ")
                    .child(div().h(px(18.0)).flex_grow(1.0).rounded_sm().bg(hsla(doc.color, 1.0)))
                    .child(color_hex(doc.color)),
            )
            .child(swatches);
        // layers
        let del = self.small_button("l-del", "Delete", false).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
            this.doc.delete_selected();
            cx.notify();
        }));
        let lup = self.small_button("l-up", "Move up", false).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
            if let Some(i) = this.doc.selected {
                this.doc.move_layer(i, -1);
            }
            cx.notify();
        }));
        let ldown = self.small_button("l-down", "Move down", false).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
            if let Some(i) = this.doc.selected {
                this.doc.move_layer(i, 1);
            }
            cx.notify();
        }));
        col = col.child(div().flex().gap_1().child(del).child(lup).child(ldown));
        let mut list = div().flex().flex_col().p_1().rounded_md().border_1().border_color(rgb_u32(0x003a_3a40));
        list = list.child(div().px_2().py_1().text_sm().child("<Empty>"));
        for (i, o) in doc.objs.iter().enumerate() {
            let on = doc.selected == Some(i);
            list = list.child(
                div()
                    .id(SharedString::from(format!("layer{i}")))
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .cursor_pointer()
                    .text_sm()
                    .bg(if on { rgb_u32(0x0014_b8a6).opacity(0.35) } else { rgb_u32(PANEL_BG) })
                    .child(o.layer_info())
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.doc.tool = Tool::None;
                        this.doc.selected = Some(i);
                        cx.notify();
                    })),
            );
        }
        let close = self.small_button("panel-close", "Close", false).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
            this.panel = false;
            cx.notify();
        }));
        col.child(list).child(close).into_any_element()
    }
}

impl Render for AnnotView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.measure_texts(window);
        let vp = window.viewport_size();
        let (width, height) = (f32::from(vp.width), f32::from(vp.height));
        self.viewport = (width, height);
        let (offset, zoom) = self.layout_long(width, height);
        self.renders += 1;
        // pictures for the layers that read the screenshot
        let mut effects = Vec::new();
        let layers: Vec<Object> = self
            .doc
            .objs
            .iter()
            .chain(self.doc.cur.iter())
            .filter(|o| matches!(o.tool, Tool::Pixelate | Tool::Invert))
            .cloned()
            .collect();
        for o in &layers {
            if let Some(e) = self.effect_for(o) {
                effects.push(e);
            }
        }
        let t = self.doc.tool;
        let drawing = t != Tool::None && t != Tool::Move;
        let bg = match self.long {
            None => self.bg.iter().map(|t| (Rc { x: 0.0, y: 0.0, w: width, h: height }, t.image.clone())).collect(),
            Some(_) => self.bg.iter().map(|t| (t.rect(self.scale), t.image.clone())).collect(),
        };
        let scene = Scene {
            bg,
            offset,
            zoom,
            objs: self.doc.objs.clone(),
            cur: self.doc.cur.clone(),
            editing: self.doc.editing.clone(),
            selected: self.doc.selected,
            effects,
            reverse_arrow: self.opts.reverse_arrow,
            counter_outline: self.opts.counter_outline,
            preview: (drawing && self.doc.cur.is_none() && self.doc.editing.is_none())
                .then_some((t, self.mouse, self.doc.color, self.doc.size)),
            wheel: self.wheel.map(|w| (w.at, self.palette.iter().map(|c| parse_color(c)).collect(), w.idx)),
            painted: self.painted.clone(),
        };
        let panel = if self.panel { Some(self.render_panel(cx)) } else { None };
        let long_bar = self.render_long(cx);
        let long = self.long.is_some();
        div()
            .id("annot")
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .overflow_hidden()
            .when(long, |d| d.bg(rgb_u32(PANEL_BG)))
            .cursor(if drawing { gpui::CursorStyle::Crosshair } else { gpui::CursorStyle::Arrow })
            .on_key_down(cx.listener(Self::key_down))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, _, cx| this.mouse_down(e, cx)))
            .on_mouse_down(MouseButton::Right, cx.listener(|this, e: &MouseDownEvent, _, cx| this.mouse_down(e, cx)))
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| this.mouse_move(e, cx)))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, e: &MouseUpEvent, _, cx| this.mouse_up(e, cx)))
            .on_mouse_up(MouseButton::Right, cx.listener(|this, e: &MouseUpEvent, _, cx| this.mouse_up(e, cx)))
            .on_scroll(cx.listener(|this, e: &ScrollEvent, _, cx| this.scroll(e, cx)))
            .child(
                canvas(|_, _, _| (), move |bounds, (), window, cx| paint_scene(bounds, &scene, window, cx))
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
            )
            .children(long_bar)
            .children(panel)
    }
}
