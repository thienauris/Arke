//! The editor on a picture bigger than its window (a scrolling capture): the layers are the same,
//! looked at through a [`Viewport`]. The wheel scrolls (Ctrl: zoom, Shift: sideways), a drag with
//! no tool picked pans, and a bar on top has the tools, Copy / Save / Pin and the zoom.
//!
//! The picture goes to the GPU in strips: a texture taller than the card allows (16384 px with
//! Direct3D 11) could not be made at all.

use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    div, px, svg, AnyElement, ClickEvent, Context, FocusHandle, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels,
    Point, RenderImage, ScrollEvent, SharedString,
};
use image::RgbaImage;

use super::{rgb_u32, to_render_image, AnnotView, PANEL_BG};
use crate::shot::annot::doc::Doc;
use crate::shot::annot::geom::{pt, Pt, Rc};
use crate::shot::annot::tool::Tool;
use crate::shot::annot::viewport::{Viewport, ZOOM_STEP};

/// Height of the bar on top.
pub(crate) const BAR_H: f32 = 44.0;
/// The tallest strip sent to the GPU as one texture.
pub(crate) const TILE: u32 = 2048;
const SCROLLBAR_W: f32 = 12.0;
/// One arrow key.
const LINE: f32 = 60.0;

/// A strip of the picture: its first row, its size (pixels) and its texture.
#[derive(Clone)]
pub(crate) struct Tile {
    pub(crate) y: u32,
    pub(crate) w: u32,
    pub(crate) h: u32,
    pub(crate) image: Arc<RenderImage>,
}

impl Tile {
    /// Where the strip goes, doc units.
    pub(super) fn rect(&self, scale: f32) -> Rc {
        Rc { x: 0.0, y: self.y as f32 / scale, w: self.w as f32 / scale, h: self.h as f32 / scale }
    }
}

/// Cuts the picture into strips. Slow for a long one: call it off the UI thread.
pub(crate) fn tiles(shot: &RgbaImage) -> Vec<Tile> {
    let (w, h) = shot.dimensions();
    (0..h)
        .step_by(TILE as usize)
        .map(|y| {
            let th = TILE.min(h - y);
            let strip = image::imageops::crop_imm(shot, 0, y, w, th).to_image();
            Tile { y, w, h: th, image: to_render_image(&strip) }
        })
        .collect()
}

/// What only a long picture needs.
pub(super) struct Long {
    pub(super) vp: Viewport,
    /// A drag that moves the picture: where it began, and the scroll then.
    pan: Option<(Pt, (f32, f32))>,
    /// The scroll bar's thumb is held.
    bar: bool,
}

fn screen(p: Point<Pixels>) -> Pt {
    pt(f32::from(p.x), f32::from(p.y))
}

impl AnnotView {
    /// The editor for a long picture already cut into `strips` (see [`tiles`]). It must fill its
    /// window.
    pub(crate) fn new_long(
        shot: Arc<RgbaImage>,
        strips: Vec<Tile>,
        scale: f32,
        doc: Doc,
        buttons: Vec<Tool>,
        lookup: Box<dyn Fn(&str) -> String>,
        cx: &mut Context<Self>,
    ) -> AnnotView {
        let content = (shot.width() as f32 / scale, shot.height() as f32 / scale);
        // The textures of a long picture are big and Arke stays running: free them with the view.
        cx.on_release(|this, cx| {
            for tile in std::mem::take(&mut this.bg) {
                cx.drop_image(tile.image, None);
            }
        })
        .detach();
        let mut view = Self::with_tiles(shot, strips, scale, doc, buttons, lookup, cx);
        view.long = Some(Long { vp: Viewport::new(content, BAR_H), pan: None, bar: false });
        view
    }

    /// A window point in doc coordinates.
    pub(super) fn doc_point(&self, p: Point<Pixels>) -> Pt {
        match &self.long {
            Some(l) => l.vp.to_doc(screen(p)),
            None => screen(p),
        }
    }

    /// Where doc (0, 0) is and the zoom, for this frame.
    pub(super) fn layout_long(&mut self, w: f32, h: f32) -> (Pt, f32) {
        match &mut self.long {
            Some(l) => {
                l.vp.resize(w, h);
                (l.vp.offset(), l.vp.zoom)
            }
            None => (pt(0.0, 0.0), 1.0),
        }
    }

