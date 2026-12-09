//! The radial format wheel of "Convert files": one sector per option around a center disc that
//! names the pinned option and its engine. The wheel is its own view, so hover, selection and
//! entry animations redraw only the ring, never the whole window.
//!
//! It knows nothing about converting: the owner hands in [`WheelOption`]s, forwards keys to
//! [`ConvertWheel::handle_key`] and listens to [`WheelEvent`]s.
//!
//! Ported from Atlas (<https://github.com/neondeex/atlas-filemanager>),
//! `crates/atlas-ui/src/ui/converter/wheel_view.rs` (with the easings of `render.rs` and the
//! keys of its key handler).
//! Copyright (c) the Atlas contributors. Licensed under AGPL-3.0-or-later.

mod geometry;
mod paint;

use std::time::Instant;

use gpui::{
    AnyElement, Context, EventEmitter, InteractiveElement, IntoElement, MouseButton, ParentElement,
    Render, Rgba, SharedString, Styled, Window, div, px,
};

use crate::{motion, theme};

/// One sector of the wheel.
#[derive(Clone, Debug, PartialEq)]
pub struct WheelOption {
    /// A few characters: `JPG`, `WebP`.
    pub label: SharedString,
    /// Whether it can run now (its engine is there).
    pub available: bool,
    /// The engine that does it, shown in the center.
    pub engine: SharedString,
}

/// What the user did on the wheel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WheelEvent {
    /// The sector under the pointer changed; a preview, never a choice.
    Hovered(Option<usize>),
    /// An option was pinned.
    Selected(usize),
    /// Run this option: the center disc, a double click or Enter, on an available option.
    Activated(usize),
}

/// The diameter of a wheel of `count` options at scale 1, for placing it before it is drawn.
pub fn diameter(count: usize) -> f32 {
    geometry::radius(&geometry::rings(count.max(1))) * 2.0
}

/// Length of the opening animation, in seconds.
const ENTRY_SECS: f32 = 0.45;

fn smooth(t: f32, start: f32, len: f32) -> f32 {
    ((t - start) / len).clamp(0.0, 1.0)
}

/// Slight overshoot, for the ring growing in.
fn ease_out_back(t: f32) -> f32 {
    let (c1, c3) = (1.2_f32, 2.2_f32);
    1.0 + c3 * (t - 1.0).powi(3) + c1 * (t - 1.0).powi(2)
}

/// Opacity of the `order`-th sector (clockwise from the pinned one) at `reveal`.
fn sector_alpha(reveal: f32, order: usize, count: usize) -> f32 {
    let start = 0.55 * order as f32 / count.max(1) as f32;
    motion::ease_out_soft(smooth(reveal, start, 0.45))
}

/// `color` at `factor` of its own opacity.
fn fade(color: Rgba, factor: f32) -> Rgba {
    Rgba {
        a: color.a * factor.clamp(0., 1.),
        ..color
    }
}

/// The option a key moves to from `current` of `count`, or `None` for a key the wheel ignores.
fn key_target(count: usize, current: usize, key: &str, shift: bool) -> Option<usize> {
    if count == 0 {
        return None;
    }
    let rings = geometry::rings(count);
    let current = current.min(count - 1);
    let outward = matches!(key, "up" | "pageup");
    Some(match key {
        "left" => geometry::rotate(&rings, current, -1),
        "right" => geometry::rotate(&rings, current, 1),
        // A single ring has nowhere to hop: arrows keep rotating.
        "up" | "down" if rings.len() == 1 => {
            geometry::rotate(&rings, current, if outward { -1 } else { 1 })
        }
        "up" | "down" | "pageup" | "pagedown" => {
            geometry::hop(&rings, current, if outward { 1 } else { -1 })
        }
        "home" => 0,
        "end" => count - 1,
        "tab" => {
            let delta = if shift { -1 } else { 1 };
            (current.cast_signed() + delta).rem_euclid(count.cast_signed()) as usize
        }
        // 1-9 pick within the ring that holds the current selection.
        digit => {
            let n = digit
                .parse::<usize>()
                .ok()
                .filter(|n| (1..=9).contains(n))?;
            let ring = geometry::ring_of(&rings, current)?;
            if n <= ring.len {
                ring.start + n - 1
            } else {
                current
            }
        }
    })
}

