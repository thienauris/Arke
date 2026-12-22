//! File CONTENT search index, ported from Tinycast's `contentindex.go` (owner's own project).
//!
//! Like Tinycast: the text of the documents in the configured folders is stored on disk
//! (`%LOCALAPPDATA%\Arke\launcher-content.bin`), accent-folded ([`fold`]) so typing without accents
//! finds it, and kept up to date in the background: once 30 seconds after Arke starts
//! ([`schedule_startup`]) and when the palette opens if the last pass is older than 15 minutes
//! ([`refresh_if_stale`]). A pass runs on one low-priority thread, only reads files that are new or
//! changed (same modified time and size = copied from the old file), forgets files that are gone,
//! never opens cloud placeholders, and ends with an atomic rename. A pass that finds nothing new,
//! changed or gone writes nothing: it compares the folders with the copy in memory. With the
//! "content" source off there is no pass and no copy in memory ([`set_on`]). A search reads the
//! file mapped into memory (or streams it, before it is mapped), so typing never walks or reads
//! the documents themselves. The index has two file names and a pass writes the one not mapped
//! ([`current_file`]).
//!
//! File format: the header `ARKC2\n`, then per document `u32 path length, path (UTF-8), u64
//! modified, u64 size, u32 folded length, folded text (UTF-8, whitespace collapsed), u32 original
//! length, original text (the same, with its accents)`, little endian. Searches match the
//! folded text and skip the original, reading it only for the few hits they show.
//!
//! Differences from Tinycast: no SQLite (a flat file, scanned per search; documents only, ~200k
//! characters kept per file) and no child process (the pass is a background-priority thread).

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use arke_core::content::{MAX_CONTENT_FILE, MAX_DOCUMENT_FILE};
use parking_lot::Mutex;

use super::fold::{fold, fold_len, words};

const MAGIC: &[u8] = b"ARKC2\n";
/// Characters of a document's text that are kept (Tinycast's `maxContentChars`).
const MAX_CHARS: usize = 200_000;
/// Time spent extracting one document.
const DOC_TIME: Duration = Duration::from_secs(5);
/// Documents a pass lists at most.
const MAX_DOCS: usize = 300_000;
/// Longest the walk of the folders may take.
const WALK_BUDGET: Duration = Duration::from_secs(120);
/// Rest between two documents, so the disk and the CPU stay free for the user.
const PAUSE: Duration = Duration::from_millis(3);
/// Waited after Arke starts before the first pass (Tinycast: 30 seconds).
const STARTUP_DELAY: Duration = Duration::from_secs(30);
/// Of that, waited before the stored index is read: the settings load meanwhile, and with the
/// source off it is not read at all.
const SETTINGS_WAIT: Duration = Duration::from_secs(2);
/// Age after which opening the palette starts a pass.
pub(crate) const STALE_AFTER: Duration = Duration::from_secs(15 * 60);

const ATTR_HIDDEN: u32 = 0x2;
const ATTR_SYSTEM: u32 = 0x4;
const ATTR_REPARSE: u32 = 0x400;
const ATTR_OFFLINE: u32 = 0x1000;
const ATTR_RECALL_ON_OPEN: u32 = 0x4_0000;
const ATTR_RECALL_ON_DATA_ACCESS: u32 = 0x40_0000;

/// Build output and caches, never documents (Tinycast's `skipDirs`).
const SKIP_DIRS: &[&str] = &[
    "node_modules",
    "bin",
    "obj",
    "target",
    "__pycache__",
    "venv",
    "build",
    "dist",
    "$recycle.bin",
    "npm-cache",
];

/// The extensions Tinycast reads (code, JSON and logs are for an editor).
const DOC_EXTENSIONS: &[&str] = &[
    "txt", "md", "markdown", "csv", "tsv", "rtf", "docx", "xlsx", "pptx", "pdf",
];

/// One document found by content.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ContentHit {
    pub(crate) path: PathBuf,
    pub(crate) size: u64,
    /// About 80 characters of the original text around the first word
    pub(crate) snippet: String,
}

struct Run {
    running: bool,
    last: Option<Instant>,
}

static RUN: Mutex<Run> = Mutex::new(Run {
    running: false,
    last: None,
});

fn index_path() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")?;
    Some(PathBuf::from(base).join("Arke").join("launcher-content.bin"))
}

/// The second file of the index at `base`. The copy in memory maps the file, and Windows doesn't
/// replace a mapped file, so a pass writes the other one; the newer of the two is the index.
fn other_file(base: &Path) -> PathBuf {
    let stem = base.file_stem().unwrap_or_default().to_string_lossy();
    let ext = base.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    base.with_file_name(format!("{stem}-2{ext}"))
}

/// Which of the index's two files is the current one: the newer (the first when neither exists).
fn current_file(base: &Path) -> PathBuf {
    let other = other_file(base);
    let modified = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    match (modified(base), modified(&other)) {
        (Some(a), Some(b)) if b > a => other,
        (None, Some(_)) => other,
        _ => base.to_path_buf(),
    }
}

