//! Clip: the clipboard history that slides out of the screen edge.
//! ported from Tinycast EdgeDrop (owner's own project)
//!
//! The core is `model` (items, settings, folders), `store` (the history on disk), `clipboard`
//! (watching and writing the Windows clipboard), `images` (stored pictures and their previews)
//! and `format` (text for the screen). `native` is the Windows part: the overlay window at the
//! edge, the pointer watch, the key, paste and drag. `panel` is what the overlay shows. `app.rs`
//! ties them together in the resident Arke.

// Parts of the core are only used by tests.
#![allow(dead_code)]

mod app;
pub mod clipboard;
pub mod format;
pub mod images;
pub mod model;
pub mod native;
pub mod panel;
mod selftest;
pub mod store;

pub(crate) use app::{edge_config, init};
pub(crate) use selftest::{is_arg as is_selftest_arg, run as run_selftest};

/// Name shown to the user.
pub(crate) const NAME: &str = "Clip";
