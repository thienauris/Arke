//! The Phone page: the address and its QR code, what is shared, and every transfer's progress.
//! ported from file-transfer-to-android (MIT, ctbot000): the desktop page, redrawn natively.

use gpui::{Context, FocusHandle, Focusable, Window, div, prelude::*};

use crate::theme;

pub(crate) struct PhoneView {
    focus: FocusHandle,
}

impl PhoneView {
    pub(crate) fn new(cx: &mut Context<Self>) -> Self {
        Self { focus: cx.focus_handle() }
    }
}

impl Focusable for PhoneView {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for PhoneView {
    fn render(&mut self, _: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        // Stub: filled in by hd/phone-ui.
        div()
            .track_focus(&self.focus)
            .size_full()
            .p(theme::s_16())
            .child(div().text_size(theme::fs_15()).font_weight(theme::FW_STRONG).child(super::NAME))
    }
}
