//! The global keys of Shot (Print, Ctrl+Print): pausing them while a shortcut is being recorded,
//! and finding out whether another program holds Print.
//!
//! The daemon that registers the keys asks [`paused`] before it registers them and installs
//! [`set_pause_hook`] to give them back at once when recording starts.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

static PAUSED: AtomicBool = AtomicBool::new(false);
/// This process holds Print itself (the daemon sets it), so a probe that fails is no other program.
static OWN_PRINT: AtomicBool = AtomicBool::new(false);
/// What the last probe found; `None` until it has run (the Shot page runs it when first drawn).
static PROBED: Mutex<Option<bool>> = Mutex::new(None);
static HOOK: Mutex<Option<fn(bool)>> = Mutex::new(None);

/// Whether the global keys are paused (a shortcut is being recorded).
#[must_use]
pub(crate) fn paused() -> bool {
    PAUSED.load(Ordering::SeqCst)
}

/// What to do when the keys are paused (`true`) or resumed (`false`): give them back to the
/// system, or register them again.
pub(crate) fn set_pause_hook(hook: fn(bool)) {
    *HOOK.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(hook);
}

/// Pauses or resumes the global keys.
pub(crate) fn pause(on: bool) {
    if PAUSED.swap(on, Ordering::SeqCst) == on {
        return;
    }
    let hook = *HOOK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(hook) = hook {
        hook(on);
    }
}

/// The daemon says whether this process holds Print.
pub(crate) fn set_own_print(held: bool) {
    OWN_PRINT.store(held, Ordering::SeqCst);
}

/// Whether another program holds the Print key: it is tried for a moment (the Snipping Tool
/// takes it by default). `false` while this process holds it itself, and where it can't be told.
#[must_use]
pub(crate) fn print_taken_by_other() -> bool {
    if OWN_PRINT.load(Ordering::SeqCst) {
        return false;
    }
    let Some(chord) = crate::platform::hotkey::Chord::parse("print") else {
        return false;
    };
    let (tx, _rx) = flume::bounded::<()>(1);
    #[cfg(windows)]
    {
        matches!(
            crate::platform::hotkey::register(&chord, tx),
            Err(crate::platform::hotkey::HotkeyError::Taken)
        )
    }
    #[cfg(not(windows))]
    {
        let _ = (chord, tx);
        false
    }
}

/// [`print_taken_by_other`], tried once and remembered until [`forget_probe`].
#[must_use]
pub(crate) fn print_taken_cached() -> bool {
    let mut cached = PROBED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    *cached.get_or_insert_with(print_taken_by_other)
}

/// The next [`print_taken_cached`] tries again.
pub(crate) fn forget_probe() {
    *PROBED.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = None;
}
