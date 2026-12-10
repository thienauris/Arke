//! The panel over the real history (`clip/store.rs`). Ported from Tinycast EdgeDrop (owner's
//! own project): the clipboard actions of `core.go`.
//!
//! Pasting and dragging out are Win32 work of `clip/native.rs`, handed in as [`Hooks`] by
//! whoever wires Clip up.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::App;

use super::entry::{Backend, Content, Entry, FileRef, Part, Picture};
use crate::clip::model::{ClipItem, DragRequest, ImageRef, ItemData};
use crate::clip::store::{ClipStore, MergeError};
use crate::clip::{clipboard, format, images};

/// Image files bigger than this are listed by name only: the panel would decode them whole.
const MAX_PREVIEW_BYTES: u64 = 8 * 1024 * 1024;

/// What the panel needs from the rest of Clip.
pub(crate) struct Hooks {
    /// Puts the item on the clipboard and pastes it into the previous window.
    pub(crate) paste: fn(&ClipItem),
    pub(crate) begin_drag: fn(&ClipItem),
    pub(crate) open_settings: Box<dyn Fn(&mut App)>,
}

/// [`Backend`] over a [`ClipStore`] shared with the clipboard watcher, which calls
/// [`super::refresh`] after adding to it.
pub(crate) struct StoreBackend {
    store: Rc<RefCell<ClipStore>>,
    hooks: Hooks,
}

impl StoreBackend {
    pub(crate) fn new(store: Rc<RefCell<ClipStore>>, hooks: Hooks) -> Self {
        Self { store, hooks }
    }

    fn item(&self, id: &str) -> Option<ClipItem> {
        self.store.borrow().get(id).cloned()
    }

    /// The item, or an item holding just that part of it.
    fn piece(&self, id: &str, part: Option<&Part>) -> Option<ClipItem> {
        let mut item = self.item(id)?;
        if let Some(part) = part {
            let data = part_of(&item.data, part)?;
            item.set_data(data);
        }
        Some(item)
    }
}

fn part_of(data: &ItemData, part: &Part) -> Option<ItemData> {
    match part {
        Part::File(path) => Some(ItemData::files([path.to_string_lossy().into_owned()])),
        Part::Image(id) => data
            .image_refs()
            .iter()
            .find(|r| r.image_id == *id)
            .cloned()
            .map(ItemData::Image),
    }
}

fn picture(r: &ImageRef, dir: &Path) -> Picture {
    let thumb = images::thumb_path(dir, &r.image_id);
    let preview = if thumb.is_file() {
        Some(thumb)
    } else {
        Some(images::image_path(dir, &r.image_id, &r.ext)).filter(|p| p.is_file())
    };
    Picture {
        id: r.image_id.clone(),
        preview,
        width: r.width,
        height: r.height,
        bytes: r.bytes,
    }
}

fn file(path: &str) -> FileRef {
    let bytes = std::fs::metadata(path)
        .ok()
        .filter(std::fs::Metadata::is_file)
        .map(|m| m.len());
    let preview = (format::is_image_path(path) && bytes.is_some_and(|b| b <= MAX_PREVIEW_BYTES))
        .then(|| PathBuf::from(path));
    FileRef {
        path: PathBuf::from(path),
        bytes,
        preview,
    }
}

/// A stored item as the panel draws it; `dir` holds the pictures.
fn entry(item: &ClipItem, dir: &Path) -> Entry {
    let content = match &item.data {
        ItemData::Text { text, is_url, .. } => Content::Text {
            text: text.clone(),
            is_url: *is_url,
        },
        ItemData::Image(r) => Content::Image(picture(r, dir)),
        ItemData::ImageCollection { images } => {
            Content::Images(images.iter().map(|r| picture(r, dir)).collect())
        }
        ItemData::Files { paths } => Content::Files(paths.iter().map(|p| file(p)).collect()),
    };
    Entry {
        id: item.id.clone(),
        created: item.created,
        hits: item.hits,
        pinned: item.pinned,
        content,
    }
}

impl Backend for StoreBackend {
    fn items(&self) -> Vec<Entry> {
        let store = self.store.borrow();
        let dir = store.images_dir();
        store.items().iter().map(|i| entry(i, &dir)).collect()
    }

    fn paste(&self, id: &str, part: Option<&Part>, _: &mut App) {
        if let Some(piece) = self.piece(id, part) {
            (self.hooks.paste)(&piece);
        }
    }

