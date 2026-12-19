//! The keyboard hook: a `WH_KEYBOARD_LL` hook on a thread of its own feeds keys to an
//! [`engine::Session`](super::engine::Session) and replaces the word through
//! [`send::replace`](super::send::replace).
//!
//! Stub: filled in by the hook work (branch `hd/ime-hook`). The contract [`ImeService`] relies
//! on is these four functions; none of them needs a GPUI `App`, reads the settings file, or
//! blocks the caller for longer than starting or joining the thread.
//!
//! [`ImeService`]: super::ImeService

use super::ImeOpts;

/// Installs the hook and starts typing with `opts`. A second call only applies `opts`.
pub(crate) fn start(opts: &ImeOpts) -> std::io::Result<()> {
    let _ = opts;
    Ok(())
}

/// Removes the hook and ends its thread. Safe when not started.
pub(crate) fn stop() {}

/// New settings for a running hook (engine options, shortcut, per-app modes, blacklist,
/// full screen); the word in progress is dropped.
pub(crate) fn set_opts(opts: &ImeOpts) {
    let _ = opts;
}

/// The mode changed from outside the hook (the indicator, Settings): drop the word in progress.
/// The hook reads the mode itself with [`super::is_vietnamese`], an atomic.
pub(crate) fn mode_changed() {}
