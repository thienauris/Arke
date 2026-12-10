//! PLACEHOLDER: an empty panel, so the edge, the key and the tray can be tried before the real
//! one is in. ported from Tinycast EdgeDrop (owner's own project).

use gpui::{AppContext as _, Context, Entity, IntoElement, Render, Subscription, Window, div, prelude::*, px};

use super::native::{BLADE_WIDTH, Edge, Indicator};
use crate::theme::{self, UiFont as _};

pub struct Panel {
    edge: Entity<Edge>,
    indicator: Entity<Indicator>,
    _observe: Subscription,
}

impl Panel {
    pub(crate) fn new(edge: Entity<Edge>, _: &mut Window, cx: &mut Context<Self>) -> Self {
        let indicator = cx.new(|cx| Indicator::new(edge.clone(), cx));
        let observe = cx.observe(&edge, |_, _, cx| cx.notify());
        Self {
            edge,
            indicator,
            _observe: observe,
        }
    }
}

impl Render for Panel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let edge = self.edge.read(cx);
        let (open, right, blade) = (edge.is_open(), edge.config().is_right(), edge.blade());
        div()
            .size_full()
            .relative()
            .ui_font()
            .child(self.indicator.clone())
            .when(open, |d| {
                d.child(
                    div()
                        .absolute()
                        .top(px(blade.panel_top as f32))
                        .h(px(blade.panel_height as f32))
                        .w(px(BLADE_WIDTH as f32))
                        .when(right, |d| d.right_0())
                        .when(!right, |d| d.left_0())
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(theme::r_12())
                        .border_1()
                        .border_color(theme::line())
                        .bg(theme::overlay())
                        .text_size(theme::fs_14())
                        .text_color(theme::text())
                        .child("Clip"),
                )
            })
    }
}
