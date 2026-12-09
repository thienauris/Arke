//! Not ported yet (Atlas `convert/pcm.rs`): replace this file with the port, keep the
//! signatures and set `READY`, which makes the catalog offer these routes.

use super::Command;
use anyhow::{Result, bail};
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::fs::File;

/// The catalog hides routes of a module that is not ported.
pub(crate) const READY: bool = false;

pub(super) struct Pcm {
    pub(super) channels: u16,
}

pub(super) fn open(_path: &Path) -> Result<(File, Pcm)> {
    bail!("Not available yet")
}

pub(super) fn convert(_command: &Command, _output: &Path, _cancel: &AtomicBool) -> Result<()> {
    bail!("Not available yet")
}