/// The wheel. Make a new one when the set of options is a different one (the Convert and Actions
/// sides), so it opens again.
pub struct ConvertWheel {
    options: Vec<WheelOption>,
    selected: usize,
    hovered: Option<usize>,
    /// Window px per base px.
    scale: f32,
    /// Shown in the center in place of the engine of an unavailable option.
    engine_needed: SharedString,
    opened: Instant,
    /// Per-sector hover and selection amounts, eased toward their targets.
    hover_amt: Vec<f32>,
    sel_amt: Vec<f32>,
    tick: Option<Instant>,
}

impl EventEmitter<WheelEvent> for ConvertWheel {}

impl ConvertWheel {
    /// A wheel opening now, with the first option pinned, at the interface scale.
    pub fn new(options: Vec<WheelOption>, engine_needed: impl Into<SharedString>) -> Self {
        Self {
            options,
            selected: 0,
            hovered: None,
            scale: theme::scale_pct() as f32 / 100.,
            engine_needed: engine_needed.into(),
            opened: Instant::now(),
            hover_amt: Vec::new(),
            sel_amt: Vec::new(),
            tick: None,
        }
    }

    /// The pinned option.
    pub fn selected(&self) -> usize {
        self.selected
    }

    /// The option under the pointer.
    pub fn hovered(&self) -> Option<usize> {
        self.hovered
    }

    /// Replaces the options, keeping the pinned place if it still exists.
    pub fn set_options(&mut self, options: Vec<WheelOption>, cx: &mut Context<Self>) {
        if self.options != options {
            self.options = options;
            self.selected = self.selected.min(self.options.len().saturating_sub(1));
            self.hovered = None;
            cx.notify();
        }
    }

    /// Pins an option without reporting it.
    pub fn set_selected(&mut self, index: usize, cx: &mut Context<Self>) {
        let index = index.min(self.options.len().saturating_sub(1));
        if self.selected != index {
            self.selected = index;
            cx.notify();
        }
    }

    /// Sets the window px per base px (to fit a small window; includes the interface scale).
    pub fn set_scale(&mut self, scale: f32, cx: &mut Context<Self>) {
        if (self.scale - scale).abs() > f32::EPSILON {
            self.scale = scale;
            cx.notify();
        }
    }

    /// Handles a key by name: arrows, Page Up and Down, Tab, Home, End, 1 to 9 and Enter.
    /// Returns whether the wheel took it. Escape is the owner's.
    pub fn handle_key(&mut self, key: &str, shift: bool, cx: &mut Context<Self>) -> bool {
        if self.options.is_empty() {
            return false;
        }
        if key == "enter" {
            self.hover(None, cx);
            self.activate(cx);
            return true;
        }
        let Some(index) = key_target(self.options.len(), self.selected, key, shift) else {
            return false;
        };
        // The keyboard takes over from a stale pointer preview.
        self.hover(None, cx);
        self.pick(index, cx);
        true
    }

    fn hover(&mut self, index: Option<usize>, cx: &mut Context<Self>) {
        if self.hovered != index {
            self.hovered = index;
            cx.emit(WheelEvent::Hovered(index));
            cx.notify();
        }
    }

    fn pick(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.options.len() && self.selected != index {
            self.selected = index;
            cx.emit(WheelEvent::Selected(index));
            cx.notify();
        }
    }

    fn activate(&mut self, cx: &mut Context<Self>) {
        if self.options.get(self.selected).is_some_and(|o| o.available) {
            cx.emit(WheelEvent::Activated(self.selected));
        }
    }

    /// Eases the amounts; true while anything still moves.
    fn step(&mut self) -> bool {
        let n = self.options.len();
        if self.hover_amt.len() != n {
            self.hover_amt = vec![0.; n];
            self.sel_amt = vec![0.; n];
            if let Some(amount) = self.sel_amt.get_mut(self.selected) {
                *amount = 1.;
            }
        }
        let now = Instant::now();
        let dt = self
            .tick
            .map_or(1. / 60., |t| now.duration_since(t).as_secs_f32())
            .clamp(0.001, 0.05);
        let animate = motion::enabled();
        let mut moving = false;
        for i in 0..n {
            let hovered = f32::from(u8::from(self.hovered == Some(i)));
            let selected = f32::from(u8::from(self.selected == i));
            for (value, target, rate) in [
                (&mut self.hover_amt[i], hovered, 16.),
                (&mut self.sel_amt[i], selected, 20.),
            ] {
                *value += (target - *value) * (1. - (-rate * dt).exp());
                if !animate || (target - *value).abs() < 0.003 {
                    *value = target;
                } else {
                    moving = true;
                }
            }
        }
        self.tick = moving.then_some(now);
        moving
    }

