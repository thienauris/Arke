//! What the panel shows and what it can ask for. Ported from Tinycast EdgeDrop (owner's own
//! project): the shapes of `model.go`, as far as the view reads them.

use std::path::PathBuf;

use gpui::App;

/// One stored picture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Picture {
    /// The store's id for it.
    pub(crate) id: String,
    /// The thumbnail to draw (the picture itself when there is none); `None` when it is gone.
    pub(crate) preview: Option<PathBuf>,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) bytes: u64,
}

/// One copied file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FileRef {
    pub(crate) path: PathBuf,
    /// `None` for a folder or a file that is gone.
    pub(crate) bytes: Option<u64>,
    /// A thumbnail, for an image file.
    pub(crate) preview: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Content {
    Text { text: String, is_url: bool },
    Image(Picture),
    Images(Vec<Picture>),
    Files(Vec<FileRef>),
}

/// One item of the history.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    pub(crate) id: String,
    /// When it was last copied, Unix milliseconds.
    pub(crate) created: i64,
    /// How many times it was copied.
    pub(crate) hits: u32,
    pub(crate) pinned: bool,
    pub(crate) content: Content,
}

/// One piece of a bundle: a file of a file list, or an image of a collection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Part {
    File(PathBuf),
    Image(String),
}

/// The history and what can be done with it. UI thread only.
pub(crate) trait Backend {
    /// Newest first.
    fn items(&self) -> Vec<Entry>;
    /// Puts the item (or one part of it) on the clipboard and pastes it into the window that
    /// was in front before the panel. The panel has already started closing.
    fn paste(&self, id: &str, part: Option<&Part>, cx: &mut App);
    /// Puts it on the clipboard, nothing more.
    fn copy(&self, id: &str, part: Option<&Part>, cx: &mut App);
    fn remove(&self, id: &str, cx: &mut App);
    fn set_pinned(&self, id: &str, pinned: bool, cx: &mut App);
    /// Removes every item that is not pinned.
    fn clear_unpinned(&self, cx: &mut App);
    /// Takes one part out of a bundle, as an item of its own.
    fn split(&self, id: &str, part: &Part, cx: &mut App);
    /// Puts card `source` into card `target` (pictures into a collection, files into a
    /// bundle); when they cannot go together, says why.
    fn merge(&self, source: &str, target: &str, cx: &mut App) -> Option<&'static str>;
    /// Files dropped on the panel.
    fn add_files(&self, paths: &[PathBuf], cx: &mut App);
    /// The pointer dragged an item (or a part) out of its card: start the system drag.
    fn begin_drag(&self, id: &str, part: Option<&Part>, cx: &mut App);
    /// The gear: Arke's Settings on the Clip page.
    fn open_settings(&self, cx: &mut App);
}
