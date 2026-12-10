//! The Clip panel: ported from Tinycast EdgeDrop (owner's own project): `view.go`, `scroll.go`,
//! `widgets.go`, `onboarding.go`, drawn with Arke's theme and components.
//!
//! [`PanelView`] fills the overlay window of `clip/native` and follows its [`Edge`]: the panel
//! shows while the edge says it is open. It lists what a [`Backend`] gives it and tells it what
//! the user did; [`StoreBackend`] is the one over the real history. Its settings are Clip's own
//! `settings.json` ([`prefs`]).
//!
//! [`Edge`]: crate::clip::native::Edge

mod adapter;
mod demo;
mod entry;
pub(crate) mod prefs;
mod rows;
pub(super) mod selftest;
mod text;
mod view;

pub(crate) use adapter::{Hooks, StoreBackend};
pub(crate) use entry::{Backend, Content, Entry, FileRef, Part, Picture};
pub(crate) use view::PanelView;
