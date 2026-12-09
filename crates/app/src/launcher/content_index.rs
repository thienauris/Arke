//! File CONTENT search index, ported from Tinycast's `contentindex.go` (owner's own project).
//!
//! Like Tinycast: the text of the documents in the configured folders is stored on disk
//! (`%LOCALAPPDATA%\Arke\launcher-content.bin`), accent-folded ([`fold`]) so typing without accents
//! finds it, and kept up to date in the background: once 30 seconds after Arke starts
//! ([`schedule_startup`]) and when the palette opens if the last pass is older than 15 minutes
//! ([`refresh_if_stale`]). A pass runs on one low-priority thread, only reads files that are new or
//! changed (same modified time and size = copied from the old file), forgets files that are gone,
//! never opens cloud placeholders, and ends with an atomic rename. A search streams the file once
//! (the system cache keeps it warm), so typing never walks or reads the documents themselves.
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

/// Arke just started: one pass in 30 seconds, whatever the last one's age.
pub(crate) fn schedule_startup(folders: impl FnOnce() -> Vec<PathBuf> + Send + 'static) {
    crate::platform::spawn_thread("launcher-content-start", move || {
        // The stored index is read into memory first, so the first search is already fast.
        let _ = crate::platform::sys::set_thread_background_priority();
        preload();
        std::thread::sleep(STARTUP_DELAY);
        // Read after the wait: the settings may have changed meanwhile.
        refresh_if_stale(&folders(), Duration::ZERO);
    });
}

/// Starts a pass in the background unless one runs or the last ended less than `min_age` ago.
pub(crate) fn refresh_if_stale(folders: &[PathBuf], min_age: Duration) {
    if folders.is_empty() {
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

/// One pass: the index follows the folders.
fn rebuild(folders: &[PathBuf]) -> io::Result<()> {
    let Some(path) = index_path() else {
        return Ok(());
    };
    std::fs::create_dir_all(path.parent().unwrap_or(Path::new(".")))?;
    let docs = walk(folders);
    let mut pending: HashMap<String, usize> = docs
        .iter()
        .enumerate()
        .map(|(i, d)| (key(&d.path), i))
        .collect();
    let temp = path.with_extension("tmp");
    let mut out = BufWriter::new(File::create(&temp)?);
    out.write_all(MAGIC)?;
    // Unchanged documents are copied from the old file, the rest is read again below.
    if let Ok(file) = File::open(&path) {
        let mut old = BufReader::new(file);
        let mut magic = [0u8; MAGIC.len()];
        if old.read_exact(&mut magic).is_ok() && magic == *MAGIC {
            let (mut buf, mut orig) = (Vec::new(), Vec::new());
            while let Ok(Some(rec)) = read_record(&mut old, &mut buf, &mut orig) {
                let k = key(Path::new(&rec.path));
                let same = pending.get(&k).is_some_and(|&i| {
                    docs[i].modified == rec.modified && docs[i].size == rec.size
                });
                if same {
                    pending.remove(&k);
                    write_record(&mut out, &rec.path, rec.modified, rec.size, &buf, &orig)?;
                }
            }
        }
    }
    let never = AtomicBool::new(false);
    for doc in &docs {
        if !pending.contains_key(&key(&doc.path)) {
            continue;
        }
        if let Some(text) = extract(&doc.path, &never) {
            let orig = text.split_whitespace().collect::<Vec<_>>().join(" ");
            write_record(
                &mut out,
                &doc.path.to_string_lossy(),
                doc.modified,
                doc.size,
                fold(&orig).as_bytes(),
                orig.as_bytes(),
            )?;
        }
        std::thread::sleep(PAUSE);
    }
    out.flush()?;
    drop(out);
    // A search holding the old file open makes this fail: the next pass replaces it.
    if let Err(error) = std::fs::rename(&temp, &path) {
        let _ = std::fs::remove_file(&temp);
        return Err(error);
    }
    Ok(())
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

/// The index file read into memory: all folded texts in one string, ranges per document. The
/// original (accented) text stays on disk, read only for the few hits shown.
struct Mem {
    stamp: (std::time::SystemTime, u64),
    text: String,
    docs: Vec<MemDoc>,
}

struct MemDoc {
    path: String,
    size: u64,
    start: usize,
    end: usize,
    /// Where the original text starts in the file, and its length.
    orig_pos: u64,
    orig_len: usize,
}

static MEM: Mutex<Option<std::sync::Arc<Mem>>> = Mutex::new(None);
static LOADING: AtomicBool = AtomicBool::new(false);

fn stamp_of(path: &Path) -> Option<(std::time::SystemTime, u64)> {
    let meta = std::fs::metadata(path).ok()?;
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

/// Reads the index file into memory (blocking: a background thread). Called at startup, after
/// each pass, and when a search finds the copy stale.
pub(crate) fn preload() {
    LOADING.store(true, Ordering::Release);
    let loaded = index_path().and_then(|p| load_mem(&p));
    *MEM.lock() = loaded.map(std::sync::Arc::new);
    LOADING.store(false, Ordering::Release);
}

fn load_mem(path: &Path) -> Option<Mem> {
    use std::io::{Seek, SeekFrom};
    let file = File::open(path).ok()?;
    let meta = file.metadata().ok()?;
    if meta.len() > MEM_CAP {
        return None;
    }
    let stamp = (meta.modified().ok()?, meta.len());
    let mut input = BufReader::with_capacity(1 << 20, file);
    let mut magic = [0u8; MAGIC.len()];
    input.read_exact(&mut magic).ok()?;
    if magic != *MAGIC {
        return None;
    }
    let mut text = String::new();
    let mut docs = Vec::new();
    let mut body = Vec::new();
    while let Ok(Some(header)) = read_header(&mut input) {
        body.resize(header.body_len, 0);
        if input.read_exact(&mut body).is_err() {
            break;
        }
        let Ok(orig_len) = read_len(&mut input) else {
            break;
        };
        let Ok(orig_pos) = input.stream_position() else {
            break;
        };
        if input.seek(SeekFrom::Current(orig_len as i64)).is_err() {
            break;
        }
        let start = text.len();
        text.push_str(&String::from_utf8_lossy(&body));
        docs.push(MemDoc {
            path: header.record.path,
            size: header.record.size,
            start,
            end: text.len(),
            orig_pos,
            orig_len,
        });
    }
    Some(Mem { stamp, text, docs })
}

/// The original text of one document, when the file is still the one `mem` was read from.
fn read_original(path: &Path, mem: &Mem, doc: &MemDoc) -> Option<String> {
    use std::io::{Seek, SeekFrom};
    if stamp_of(path)? != mem.stamp {
        return None;
    }
    let mut file = File::open(path).ok()?;
    file.seek(SeekFrom::Start(doc.orig_pos)).ok()?;
    let mut orig = vec![0u8; doc.orig_len];
    file.read_exact(&mut orig).ok()?;
    Some(String::from_utf8_lossy(&orig).into_owned())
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
        let text = &mem.text[doc.start..doc.end];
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
    let path = index_path();
    phrased
        .into_iter()
        .map(|(doc, at)| {
            let folded = &mem.text[doc.start..doc.end];
            let folded_pos = folded[..at].chars().count();
            let snippet = path
                .as_deref()
                .and_then(|p| read_original(p, mem, doc))
                .map_or_else(|| snippet(folded, folded_pos), |orig| snippet(&orig, folded_pos));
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
    let Ok(file) = File::open(path) else {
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
    fn only_documents_are_indexed() {
        assert!(is_document("Report.PDF"));
        assert!(is_document("notes.md"));
        assert!(!is_document("main.rs"));
    }
}
