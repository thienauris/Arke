//! PLACEHOLDER: the shared shape of an item, until the history part brings the real one.
//! ported from Tinycast EdgeDrop (owner's own project).

#![allow(dead_code)]

use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipKind {
    Text,
    Image,
    ImageCollection,
    Files,
}

#[derive(Clone, Debug, Default)]
pub struct ItemData {
    /// `Text`.
    pub text: Option<String>,
    /// `Image` and `ImageCollection`: the stored picture files.
    pub images: Vec<PathBuf>,
    /// `Files`.
    pub paths: Vec<PathBuf>,
}

#[derive(Clone, Debug)]
pub struct ClipItem {
    pub id: String,
    pub kind: ClipKind,
    /// Unix milliseconds.
    pub created: i64,
    pub pinned: bool,
    pub data: ItemData,
}
