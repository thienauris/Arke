//! The mark that bulges out of the screen edge when something is copied, with a gently
//! floating glyph, and the short line that shows where the trigger strip is. ported from
//! Tinycast EdgeDrop (owner's own project): `indicator.go`.
//!
//! The panel view makes one [`Indicator`] and adds it as a child of its (full-window) root.

use std::time::{Instant, SystemTime, UNIX_EPOCH};

use gpui::{
    AnyElement, Bounds, Context, Entity, IntoElement, PathBuilder, Pixels, Render, Subscription,
    Transformation, Window, canvas, div, img, point, prelude::*, px, radians, svg,
};

use super::edge::Edge;
use crate::assets::Icon;
use crate::theme;

const GROW_SECONDS: f32 = 0.38;
/// The box the bulge is drawn in, and how far it reaches.
const WIDTH: f32 = 75.;
const REACH: f32 = 48.;
const GLYPH: f32 = 26.;

/// One slow sine, about 5.75 s a cycle, -1 to 1.
fn float_phase() -> f32 {
    const PERIOD: f64 = 2.4 / (0.0167 / 0.040);
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0., |d| (d.as_millis() % 1_000_000) as f64 / 1000.);
    (std::f64::consts::TAU * (seconds % PERIOD) / PERIOD).sin() as f32
}

/// The glyph of a style, `size` logical pixels, tilted a little by `phase`.
pub(super) fn glyph(style: &str, size: f32, phase: f32) -> AnyElement {
    let icon = match style {
        "check" => Icon::Check,
        "copy" => Icon::Copy,
        "sparkle" => Icon::Sparkles,
        _ => {
            return img(crate::brand::mark_image())
                .size(px(size * (1. + phase * 0.03)))
                .into_any_element();
        }
    };
    svg()
        .path(icon.path())
        .size(px(size))
        .text_color(theme::signal())
        .with_transformation(Transformation::rotate(radians((phase * 4.).to_radians())))
        .into_any_element()
}

pub(crate) struct Indicator {
    edge: Entity<Edge>,
    /// The growth goes from `from` toward `to`, starting at `since`.
    from: f32,
    to: f32,
    since: Instant,
    _observe: Subscription,
}

impl Indicator {
    pub(crate) fn new(edge: Entity<Edge>, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&edge, |_, _, cx| cx.notify());
        Self {
            edge,
            from: 0.,
            to: 0.,
            since: Instant::now(),
            _observe: observe,
        }
    }

    /// 0 (hidden) to 1 (all the way out).
    fn grown(&self) -> f32 {
        let t = (self.since.elapsed().as_secs_f32() / GROW_SECONDS).min(1.);
        let eased = 1. - (1. - t).powi(3);
        self.from + (self.to - self.from) * eased
    }
}

impl Render for Indicator {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let edge = self.edge.read(cx);
        let config = edge.config();
        let shown = config.show_copy_indicator && edge.is_flaring() && !edge.is_open();
        let hint = edge.edge_hint() && !edge.is_open() && !shown;
        let right = config.is_right();
        let style = config.copy_indicator_style.clone();
        let hot = config.hot_zone_width as f32;
        let blade = edge.blade();
        let (top, height) = (blade.trigger_top as f32, blade.trigger_height as f32);

        let wanted = if shown { 1. } else { 0. };
        if wanted != self.to {
            self.from = self.grown();
            self.to = wanted;
            self.since = Instant::now();
        }
        let grown = self.grown();
        if shown || self.since.elapsed().as_secs_f32() < GROW_SECONDS {
            window.request_animation_frame();
        }

        let strip = div()
            .absolute()
            .top(px(top))
            .h(px(height))
            .w(px(WIDTH))
            .when(right, |d| d.right_0())
            .when(!right, |d| d.left_0());
        if grown < 0.01 {
            return strip.when(hint, |d| {
                d.child(
                    div()
                        .absolute()
                        .top_0()
                        .h_full()
                        .w(px(3.))
                        .rounded(theme::R_FULL)
                        .bg(theme::signal())
                        .when(right, |d| d.right_0())
                        .when(!right, |d| d.left_0()),
                )
            });
        }
        let phase = if shown { float_phase() } else { 0. };
        let fill = theme::overlay();
        let bulge = (REACH * grown).max(hot);
        let size = GLYPH * grown.max(0.3);
        // The glyph slides out with the bulge and floats.
        let inset = (REACH - size) / 2. - (1. - grown) * 10.;
        strip
            .opacity(grown.min(1.))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, (), window, _| {
                        if let Some(path) = outline(bounds, hot, bulge, right) {
                            window.paint_path(path, gpui::Hsla::from(fill));
                        }
                    },
                )
                .size_full(),
            )
            .child(
                div()
                    .absolute()
                    .top(px((height - size) / 2. + phase * 2.5))
                    .when(right, |d| d.right(px(inset)))
                    .when(!right, |d| d.left(px(inset)))
                    .child(glyph(&style, size, phase)),
            )
    }
}

/// A sine-like bulge out of the edge: `hot` wide at both ends, `bulge` at the middle.
fn outline(bounds: Bounds<Pixels>, hot: f32, bulge: f32, right: bool) -> Option<gpui::Path<Pixels>> {
    let width = f32::from(bounds.size.width);
    let height = f32::from(bounds.size.height);
    let at = |x: f32, y: f32| {
        let x = if right { width - x } else { x };
        point(bounds.origin.x + px(x), bounds.origin.y + px(height * y))
    };
    let mut path = PathBuilder::fill();
    path.move_to(at(0., 0.));
    path.line_to(at(hot, 0.));
    path.cubic_bezier_to(at(bulge, 0.5), at(hot, 0.22), at(bulge, 0.28));
    path.cubic_bezier_to(at(hot, 1.), at(bulge, 0.72), at(hot, 0.78));
    path.line_to(at(0., 1.));
    path.close();
    path.build().ok()
}
