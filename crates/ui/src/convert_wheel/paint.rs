//! The sectors: the same polar geometry owns paint and hit testing; no invisible box targets.
//!
//! Ported from Atlas (<https://github.com/neondeex/atlas-filemanager>),
//! `crates/atlas-ui/src/ui/converter/wheel.rs`.
//! Copyright (c) the Atlas contributors. Licensed under AGPL-3.0-or-later.

use std::f32::consts::{PI, TAU};

use gpui::{
    AnyElement, Bounds, DispatchPhase, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent,
    PathBuilder, Pixels, Point, Rgba, Styled, WeakEntity, Window, canvas, point, px,
};

use super::geometry::{self, GAP, Ring};
use super::{ConvertWheel, fade, sector_alpha};

fn polar(center: Point<Pixels>, radius: f32, angle: f32) -> Point<Pixels> {
    point(
        center.x + px(radius * angle.cos()),
        center.y + px(radius * angle.sin()),
    )
}

/// Point `distance` px from `a` toward `b`.
fn toward(a: Point<Pixels>, b: Point<Pixels>, distance: f32) -> Point<Pixels> {
    let (dx, dy) = (f32::from(b.x - a.x), f32::from(b.y - a.y));
    let t = distance / dx.hypot(dy).max(f32::EPSILON);
    point(a.x + px(dx * t), a.y + px(dy * t))
}

/// A quadratic corner from `from` around `corner` to `to`, as the equivalent cubic.
fn round(path: &mut PathBuilder, from: Point<Pixels>, corner: Point<Pixels>, to: Point<Pixels>) {
    let control = |end: Point<Pixels>| {
        point(
            end.x + (corner.x - end.x) * (2.0 / 3.0),
            end.y + (corner.y - end.y) * (2.0 / 3.0),
        )
    };
    path.cubic_bezier_to(to, control(from), control(to));
}

/// One annular sector with a constant pixel gutter and four rounded corners.
fn sector(
    center: Point<Pixels>,
    inner: f32,
    outer: f32,
    mid: f32,
    step: f32,
) -> Option<gpui::Path<Pixels>> {
    let half = step * 0.5;
    let far_from = mid - half + GAP * 0.5 / outer;
    let far_to = mid + half - GAP * 0.5 / outer;
    let near_from = mid - half + GAP * 0.5 / inner;
    let near_to = mid + half - GAP * 0.5 / inner;
    let corner = ((outer - inner) * 0.22).min(inner * (near_to - near_from).max(0.0) * 0.3);
    // Where the two arcs start and stop, short of the corners.
    let arc_out = (far_from + corner / outer, far_to - corner / outer);
    let arc_in = (near_from + corner / inner, near_to - corner / inner);
    let out_last = polar(center, outer, far_to);
    let in_last = polar(center, inner, near_to);
    let out_first = polar(center, outer, far_from);
    let in_first = polar(center, inner, near_from);
    // Exact circular arcs, rounded corners: a constant-size command buffer, no per-frame
    // polygon allocations.
    let mut path = PathBuilder::fill();
    path.move_to(polar(center, outer, arc_out.0));
    path.arc_to(
        point(px(outer), px(outer)),
        px(0.),
        arc_out.1 - arc_out.0 > PI,
        true,
        polar(center, outer, arc_out.1),
    );
    round(
        &mut path,
        polar(center, outer, arc_out.1),
        out_last,
        toward(out_last, in_last, corner),
    );
    path.line_to(toward(in_last, out_last, corner));
    round(
        &mut path,
        toward(in_last, out_last, corner),
        in_last,
        polar(center, inner, arc_in.1),
    );
    path.arc_to(
        point(px(inner), px(inner)),
        px(0.),
        arc_in.1 - arc_in.0 > PI,
        false,
        polar(center, inner, arc_in.0),
    );
    round(
        &mut path,
        polar(center, inner, arc_in.0),
        in_first,
        toward(in_first, out_first, corner),
    );
    path.line_to(toward(out_first, in_first, corner));
    round(
        &mut path,
        toward(out_first, in_first, corner),
        out_first,
        polar(center, outer, arc_out.0),
    );
    path.close();
    path.build().ok()
}

