//! The Clip panel: ported from Tinycast EdgeDrop (owner's own project): `view.go`, `scroll.go`,
//! `widgets.go`, `onboarding.go`, drawn with Arke's theme and components.
//!
//! The panel shows what a [`Backend`] lists and tells it what the user did; [`StoreBackend`] is
//! the one over the real history. Its settings are Clip's own `settings.json` ([`prefs`]).
//! Whoever wires Clip up calls [`init`] once,
//! then [`toggle`] (the hotkey), [`open`] / [`close`] (the edge watcher) and [`refresh`] (the
//! history changed). [`screen_rect`] is where the open panel is, for the watcher.

mod adapter;
mod demo;
mod dropping;
mod entry;
pub(crate) mod prefs;
mod rows;
mod slide;
pub(super) mod selftest;
mod topline;
mod text;
mod view;
mod winpos;

use std::rc::Rc;

use gpui::{App, Global, WindowHandle};

pub(crate) use winpos::{chosen, monitors};

pub(crate) use adapter::{Hooks, StoreBackend};
pub(crate) use entry::{Backend, Content, Entry, FileRef, Part, Picture};

/// Why the panel is being opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Open {
    /// The hotkey or the tray: takes the keyboard, closes on Esc or when another window is used.
    Key,
    /// The pointer at the screen edge: takes no focus, closes when the pointer leaves.
    Hover,
    /// The self-test: shown without focus and never closes by itself.
    Probe,
}

struct Panel {
    window: WindowHandle<view::PanelView>,
}

impl Global for Panel {}

/// Makes the panel's window, hidden. Once per process, UI thread. False when it cannot be made.
pub(crate) fn init(backend: Rc<dyn Backend>, cx: &mut App) -> bool {
    view::bind_keys(cx);
    prefs::prime(cx);
    let Some(window) = view::create(backend, cx) else {
        return false;
    };
    cx.set_global(Panel { window });
    true
}

fn handle(cx: &App) -> Option<WindowHandle<view::PanelView>> {
    cx.try_global::<Panel>().map(|p| p.window)
}

/// Shows the panel.
pub(crate) fn open(how: Open, cx: &mut App) {
    if let Some(handle) = handle(cx) {
        let _ = handle.update(cx, |view, window, cx| view.open(how, window, cx));
    }
}

/// Slides the panel away if it shows; whether it did.
pub(crate) fn close(cx: &mut App) -> bool {
    handle(cx).is_some_and(|handle| {
        handle
            .update(cx, |view, window, cx| {
                let was = view.is_open();
                view.close(window, cx);
                was
            })
            .unwrap_or(false)
    })
}

/// The hotkey: closes the panel when it shows, opens it otherwise.
pub(crate) fn toggle(cx: &mut App) {
    if !close(cx) {
        open(Open::Key, cx);
    }
}

pub(crate) fn is_open(cx: &mut App) -> bool {
    handle(cx).is_some_and(|handle| {
        handle
            .update(cx, |view, _, _| view.is_open())
            .unwrap_or(false)
    })
}

/// The history changed: reads it again (cheap while the panel is closed).
pub(crate) fn refresh(cx: &mut App) {
    if let Some(handle) = handle(cx) {
        let _ = handle.update(cx, |view, _, cx| view.history_changed(cx));
    }
}

/// One of the panel's cards is being dragged and the pointer is at `at` (screen pixels).
pub(crate) fn drag_moved(at: (i32, i32), cx: &mut App) {
    if let Some(handle) = handle(cx) {
        let _ = handle.update(cx, |view, window, cx| view.drag_moved(at, window, cx));
    }
}

/// The drag ended at `at`; `cancelled` when it was given up.
pub(crate) fn drag_ended(at: (i32, i32), cancelled: bool, cx: &mut App) {
    if let Some(handle) = handle(cx) {
        let _ = handle.update(cx, |view, window, cx| view.drag_ended(at, cancelled, window, cx));
    }
}

/// The screen point in the middle of a card, or of the `part`th row of an unfolded one (the
/// self-test).
pub(super) fn point_of(id: &str, part: Option<usize>, cx: &mut App) -> Option<(i32, i32)> {
    handle(cx)?
        .update(cx, |view, window, _| view.point_of(id, part, window))
        .ok()
        .flatten()
}

/// Unfolds a bundle (the self-test).
pub(super) fn unfold(id: &str, cx: &mut App) {
    if let Some(handle) = handle(cx) {
        let _ = handle.update(cx, |view, _, cx| view.unfold(id, cx));
    }
}

/// Items listed, and cards laid out since the panel opened (the self-test).
pub(super) fn counts(cx: &mut App) -> (usize, usize) {
    handle(cx)
        .and_then(|h| h.update(cx, |view, _, _| view.counts()).ok())
        .unwrap_or_default()
}

/// Where the open panel is, in physical screen pixels: (x, y, width, height).
pub(crate) fn screen_rect(cx: &mut App) -> Option<(i32, i32, i32, i32)> {
    handle(cx)?
        .update(cx, |view, _, _| view.screen_rect())
        .ok()
        .flatten()
}
