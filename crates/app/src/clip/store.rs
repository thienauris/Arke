//! The history on disk: dedupe, trim, merge, split, prune.
//! ported from Tinycast EdgeDrop (owner's own project): `store.go`, and `dpapi` of `native.go`
//!
//! `<dir>/items.json` is a DPAPI envelope (`{"v":2,"encrypted":true,"payload":base64}`) around
//! `{"items":[...]}`; pictures are in `<dir>/images`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde::{Deserialize, Serialize};

use super::model::{self, ClipItem, ClipKind, DragRequest, ImageRef, ItemData};
use super::{format, images};

/// Sub-items in a single stack or bundle.
pub const MAX_STACK: usize = 10;
/// Rich HTML kept per text item: the whole index is rewritten on every change.
pub const MAX_HTML_BYTES: usize = 64 * 1024;
/// The history cap until [`ClipStore::set_limit`] says otherwise.
pub const DEFAULT_LIMIT: usize = 500;

/// `codec(bytes, encrypt)`; `None` when it can't.
pub type Codec = fn(&[u8], bool) -> Option<Vec<u8>>;

/// Why two cards could not be merged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MergeError {
    /// A card dropped on itself: nothing to say.
    SameItem,
    NotFound,
    /// The stack would pass [`MAX_STACK`]; the text is for a toast.
    Full(&'static str),
    /// The kinds don't mix; the text is for a toast.
    Incompatible(&'static str),
}

impl MergeError {
    /// What to tell the user, if anything.
    pub fn message(self) -> Option<&'static str> {
        match self {
            Self::SameItem | Self::NotFound => None,
            Self::Full(m) | Self::Incompatible(m) => Some(m),
        }
    }
}

const MSG_IMAGES_FULL: &str = "An image set holds at most 10 images";
const MSG_FILES_FULL: &str = "A file group holds at most 10 files";
const MSG_IMAGES_ONLY: &str = "Images only merge with images";
const MSG_FILES_ONLY: &str = "Files only merge with files";
const MSG_NO_TEXT: &str = "Text and links can't be merged";

#[derive(Deserialize)]
struct Index {
    #[serde(default)]
    items: Option<Vec<serde_json::Value>>,
}

#[derive(Deserialize)]
struct Envelope {
    #[serde(default)]
    encrypted: bool,
    #[serde(default)]
    payload: String,
    #[serde(default)]
    items: Option<Vec<serde_json::Value>>,
}

#[derive(Serialize)]
struct IndexOut<'a> {
    items: &'a [ClipItem],
}

#[derive(Serialize)]
struct EnvelopeOut {
    v: u32,
    encrypted: bool,
    payload: String,
}

/// The history, newest first. Every change is written to disk before the call returns.
pub struct ClipStore {
    dir: PathBuf,
    items: Vec<ClipItem>,
    /// Content signature → item id.
    signatures: HashMap<String, String>,
    codec: Option<Codec>,
    limit: usize,
}

impl ClipStore {
    /// The history in `dir`, encrypted for this Windows user. When `dir` is Clip's own folder,
    /// the first run takes over EdgeDrop's history. Reads files.
    pub fn open(dir: impl Into<PathBuf>) -> Self {
        let dir = dir.into();
        if model::data_dir().as_deref() == Some(dir.as_path())
            && let Some(old) = model::edgedrop_dir()
        {
            import_edgedrop(&old, &dir);
        }
        Self::open_with(dir, Some(dpapi))
    }

    /// [`Self::open`] of [`model::data_dir`]; `None` without `%APPDATA%`.
    pub fn open_default() -> Option<Self> {
        model::data_dir().map(Self::open)
    }

