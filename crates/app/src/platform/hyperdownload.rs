//! What the HyperDownload client (`crate::hyperdownload`) asks of the system.

use std::path::PathBuf;
use std::process::Command;

/// The user's Downloads folder, also when it was moved elsewhere. Does not touch the disk.
#[cfg(windows)]
pub(crate) fn downloads_dir() -> Option<PathBuf> {
    super::windows::downloads_folder()
}

/// The user's Downloads folder (not ported: always `None`).
#[cfg(not(windows))]
pub(crate) fn downloads_dir() -> Option<PathBuf> {
    None
}

/// `command` starts its process without a console window.
pub(crate) fn hidden(command: &mut Command) {
    #[cfg(windows)]
    arke_platform::windows::process::without_console(command);
    #[cfg(not(windows))]
    let _ = command;
}
