//! Clip: the clipboard history that slides out of the screen edge.
//! ported from Tinycast EdgeDrop (owner's own project)
//!
//! The core is here: `model` (items, settings, folders), `store` (the history on disk),
//! `clipboard` (watching and writing the Windows clipboard), `images` (stored pictures and their
//! previews) and `format` (text for the screen, panel geometry). `panel` is the window and
//! `native` the Win32 glue around it (paste, edge watch, drag).

// The panel and the native glue that use these come in other parts.
#![allow(dead_code)]

pub mod clipboard;
pub mod format;
pub mod images;
pub mod model;
pub mod native;
pub mod panel;
pub mod store;

/// Name shown to the user.
pub(crate) const NAME: &str = "Clip";
