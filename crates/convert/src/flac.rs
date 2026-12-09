//! Not ported yet (Atlas `convert/flac.rs`): replace this file with the port, keep the
//! signatures and set `READY`, which makes the catalog offer these routes.

use super::Command;
use anyhow::{Result, bail};
use std::path::Path;
use std::sync::atomic::AtomicBool;

/// The catalog hides routes of a module that is not ported.
pub(crate) const READY: bool = false;

pub(super) fn convert(_command: &Command, _output: &Path, _cancel: &AtomicBool) -> Result<()> {
    bail!("Not available yet")
}