    /// With a codec of one's own (`None` = plain JSON, for tests); no import.
    pub fn open_with(dir: impl Into<PathBuf>, codec: Option<Codec>) -> Self {
        let mut store = Self {
            dir: dir.into(),
            items: Vec::new(),
            signatures: HashMap::new(),
            codec,
            limit: DEFAULT_LIMIT,
        };
        store.load();
        store
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn images_dir(&self) -> PathBuf {
        model::images_dir(&self.dir)
    }

    fn index_file(&self) -> PathBuf {
        self.dir.join("items.json")
    }

    /// The stored picture; see [`images::image_path`].
    pub fn image_path(&self, id: &str, ext: &str) -> PathBuf {
        images::image_path(&self.images_dir(), id, ext)
    }

    pub fn items(&self) -> &[ClipItem] {
        &self.items
    }

    pub fn get(&self, id: &str) -> Option<&ClipItem> {
        self.items.iter().find(|i| i.id == id)
    }

    fn find(&self, id: &str) -> Option<usize> {
        self.items.iter().position(|i| i.id == id)
    }

    /// Items holding `query` (any case) in their text or file paths, of `kind` when given. An
    /// empty query matches everything.
    pub fn search(&self, query: &str, kind: Option<ClipKind>) -> Vec<&ClipItem> {
        let q = query.trim().to_lowercase();
        self.items
            .iter()
            .filter(|i| kind.is_none_or(|k| i.kind == k))
            .filter(|i| {
                q.is_empty()
                    || match &i.data {
                        ItemData::Text { text, .. } => text.to_lowercase().contains(&q),
                        ItemData::Files { paths } => paths.iter().any(|p| p.to_lowercase().contains(&q)),
                        ItemData::Image(_) | ItemData::ImageCollection { .. } => false,
                    }
            })
            .collect()
    }

    fn load(&mut self) {
        self.items.clear();
        self.signatures.clear();
        let Ok(raw) = std::fs::read(self.index_file()) else { return };
        let text = raw.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&raw);
        let mut migrate = false;
        let mut entries: Option<Vec<serde_json::Value>> = None;
        if let Ok(env) = serde_json::from_slice::<Envelope>(text) {
            if env.encrypted {
                entries = self
                    .codec
                    .zip(BASE64.decode(env.payload.as_bytes()).ok())
                    .and_then(|(codec, sealed)| codec(&sealed, false))
                    .and_then(|plain| serde_json::from_slice::<Index>(&plain).ok())
                    .map(|index| index.items.unwrap_or_default());
            } else if let Some(items) = env.items {
                entries = Some(items);
                migrate = self.codec.is_some();
            }
        }
        let Some(entries) = entries else {
            // Kept aside: the next change writes a new index over this one.
            let aside = self.dir.join(format!("items.json.corrupted.{}", model::now_ms()));
            log::warn!("clip: the history could not be read; a copy is at {}", aside.display());
            if let Err(err) = std::fs::write(&aside, &raw) {
                log::warn!("clip: could not keep that copy: {err}");
            }
            return;
        };
        let mut compacted = false;
        for entry in entries {
            let Ok(mut item) = serde_json::from_value::<ClipItem>(entry) else { continue };
            item.kind = item.data.kind();
            item.hits = item.hits.max(1);
            if let ItemData::Text { html, .. } = &mut item.data
                && html.as_ref().is_some_and(|h| h.len() > MAX_HTML_BYTES)
            {
                *html = None;
                compacted = true;
            }
            self.items.push(item);
        }
        self.rebuild_signatures();
        if migrate {
            let backup = self.dir.join("items.json.v1.bak");
            if !backup.exists()
                && let Err(err) = std::fs::write(&backup, &raw)
            {
                log::warn!("clip: could not back up the old history: {err}");
            }
        }
        if compacted || migrate {
            self.persist();
        }
    }

    fn rebuild_signatures(&mut self) {
        self.signatures =
            self.items.iter().map(|i| (i.data.signature(), i.id.clone())).collect();
    }

    /// Writes the index (beside the old one, then renamed over it).
    pub fn persist(&self) {
        if let Err(err) = self.try_persist() {
            log::warn!("clip: could not save the history: {err}");
        }
    }

    fn try_persist(&self) -> std::io::Result<()> {
        let index = IndexOut { items: &self.items };
        let out = match self.codec {
            Some(codec) => {
                // Never written in the clear when encryption fails.
                let sealed = codec(&serde_json::to_vec(&index)?, true)
                    .ok_or_else(|| std::io::Error::other("encryption failed"))?;
                serde_json::to_vec_pretty(&EnvelopeOut {
                    v: 2,
                    encrypted: true,
                    payload: BASE64.encode(sealed),
                })?
            }
            None => serde_json::to_vec_pretty(&index)?,
        };
        std::fs::create_dir_all(&self.dir)?;
        let tmp = self.dir.join("items.json.tmp");
        std::fs::write(&tmp, out)?;
        std::fs::rename(&tmp, self.index_file())
    }

