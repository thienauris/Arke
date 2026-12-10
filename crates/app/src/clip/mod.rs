//! Clip: the clipboard history that slides out of the screen edge. ported from Tinycast
//! EdgeDrop (owner's own project).
//!
//! `native/` is the Windows part. `model`, `clipboard` and `panel` here are placeholders with
//! just what that part needs to build and be tried; the history and the panel replace them
//! (with `store`, `images` and `format`).

pub mod clipboard;
pub mod model;
pub mod native;
pub mod panel;

/// Starts Clip in the resident Arke. Once per process, UI thread.
pub(crate) fn init(cx: &mut gpui::App) {
    native::start_edge_watch(native::EdgeConfig::default(), panel::Panel::new, cx);
}
