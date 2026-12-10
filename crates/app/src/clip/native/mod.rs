//! Clip's Windows part: the pointer watch at the screen edge, the global key, paste, drag-out,
//! the copy indicator and its style picker, sounds, the tray menu, and the clipboard watcher's
//! end. ported from Tinycast EdgeDrop (owner's own project).
//!
//! Wiring it up (once, in the resident Arke, UI thread):
//!
//! ```text
//! let history = Rc::new(RefCell::new(ClipStore::open_default()?));
//! panel::init(Rc::new(StoreBackend::new(history.clone(), Hooks {
//!     paste: native::paste_into_previous,
//!     begin_drag: native::begin_drag,
//!     open_settings: Box::new(open_clip_settings),
//! })), cx);
//! native::start(native::Host {
//!     open_hover: |cx| panel::open(panel::Open::Hover, cx),
//!     open: |cx| panel::open(panel::Open::Key, cx),
//!     toggle: panel::toggle,
//!     close: |cx| { panel::close(cx); },
//!     is_open: panel::is_open,
//!     refresh: panel::refresh,
//!     settings: panel::prefs::get,
//!     update_settings: |new, cx| panel::prefs::update(cx, |s| *s = new),
//!     open_settings: open_clip_settings,
//! }, Some(history), cx);
//! panel::prefs::observe(cx, native::settings_changed).detach();
//! ```

// What the panel and Settings call comes with those parts.
#![allow(dead_code)]

mod capture;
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

pub(crate) use capture::History;
pub(crate) use edge::{Host, start};
pub(crate) use indicator::STYLES;
pub(crate) use selftest::{ARG as SELFTEST_ARG, run as run_selftest};
pub(crate) use sound::{Sfx, play};
pub(crate) use tray::{command as tray_command, menu as tray_menu};
/// Every screen with the ids EdgeDrop saved (a hash of the device name), primary first.
pub(crate) use win::monitors;

use gpui::App;

use super::clipboard;
use super::model::{self, ClipItem};

/// A second paste this soon is a double click.
const PASTE_GUARD: std::time::Duration = std::time::Duration::from_millis(600);

/// Puts the item on the clipboard, closes the panel and types Ctrl+V into the window that was
/// in front before.
pub(crate) fn paste_into_previous(item: &ClipItem) {
    static LAST: parking_lot::Mutex<Option<std::time::Instant>> = parking_lot::Mutex::new(None);
    {
        let mut last = LAST.lock();
        if last.is_some_and(|at| at.elapsed() < PASTE_GUARD) {
            return;
        }
        *last = Some(std::time::Instant::now());
    }
    match clipboard::write(item) {
        Ok(()) => edge::request(edge::Request::Paste),
        Err(err) => log::warn!("clip: paste: {err}"),
    }
}

/// Starts dragging the item out. Call while the mouse button is down on its card.
pub(crate) fn begin_drag(item: &ClipItem) {
    let Some(dir) = model::data_dir() else {
        return;
    };
    let content = item::content(item, &model::images_dir(&dir));
    edge::request(edge::Request::Drag(content));
}

/// The settings were changed elsewhere (the Settings page, the panel): apply them.
pub(crate) fn settings_changed(cx: &mut App) {
    if let Some(edge) = edge::running(cx) {
        edge.update(cx, |edge, cx| edge.reload(cx));
    }
}

/// Opens the picker of the copy indicator's look, beside the screen edge.
pub(crate) fn open_style_picker(cx: &mut App) {
    if let Some(edge) = edge::running(cx) {
        edge.update(cx, |edge, cx| edge.set_style_picker(true, cx));
    }
}

/// Why the global key (`Settings::hotkey`) does not work, for the Settings page.
pub(crate) fn hotkey_problem(cx: &App) -> Option<String> {
    edge::running(cx)?.read(cx).key_problem().map(str::to_owned)
}