    pub(super) fn start_pan(&mut self, at: Point<Pixels>) {
        if self.doc.tool != Tool::None {
            return;
        }
        if let Some(l) = &mut self.long {
            l.pan = Some((screen(at), l.vp.scroll));
        }
    }

    /// A move while the picture or the scroll bar is held.
    pub(super) fn drag_long(&mut self, e: &MouseMoveEvent) -> bool {
        let Some(l) = &mut self.long else { return false };
        if e.pressed_button != Some(MouseButton::Left) {
            l.pan = None;
            l.bar = false;
            return false;
        }
        let p = screen(e.position);
        if l.bar {
            let f = l.vp.fraction_at(p.y);
            l.vp.scroll_to_fraction(f);
            return true;
        }
        let Some((from, scroll)) = l.pan else { return false };
        l.vp.scroll = scroll;
        l.vp.scroll_by(from.x - p.x, from.y - p.y);
        true
    }

    pub(super) fn end_pan(&mut self) {
        if let Some(l) = &mut self.long {
            l.pan = None;
            l.bar = false;
        }
    }

    pub(super) fn long_wheel(&mut self, e: &ScrollEvent, cx: &mut Context<Self>) {
        let Some(l) = &mut self.long else { return };
        let d = e.delta.pixel_delta(px(40.0));
        let (dx, dy) = (f32::from(d.x), f32::from(d.y));
        if e.modifiers.control {
            if dy != 0.0 {
                let factor = if dy > 0.0 { ZOOM_STEP } else { 1.0 / ZOOM_STEP };
                l.vp.zoom_at(l.vp.zoom * factor, screen(e.position));
            }
        } else if e.modifiers.shift && dx == 0.0 {
            l.vp.scroll_by(-dy, 0.0);
        } else {
            l.vp.scroll_by(-dx, -dy);
        }
        cx.notify();
    }

    /// The keys that move and zoom. `false`: not one of them.
    pub(super) fn long_key(&mut self, key: &str, ctrl: bool, shift: bool, alt: bool, cx: &mut Context<Self>) -> bool {
        let Some(l) = &mut self.long else { return false };
        if shift && !matches!(key, "+" | "=") || alt {
            return false;
        }
        let page = (l.vp.view.1 - l.vp.top) * 0.9;
        match (key, ctrl) {
            ("pageup", false) => l.vp.scroll_by(0.0, -page),
            ("pagedown", false) => l.vp.scroll_by(0.0, page),
            ("home", false) => l.vp.scroll_to_fraction(0.0),
            ("end", false) => l.vp.scroll_to_fraction(1.0),
            ("up", false) => l.vp.scroll_by(0.0, -LINE),
            ("down", false) => l.vp.scroll_by(0.0, LINE),
            ("left", false) => l.vp.scroll_by(-LINE, 0.0),
            ("right", false) => l.vp.scroll_by(LINE, 0.0),
            ("=" | "+", true) => l.vp.zoom_to(l.vp.zoom * ZOOM_STEP),
            ("-", true) => l.vp.zoom_to(l.vp.zoom / ZOOM_STEP),
            ("0", true) => l.vp.fit_width(),
            ("1", true) => l.vp.zoom_to(1.0),
            _ => return false,
        }
        cx.notify();
        true
    }

    /// A key that moves or zooms, for the self-test.
    pub(crate) fn sim_key(&mut self, key: &str, ctrl: bool, cx: &mut Context<Self>) {
        self.long_key(key, ctrl, false, false, cx);
    }

    /// The zoom and scroll, for the self-test.
    pub(crate) fn long_viewport(&self) -> Option<Viewport> {
        self.long.as_ref().map(|l| l.vp)
    }

