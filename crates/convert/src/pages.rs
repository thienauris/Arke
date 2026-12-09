//! Not ported yet (Atlas `convert/pages.rs`): replace this file with the port, keep the
//! signatures and set `READY`, which makes the catalog offer these routes.

use super::{Command, Plan};
use anyhow::{Result, bail};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

/// The catalog hides routes of a module that is not ported.
pub(crate) const READY: bool = false;

pub(super) fn execute(
    _command: &Command,
    _plan: &Plan,
    _parent: &Path,
    _cancel: &AtomicBool,
) -> Result<PathBuf> {
    bail!("Not available yet")
}
