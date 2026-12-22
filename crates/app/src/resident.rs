//! Running in the background with no window (tray only, or autostart at sign-in): Arke gives back
//! what it doesn't need until a window opens again.
//!
//! Only Explorer's own windows count ([`explorer_open`]). The Launcher and Clip keep a hidden
//! window from their start on, ready to show at once, and go on working from the background.
//!
//! - Frees its own caches: decoded thumbnails and icons, and the in-memory compressed thumbnails.
//!   The disk cache stays, so the next window gets its thumbnails back without decoding again.
//! - Lowers the process's memory priority, so Windows trims its pages first under pressure, and
//!   turns on EcoQoS (power throttling), so what still runs (index updates) uses efficiency
//!   cores at low clocks.
//!
//! It doesn't force the working set out (`EmptyWorkingSet`): that only pages it out, and the next
//! window would page it back in. The GPU device stays too: making it again costs 0.2–0.6 s, and
//! with no window the vsync thread already sleeps (third_party/README.md).

use std::sync::atomic::{AtomicBool, Ordering};

use gpui::App;

use crate::workspace::Workspace;

static RESIDENT: AtomicBool = AtomicBool::new(false);

/// Whether an Explorer or a Properties window is open (minimized counts). The other windows Arke
/// makes (the Launcher's and Clip's hidden ones, Clip's edge, Shot's pictures) don't need what
/// background mode gives back.
fn explorer_open(cx: &App) -> bool {
    cx.windows().iter().any(|w| {
        w.downcast::<Workspace>().is_some()
            || w.downcast::<crate::properties::Properties>().is_some()
    })
}

/// Enters background mode when the last Explorer window closes, and leaves it when one opens.
pub(crate) fn watch(cx: &mut App) {
    cx.on_window_closed(|cx, _| {
        if !explorer_open(cx) {
            enter(cx);
            // An update downloaded in the background goes in a minute later unless a window
            // opens again: the next window is the new version (never while a file operation runs).
            crate::update_quiet::last_window_closed(cx);
        }
    })
    .detach();
    cx.observe_new(|_: &mut Workspace, _, _| leave()).detach();
}

/// No window is open: free caches and lower the process's priority.
pub(crate) fn enter(cx: &mut App) {
    if RESIDENT.swap(true, Ordering::AcqRel) {
        return;
    }
    crate::media::MediaStore::release_all(cx);
    crate::path_image::release_all(cx);
    crate::platform::sys::set_background_priority(true);
    log::info!("no window open: freed caches, lowered memory priority, EcoQoS on");
}

/// [`enter`], if no window is open: a request that left background mode opened none.
pub(crate) fn enter_without_window(cx: &mut App) {
    if !explorer_open(cx) {
        enter(cx);
    }
}

/// A window is asked for or opens: back to normal priority. Caches refill as the window asks for
/// them. Any thread.
pub(crate) fn leave() {
    if RESIDENT.swap(false, Ordering::AcqRel) {
        crate::platform::sys::set_background_priority(false);
        log::info!("window wanted: normal priority");
    }
}

/// A panel (Clip, the Launcher) is on screen, or has gone: while it shows, the process runs at
/// full speed, or its slide stutters on the efficiency cores and its search answers late.
/// Afterwards the priority is what it was. Any thread.
pub(crate) fn panel_on_screen(shown: bool) {
    if shown {
        crate::platform::sys::set_full_speed();
    } else {
        crate::platform::sys::set_background_priority(RESIDENT.load(Ordering::Acquire));
    }
}

/// Whether Arke is in background mode (tests).
#[cfg(test)]
pub(crate) fn is_resident() -> bool {
    RESIDENT.load(Ordering::Acquire)
}
