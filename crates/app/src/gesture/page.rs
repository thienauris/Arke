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

pub(crate) struct CommandEditor(crate::gesture::model::Command);
impl CommandEditor {
    pub(crate) fn new(c: crate::gesture::model::Command, _: &mut Window, _: &mut Context<Self>) -> Self { Self(c) }
    pub(crate) fn command(&self, _: &gpui::App) -> crate::gesture::model::Command { self.0.clone() }
}
impl Render for CommandEditor {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement { div() }
}
