//! Replacing the word in the focused app: one `SendInput` batch of Backspaces and Unicode
//! characters, tagged so the hook lets them through.
//!
//! Stub: filled in by the send work (branch `hd/ime-send`), whose API this mirrors.

/// `dwExtraInfo` of every event Arke injects; the hook passes those through untouched.
pub(crate) const TAG: usize = 0x4152_4B45;

/// True while our own `SendInput` runs on this thread.
pub(crate) fn is_sending() -> bool {
    false
}

/// How an app takes a replacement.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) enum Strategy {
    #[default]
    Direct,
    SelectLeft,
    EmptyChar,
    Console,
    Paste,
}

/// What is known about the app in front.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) struct AppProfile {
    pub strategy: Strategy,
}

impl AppProfile {
    /// The profile for a program file name (`chrome.exe`, any case; a full path works too).
    pub(crate) fn for_exe(exe: &str) -> Self {
        let _ = exe;
        Self::default()
    }
}

/// Deletes `backspaces` characters before the caret and types `text`. False when nothing was
/// injected.
pub(crate) fn replace(backspaces: usize, text: &str, profile: &AppProfile) -> bool {
    let _ = (backspaces, text, profile);
    false
}
