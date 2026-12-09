//! Shot: the screenshot tool taken from FlameSharp (owner's own project). This part is its
//! configuration (`flameshot.ini`), shown in Settings > Shot.

pub(crate) mod config;
pub(crate) mod keys;
mod selftest;

pub(crate) use selftest::{ARG as SELFTEST_ARG, run as run_selftest};