    /// Removes the picture files of an item that has left the list, except those another item
    /// still shows.
    fn drop_files(&self, item: &ClipItem) {
        for r in item.data.image_refs() {
            let prefix = format!("{}.", r.image_id);
            let used = self.items.iter().any(|other| {
                other.data.image_refs().iter().any(|o| o.image_id == r.image_id)
                    || matches!(&other.data, ItemData::Files { paths }
                        if paths.iter().any(|p| format::basename(p).starts_with(&prefix)))
            });
            if !used {
                images::remove(&self.images_dir(), &r.image_id);
            }
        }
    }

    fn take(&mut self, index: usize) -> ClipItem {
        let item = self.items.remove(index);
        self.signatures.remove(&item.data.signature());
        self.drop_files(&item);
        item
    }

    /// Evicts the oldest unpinned items beyond `limit`.
    fn trim(&mut self, limit: usize) {
        let mut over = self.items.len().saturating_sub(limit);
        let mut i = self.items.len();
        while over > 0 && i > 0 {
            i -= 1;
            if !self.items[i].pinned {
                self.take(i);
                over -= 1;
            }
        }
    }

    /// Adds content, or moves the item that already has it to the top. Returns its id.
    pub fn add(&mut self, data: ItemData) -> String {
        let signature = data.signature();
        if let Some(i) = self.signatures.get(&signature).and_then(|id| self.find(id)) {
            let mut item = self.items.remove(i);
            item.hits += 1;
            item.created = model::now_ms();
            let id = item.id.clone();
            self.items.insert(0, item);
            self.persist();
            return id;
        }
        let item = ClipItem::new(data);
        let id = item.id.clone();
        self.signatures.insert(signature, id.clone());
        self.items.insert(0, item);
        self.trim(self.limit);
        self.persist();
        id
    }

    pub fn limit(&self) -> usize {
        self.limit
    }

    /// Sets the history cap (`Settings::limit`) and applies it; `true` when items were dropped.
    /// Hit counts and times are left alone.
    pub fn set_limit(&mut self, limit: usize) -> bool {
        self.limit = limit.max(1);
        if self.items.len() <= self.limit {
            return false;
        }
        let before = self.items.len();
        self.trim(self.limit);
        self.persist();
        self.items.len() != before
    }

    pub fn pin(&mut self, id: &str, pinned: bool) {
        if let Some(i) = self.find(id) {
            self.items[i].pinned = pinned;
            self.persist();
        }
    }

    /// Deletes an item and returns it (to clear the clipboard if it still holds it:
    /// `clipboard::matches`).
    pub fn remove(&mut self, id: &str) -> Option<ClipItem> {
        let i = self.find(id)?;
        let item = self.take(i);
        self.persist();
        Some(item)
    }

    /// Deletes everything that isn't pinned.
    pub fn clear_unpinned(&mut self) {
        let (keep, gone): (Vec<_>, Vec<_>) =
            std::mem::take(&mut self.items).into_iter().partition(|i| i.pinned);
        self.items = keep;
        for item in &gone {
            self.signatures.remove(&item.data.signature());
            self.drop_files(item);
        }
        self.persist();
    }

    /// Deletes unpinned items older than `hours` (0 = never); `true` when something went.
    pub fn prune_expired(&mut self, hours: f64) -> bool {
        if !(hours > 0.0) {
            return false;
        }
        let cutoff = model::now_ms() - (hours * 3_600_000.0) as i64;
        let (keep, gone): (Vec<_>, Vec<_>) = std::mem::take(&mut self.items)
            .into_iter()
            .partition(|i| i.pinned || i.created >= cutoff);
        self.items = keep;
        if gone.is_empty() {
            return false;
        }
        for item in &gone {
            self.signatures.remove(&item.data.signature());
            self.drop_files(item);
        }
        self.persist();
        true
    }

    /// The files an image-like item stands for.
    fn file_paths(&self, data: &ItemData) -> Vec<String> {
        match data {
            ItemData::Files { paths } => paths.clone(),
            _ => data
                .image_refs()
                .iter()
                .map(|r| self.image_path(&r.image_id, &r.ext).to_string_lossy().into_owned())
                .collect(),
        }
    }

