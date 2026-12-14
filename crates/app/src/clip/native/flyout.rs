//! The picker of the copy indicator's look, in its own small window beside the panel (the
//! overlay never changes width). ported from Tinycast EdgeDrop (owner's own project):
//! `flyout.go`.

use gpui::{
    App, AppContext as _, Bounds, ClickEvent, Context, Entity, IntoElement, Render, Subscription,
    Window, WindowBackgroundAppearance, WindowBounds, WindowHandle, WindowKind, WindowOptions,
    div, point, prelude::*, px, size,
};

use super::edge::Edge;
use super::geometry::{FLYOUT_HEIGHT, FLYOUT_WIDTH};
use super::indicator::{self, STYLES};
use super::{overlay, sound};
use crate::assets::Icon;
use crate::clip::model::RectI;
use crate::theme::{self, UiFont as _};

pub(super) struct Flyout {
    edge: Entity<Edge>,
    _observe: Subscription,
}

/// Opens it at `at` (physical pixels) without taking the focus.
pub(super) fn open(
    edge: Entity<Edge>,
    at: RectI,
    scale: f32,
    cx: &mut App,
) -> Option<WindowHandle<Flyout>> {
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            point(px(at.x as f32 / scale), px(at.y as f32 / scale)),
            size(px(FLYOUT_WIDTH as f32), px(FLYOUT_HEIGHT as f32)),
        ))),
        titlebar: None,
        focus: false,
        show: false,
        kind: WindowKind::PopUp,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        ..Default::default()
    };
    #[cfg(windows)]
    gpui_windows::frameless_next_window();
    let handle = cx
        .open_window(options, move |_, cx| {
            cx.new(|cx| {
                let observe = cx.observe(&edge, |_, _, cx| cx.notify());
                Flyout { edge, _observe: observe }
            })
        })
        .inspect_err(|err| log::warn!("clip: cannot make the style picker: {err:#}"))
        .ok()?;
    let _ = handle.update(cx, |_, window, cx| {
        if let Some(target) = overlay::target(window) {
            target.prepare(at, false, cx);
            target.set_visible(true, cx);
        }
    });
    Some(handle)
}

pub(super) fn place(handle: WindowHandle<Flyout>, at: RectI, cx: &mut App) {
    let _ = handle.update(cx, |_, window, cx| {
        if let Some(target) = overlay::target(window) {
            target.place(at, cx);
        }
    });
}

pub(super) fn close(handle: WindowHandle<Flyout>, cx: &mut App) {
    let _ = handle.update(cx, |_, window, _| window.remove_window());
}

impl Flyout {
    fn card(&self, ix: usize, active: &str, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (style, title) = STYLES[ix];
        let on = style == active;
        div()
            .id(("clip-style", ix))
            .flex_1()
            .h(px(112.))
            .p(theme::s_8())
            .flex()
            .flex_col()
            .gap(theme::s_8())
            .rounded(theme::r_12())
            .border_1()
            .border_color(if on { theme::signal() } else { theme::line() })
            .when(on, |d| d.bg(theme::signal_wash()))
            .when(!on, |d| d.hover(|s| s.bg(theme::wash())))
            .cursor_pointer()
            .child(
                div()
                    .h(px(60.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(theme::r_8())
                    .bg(theme::wash())
                    .child(indicator::glyph(style, 30., 0.)),
            )
            .child(
                div()
                    .flex()
                    .justify_center()
                    .text_size(theme::fs_12())
                    .text_color(if on { theme::text() } else { theme::text_muted() })
                    .child(title),
            )
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                sound::play(sound::Sfx::ButtonClick);
                let (host, mut settings) = {
                    let edge = this.edge.read(cx);
                    (edge.host, edge.settings().clone())
                };
                style.clone_into(&mut settings.copy_indicator_style);
                (host.update_settings)(settings, cx);
                this.edge.update(cx, |edge, cx| {
                    edge.reload(cx);
                    // Picked: show how it looks.
                    edge.captured(cx);
                });
            }))
    }
}

impl Render for Flyout {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let active = self.edge.read(cx).settings().copy_indicator_style.clone();
        let first = div()
            .flex()
            .gap(theme::s_8())
            .child(self.card(0, &active, cx))
            .child(self.card(1, &active, cx));
        let second = div()
            .flex()
            .gap(theme::s_8())
            .child(self.card(2, &active, cx))
            .child(self.card(3, &active, cx));
        div()
            .id("clip-style-picker")
            .size_full()
            .ui_font()
            .text_color(theme::text())
            .p(theme::s_12())
            .flex()
            .flex_col()
            .gap(theme::s_12())
            .rounded(theme::r_12())
            .border_1()
            .border_color(theme::line())
            .bg(theme::overlay())
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .text_size(theme::fs_13())
                            .font_weight(theme::FW_STRONG)
                            .child("Copy indicator style"),
                    )
                    .child(
                        div()
                            .id("clip-style-close")
                            .size(px(26.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(theme::r_8())
                            .cursor_pointer()
                            .hover(|s| s.bg(theme::wash()))
                            .child(
                                gpui::svg()
                                    .path(Icon::Close.path())
                                    .size(px(12.))
                                    .text_color(theme::text_muted()),
                            )
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                sound::play(sound::Sfx::ButtonClick);
                                this.edge.update(cx, |edge, cx| edge.set_style_picker(false, cx));
                            })),
                    ),
            )
            .child(first)
            .child(second)
    }
}
