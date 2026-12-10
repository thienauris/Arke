//! Clip's Windows part: the overlay window at the screen edge, the pointer watch that slides
//! it out, the global key, paste, drag-out, the copy indicator, sounds and the tray menu.
//! ported from Tinycast EdgeDrop (owner's own project).
//!
//! How the other parts use it:
//! - [`start_edge_watch`] makes the window around the panel view and returns the controller
//!   ([`Edge`]); subscribe to it for [`EdgeEvent`]s, call [`Edge::captured`] on a new copy.
//! - [`paste_into_previous`] and [`begin_drag`] act on a card.
//! - [`capture_allowed`] says whether what the clipboard watcher sends should be kept.
//! - [`Indicator`] is a child for the panel's root element.

// What the panel and Settings call comes with those parts.
#![allow(dead_code)]

mod config;
mod drag;
mod dragicon;
mod edge;
mod flyout;
mod geometry;
mod indicator;
mod item;
mod machine;
mod overlay;
mod selftest;
mod sound;
mod system;
mod tray;
mod win;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

pub(crate) use config::{EdgeConfig, STYLES};
pub(crate) use drag::DragContent;
pub(crate) use edge::{Edge, EdgeEvent, running, start_edge_watch};
pub(crate) use geometry::{
    BLADE_WIDTH, Blade, DisplayEntry, Monitor, RectI, WINDOW_WIDTH, resolve_display,
};
pub(crate) use indicator::Indicator;
pub(crate) use selftest::run as run_selftest;
pub(in crate::clip) use win::foreground;
pub(crate) use win::monitors;
pub(crate) use sound::{Sfx, play};
pub(crate) use tray::{command as tray_command, menu as tray_menu};

use super::model::ClipItem;

/// A second paste this soon is a double click.
const PASTE_GUARD: Duration = Duration::from_millis(600);

static INCOGNITO: AtomicBool = AtomicBool::new(false);
static AWAY: AtomicBool = AtomicBool::new(false);
/// Until when (ms since [`CLOCK`]) clipboard changes are our own doing.
static QUIET_UNTIL: AtomicU64 = AtomicU64::new(0);
static LAST_PASTE: AtomicU64 = AtomicU64::new(0);
static CLOCK: LazyLock<Instant> = LazyLock::new(Instant::now);

fn clock_ms() -> u64 {
    CLOCK.elapsed().as_millis() as u64 + 1
}

fn set_incognito(on: bool) {
    INCOGNITO.store(on, Ordering::Relaxed);
}

fn set_away(away: bool) {
    AWAY.store(away, Ordering::Relaxed);
}

/// Whether a clipboard change should go into the history now: not while paused, locked or
/// asleep, and not right after Clip wrote to the clipboard itself.
pub(crate) fn capture_allowed() -> bool {
    !INCOGNITO.load(Ordering::Relaxed)
        && !AWAY.load(Ordering::Relaxed)
        && clock_ms() >= QUIET_UNTIL.load(Ordering::Relaxed)
}

/// Call before writing to the clipboard, so the watcher's report of it is not kept.
pub(crate) fn suppress_capture(for_how_long: Duration) {
    QUIET_UNTIL.fetch_max(clock_ms() + for_how_long.as_millis() as u64, Ordering::Relaxed);
}

/// Puts the item on the clipboard, closes the panel and types Ctrl+V into the window that was
/// in front before.
pub(crate) fn paste_into_previous(item: &ClipItem) {
    let now = clock_ms();
    let last = LAST_PASTE.load(Ordering::Relaxed);
    if last != 0 && now - last < PASTE_GUARD.as_millis() as u64 {
        return;
    }
    LAST_PASTE.store(now, Ordering::Relaxed);
    suppress_capture(Duration::from_millis(1000));
    if let Err(err) = super::clipboard::write(item) {
        log::warn!("clip: paste: {err}");
        return;
    }
    edge::request(edge::Request::Paste);
}

/// Starts dragging the item out. Call while the mouse button is down on its card.
pub(crate) fn begin_drag(item: &ClipItem) {
    begin_drag_content(item.id.clone(), item::content(item), false);
}

/// [`begin_drag`] for the panel: `sub_item` when `item` holds one part of a bundle.
pub(crate) fn begin_drag_piece(item: &ClipItem, sub_item: bool) {
    begin_drag_content(item.id.clone(), item::content(item), sub_item);
}

/// The same for one file or picture out of a bundle (`sub_item`).
pub(crate) fn begin_drag_content(id: String, content: DragContent, sub_item: bool) {
    edge::request(edge::Request::Drag { id, content, sub_item });
}