    /// Drops the card `source` on `target`: pictures become a collection, files a bundle.
    pub fn merge(&mut self, source: &str, target: &str) -> Result<(), MergeError> {
        if source == target {
            return Err(MergeError::SameItem);
        }
        let (Some(si), Some(ti)) = (self.find(source), self.find(target)) else {
            return Err(MergeError::NotFound);
        };
        let src = &self.items[si].data;
        let tgt = &self.items[ti].data;
        let is_files = |d: &ItemData| matches!(d, ItemData::Files { .. });
        let merged = if src.is_image_like() && tgt.is_image_like() {
            if !is_files(src) && !is_files(tgt) {
                let mut all: Vec<ImageRef> = tgt.image_refs().to_vec();
                for r in src.image_refs() {
                    if !all.iter().any(|a| a.image_id == r.image_id) {
                        all.push(r.clone());
                    }
                }
                if all.len() > MAX_STACK {
                    return Err(MergeError::Full(MSG_IMAGES_FULL));
                }
                ItemData::ImageCollection { images: all }
            } else {
                let all = append_new(self.file_paths(tgt), self.file_paths(src));
                if all.len() > MAX_STACK {
                    return Err(MergeError::Full(MSG_IMAGES_FULL));
                }
                ItemData::Files { paths: all }
            }
        } else if let (ItemData::Files { paths: s }, ItemData::Files { paths: t }) = (src, tgt) {
            let all = append_new(t.clone(), s.clone());
            if all.len() > MAX_STACK {
                return Err(MergeError::Full(MSG_FILES_FULL));
            }
            ItemData::Files { paths: all }
        } else {
            let message = if src.is_image_like() || tgt.is_image_like() {
                MSG_IMAGES_ONLY
            } else if is_files(src) || is_files(tgt) {
                MSG_FILES_ONLY
            } else {
                MSG_NO_TEXT
            };
            return Err(MergeError::Incompatible(message));
        };
        self.items[ti].set_data(merged);
        self.items[ti].created = model::now_ms();
        // The source goes, but its files stay: they belong to the target now.
        self.items.remove(si);
        // Rebuilt: the merged target can end up with exactly the source's old signature.
        self.rebuild_signatures();
        self.persist();
        Ok(())
    }

    /// Takes a picture out of a collection (`image_id`) or files out of a bundle (`paths`) into
    /// a card of its own.
    pub fn split(&mut self, request: &DragRequest) -> bool {
        let Some(i) = self.find(&request.id) else { return false };
        let mut remove_whole = false;
        let new_data = match self.items[i].data.clone() {
            ItemData::ImageCollection { mut images } => {
                let Some(wanted) = request.image_id.as_deref() else { return false };
                let Some(p) = images.iter().position(|r| r.image_id == wanted) else { return false };
                let taken = images.remove(p);
                match images.len() {
                    0 => remove_whole = true,
                    1 => self.items[i].set_data(ItemData::Image(images.remove(0))),
                    _ => self.items[i].set_data(ItemData::ImageCollection { images }),
                }
                ItemData::Image(taken)
            }
            ItemData::Files { mut paths } => {
                if request.paths.is_empty() {
                    return false;
                }
                paths.retain(|p| !request.paths.contains(p));
                remove_whole = paths.is_empty();
                self.items[i].set_data(ItemData::Files { paths });
                match request.paths.as_slice() {
                    // One of Clip's own pictures comes out as a picture again.
                    [p] if format::is_internal_hash_path(p) => {
                        let ext = format::ext_of(p);
                        let name = format::basename(p);
                        ItemData::Image(ImageRef {
                            image_id: name.split('.').next().unwrap_or(name).to_owned(),
                            width: 0,
                            height: 0,
                            bytes: std::fs::metadata(p).map_or(0, |m| m.len()),
                            ext: if ext.is_empty() { "png".into() } else { ext },
                        })
                    }
                    several => ItemData::Files { paths: several.to_vec() },
                }
            }
            ItemData::Text { .. } | ItemData::Image(_) => return false,
        };
        let new_item = ClipItem::new(new_data);
        if remove_whole {
            self.items[i] = new_item;
        } else {
            self.items.insert(if request.before { i } else { i + 1 }, new_item);
        }
        self.rebuild_signatures();
        self.persist();
        true
    }