/// Arke just started: one pass in 30 seconds, whatever the last one's age.
pub(crate) fn schedule_startup(folders: impl FnOnce() -> Vec<PathBuf> + Send + 'static) {
    crate::platform::spawn_thread("launcher-content-start", move || {
        // The stored index is read into memory first, so the first search is already fast.
        let _ = crate::platform::sys::set_thread_background_priority();
        std::thread::sleep(SETTINGS_WAIT);
        preload();
        std::thread::sleep(STARTUP_DELAY.saturating_sub(SETTINGS_WAIT));
        // Read after the wait: the settings may have changed meanwhile.
        refresh_if_stale(&folders(), Duration::ZERO);
    });
}

/// The "content" source is on (until the settings say otherwise).
static ON: AtomicBool = AtomicBool::new(true);

/// Takes the "content" source's switch from the settings. Off: no passes, and the copy in memory
/// goes (the file stays, for when it is turned on again).
pub(crate) fn set_on(on: bool) {
    ON.store(on, Ordering::Release);
    if !on {
        *MEM.lock() = None;
    }
}

/// Starts a pass in the background unless one runs, the last ended less than `min_age` ago, or
/// the source is off.
pub(crate) fn refresh_if_stale(folders: &[PathBuf], min_age: Duration) {
    if folders.is_empty() || !ON.load(Ordering::Acquire) {
        return;
    }
    {
        let mut run = RUN.lock();
        if run.running || run.last.is_some_and(|t| t.elapsed() < min_age) {
            return;
        }
        run.running = true;
    }
    let folders = folders.to_vec();
    crate::platform::spawn_thread("launcher-content", move || {
        // Lowest priority: CPU, disk and memory.
        let _ = crate::platform::sys::set_thread_background_priority();
        if let Err(error) = rebuild(&folders) {
            log::warn!("content index pass failed: {error}");
        }
        preload();
        let mut run = RUN.lock();
        run.running = false;
        run.last = Some(Instant::now());
    });
}

struct Doc {
    path: PathBuf,
    size: u64,
    modified: u64,
}

/// One pass: the index follows the folders. Returns whether the file was written.
fn rebuild(folders: &[PathBuf]) -> io::Result<bool> {
    let Some(path) = index_path() else {
        return Ok(false);
    };
    // What the file holds, to compare with: read once, then it stays in memory.
    preload();
    let mem = MEM.lock().clone();
    rebuild_at(&path, folders, mem.as_deref())
}

/// What tells whether a stored document is still the one on disk.
struct Stamp {
    key: String,
    modified: u64,
    size: u64,
}

/// [`rebuild`] of the index at `path`, whose copy in memory is `mem` (if there is one).
fn rebuild_at(path: &Path, folders: &[PathBuf], mem: Option<&Mem>) -> io::Result<bool> {
    std::fs::create_dir_all(path.parent().unwrap_or(Path::new(".")))?;
    let docs = walk(folders);
    // By path: overlapping folders list a document twice.
    let mut listed: HashMap<String, usize> = HashMap::with_capacity(docs.len());
    for (i, doc) in docs.iter().enumerate() {
        listed.entry(key(&doc.path)).or_insert(i);
    }
    let in_memory = mem
        .filter(|m| m.whole && stamp_of(path) == Some(m.stamp))
        .map(|m| {
            m.docs
                .iter()
                .map(|d| Stamp {
                    key: key(Path::new(&d.path)),
                    modified: d.modified,
                    size: d.size,
                })
                .collect::<Vec<_>>()
        });
    let stored = in_memory.or_else(|| read_stamps(path));
    // The file has to be written when it is missing or damaged, or holds a document that is gone
    // or changed.
    let mut outdated = stored.is_none();
    let mut unread = listed.clone();
    for stamp in stored.unwrap_or_default() {
        let same = unread
            .get(&stamp.key)
            .is_some_and(|&i| docs[i].modified == stamp.modified && docs[i].size == stamp.size);
        if same {
            unread.remove(&stamp.key);
        } else {
            outdated = true;
        }
    }
    let temp = path.with_extension("tmp");
    let mut out = None;
    if outdated {
        // What a damaged file still gave needn't be read again.
        let (copied, left) = copy_unchanged(path, &temp, &docs, &listed)?;
        out = Some(copied);
        unread = left;
    }
    let never = AtomicBool::new(false);
    let mut unread: Vec<usize> = unread.into_values().collect();
    unread.sort_unstable();
    for doc in unread.into_iter().map(|i| &docs[i]) {
        if let Some(text) = extract(&doc.path, &never) {
            let orig = text.split_whitespace().collect::<Vec<_>>().join(" ");
            if out.is_none() {
                out = Some(copy_unchanged(path, &temp, &docs, &listed)?.0);
            }
            let Some(out) = &mut out else { continue };
            write_record(
                out,
                &doc.path.to_string_lossy(),
                doc.modified,
                doc.size,
                fold(&orig).as_bytes(),
                orig.as_bytes(),
            )?;
        }
        std::thread::sleep(PAUSE);
    }
    // Nothing new, changed or gone (or only documents that can't be read): the file stays.
    let Some(mut out) = out else {
        return Ok(false);
    };
    out.flush()?;
    drop(out);
    // The file not in use; it is an older index, if there.
    let current = current_file(path);
    let target = if !current.exists() {
        current.clone()
    } else if current == path {
        other_file(path)
    } else {
        path.to_path_buf()
    };
    let replaced = match std::fs::remove_file(&target) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => std::fs::rename(&temp, &target),
    };
    // Still mapped by a search that was under way: the next pass tries again.
    if let Err(error) = replaced {
        let _ = std::fs::remove_file(&temp);
        return Err(error);
    }
    // Fails while the copy in memory still maps it; the next pass removes it before writing.
    if target != current {
        let _ = std::fs::remove_file(&current);
    }
    Ok(true)
}

