//! The HyperDownload page: its heading with "Add link" and the button beside it, then the
//! "Downloading" and "Finished" lists.

use std::sync::Arc;

use gpui::{
    ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable, Window, div, prelude::*,
};
use rust_i18n::t;

use crate::assets::Icon;
use crate::components::{Button, ButtonSize, ButtonVariant, IconButton};
use crate::hd_finished::{FinishedSection, ShowInFolder};
use crate::hyperdownload::active::HdActive;
use crate::shell::Shell;
use crate::theme::{self, UiFont as _};

/// "Add link" was pressed: the workspace opens its dialog.
pub(crate) struct AddLinkPressed;

impl EventEmitter<AddLinkPressed> for HyperDownloadView {}
impl EventEmitter<ShowInFolder> for HyperDownloadView {}

pub(crate) struct HyperDownloadView {
    focus: FocusHandle,
    /// The "Downloading" list.
    active: Entity<HdActive>,
    /// The "Finished" list.
    finished: Entity<FinishedSection>,
}

impl HyperDownloadView {
    pub(crate) fn new(shell: Arc<dyn Shell>, cx: &mut Context<Self>) -> Self {
        let finished = cx.new(|cx| FinishedSection::new(shell, cx));
        // The workspace hears the page only.
        cx.subscribe(&finished, |_, _, event: &ShowInFolder, cx| {
            cx.emit(event.clone());
        })
        .detach();
        Self {
            focus: cx.focus_handle(),
            active: cx.new(HdActive::new),
            finished,
        }
    }
}

impl Focusable for HyperDownloadView {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for HyperDownloadView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(theme::s_8())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(theme::fs_15())
                    .font_weight(theme::FW_STRONG)
                    .child(t!("hyperdownload.title").into_owned()),
            )
            .child(
                Button::new("hd-add-link", t!("hyperdownload.add_link").into_owned())
                    .variant(ButtonVariant::Primary)
                    .size(ButtonSize::Regular)
                    .icon(Icon::Plus)
                    .on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(AddLinkPressed))),
            )
            .child(IconButton::new(
                "hd-more",
                Icon::More,
                t!("hyperdownload.more").into_owned(),
            ));
        div()
            .id("hyperdownload-view")
            .track_focus(&self.focus)
            .ui_font()
            .text_color(theme::text())
            .size_full()
            .flex()
            .flex_col()
            .gap(theme::s_12())
            .p(theme::s_16())
            .child(header)
            .child(
                div()
                    .id("hd-lists")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .gap(theme::s_16())
                    .overflow_y_scroll()
                    .child(self.active.clone())
                    .child(self.finished.clone()),
            )
    }
}