    /// Takes in files dropped on the panel: pictures are copied in, the rest kept as paths,
    /// both in stacks of [`MAX_STACK`]. Returns the number of stacks made.
    pub fn add_files(&mut self, paths: &[String]) -> usize {
        let temp = model::temp_dir(&self.dir).to_string_lossy().to_lowercase();
        let mut pictures = Vec::new();
        let mut others = Vec::new();
        for p in paths {
            if p.to_lowercase().starts_with(&temp) {
                continue;
            }
            let raw = if format::is_image_path(p) { std::fs::read(p).ok() } else { None };
            let Some(raw) = raw else {
                others.push(p.clone());
                continue;
            };
            let ext = format::ext_of(p);
            let ext = if ext.is_empty() { "png".to_owned() } else { ext };
            let (width, height) = images::dims(&raw).unwrap_or((300, 300));
            let id = model::content_id(&raw);
            if let Err(err) = images::stage(&self.images_dir(), &id, &raw, &ext) {
                log::warn!("clip: could not keep a dropped picture: {err}");
                others.push(p.clone());
                continue;
            }
            pictures.push(ImageRef { image_id: id, width, height, bytes: raw.len() as u64, ext });
        }
        let mut stacks = 0;
        for chunk in pictures.chunks(MAX_STACK) {
            match chunk {
                [one] => self.add(ItemData::Image(one.clone())),
                several => self.add(ItemData::ImageCollection { images: several.to_vec() }),
            };
            stacks += 1;
        }
        for chunk in others.chunks(MAX_STACK) {
            self.add(ItemData::Files { paths: chunk.to_vec() });
            stacks += 1;
        }
        stacks
    }
}

fn append_new(mut into: Vec<String>, from: Vec<String>) -> Vec<String> {
    for p in from {
        if !into.contains(&p) {
            into.push(p);
        }
    }
    into
}

/// First run: copies EdgeDrop's history, pictures and settings from `old` into `new`. Tried
/// once (a marker file stays), never over a history Clip already has; `old` is only read.
pub fn import_edgedrop(old: &Path, new: &Path) {
    let marker = new.join("imported-edgedrop");
    if marker.exists() || new.join("items.json").exists() || !old.is_dir() {
        return;
    }
    let mut failed = 0usize;
    let mut copy = |from: &Path, to: &Path| {
        if from.is_file()
            && let Err(err) = std::fs::copy(from, to)
        {
            log::warn!("clip: could not import {}: {err}", from.display());
            failed += 1;
        }
    };
    if let Err(err) = std::fs::create_dir_all(model::images_dir(new)) {
        log::warn!("clip: could not make the data folder: {err}");
        return;
    }
    if let Ok(entries) = std::fs::read_dir(old.join("images")) {
        for entry in entries.flatten() {
            copy(&entry.path(), &model::images_dir(new).join(entry.file_name()));
        }
    }
    for name in ["settings.json", "ui-state.json", "items.json"] {
        copy(&old.join(name), &new.join(name));
    }
    log::info!("clip: imported the EdgeDrop history ({failed} files failed)");
    if let Err(err) = std::fs::write(&marker, b"") {
        log::warn!("clip: could not mark the import as done: {err}");
    }
}

/// Windows data protection (this user, this PC): `encrypt` seals, otherwise opens.
#[cfg(windows)]
pub fn dpapi(data: &[u8], encrypt: bool) -> Option<Vec<u8>> {
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    };
    use windows::core::PCWSTR;

    if data.is_empty() {
        return None;
    }
    let input = CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(data.len()).ok()?,
        pbData: data.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    let done = if encrypt {
        // SAFETY: `input` points at `data`, which outlives the call and is only read; `output`
        // is filled with memory freed below.
        unsafe {
            CryptProtectData(
                &raw const input,
                PCWSTR::null(),
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &raw mut output,
            )
        }
    } else {
        // SAFETY: as above.
        unsafe {
            CryptUnprotectData(
                &raw const input,
                None,
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &raw mut output,
            )
        }
    };
    done.ok()?;
    if output.pbData.is_null() {
        return None;
    }
    // SAFETY: Windows returned `cbData` bytes at `pbData`.
    let copy = unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize) }.to_vec();
    // SAFETY: the API's memory, freed once with LocalFree as it requires.
    let _ = unsafe { LocalFree(Some(HLOCAL(output.pbData.cast()))) };
    Some(copy)
}

