//! Shot: Arke's screenshot tool, ported from FlameSharp (Go). This part is the button bar around
//! the selection (`buttons`), file names from a pattern (`filename`), image encoding and saving
//! (`export`), the image clipboard (`clip`) and `arke.exe --shot-selftest` (`selftest`).
//!
//! Nothing here touches a window: the encoding, the file writing and the clipboard run on a
//! worker thread, and the capture overlay only receives the outcome.

// Used by the capture overlay that is wired in separately.
#![allow(dead_code, unreachable_pub)]

pub(crate) mod buttons;
pub(crate) mod clip;
pub(crate) mod export;
pub(crate) mod filename;
mod selftest;

pub(crate) use selftest::{ARG as SELFTEST_ARG, run as run_selftest};
