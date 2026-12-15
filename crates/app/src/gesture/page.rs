//! ported from GestureSign Go (owner's own project)
//! Settings › Gestures. This is a placeholder until the page itself lands.

use gpui::{Context, IntoElement, Render, Window, div, prelude::*};

pub(crate) struct GesturesPage;

impl GesturesPage {
    pub(crate) fn new(_window: &mut Window, _cx: &mut Context<Self>) -> Self {
        Self
    }
}

impl Render for GesturesPage {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}