/// Starts the new index at `temp` with the records of the old one at `path` whose document is
/// still the same. Returns it with the documents that were not copied.
fn copy_unchanged(
    path: &Path,
    temp: &Path,
    docs: &[Doc],
    listed: &HashMap<String, usize>,
) -> io::Result<(BufWriter<File>, HashMap<String, usize>)> {
    let mut out = BufWriter::new(File::create(temp)?);
    out.write_all(MAGIC)?;
    let mut left = listed.clone();
    let Ok(file) = File::open(current_file(path)) else {
        return Ok((out, left));
    };
    let mut old = BufReader::with_capacity(1 << 20, file);
    let mut magic = [0u8; MAGIC.len()];
    if old.read_exact(&mut magic).is_err() || magic != *MAGIC {
        return Ok((out, left));
    }
    let (mut buf, mut orig) = (Vec::new(), Vec::new());
    while let Ok(Some(rec)) = read_record(&mut old, &mut buf, &mut orig) {
        let k = key(Path::new(&rec.path));
        let same = left
            .get(&k)
            .is_some_and(|&i| docs[i].modified == rec.modified && docs[i].size == rec.size);
        if same {
            left.remove(&k);
            write_record(&mut out, &rec.path, rec.modified, rec.size, &buf, &orig)?;
        }
    }
    Ok((out, left))
}

/// The documents the file holds, without their text (an index too big for memory). `None` when
/// it is missing or damaged.
fn read_stamps(path: &Path) -> Option<Vec<Stamp>> {
    use std::io::Seek;
    let file = File::open(current_file(path)).ok()?;
    let len = file.metadata().ok()?.len();
    let mut input = BufReader::with_capacity(64 << 10, file);
    let mut magic = [0u8; MAGIC.len()];
    input.read_exact(&mut magic).ok()?;
    if magic != *MAGIC {
        return None;
    }
    let mut stamps = Vec::new();
    while let Some(header) = read_header(&mut input).ok()? {
        input.seek_relative(i64::try_from(header.body_len).ok()?).ok()?;
        let orig_len = read_len(&mut input).ok()?;
        input.seek_relative(i64::try_from(orig_len).ok()?).ok()?;
        stamps.push(Stamp {
            key: key(Path::new(&header.record.path)),
            modified: header.record.modified,
            size: header.record.size,
        });
    }
    // Cut off inside the last text: the seek went past the end.
    (input.stream_position().ok()? == len).then_some(stamps)
}