    fn bar_button(&self, id: SharedString, on: bool, cx: &mut Context<Self>, press: fn(&mut Self, &mut Context<Self>)) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id)
            .h(px(30.0))
            .min_w(px(30.0))
            // Never squeezed below its label: the labels would run into each other.
            .flex_none()
            .px(px(6.0))
            .rounded_md()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .text_sm()
            .bg(if on { rgb_u32(0x0014_b8a6).opacity(0.35) } else { rgb_u32(0x002a_2a2e) })
            .hover(|s| s.bg(rgb_u32(0x0014_b8a6).opacity(0.55)))
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                press(this, cx);
                let focus: FocusHandle = this.focus.clone();
                window.focus(&focus, cx);
                cx.notify();
            }))
    }

    /// The bar and the scroll bar of a long picture.
    pub(super) fn render_long(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let l = self.long.as_ref()?;
        let (zoom, thumb, height) = (l.vp.zoom, l.vp.thumb(), l.vp.view.1);
        let mut bar = div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(px(BAR_H))
            .px(px(8.0))
            .flex()
            .items_center()
            .gap(px(4.0))
            .overflow_hidden()
            .bg(rgb_u32(PANEL_BG))
            .text_color(rgb_u32(0x00ec_ecee))
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        let tools: Vec<Tool> = self
            .buttons
            .iter()
            .copied()
            .filter(|t| !matches!(t, Tool::Accept | Tool::Move | Tool::Scroll))
            .collect();
        for t in tools {
            let info = t.info();
            let on = info.drawing && self.doc.tool == t;
            let id = SharedString::from(format!("long-{}", info.key));
            let button = div()
                .id(id)
                .size(px(30.0))
                .flex_none()
                .rounded_md()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .bg(if on { rgb_u32(0x0014_b8a6).opacity(0.35) } else { rgb_u32(0x002a_2a2e) })
                .hover(|s| s.bg(rgb_u32(0x0014_b8a6).opacity(0.55)))
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    let focus = this.focus.clone();
                    window.focus(&focus, cx);
                    this.press_tool(t, cx);
                }))
                .child(
                    svg()
                        .path(SharedString::from(format!("shot/{}.svg", info.icon)))
                        .size(px(18.0))
                        .flex_none()
                        .text_color(rgb_u32(0x00ec_ecee)),
                );
            bar = bar.child(button);
        }
        bar = bar
            .child(self.bar_button("long-panel".into(), self.panel, cx, |this, _| this.panel = !this.panel).child("Colors"))
            .child(div().flex_grow(1.0))
            .child(
                self.bar_button("long-zoom-out".into(), false, cx, |this, _| {
                    if let Some(l) = &mut this.long {
                        l.vp.zoom_to(l.vp.zoom / ZOOM_STEP);
                    }
                })
                .child("−"),
            )
            .child(div().w(px(48.0)).flex_none().flex().justify_center().text_sm().child(format!("{:.0}%", zoom * 100.0)))
            .child(
                self.bar_button("long-zoom-in".into(), false, cx, |this, _| {
                    if let Some(l) = &mut this.long {
                        l.vp.zoom_to(l.vp.zoom * ZOOM_STEP);
                    }
                })
                .child("+"),
            )
            .child(
                self.bar_button("long-fit".into(), false, cx, |this, _| {
                    if let Some(l) = &mut this.long {
                        l.vp.fit_width();
                    }
                })
                .child("Fit width"),
            );
        let mut out = div().absolute().top_0().left_0().size_full().child(bar);
        if let Some((top, len)) = thumb {
            out = out.child(
                div()
                    .id("long-scrollbar")
                    .absolute()
                    .top(px(BAR_H))
                    .right_0()
                    .w(px(SCROLLBAR_W))
                    .h(px((height - BAR_H).max(0.0)))
                    .bg(rgb_u32(0x0000_0000).opacity(0.35))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, e: &MouseDownEvent, _, cx| {
                            if let Some(l) = &mut this.long {
                                l.bar = true;
                                let f = l.vp.fraction_at(f32::from(e.position.y));
                                l.vp.scroll_to_fraction(f);
                            }
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    )
                    .child(
                        div()
                            .absolute()
                            .top(px(top))
                            .left(px(2.0))
                            .w(px(SCROLLBAR_W - 4.0))
                            .h(px(len))
                            .rounded_full()
                            .bg(rgb_u32(0x00b0_b0b8)),
                    ),
            );
        }
        Some(out.into_any_element())
    }
}
