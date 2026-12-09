//! Shot: screenshots (FlameSharp ported into Arke). This branch holds the pinned-image window;
//! the capture, editor and settings parts are other branches and add their modules here.
#![allow(dead_code)] // the capture part (other branches) is what opens pins

pub(crate) mod pin;
mod selftest;

pub(crate) use selftest::{ARG as SELFTEST_ARG, run as run_selftest};