fn key(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

struct Record {
    path: String,
    modified: u64,
    size: u64,
}

fn write_record(
    out: &mut impl Write,
    path: &str,
    modified: u64,
    size: u64,
    body: &[u8],
    orig: &[u8],
) -> io::Result<()> {
    out.write_all(&(path.len() as u32).to_le_bytes())?;
    out.write_all(path.as_bytes())?;
    out.write_all(&modified.to_le_bytes())?;
    out.write_all(&size.to_le_bytes())?;
    out.write_all(&(body.len() as u32).to_le_bytes())?;
    out.write_all(body)?;
    out.write_all(&(orig.len() as u32).to_le_bytes())?;
    out.write_all(orig)
}

/// A record's fixed part; the folded text (`body_len` bytes) and the original follow.
struct Header {
    record: Record,
    body_len: usize,
}

/// The next record's path, stamps and folded length; `None` at the end of the file.
fn read_header(input: &mut impl Read) -> io::Result<Option<Header>> {
    let mut n = [0u8; 4];
    if input.read(&mut n[..1])? == 0 {
        return Ok(None);
    }
    input.read_exact(&mut n[1..])?;
    let mut path = vec![0u8; u32::from_le_bytes(n) as usize];
    input.read_exact(&mut path)?;
    let mut q = [0u8; 8];
    input.read_exact(&mut q)?;
    let modified = u64::from_le_bytes(q);
    input.read_exact(&mut q)?;
    let size = u64::from_le_bytes(q);
    input.read_exact(&mut n)?;
    Ok(Some(Header {
        record: Record {
            path: String::from_utf8_lossy(&path).into_owned(),
            modified,
            size,
        },
        body_len: u32::from_le_bytes(n) as usize,
    }))
}

fn read_len(input: &mut impl Read) -> io::Result<usize> {
    let mut n = [0u8; 4];
    input.read_exact(&mut n)?;
    Ok(u32::from_le_bytes(n) as usize)
}

/// The next record whole: folded text in `body`, original in `orig`.
fn read_record(
    input: &mut impl Read,
    body: &mut Vec<u8>,
    orig: &mut Vec<u8>,
) -> io::Result<Option<Record>> {
    let Some(header) = read_header(input)? else {
        return Ok(None);
    };
    body.resize(header.body_len, 0);
    input.read_exact(body)?;
    let orig_len = read_len(input)?;
    orig.resize(orig_len, 0);
    input.read_exact(orig)?;
    Ok(Some(header.record))
}

/// Breadth first, so shallow folders come first if the budget ends.
fn walk(folders: &[PathBuf]) -> Vec<Doc> {
    use std::os::windows::fs::MetadataExt as _;
    let deadline = Instant::now() + WALK_BUDGET;
    let mut queue: std::collections::VecDeque<PathBuf> = folders.iter().cloned().collect();
    let mut docs = Vec::new();
    while let Some(dir) = queue.pop_front() {
        if Instant::now() >= deadline || docs.len() >= MAX_DOCS {
            break;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            let attrs = meta.file_attributes();
            if attrs & (ATTR_HIDDEN | ATTR_SYSTEM | ATTR_REPARSE) != 0 {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if meta.is_dir() {
                if !name.starts_with('.') && !SKIP_DIRS.contains(&name.to_lowercase().as_str()) {
                    queue.push_back(entry.path());
                }
            } else if is_document(&name)
                && attrs & (ATTR_OFFLINE | ATTR_RECALL_ON_OPEN | ATTR_RECALL_ON_DATA_ACCESS) == 0
                && meta.len() > 0
                && meta.len() <= size_cap(&name)
            {
                docs.push(Doc {
                    path: entry.path(),
                    size: meta.len(),
                    modified: meta.last_write_time(),
                });
            }
        }
    }
    docs
}

fn extension(name: &str) -> Option<String> {
    name.rsplit_once('.').map(|(_, e)| e.to_lowercase())
}

fn is_document(name: &str) -> bool {
    extension(name).is_some_and(|e| DOC_EXTENSIONS.contains(&e.as_str()))
}

fn size_cap(name: &str) -> u64 {
    match extension(name).as_deref() {
        Some("docx" | "xlsx" | "pptx" | "pdf") => MAX_DOCUMENT_FILE,
        _ => MAX_CONTENT_FILE,
    }
}

/// The text of a document (raw, at most [`MAX_CHARS`]); `None` when it can't be read (retried by
/// the next pass).
fn extract(path: &Path, cancel: &AtomicBool) -> Option<String> {
    let name = path.file_name()?.to_string_lossy().into_owned();
    let deadline = Instant::now() + DOC_TIME;
    let mut stop = || cancel.load(Ordering::Relaxed) || Instant::now() >= deadline;
    let mut text = String::new();
    let mut collect = |line: &str| -> Option<()> {
        text.push_str(line);
        text.push('\n');
        (text.len() > MAX_CHARS * 4).then_some(())
    };
    // Parsers of untrusted files: a panic costs that file.
    let read = std::panic::catch_unwind(AssertUnwindSafe(|| {
        if let Some(kind) = arke_core::office::office_kind(&name) {
            let file = File::open(path).ok()?;
            arke_core::office::search_text::<()>(file, kind, &mut stop, &mut collect).ok()?;
            Some(())
        } else if extension(&name).as_deref() == Some("pdf") {
            let file = File::open(path).ok()?;
            arke_core::pdf_text::search_text::<()>(file, &mut stop, &mut collect);
            Some(())
        } else {
            let line = read_text(path)?;
            collect(&line);
            Some(())
        }
    }))
    .ok()
    .flatten();
    read?;
    Some(text.chars().take(MAX_CHARS).collect())
}

/// Plain text: UTF-8 or UTF-16 with a byte order mark, the first few hundred KB.
fn read_text(path: &Path) -> Option<String> {
    let mut bytes = Vec::new();
    File::open(path)
        .ok()?
        .take(MAX_CHARS as u64 * 4)
        .read_to_end(&mut bytes)
        .ok()?;
    if let [0xFF, 0xFE, rest @ ..] = bytes.as_slice() {
        let units: Vec<u16> = rest.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        return Some(String::from_utf16_lossy(&units));
    }
    if let [0xFE, 0xFF, rest @ ..] = bytes.as_slice() {
        let units: Vec<u16> = rest.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
        return Some(String::from_utf16_lossy(&units));
    }
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF][..]).unwrap_or(&bytes);
    Some(String::from_utf8_lossy(bytes).into_owned())
}

/// Folded text kept in memory at most this big (bytes); a bigger index is streamed per search.
const MEM_CAP: u64 = 192 << 20;