/// Other platforms have no data protection here.
#[cfg(not(windows))]
pub fn dpapi(_data: &[u8], _encrypt: bool) -> Option<Vec<u8>> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_store() -> (tempfile::TempDir, ClipStore) {
        let dir = tempfile::tempdir().unwrap();
        let store = ClipStore::open_with(dir.path(), None);
        (dir, store)
    }

    fn text(s: &str) -> ItemData {
        ItemData::text(s, None)
    }

    fn files(p: &[&str]) -> ItemData {
        ItemData::files(p.iter().copied())
    }

    fn image_ref(id: &str) -> ImageRef {
        ImageRef { image_id: id.into(), width: 10, height: 10, bytes: 100, ext: "png".into() }
    }

    fn text_of(item: &ClipItem) -> &str {
        match &item.data {
            ItemData::Text { text, .. } => text,
            other => panic!("not text: {other:?}"),
        }
    }

    fn paths_of(item: &ClipItem) -> &[String] {
        match &item.data {
            ItemData::Files { paths } => paths,
            other => panic!("not files: {other:?}"),
        }
    }

    #[test]
    fn the_same_content_moves_to_the_top() {
        let (_d, mut s) = temp_store();
        let a = s.add(text("a"));
        s.add(text("b"));
        assert_eq!(s.add(text("a")), a);
        assert_eq!(s.items().len(), 2);
        assert_eq!(s.items()[0].hits, 2);
        assert_eq!(text_of(&s.items()[0]), "a");
    }

    #[test]
    fn trimming_keeps_pinned_items() {
        let (_d, mut s) = temp_store();
        for i in 0..5 {
            s.add(text(&format!("t{i}")));
        }
        let oldest = s.items()[4].id.clone();
        s.pin(&oldest, true);
        assert!(s.set_limit(3));
        s.add(text("new"));
        assert_eq!(s.items().len(), 3);
        assert!(s.get(&oldest).is_some());
        assert_eq!(text_of(&s.items()[0]), "new");
    }

    #[test]
    fn lowering_the_limit_leaves_counts_alone() {
        let (_d, mut s) = temp_store();
        for i in 0..6 {
            s.add(text(&format!("t{i}")));
        }
        s.add(text("t5"));
        let top = s.items()[0].clone();
        assert!(s.set_limit(3));
        assert_eq!(s.items().len(), 3);
        assert_eq!(s.items()[0], top);
        assert!(!s.set_limit(3));
    }

    #[test]
    fn merging_files_and_the_wrong_kinds() {
        let (_d, mut s) = temp_store();
        s.add(files(&[r"C:\a.txt"]));
        s.add(files(&[r"C:\b.txt", r"C:\a.txt"]));
        let (src, tgt) = (s.items()[0].id.clone(), s.items()[1].id.clone());
        assert_eq!(s.merge(&src, &tgt), Ok(()));
        assert_eq!(s.items().len(), 1);
        assert_eq!(paths_of(&s.items()[0]).len(), 2);
        s.add(text("x"));
        let (src, tgt) = (s.items()[0].id.clone(), s.items()[1].id.clone());
        assert!(matches!(s.merge(&src, &tgt), Err(MergeError::Incompatible(_))));
        assert_eq!(s.merge(&src, &src), Err(MergeError::SameItem));
        assert_eq!(s.merge(&src, "nope"), Err(MergeError::NotFound));
    }

    #[test]
    fn merging_pictures_makes_a_collection_of_at_most_ten() {
        let (_d, mut s) = temp_store();
        let one = s.add(ItemData::Image(image_ref("i1")));
        let ten = (0..10).map(|i| image_ref(&format!("c{i}"))).collect();
        let full = s.add(ItemData::ImageCollection { images: ten });
        assert!(matches!(s.merge(&one, &full), Err(MergeError::Full(_))));
        let two = s.add(ItemData::Image(image_ref("i2")));
        assert_eq!(s.merge(&two, &one), Ok(()));
        let merged = s.get(&one).unwrap();
        assert_eq!(merged.kind, ClipKind::ImageCollection);
        assert_eq!(merged.data.image_refs().len(), 2);
    }

    #[test]
    fn a_merge_that_collides_keeps_deduping() {
        let (_d, mut s) = temp_store();
        s.add(files(&["C:/a.txt"]));
        s.add(files(&["C:/a.txt", "C:/b.txt"]));
        let (src, tgt) = (s.items()[0].id.clone(), s.items()[1].id.clone());
        // Merging {a,b} dropped onto... the newest is {a,b}, the target {a}.
        assert_eq!(s.merge(&src, &tgt), Ok(()));
        s.add(files(&["C:/a.txt", "C:/b.txt"]));
        assert_eq!(s.items().len(), 1);
        assert_eq!(s.items()[0].hits, 2);
    }

    #[test]
    fn splitting_a_bundle() {
        let (_d, mut s) = temp_store();
        let id = s.add(files(&[r"C:\a.txt", r"C:\b.txt", r"C:\c.txt"]));
        let request = DragRequest { id, paths: vec![r"C:\b.txt".into()], ..Default::default() };
        assert!(s.split(&request));
        assert_eq!(s.items().len(), 2);
        assert_eq!(paths_of(&s.items()[0]).len(), 2);
        assert_eq!(paths_of(&s.items()[1]), [r"C:\b.txt"]);
    }

    #[test]
    fn splitting_a_collection_of_two_leaves_a_picture() {
        let (_d, mut s) = temp_store();
        let id = s.add(ItemData::ImageCollection { images: vec![image_ref("a"), image_ref("b")] });
        let request =
            DragRequest { id: id.clone(), image_id: Some("b".into()), ..Default::default() };
        assert!(s.split(&request));
        assert_eq!(s.items().len(), 2);
        assert_eq!(s.get(&id).unwrap().data, ItemData::Image(image_ref("a")));
    }

    #[test]
    fn expiry_and_clearing_spare_pinned_items() {
        let (_d, mut s) = temp_store();
        s.add(text("old"));
        let pinned = s.add(text("pinned"));
        s.pin(&pinned, true);
        for item in &mut s.items {
            item.created -= 10 * 3_600_000;
        }
        assert!(!s.prune_expired(0.0));
        assert!(s.prune_expired(1.0));
        assert_eq!(s.items().len(), 1);
        s.add(text("x"));
        s.clear_unpinned();
        assert_eq!(s.items().len(), 1);
        assert_eq!(s.items()[0].id, pinned);
    }

    #[test]
    fn removing_deletes_the_picture_unless_it_is_still_shown() {
        let (_d, mut s) = temp_store();
        let dir = s.images_dir();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("p1.png"), b"x").unwrap();
        std::fs::write(dir.join("p1.thumb.png"), b"x").unwrap();
        let alone = s.add(ItemData::Image(image_ref("p1")));
        let stack = s.add(ItemData::ImageCollection { images: vec![image_ref("p1"), image_ref("p2")] });
        assert!(s.remove(&alone).is_some());
        assert!(dir.join("p1.png").exists());
        assert!(s.remove(&stack).is_some());
        assert!(!dir.join("p1.png").exists() && !dir.join("p1.thumb.png").exists());
        assert!(s.remove(&stack).is_none());
    }

    #[test]
    fn search_by_words_and_kind() {
        let (_d, mut s) = temp_store();
        s.add(text("Xin Chào"));
        s.add(files(&[r"C:\Bao Cao.docx"]));
        assert_eq!(s.search("", None).len(), 2);
        assert_eq!(s.search("chào", None).len(), 1);
        assert_eq!(s.search("bao cao", Some(ClipKind::Files)).len(), 1);
        assert_eq!(s.search("bao cao", Some(ClipKind::Text)).len(), 0);
    }

    #[test]
    fn dropped_files_are_stacked_by_ten() {
        let (_d, mut s) = temp_store();
        let paths: Vec<String> = (0..23).map(|i| format!(r"C:\f{i}.txt")).collect();
        assert_eq!(s.add_files(&paths), 3);
        assert_eq!(s.items().len(), 3);
    }

    #[test]
    fn it_comes_back_from_disk_plain_and_encrypted() {
        let (dir, mut s) = temp_store();
        s.add(text("hello"));
        let plain = ClipStore::open_with(dir.path(), None);
        assert_eq!(plain.items(), s.items());
        // A plain index is encrypted on the first load with a codec, the old one kept.
        let sealed = ClipStore::open_with(dir.path(), Some(dpapi));
        assert_eq!(sealed.items(), s.items());
        let disk = std::fs::read_to_string(dir.path().join("items.json")).unwrap();
        assert!(disk.contains("\"encrypted\": true") && !disk.contains("hello"));
        assert!(dir.path().join("items.json.v1.bak").exists());
        assert_eq!(ClipStore::open(dir.path()).items(), s.items());
    }

    /// An index exactly as EdgeDrop (and the builds before it) wrote it.
    const OLD_INDEX: &str = r##"{"items":[
        {"id":"a-1","data":{"kind":"text","text":"https://x.y","html":"<b>x</b>","isUrl":true},"capturedAt":1700000000000,"hitCount":3,"pinned":true},
        {"id":"a-2","data":{"kind":"image","imageId":"abc-def","width":10,"height":20,"bytes":300,"ext":"png"},"capturedAt":1700000000001,"hitCount":1,"pinned":false},
        {"id":"a-3","data":{"kind":"image-collection","images":[{"imageId":"i1","width":1,"height":1,"bytes":1},{"imageId":"i2","width":1,"height":1,"bytes":1,"ext":"jpg"}]},"capturedAt":1700000000002,"pinned":false},
        {"id":"a-4","data":{"kind":"files","paths":["C:\\a.txt"]},"capturedAt":1700000000003,"hitCount":0,"pinned":false},
        {"id":"a-5","data":{"kind":"text","text":"#fff","isColor":true},"capturedAt":1700000000004,"hitCount":1,"pinned":false},
        null
    ]}"##;

    fn assert_old_index(s: &ClipStore) {
        let kinds: Vec<ClipKind> = s.items().iter().map(|i| i.kind).collect();
        assert_eq!(
            kinds,
            [ClipKind::Text, ClipKind::Image, ClipKind::ImageCollection, ClipKind::Files, ClipKind::Text]
        );
        let first = &s.items()[0];
        assert!(first.pinned && first.hits == 3 && first.created == 1700000000000);
        assert_eq!(first.data, ItemData::text("https://x.y", Some("<b>x</b>".into())));
        assert_eq!(s.items()[2].hits, 1);
        assert_eq!(s.items()[3].hits, 1);
    }

    #[test]
    fn reads_an_old_plain_index() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("items.json"), OLD_INDEX).unwrap();
        assert_old_index(&ClipStore::open_with(dir.path(), None));
    }

    #[test]
    fn reads_an_old_encrypted_index() {
        let dir = tempfile::tempdir().unwrap();
        let payload = BASE64.encode(dpapi(OLD_INDEX.as_bytes(), true).unwrap());
        let envelope = format!("{{\n  \"encrypted\": true,\n  \"payload\": \"{payload}\",\n  \"v\": 2\n}}");
        std::fs::write(dir.path().join("items.json"), envelope).unwrap();
        assert_old_index(&ClipStore::open_with(dir.path(), Some(dpapi)));
    }

    #[test]
    fn oversized_html_is_dropped_on_load() {
        let (dir, mut s) = temp_store();
        s.add(ItemData::text("t", Some("x".repeat(MAX_HTML_BYTES + 1))));
        let back = ClipStore::open_with(dir.path(), None);
        assert_eq!(back.items()[0].data, ItemData::text("t", None));
    }

    #[test]
    fn a_broken_index_is_kept_aside() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("items.json"), b"{not json").unwrap();
        assert!(ClipStore::open_with(dir.path(), None).items().is_empty());
        let aside = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().starts_with("items.json.corrupted."));
        assert!(aside);
    }

    #[test]
    fn edgedrop_is_imported_once_and_left_alone() {
        let root = tempfile::tempdir().unwrap();
        let (old, new) = (root.path().join("old"), root.path().join("new"));
        std::fs::create_dir_all(old.join("images")).unwrap();
        std::fs::write(old.join("items.json"), OLD_INDEX).unwrap();
        std::fs::write(old.join("images").join("abc-def.png"), b"png").unwrap();
        import_edgedrop(&old, &new);
        assert_old_index(&ClipStore::open_with(&new, None));
        assert!(new.join("images").join("abc-def.png").exists());
        assert!(old.join("items.json").exists());
        // Deleted on purpose later: not brought back.
        std::fs::remove_file(new.join("items.json")).unwrap();
        import_edgedrop(&old, &new);
        assert!(!new.join("items.json").exists());
    }
}