/// The sector colors.
#[derive(Clone, Copy)]
pub(super) struct Fills {
    pub(super) idle: Rgba,
    pub(super) selected: Rgba,
    pub(super) disabled: Rgba,
    pub(super) hover: Rgba,
}

/// What one frame of the ring shows. `rings` are in base px; `scale` fits them into the window.
pub(super) struct Frame {
    pub(super) scale: f32,
    pub(super) rings: Vec<Ring>,
    pub(super) selected: usize,
    pub(super) available: Vec<bool>,
    pub(super) fills: Fills,
    pub(super) reveal: f32,
    /// Per sector, 0 to 1: how far it is into its hover and selected looks.
    pub(super) hover: Vec<f32>,
    pub(super) selection: Vec<f32>,
}

impl Frame {
    fn paint(&self, center: Point<Pixels>, window: &mut Window) {
        let count = self.available.len().max(1);
        let scale = self.scale;
        for ring in &self.rings {
            let step = TAU / ring.len as f32;
            for local in 0..ring.len {
                let index = ring.start + local;
                let mid = geometry::angle(local, ring.len);
                let h = self.hover.get(index).copied().unwrap_or(0.);
                let s = self.selection.get(index).copied().unwrap_or(0.);
                // The hovered sector lifts outward a few pixels.
                let lift = (h * 5.0 + s * 2.0) * scale;
                let Some(path) = sector(
                    center,
                    ring.inner * scale,
                    ring.outer * scale + lift,
                    mid,
                    step,
                ) else {
                    continue;
                };
                let base = if index == self.selected {
                    self.fills.selected
                } else if self.available.get(index).copied().unwrap_or(false) {
                    self.fills.idle
                } else {
                    self.fills.disabled
                };
                // Sectors fade in clockwise from the pinned one.
                let order = (index + count - self.selected.min(count - 1)) % count;
                let alpha = sector_alpha(self.reveal, order, count);
                window.paint_path(path.clone(), fade(base, alpha));
                if index == self.selected {
                    continue;
                }
                if h > 0.003 {
                    window.paint_path(path.clone(), fade(self.fills.hover, alpha * h * (1. - s)));
                }
                if s > 0.003 {
                    window.paint_path(path, fade(self.fills.selected, alpha * s));
                }
            }
        }
    }
}

/// The ring of sectors, painted and listening to the pointer.
pub(super) fn sectors(frame: Frame, view: WeakEntity<ConvertWheel>) -> AnyElement {
    let diameter = geometry::radius(&frame.rings) * 2.0 * frame.scale;
    canvas(
        |_, _, _| (),
        move |bounds: Bounds<Pixels>, (), window: &mut Window, _| {
            let center = bounds.center();
            frame.paint(center, window);
            let scale = frame.scale;
            let rings = frame.rings;
            let locate = move |position: Point<Pixels>| {
                if !bounds.contains(&position) {
                    return None;
                }
                geometry::hit(
                    f32::from(position.x - center.x) / scale,
                    f32::from(position.y - center.y) / scale,
                    &rings,
                )
            };
            // Hover only previews: crossing sectors on the way to the panel beside the wheel
            // must not change the pinned choice.
            let hover_view = view.clone();
            let hover_locate = locate.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                if phase != DispatchPhase::Bubble {
                    return;
                }
                let index = hover_locate(event.position);
                // The wheel may be gone by the time the pointer moves; nothing to tell then.
                let _ = hover_view.update(cx, |wheel, cx| wheel.hover(index, cx));
            });
            // Click pins an option; a double click runs it straight away.
            window.on_mouse_event(move |event: &MouseDownEvent, phase, _, cx| {
                if phase != DispatchPhase::Bubble || event.button != MouseButton::Left {
                    return;
                }
                let Some(index) = locate(event.position) else {
                    return;
                };
                let run = event.click_count >= 2;
                let _ = view.update(cx, |wheel, cx| {
                    wheel.pick(index, cx);
                    if run {
                        wheel.activate(cx);
                    }
                });
                cx.stop_propagation();
            });
        },
    )
    .size(px(diameter))
    .into_any_element()
}
