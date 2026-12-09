//! Not ported yet (Atlas `convert/vector.rs`): replace this file with the port, keep the
//! signatures and set `READY`, which makes the catalog offer these routes.

use super::{Command, Settings};
use anyhow::{Result, bail};
use std::path::Path;

/// The catalog hides routes of a module that is not ported.
pub(crate) const READY: bool = false;

pub(super) fn convert(_command: &Command, _settings: &Settings, _output: &Path) -> Result<()> {
    bail!("Not available yet")
}