    fn copy(&self, id: &str, part: Option<&Part>, _: &mut App) {
        let (Some(item), Some(piece)) = (self.item(id), self.piece(id, part)) else {
            return;
        };
        let dir = self.store.borrow().images_dir();
        match clipboard::write_data(&piece.data, &dir) {
            // The copied item goes back to the top, as a copy from any program would.
            Ok(()) => {
                self.store.borrow_mut().add(item.data);
            }
            Err(err) => log::warn!("clip: copy: {err}"),
        }
    }

    fn remove(&self, id: &str, _: &mut App) {
        let removed = self.store.borrow_mut().remove(id);
        // What was just deleted must not stay ready to paste.
        if removed.is_some_and(|item| clipboard::matches(&item.data)) {
            clipboard::clear();
        }
    }

    fn set_pinned(&self, id: &str, pinned: bool, _: &mut App) {
        self.store.borrow_mut().pin(id, pinned);
    }

    fn clear_unpinned(&self, _: &mut App) {
        self.store.borrow_mut().clear_unpinned();
        clipboard::clear();
    }

    fn split(&self, id: &str, part: &Part, _: &mut App) {
        let mut request = DragRequest {
            id: id.to_owned(),
            ..DragRequest::default()
        };
        match part {
            Part::File(path) => request.paths = vec![path.to_string_lossy().into_owned()],
            Part::Image(image) => request.image_id = Some(image.clone()),
        }
        self.store.borrow_mut().split(&request);
    }

    fn merge(&self, source: &str, target: &str, _: &mut App) -> Option<&'static str> {
        let merged = self.store.borrow_mut().merge(source, target);
        merged.err().and_then(MergeError::message)
    }

    fn add_files(&self, paths: &[PathBuf], _: &mut App) {
        let paths: Vec<String> = paths
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        self.store.borrow_mut().add_files(&paths);
    }

    fn begin_drag(&self, id: &str, part: Option<&Part>, _: &mut App) {
        if let Some(piece) = self.piece(id, part) {
            (self.hooks.begin_drag)(&piece);
        }
    }

    fn open_settings(&self, cx: &mut App) {
        (self.hooks.open_settings)(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_store_is_listed_newest_first_and_a_part_can_be_taken() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = ClipStore::open_with(dir.path(), None);
        store.add(ItemData::text("https://example.com", None));
        let id = store.add(ItemData::files([r"C:\gone\a.txt", r"C:\gone\b.txt"]));
        let hooks = Hooks {
            paste: |_| {},
            begin_drag: |_| {},
            open_settings: Box::new(|_| {}),
        };
        let backend = StoreBackend::new(Rc::new(RefCell::new(store)), hooks);
        let items = backend.items();
        assert_eq!(items.len(), 2);
        assert!(matches!(&items[0].content, Content::Files(f) if f.len() == 2));
        assert!(matches!(&items[1].content, Content::Text { is_url: true, .. }));
        let part = Part::File(PathBuf::from(r"C:\gone\b.txt"));
        let piece = backend.piece(&id, Some(&part)).unwrap();
        assert_eq!(piece.data, ItemData::files([r"C:\gone\b.txt"]));
    }

    #[gpui::test]
    fn cards_merge_and_say_why_when_they_cannot(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let mut store = ClipStore::open_with(dir.path(), None);
        let text = store.add(ItemData::text("hello", None));
        let one = store.add(ItemData::files([r"C:\gone\a.txt"]));
        let two = store.add(ItemData::files([r"C:\gone\b.txt"]));
        let hooks = Hooks {
            paste: |_| {},
            begin_drag: |_| {},
            open_settings: Box::new(|_| {}),
        };
        let backend = StoreBackend::new(Rc::new(RefCell::new(store)), hooks);
        cx.update(|cx| {
            assert!(backend.merge(&two, &text, cx).is_some(), "files do not go into text");
            assert_eq!(backend.items().len(), 3);
            assert_eq!(backend.merge(&two, &one, cx), None);
            assert_eq!(backend.merge(&one, &one, cx), None, "on itself: nothing to say");
            let items = backend.items();
            assert_eq!(items.len(), 2);
            let bundle = backend.piece(&one, None).unwrap();
            assert_eq!(bundle.data, ItemData::files([r"C:\gone\a.txt", r"C:\gone\b.txt"]));
            backend.split(&one, &Part::File(PathBuf::from(r"C:\gone\b.txt")), cx);
            assert_eq!(backend.items().len(), 3);
        });
    }
}