/// The index file mapped into memory, with where each document's folded text is in it. Mapped,
/// not copied: the pages belong to the file, so Windows drops them under memory pressure and
/// reads them again when searched, and they are not Arke's private memory (a 122 MB index held
/// about 60 MB of it). The original (accented) text is read only for the few hits shown.
struct Mem {
    stamp: (std::time::SystemTime, u64),
    file: memmap2::Mmap,
    docs: Vec<MemDoc>,
    /// Read to the end: a damaged file is written again by the next pass.
    whole: bool,
}

struct MemDoc {
    path: String,
    /// Where the folded text is in the file (checked to be UTF-8 when the file was mapped).
    modified: u64,
    size: u64,
    start: usize,
    end: usize,
    /// Where the original text starts in the file, and its length.
    orig_pos: u64,
    orig_len: usize,
}

static MEM: Mutex<Option<std::sync::Arc<Mem>>> = Mutex::new(None);
static LOADING: AtomicBool = AtomicBool::new(false);

/// The current file's time and length (see [`current_file`]).
fn stamp_of(path: &Path) -> Option<(std::time::SystemTime, u64)> {
    let meta = std::fs::metadata(current_file(path)).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

/// The in-memory copy when it matches the file on disk; otherwise starts loading it in the
/// background and answers `None` (the caller streams the file this once).
fn current_mem(path: &Path) -> Option<std::sync::Arc<Mem>> {
    let stamp = stamp_of(path)?;
    if stamp.1 > MEM_CAP {
        return None;
    }
    if let Some(mem) = MEM.lock().as_ref().filter(|m| m.stamp == stamp) {
        return Some(std::sync::Arc::clone(mem));
    }
    if !LOADING.swap(true, Ordering::AcqRel) {
        crate::platform::spawn_thread("launcher-content-load", || {
            let _ = crate::platform::sys::set_thread_background_priority();
            preload();
        });
    }
    None
}

/// Heap bytes the copy in memory holds, the mapped file not counted (the memory report).
pub(crate) fn memory_bytes() -> usize {
    MEM.lock().as_ref().map_or(0, |m| {
        m.docs.capacity() * size_of::<MemDoc>()
            + m.docs.iter().map(|d| d.path.capacity()).sum::<usize>()
    })
}

/// One reader of the file at a time: whoever waits finds the copy already there.
static READING: Mutex<()> = Mutex::new(());

/// Reads the index file into memory, unless the copy there is of this very file (blocking: a
/// background thread). Called at startup, before and after each pass, and when a search finds the
/// copy stale. Nothing with the source off.
pub(crate) fn preload() {
    let _one = READING.lock();
    LOADING.store(true, Ordering::Release);
    if let Some(path) = index_path().filter(|_| ON.load(Ordering::Acquire)) {
        let stamp = stamp_of(&path);
        let current = stamp.is_some() && MEM.lock().as_ref().map(|m| m.stamp) == stamp;
        if !current {
            let loaded = load_mem(&path).map(std::sync::Arc::new);
            let mut mem = MEM.lock();
            // Turned off while it was read.
            *mem = loaded.filter(|_| ON.load(Ordering::Acquire));
        }
    }
    LOADING.store(false, Ordering::Release);
}

fn load_mem(path: &Path) -> Option<Mem> {
    let file = File::open(current_file(path)).ok()?;
    let meta = file.metadata().ok()?;
    if meta.len() > MEM_CAP {
        return None;
    }
    let stamp = (meta.modified().ok()?, meta.len());
    // SAFETY: read-only mapping of a file only Arke writes, and never in place: a pass writes a
    // new file and renames it to the index's other name (see `rebuild_at`), so these bytes don't
    // change while mapped. The ranges and encoding are checked below, once.
    let map = unsafe { memmap2::Mmap::map(&file) }.ok()?;
    let (docs, whole) = parse_mem(&map)?;
    Some(Mem {
        stamp,
        file: map,
        docs,
        whole,
    })
}

/// The documents in the index file `bytes`, with whether it is whole (a damaged file is written
/// again by the next pass). A document whose folded text isn't UTF-8 is left out.
fn parse_mem(bytes: &[u8]) -> Option<(Vec<MemDoc>, bool)> {
    let mut input = io::Cursor::new(bytes);
    let mut magic = [0u8; MAGIC.len()];
    input.read_exact(&mut magic).ok()?;
    if magic != *MAGIC {
        return None;
    }
    let len = bytes.len() as u64;
    let mut docs = Vec::new();
    let mut whole = false;
    loop {
        let header = match read_header(&mut input) {
            Ok(Some(header)) => header,
            Ok(None) => {
                whole = true;
                break;
            }
            Err(_) => break,
        };
        let start = input.position();
        let Some(end) = start.checked_add(header.body_len as u64).filter(|&e| e <= len) else {
            break;
        };
        input.set_position(end);
        let Ok(orig_len) = read_len(&mut input) else {
            break;
        };
        let orig_pos = input.position();
        if orig_pos.checked_add(orig_len as u64).is_none_or(|e| e > len) {
            break;
        }
        input.set_position(orig_pos + orig_len as u64);
        let (start, end) = (start as usize, end as usize);
        if std::str::from_utf8(&bytes[start..end]).is_err() {
            continue;
        }
        docs.push(MemDoc {
            path: header.record.path,
            modified: header.record.modified,
            size: header.record.size,
            start,
            end,
            orig_pos,
            orig_len,
        });
    }
    docs.shrink_to_fit();
    Some((docs, whole))
}

impl Mem {
    /// The folded text of `doc`, one of this file's documents.
    fn text(&self, doc: &MemDoc) -> &str {
        let bytes = &self.file[doc.start..doc.end];
        debug_assert!(std::str::from_utf8(bytes).is_ok());
        // SAFETY: `parse_mem` kept only documents whose range is inside the file and UTF-8, and
        // the mapped bytes don't change (see `load_mem`).
        unsafe { std::str::from_utf8_unchecked(bytes) }
    }
}

/// The original text of one document (the mapped file holds it).
fn read_original(mem: &Mem, doc: &MemDoc) -> String {
    let at = doc.orig_pos as usize;
    String::from_utf8_lossy(&mem.file[at..at + doc.orig_len]).into_owned()
}

/// [`search`] over the in-memory copy: no disk but the few snippets.
fn search_mem(mem: &Mem, words: &[String], limit: usize, cancel: &AtomicBool) -> Vec<ContentHit> {
    let phrase = words.join(" ");
    let (mut phrased, mut scattered): (Vec<(&MemDoc, usize)>, Vec<(&MemDoc, usize)>) =
        (Vec::new(), Vec::new());
    for doc in &mem.docs {
        if phrased.len() >= limit || cancel.load(Ordering::Relaxed) {
            break;
        }
        let text = mem.text(doc);
        if !words.iter().all(|w| text.contains(w.as_str())) {
            continue;
        }
        let phrase_hit = text.contains(&phrase);
        if !phrase_hit && scattered.len() >= limit {
            continue;
        }
        let at = text.find(words[0].as_str()).unwrap_or(0);
        if phrase_hit {
            phrased.push((doc, at));
        } else {
            scattered.push((doc, at));
        }
    }
    phrased.extend(scattered);
    phrased.truncate(limit);
    phrased
        .into_iter()
        .map(|(doc, at)| {
            let folded = mem.text(doc);
            let folded_pos = folded[..at].chars().count();
            let snippet = snippet(&read_original(mem, doc), folded_pos);
            ContentHit {
                path: PathBuf::from(&doc.path),
                size: doc.size,
                snippet,
            }
        })
        .collect()
}

/// Documents whose text holds every word of `query` (accents ignored, each word as a prefix or
/// anywhere inside a word), those with the whole phrase first, at most `limit`. Blocks on the
/// file: background threads only. Empty while there is no index yet.
pub(crate) fn search(query: &str, limit: usize, cancel: &AtomicBool) -> Vec<ContentHit> {
    let words = words(query);
    if words.is_empty() || limit == 0 {
        return Vec::new();
    }
    let Some(path) = index_path() else {
        return Vec::new();
    };
    // Normal case: the index is in memory, a search never touches the disk.
    if let Some(mem) = current_mem(&path) {
        return search_mem(&mem, &words, limit, cancel);
    }
    // Not loaded yet (or too big for memory): stream the file.
    let Ok(file) = File::open(current_file(&path)) else {
        return Vec::new();
    };
    let mut input = BufReader::with_capacity(1 << 20, file);
    let mut magic = [0u8; MAGIC.len()];
    if input.read_exact(&mut magic).is_err() || magic != *MAGIC {
        return Vec::new();
    }
    let phrase = words.join(" ");
    let (mut phrased, mut scattered) = (Vec::new(), Vec::new());
    let mut body = Vec::new();
    while !cancel.load(Ordering::Relaxed) && phrased.len() < limit {
        let Ok(Some(header)) = read_header(&mut input) else {
            break;
        };
        body.resize(header.body_len, 0);
        if input.read_exact(&mut body).is_err() {
            break;
        }
        let Ok(orig_len) = read_len(&mut input) else {
            break;
        };
        let text = std::str::from_utf8(&body).unwrap_or("");
        let matches = words.iter().all(|w| text.contains(w.as_str()));
        let phrase_hit = matches && text.contains(&phrase);
        if !(matches && (phrase_hit || scattered.len() < limit)) {
            // The original text is skipped without being read.
            if input.seek_relative(orig_len as i64).is_err() {
                break;
            }
            continue;
        }
        let at = text.find(words[0].as_str()).unwrap_or(0);
        let folded_pos = text[..at].chars().count();
        let mut orig = vec![0u8; orig_len];
        if input.read_exact(&mut orig).is_err() {
            break;
        }
        let hit = ContentHit {
            path: PathBuf::from(header.record.path),
            size: header.record.size,
            snippet: snippet(&String::from_utf8_lossy(&orig), folded_pos),
        };
        if phrase_hit {
            phrased.push(hit);
        } else {
            scattered.push(hit);
        }
    }
    phrased.extend(scattered);
    phrased.truncate(limit);
    phrased
}

/// About 80 characters of the ORIGINAL text (accents kept) around the match, which starts at
/// character `folded_pos` of the folded text: folding is per character ([`fold_len`]), so the
/// position maps back exactly.
fn snippet(orig: &str, folded_pos: usize) -> String {
    let chars: Vec<char> = orig.chars().collect();
    let mut seen = 0;
    let mut centre = chars.len();
    for (i, &c) in chars.iter().enumerate() {
        if seen >= folded_pos {
            centre = i;
            break;
        }
        seen += fold_len(c);
    }
    let (start, end) = (centre.saturating_sub(30), (centre + 50).min(chars.len()));
    let mut out: String = chars[start..end].iter().collect();
    if start > 0 {
        out.insert(0, '…');
    }
    if end < chars.len() {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_round_trip() {
        let mut bytes = Vec::new();
        write_record(&mut bytes, r"C:\a\b.txt", 7, 9, b"hop dong", "hợp đồng".as_bytes()).unwrap();
        let (mut body, mut orig) = (Vec::new(), Vec::new());
        let rec = read_record(&mut bytes.as_slice(), &mut body, &mut orig)
            .unwrap()
            .unwrap();
        assert_eq!((rec.path.as_str(), rec.modified, rec.size), (r"C:\a\b.txt", 7, 9));
        assert_eq!(body, b"hop dong");
        assert_eq!(orig, "hợp đồng".as_bytes());
    }

    #[test]
    fn the_end_of_the_file_is_not_a_record() {
        let (mut body, mut orig) = (Vec::new(), Vec::new());
        assert!(
            read_record(&mut [].as_slice(), &mut body, &mut orig)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn a_snippet_keeps_the_accents() {
        let orig = format!("{} hợp đồng {}", "á".repeat(100), "b".repeat(100));
        let folded = fold(&orig);
        let pos = folded.find("hop").unwrap();
        let s = snippet(&orig, folded[..pos].chars().count());
        assert!(s.starts_with('…') && s.ends_with('…') && s.contains("hợp đồng"));
    }

    #[test]
    fn memory_search_matches_without_accents_and_is_fast() {
        let dir = std::env::temp_dir().join(format!("arke-content-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("index.bin");
        let mut bytes = MAGIC.to_vec();
        for i in 0..20_000 {
            let orig = format!("tài liệu số {i} hợp đồng thuê nhà và nhiều chữ khác nữa để dài ra một chút");
            write_record(&mut bytes, &format!(r"C:\d\{i}.txt"), 1, 2, fold(&orig).as_bytes(), orig.as_bytes()).unwrap();
        }
        std::fs::write(&file, &bytes).unwrap();
        let mem = load_mem(&file).unwrap();
        assert_eq!(mem.docs.len(), 20_000);
        let never = AtomicBool::new(false);
        let started = Instant::now();
        let hits = search_mem(&mem, &words("hop dong 19999"), 8, &never);
        let took = started.elapsed();
        assert_eq!(hits.len(), 1);
        assert!(hits[0].snippet.contains("hợp đồng") || hits[0].snippet.contains("hop dong"));
        eprintln!("content search over 20000 docs: {took:?}");
        // a cancelled search stops at once
        let stop = AtomicBool::new(true);
        assert!(search_mem(&mem, &words("hop dong"), 8, &stop).is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn mapping_finds_every_document_and_knows_a_cut_file() {
        let orig = "hợp đồng thuê nhà ".repeat(500);
        let folded = fold(&orig);
        let mut bytes = MAGIC.to_vec();
        for i in 0..400 {
            let path = format!(r"C:\d\{i}.txt");
            write_record(&mut bytes, &path, 1, 2, folded.as_bytes(), orig.as_bytes()).unwrap();
        }
        // Folded text that isn't UTF-8: left out, the rest still whole.
        write_record(&mut bytes, r"C:\d\bad.txt", 1, 2, &[0xFF, 0xFE], b"x").unwrap();
        let (docs, whole) = parse_mem(&bytes).unwrap();
        assert_eq!(docs.len(), 400);
        assert!(whole);
        let last = &docs[399];
        let at = last.orig_pos as usize;
        assert_eq!(&bytes[at..at + last.orig_len], orig.as_bytes());
        assert_eq!(&bytes[last.start..last.end], folded.as_bytes());

        // Cut off anywhere: known, so the next pass writes it again.
        let bad = 4 + r"C:\d\bad.txt".len() + 16 + 4 + 2 + 4 + 1;
        assert!(parse_mem(&bytes[..bytes.len() - bad]).unwrap().1);
        for cut in [1, bad + 1, bad + orig.len() + 2, bad + orig.len() + 4 + folded.len()] {
            let part = &bytes[..bytes.len() - cut];
            assert!(!parse_mem(part).unwrap().1, "{cut} bytes missing");
        }
        assert!(parse_mem(b"not an index").is_none());
    }

    /// The copy in memory maps the file, and Windows doesn't replace a mapped file: a pass writes
    /// the other one, which is then the index.
    #[test]
    fn a_pass_writes_the_file_not_mapped() {
        let dir = tempfile::tempdir().unwrap();
        let docs = dir.path().join("docs");
        std::fs::create_dir_all(&docs).unwrap();
        std::fs::write(docs.join("a.txt"), "hợp đồng thuê nhà").unwrap();
        let index = dir.path().join("content.bin");
        let folders = [docs.clone()];
        assert!(rebuild_at(&index, &folders, None).unwrap());
        let first = current_file(&index);
        let mem = load_mem(&index).unwrap();
        std::thread::sleep(Duration::from_millis(30));
        std::fs::write(docs.join("b.txt"), "hợp đồng lao động").unwrap();
        assert!(rebuild_at(&index, &folders, Some(&mem)).unwrap(), "written while mapped");
        assert_ne!(current_file(&index), first);
        // The mapped copy still reads the old file.
        assert_eq!(search_mem(&mem, &words("hop dong"), 9, &AtomicBool::new(false)).len(), 1);
        drop(mem);
        assert_eq!(names(&index, "hop dong"), ["a.txt", "b.txt"]);
        // And back to the first name, the old file going.
        std::thread::sleep(Duration::from_millis(30));
        std::fs::write(docs.join("c.txt"), "hợp đồng mới").unwrap();
        let mem = load_mem(&index).unwrap();
        assert!(rebuild_at(&index, &folders, Some(&mem)).unwrap());
        drop(mem);
        assert_eq!(current_file(&index), first);
        assert_eq!(names(&index, "hop dong"), ["a.txt", "b.txt", "c.txt"]);
    }

    /// One pass over `folders`: whether it wrote the index at `path`.
    fn pass(path: &Path, folders: &[PathBuf], in_memory: bool) -> bool {
        let mem = load_mem(path).filter(|_| in_memory);
        rebuild_at(path, folders, mem.as_ref()).unwrap()
    }

    fn names(path: &Path, query: &str) -> Vec<String> {
        let mem = load_mem(path).unwrap();
        let mut found: Vec<String> = search_mem(&mem, &words(query), 50, &AtomicBool::new(false))
            .iter()
            .map(|h| h.path.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        found.sort();
        found
    }

    /// A pass writes the file only when a document is new, changed or gone, with the copy in
    /// memory or (an index too big for it) without.
    #[test]
    fn a_pass_with_nothing_new_writes_nothing() {
        for in_memory in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let docs = dir.path().join("docs");
            let sub = docs.join("sub");
            std::fs::create_dir_all(&sub).unwrap();
            std::fs::write(docs.join("a.txt"), "hợp đồng thuê nhà").unwrap();
            std::fs::write(sub.join("b.md"), "hợp đồng lao động").unwrap();
            // Listed twice (one folder inside the other), kept once.
            let folders = [docs.clone(), sub.clone()];
            let index = dir.path().join("index").join("content.bin");
            assert!(pass(&index, &folders, in_memory), "the first pass writes it");
            assert_eq!(names(&index, "hop dong"), ["a.txt", "b.md"]);

            let written = stamp_of(&index);
            std::thread::sleep(Duration::from_millis(30));
            assert!(!pass(&index, &folders, in_memory), "nothing changed");
            // A document that can't be read is no reason to write either.
            std::fs::write(docs.join("broken.docx"), "not a zip").unwrap();
            assert!(!pass(&index, &folders, in_memory), "nothing to add");
            assert_eq!(stamp_of(&index), written, "the file was not touched");
            assert!(!index.with_extension("tmp").exists());

            std::fs::write(docs.join("c.txt"), "hợp đồng mới").unwrap();
            assert!(pass(&index, &folders, in_memory), "a new document");
            assert_eq!(names(&index, "hop dong"), ["a.txt", "b.md", "c.txt"]);

            std::fs::write(docs.join("a.txt"), "hoá đơn tiền điện").unwrap();
            assert!(pass(&index, &folders, in_memory), "a changed document");
            assert_eq!(names(&index, "hop dong"), ["b.md", "c.txt"]);
            assert_eq!(names(&index, "hoa don"), ["a.txt"]);

            std::fs::remove_file(sub.join("b.md")).unwrap();
            assert!(pass(&index, &folders, in_memory), "a document gone");
            assert_eq!(names(&index, "hop dong"), ["c.txt"]);
            assert!(!pass(&index, &folders, in_memory));

            // Damaged: written again, whole.
            let current = current_file(&index);
            let bytes = std::fs::read(&current).unwrap();
            std::fs::write(&current, &bytes[..bytes.len() - 3]).unwrap();
            assert!(pass(&index, &folders, in_memory), "a damaged file");
            assert_eq!(names(&index, "hoa don"), ["a.txt"]);
            assert_eq!(names(&index, "hop dong"), ["c.txt"]);
        }
    }

    #[test]
    fn only_documents_are_indexed() {
        assert!(is_document("Report.PDF"));
        assert!(is_document("notes.md"));
        assert!(!is_document("main.rs"));
    }
}
