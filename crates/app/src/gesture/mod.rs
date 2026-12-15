//! Gestures: draw a mouse gesture (hold the button, drag) and run an action for it.
//! ported from GestureSign Go (owner's own project)

// Parts of the core are only used by tests or by later work.
#![allow(dead_code)]

pub mod model;
pub mod recognize;
pub mod config;
pub mod hook;
pub mod trail;
pub mod commands;
pub mod import;
pub mod page;
pub mod edit;
pub mod app;
pub mod selftest;
pub mod apps;
pub mod shots;

/// Name shown to the user.
pub(crate) const NAME: &str = "Gestures";
