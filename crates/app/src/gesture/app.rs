//! Gestures wired up in the resident Arke: config, hook, stroke handling, tray line.
//! ported from GestureSign Go (owner's own project): `main.go`.

use gpui::App;

/// The tray's "Gestures" line and whether it is on; `None` while Gestures is not running.
pub(crate) fn tray_line() -> Option<(String, bool)> {
    None
}

/// The tray's "Gestures" line was chosen: switch them on or off.
pub(crate) fn toggle(_cx: &mut App) {}