    /// The labels on the sectors.
    fn labels(&self, rings: &[geometry::Ring], scale: f32, reveal: f32) -> Vec<AnyElement> {
        let center = geometry::radius(rings) * scale;
        let count = self.options.len();
        let mut labels = Vec::with_capacity(count);
        for (k, ring) in rings.iter().enumerate() {
            let radius = ring.mid() * scale;
            let arc = std::f32::consts::TAU * ring.mid() / ring.len as f32;
            let width = arc.min(geometry::BAND * 1.7) * scale;
            for local in 0..ring.len {
                let index = ring.start + local;
                let Some(option) = self.options.get(index) else {
                    continue;
                };
                let base = if k == 0 { 15. } else { 13. };
                let narrow = if option.label.len() > 4 { 0.84 } else { 1.0 };
                let size = (base * narrow * scale).max(9.);
                let font_size = px(size);
                let angle = geometry::angle(local, ring.len);
                let x = center + radius * angle.cos();
                let y = center + radius * angle.sin();
                let order = (index + count - self.selected) % count;
                let lift = 2.5 * scale * self.hover_amt.get(index).copied().unwrap_or(0.);
                let ink = if self.selected == index {
                    theme::on_signal()
                } else if option.available {
                    theme::text()
                } else {
                    theme::text_muted()
                };
                labels.push(
                    div()
                        .absolute()
                        .opacity(sector_alpha(reveal, order, count))
                        .left(px(x - width * 0.5))
                        .top(px(y - size * 0.7 - lift))
                        .w(px(width))
                        .h(px(size * 1.4))
                        .text_center()
                        .truncate()
                        .text_size(font_size)
                        .line_height(px(size * 1.4))
                        .font_weight(theme::FW_STRONG)
                        .text_color(ink)
                        .child(option.label.clone())
                        .into_any_element(),
                );
            }
        }
        labels
    }

    /// The center disc: the pinned option and its engine; a click runs it.
    fn hub(&self, center: f32, scale: f32, cx: &mut Context<Self>) -> Option<AnyElement> {
        let option = self.options.get(self.selected)?;
        let enabled = option.available;
        let size = (geometry::HUB - geometry::GAP) * 2.0 * scale;
        let label_size = px((17. * scale).max(10.));
        let engine_size = px(10. * scale);
        let (pill, ink) = if enabled {
            (fade(theme::signal(), 0.16), theme::signal())
        } else {
            (fade(theme::text(), 0.08), theme::text_muted())
        };
        let engine = if enabled {
            option.engine.clone()
        } else {
            self.engine_needed.clone()
        };
        let hover_fill = theme::blend(theme::overlay(), theme::signal(), 0.10);
        let mut hub = div()
            .id("convert-hub")
            .absolute()
            .left(px(center - size * 0.5))
            .top(px(center - size * 0.5))
            .size(px(size))
            .rounded(theme::R_FULL)
            .bg(theme::overlay())
            .border_1()
            .border_color(theme::line())
            .shadow(theme::elev_1())
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(theme::s_2())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|wheel, _, _, cx| {
                    wheel.activate(cx);
                    cx.stop_propagation();
                }),
            )
            .child(
                div()
                    .text_size(label_size)
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_color(theme::text())
                    .child(option.label.clone()),
            );
        if enabled {
            hub = hub
                .cursor_pointer()
                .hover(move |s| s.border_color(theme::signal()).bg(hover_fill));
        }
        // Too small to read below this.
        if scale >= 0.8 {
            hub = hub.child(
                div()
                    .max_w(px(size * 0.86))
                    .truncate()
                    .px(theme::s_6())
                    .rounded(theme::R_FULL)
                    .bg(pill)
                    .text_size(engine_size)
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(ink)
                    .child(engine),
            );
        }
        Some(hub.into_any_element())
    }
}

