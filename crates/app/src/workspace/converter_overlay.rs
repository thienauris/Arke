//! Where the converter opens. A stand-in until the ported Atlas panel and format wheel replace
//! this file: its card names the files, and Esc or Cancel closes it. The interface to keep is
//! [`Workspace::open_converter`] (the files, and the point to open beside in window coordinates).

use std::path::PathBuf;

use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, EventEmitter, FocusHandle, KeyDownEvent, Pixels,
    Point, Subscription, Window, anchored, deferred, div, prelude::*,
};
use rust_i18n::t;

use super::Workspace;
use crate::components::Button;
use crate::theme;

/// The open converter, if any.
#[derive(Default)]
pub(super) struct Overlay(Option<(Entity<Card>, Subscription)>);

impl Overlay {
    pub(super) fn view(&self) -> Option<AnyElement> {
        self.0
            .as_ref()
            .map(|(card, _)| card.clone().into_any_element())
    }
}

impl Workspace {
    /// Opens the converter for `paths` (files or folders on this PC) beside `at`. Without paths it stays shut.
    pub(crate) fn open_converter(
        &mut self,
        paths: Vec<PathBuf>,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if paths.is_empty() {
            return;
        }
        let card = cx.new(|cx| Card::new(paths, at, window, cx));
        let events = cx.subscribe_in(&card, window, |this, _, _: &Closed, window, cx| {
            this.converter.0 = None;
            this.focus_active(window, cx);
            cx.notify();
        });
        self.converter.0 = Some((card, events));
        cx.notify();
    }
}

struct Closed;

struct Card {
    paths: Vec<PathBuf>,
    at: Point<Pixels>,
    focus: FocusHandle,
}

impl EventEmitter<Closed> for Card {}

impl Card {
    fn new(paths: Vec<PathBuf>, at: Point<Pixels>, window: &mut Window, cx: &mut App) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Self { paths, at, focus }
    }
}

impl Render for Card {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let names = self.paths.iter().take(8).map(|path| {
            let name = path.file_name().unwrap_or(path.as_os_str());
            div().child(name.to_string_lossy().into_owned())
        });
        let card = div()
            .id("converter")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|_, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    cx.emit(Closed);
                }
            }))
            .occlude()
            .flex()
            .flex_col()
            .gap(theme::s_8())
            .p(theme::s_16())
            .w(theme::sidebar_full_width())
            .rounded(theme::r_8())
            .bg(theme::overlay())
            .shadow(theme::elev_float())
            .child(t!("menu.convert_files").into_owned())
            .children(names)
            .child(
                div().flex().child(
                    Button::new("converter-close", t!("confirm.cancel").into_owned())
                        .on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(Closed))),
                ),
            );
        deferred(
            anchored()
                .position(self.at)
                .snap_to_window_with_margin(theme::s_8())
                .child(card),
        )
        .with_priority(1)
    }
}
