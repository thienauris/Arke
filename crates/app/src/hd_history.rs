//! What HyperDownload has finished: the data behind the "Finished" list (`hd_finished.rs`).
//!
//! HyperDownload keeps no history of its own: the app takes each `complete` result off
//! `aria2.tellStopped`, writes it to `<local data>\hyperdownload-history.json` (newest first, at
//! most [`MAX`] entries) and then drops the result with `aria2.removeDownloadResult`
//! ([`absorb`]). While Arke has no list yet, the one rustyfiles kept (same format) is read.
//!
//! Adapted from rustyfiles' `hd_history.rs` (MIT, see `THIRD_PARTY_NOTICES.md`).
//!
//! Everything here reads or writes files: background threads only.

#![allow(
    dead_code,
    reason = "parts are called once the HyperDownload page and client are joined"
)]

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::hyperdownload::{Job, Status};

/// The most entries kept.
const MAX: usize = 500;

const FILE: &str = "hyperdownload-history.json";

/// One finished download.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Entry {
    /// What the row shows: the file's name, or a torrent's name.
    pub(crate) name: String,
    /// The file, or a torrent's folder (or its single file).
    pub(crate) path: PathBuf,
    /// Its size in bytes when it finished.
    pub(crate) size: u64,
    /// Where it came from: the link, or the `.torrent` file.
    #[serde(default)]
    pub(crate) source: String,
    #[serde(default)]
    pub(crate) torrent: bool,
    /// When it finished (milliseconds since 1970, UTC).
    pub(crate) finished_ms: i64,
}

fn file() -> Option<PathBuf> {
    arke_platform::paths::local_dir().map(|dir| dir.join(FILE))
}

/// The list rustyfiles kept on this PC.
fn rustyfiles_file() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|dir| PathBuf::from(dir).join("rustyfiles").join(FILE))
}

fn read(path: &Path) -> Option<Vec<Entry>> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// The entries, newest first.
pub(crate) fn load() -> Vec<Entry> {
    match file() {
        Some(own) if own.exists() => read(&own).unwrap_or_default(),
        _ => rustyfiles_file()
            .and_then(|path| read(&path))
            .unwrap_or_default(),
    }
}

fn save(list: &[Entry]) -> bool {
    let Some(path) = file() else { return false };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = path.with_extension("json.tmp");
    serde_json::to_vec_pretty(list)
        .ok()
        .is_some_and(|bytes| std::fs::write(&tmp, bytes).is_ok())
        && std::fs::rename(&tmp, &path).is_ok()
}

/// `list` with `entry` put first: an older entry for the same file goes, and the list keeps at
/// most [`MAX`].
fn with_entry(mut list: Vec<Entry>, entry: Entry) -> Vec<Entry> {
    list.retain(|old| old.path != entry.path);
    list.insert(0, entry);
    list.truncate(MAX);
    list
}

/// Takes one file off the list (the file itself stays).
pub(crate) fn forget(path: &Path) {
    let mut list = load();
    list.retain(|entry| entry.path != path);
    save(&list);
}

/// Empties the list (the files stay).
pub(crate) fn clear() {
    save(&[]);
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| i64::try_from(since.as_millis()).unwrap_or(i64::MAX))
}

/// The entry for one download of `aria2.tellStopped`; `None` unless it is complete and says
/// where the file is.
fn entry_of(job: &Job, finished_ms: i64) -> Option<Entry> {
    if job.status != Status::Complete {
        return None;
    }
    // HyperDownload's torrent ids start with 7470. A torrent's file paths are relative: its place
    // is its name inside `dir`.
    let torrent = job.gid.starts_with("7470");
    let path = if torrent {
        job.dir.join(&job.name)
    } else {
        job.path.clone()?
    };
    let name = path.file_name()?.to_string_lossy().into_owned();
    Some(Entry {
        name,
        size: job.total.max(job.done),
        source: job.url.clone(),
        path,
        torrent,
        finished_ms,
    })
}

/// Records the complete downloads among `stopped` and returns their gids, for the caller to pass
/// to `aria2.removeDownloadResult`. Nothing is returned when the list could not be written, so no
/// result is lost.
pub(crate) fn absorb(stopped: &[Job]) -> Vec<String> {
    let now = now_ms();
    let mut list = load();
    let mut gids = Vec::new();
    let mut changed = false;
    for job in stopped {
        let Some(entry) = entry_of(job, now) else {
            continue;
        };
        gids.push(job.gid.clone());
        // A torrent's result can stay with HyperDownload: listed once, it keeps its time.
        if !(entry.torrent && list.iter().any(|old| old.path == entry.path)) {
            list = with_entry(list, entry);
            changed = true;
        }
    }
    if !changed || save(&list) {
        gids
    } else {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(path: &str, at: i64) -> Entry {
        Entry {
            name: path.into(),
            path: PathBuf::from(path),
            size: 1,
            source: String::new(),
            torrent: false,
            finished_ms: at,
        }
    }

    #[test]
    fn the_newest_comes_first_and_a_file_is_listed_once() {
        let list = with_entry(with_entry(Vec::new(), entry("a", 1)), entry("b", 2));
        let list = with_entry(list, entry("a", 3));
        let order: Vec<_> = list.iter().map(|e| (e.name.as_str(), e.finished_ms)).collect();
        assert_eq!(order, [("a", 3), ("b", 2)]);
    }

    #[test]
    fn only_a_complete_download_becomes_an_entry() {
        let mut job = Job {
            gid: "0000000000000001".into(),
            status: Status::Complete,
            total: 10,
            path: Some(PathBuf::from("downloads/video.mp4")),
            url: "https://e/v".into(),
            ..Job::default()
        };
        let found = entry_of(&job, 5).unwrap();
        assert_eq!(found.name, "video.mp4");
        assert_eq!(found.size, 10);
        assert_eq!(found.source, "https://e/v");
        job.status = Status::Error;
        assert_eq!(entry_of(&job, 5), None);
    }
}
