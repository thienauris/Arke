//! ported from GestureSign Go (owner's own project)
//!
//! STUB from the gest-cmd branch: only what `commands.rs` needs (`Command`, `Target`). The real
//! model (gest-model branch) replaces this whole file; take its version when merging.

use serde::{Deserialize, Serialize};

/// One step of an action.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Command {
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub arg: String,
}

/// Where a gesture was drawn; commands act on that window.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Target {
    pub hwnd: isize,
    pub exe: String,
    pub title: String,
    pub class: String,
}