impl Render for ConvertWheel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let progress = if motion::enabled() {
            (self.opened.elapsed().as_secs_f32() / ENTRY_SECS).min(1.0)
        } else {
            1.0
        };
        if self.step() || progress < 1.0 {
            window.request_animation_frame();
        }
        let rings = geometry::rings(self.options.len().max(1));
        // The slot keeps its final size, so nothing around the wheel moves while it grows.
        let slot = px(geometry::radius(&rings) * 2.0 * self.scale);
        let outer = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(slot);
        if self.options.is_empty() {
            return outer;
        }
        // The ring grows with a small overshoot.
        let scale = self.scale * (0.80 + 0.20 * ease_out_back(smooth(progress, 0.0, 0.7)));
        let center = geometry::radius(&rings) * scale;

        // A faint halo keeps the sectors legible over busy file lists.
        let halo = motion::ease_out_soft(smooth(progress, 0.0, 0.5));
        let mut shadow = theme::elev_2();
        for layer in &mut shadow {
            layer.color = layer.color.opacity(halo);
        }
        // Opaque sectors keep file names from showing through the labels.
        let frame = paint::Frame {
            scale,
            rings: rings.clone(),
            selected: self.selected,
            available: self.options.iter().map(|o| o.available).collect(),
            fills: paint::Fills {
                idle: theme::blend(theme::overlay(), theme::text(), 0.09),
                selected: theme::signal(),
                disabled: theme::overlay(),
                hover: fade(theme::signal(), 0.22),
            },
            reveal: progress,
            hover: self.hover_amt.clone(),
            selection: self.sel_amt.clone(),
        };
        outer.child(
            div()
                .relative()
                .flex_none()
                .size(px(center * 2.0))
                .rounded(theme::R_FULL)
                .shadow(shadow)
                .child(paint::sectors(frame, cx.entity().downgrade()))
                .children(self.labels(&rings, scale, progress))
                .children(self.hub(center, scale, cx)),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui::{Modifiers, TestAppContext, point};

    use super::*;

    fn options() -> Vec<WheelOption> {
        ["JPG", "WebP", "PDF", "BMP"]
            .into_iter()
            .map(|label| WheelOption {
                label: label.into(),
                available: label != "BMP",
                engine: "Arke".into(),
            })
            .collect()
    }

    #[test]
    fn keys_move_the_pin() {
        assert_eq!(key_target(7, 0, "right", false), Some(1));
        assert_eq!(key_target(7, 0, "left", false), Some(6));
        assert_eq!(key_target(7, 0, "up", false), Some(6));
        assert_eq!(key_target(7, 0, "tab", true), Some(6));
        assert_eq!(key_target(7, 3, "home", false), Some(0));
        assert_eq!(key_target(7, 3, "end", false), Some(6));
        assert_eq!(key_target(7, 0, "3", false), Some(2));
        assert_eq!(key_target(7, 1, "9", false), Some(1));
        assert_eq!(key_target(7, 0, "a", false), None);
        assert_eq!(key_target(0, 0, "right", false), None);
    }

    #[gpui::test]
    fn the_pointer_pins_and_the_hub_runs(cx: &mut TestAppContext) {
        let (wheel, cx) = cx.add_window_view(|_, _| ConvertWheel::new(options(), "Needs engine"));
        let seen = Rc::new(RefCell::new(Vec::new()));
        let log = Rc::clone(&seen);
        cx.update(|_, app| {
            app.subscribe(&wheel, move |_, event: &WheelEvent, _| {
                log.borrow_mut().push(*event);
            })
            .detach();
        });
        cx.run_until_parked();
        let center = diameter(4) / 2.;
        let mid = geometry::rings(4)[0].mid();
        // The right-hand sector, then the center disc.
        cx.simulate_click(point(px(center + mid), px(center)), Modifiers::default());
        cx.simulate_click(point(px(center), px(center)), Modifiers::default());
        let events: Vec<_> = seen
            .borrow()
            .iter()
            .copied()
            .filter(|e| !matches!(e, WheelEvent::Hovered(_)))
            .collect();
        assert_eq!(events, [WheelEvent::Selected(1), WheelEvent::Activated(1)]);
        // An unavailable option can be pinned but not run.
        seen.borrow_mut().clear();
        wheel.update(cx, |wheel, cx| {
            assert!(wheel.handle_key("end", false, cx));
            assert!(wheel.handle_key("enter", false, cx));
        });
        cx.run_until_parked();
        let events: Vec<_> = seen
            .borrow()
            .iter()
            .copied()
            .filter(|e| !matches!(e, WheelEvent::Hovered(_)))
            .collect();
        assert_eq!(events, [WheelEvent::Selected(3)]);
    }
}
