//! File and folder search for the launcher palette: ported from Tinycast's `filesearch.go` and
//! `contentindex.go` (owner's own project), rebuilt on Arke's own machinery instead of a second
//! file index.
//!
//! - Names come from the index Arke already keeps for "This PC" search
//!   ([`global_search::search_published`], the call the integration API answers from), so there is
//!   no scanner of our own. The index matches letters as typed, so for accent-blind matching
//!   ("hop dong" finds "Hợp đồng", as Tinycast's `norm_` did) the query is also asked as its
//!   consonants ([`fold::skeleton`], a letters-in-order search) and every candidate is kept or
//!   dropped by comparing [`fold`]ed names, then ranked like Tinycast's `fileScore`. `scope`
//!   narrows hits to the configured folders (`FileSearchFolders`); empty means the whole index.
//! - The index exists only when Arke's "This PC" search is on: [`ensure_index`] turns it on, and
//!   [`not_ready_text`] tells the palette what to show while it is off or still being built.
//! - Content search ([`content_index`]) is Tinycast's: a stored, accent-folded index of the
//!   documents in the content folders, updated in the background; asked only from 3 characters,
//!   after the name hits, leaving out files already found by name (group "Nội dung").
//! - Enter opens ([`open`]); the secondary key is "Show in folder" ([`show_in_folder`]): a tab on
//!   the folder with the file selected, inside Arke.
//!
//! Search functions block and never touch GPUI: call them from a background thread.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, OnceLock};

use gpui::App;

use super::content_index;
use super::fold::{fold, skeleton, words};
use super::{Icon, Item, Outcome, Provider};
use crate::explorer::Services;
use crate::global_search::{self, GlobalSearch, NotSearchable};
use crate::shell::{Shell, ShellError};

/// Names asked from the index before filtering, per wanted hit.
const OVERSAMPLE: usize = 8;
/// Names asked for the consonants pass (the index's own ranking decides what comes back).
const SKELETON_ASK: usize = 600;
/// Content is asked only from this many characters: 1-2 match nearly every file.
const CONTENT_MIN_CHARS: usize = 3;
/// Content hits shown at most (Tinycast: 8).
const CONTENT_SHOWN: usize = 8;

/// One file or folder found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FileHit {
    pub(crate) path: PathBuf,
    pub(crate) is_dir: bool,
    /// `None` for a folder
    pub(crate) size: Option<u64>,
    /// The matching text, for a content hit (group "Nội dung")
    pub(crate) snippet: Option<String>,
}

impl FileHit {
    /// The row title: the file or folder name.
    pub(crate) fn name(&self) -> String {
        self.path
            .file_name()
            .map_or_else(|| self.path.to_string_lossy(), |n| n.to_string_lossy())
            .into_owned()
    }

    /// The row's second line: the folder it is in.
    pub(crate) fn location(&self) -> String {
        self.path
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default()
    }
}

/// Turns on Arke's "This PC" search when it is off (it builds the index names come from).
/// Returns whether it was off. Call it when the palette opens.
pub(crate) fn ensure_index(cx: &mut App) -> bool {
    let off = GlobalSearch::global(cx).is_none_or(|g| !g.read(cx).enabled());
    if off {
        GlobalSearch::enable(cx);
    }
    off
}

/// What the palette says in place of file results while the index can't answer.
pub(crate) const fn not_ready_text(why: NotSearchable) -> Option<&'static str> {
    match why {
        NotSearchable::Off => {
            Some("Đang bật tìm kiếm trên máy tính (This PC) để tìm file…")
        }
        NotSearchable::Building => {
            Some("Đang lập chỉ mục file của máy, kết quả sẽ có sau ít phút…")
        }
        NotSearchable::Cancelled => None,
    }
}

/// Files and folders matching `query` by NAME, accents ignored, best first, at most `limit`.
pub(crate) fn search_names(
    query: &str,
    scope: &[PathBuf],
    limit: usize,
    cancel: &AtomicBool,
) -> Result<Vec<FileHit>, NotSearchable> {
    let words = words(query);
    if words.is_empty() {
        return Ok(Vec::new());
    }
    let ask = if scope.is_empty() {
        limit
    } else {
        limit.saturating_mul(OVERSAMPLE)
    };
    // As typed first: when it is enough, the consonants pass is not needed.
    let mut hits = global_search::search_published(query, ask, cancel)?;
    if hits.len() < ask
        && let Some(skeleton) = skeleton(query)
    {
        hits.extend(global_search::search_published_similar(
            &skeleton,
            SKELETON_ASK,
            cancel,
        )?);
    }
    let mut seen = std::collections::HashSet::new();
    let mut scored: Vec<(u8, usize, FileHit)> = hits
        .into_iter()
        .filter(|h| in_scope(&h.path, scope) && seen.insert(h.path.clone()))
        .filter_map(|h| {
            let name = h.path.file_name()?.to_string_lossy().into_owned();
            let score = name_score(&fold(&name), &words)?;
            Some((
                score,
                name.chars().count(),
                FileHit {
                    is_dir: h.is_dir,
                    size: (!h.is_dir).then_some(h.size),
                    path: h.path,
                    snippet: None,
                },
            ))
        })
        .collect();
    // Prefix, then contains, then scattered words; shorter names first (Tinycast's order).
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    Ok(scored.into_iter().take(limit).map(|(_, _, h)| h).collect())
}

/// Tinycast's `fileScore`: `None` unless every word is in the folded `name`; 3 when the name
/// starts with the query (separators ignored), 2 when it holds it, 1 otherwise.
fn name_score(name: &str, words: &[String]) -> Option<u8> {
    if !words.iter().all(|w| name.contains(w.as_str())) {
        return None;
    }
    let compact = |s: &str| s.replace([' ', '-', '_', '.'], "");
    let (n, q) = (compact(name), compact(&words.join(" ")));
    Some(if n.starts_with(&q) {
        3
    } else if n.contains(&q) {
        2
    } else {
        1
    })
}

/// Name hits, then content hits for files the names didn't find (Tinycast's `fileItems`).
/// Content is searched only from [`CONTENT_MIN_CHARS`] characters.
pub(crate) fn search_all(
    query: &str,
    name_scope: &[PathBuf],
    limit: usize,
    cancel: &AtomicBool,
) -> Result<Vec<FileHit>, NotSearchable> {
    let mut hits = search_names(query, name_scope, limit, cancel)?;
    if query.trim().chars().count() >= CONTENT_MIN_CHARS {
        let seen: std::collections::HashSet<String> = hits
            .iter()
            .map(|h| h.path.to_string_lossy().to_lowercase())
            .collect();
        hits.extend(
            content_index::search(query, CONTENT_SHOWN, cancel)
                .into_iter()
                .filter(|c| !seen.contains(&c.path.to_string_lossy().to_lowercase()))
                .map(|c| FileHit {
                    path: c.path,
                    is_dir: false,
                    size: Some(c.size),
                    snippet: Some(c.snippet),
                }),
        );
    }
    Ok(hits)
}

/// Whether `path` is inside one of `scope` (empty is everything). Case-insensitive, as Windows
/// paths are.
fn in_scope(path: &Path, scope: &[PathBuf]) -> bool {
    if scope.is_empty() {
        return true;
    }
    let lower = |p: &Path| p.to_string_lossy().to_lowercase().replace('/', "\\");
    let path = lower(path);
    scope.iter().any(|root| {
        let root = lower(root);
        let root = root.trim_end_matches('\\');
        path == root
            || path
                .strip_prefix(root)
                .is_some_and(|rest| rest.starts_with('\\'))
    })
}

/// Enter: opens the file or folder (a folder opens in Arke).
pub(crate) fn open(shell: &dyn Shell, hit: &FileHit) -> Result<(), ShellError> {
    shell.open(&hit.path, None)
}

/// The secondary key, "Show in folder": a tab on the containing folder with the item selected,
/// in Arke (a window already showing the folder is brought forward instead). `false` when there
/// is no containing folder.
pub(crate) fn show_in_folder(cx: &mut App, services: &Services, hit: &FileHit) -> bool {
    let Some(folder) = hit.path.parent() else {
        return false;
    };
    crate::open_request::select_items(cx, services, folder, std::slice::from_ref(&hit.path))
}

/// Files shown for a query (Tinycast's `maxShownFiles`).
const SHOWN: usize = 15;

/// The folders searched when none are configured: the user folder and every fixed drive but the
/// Windows one (Tinycast's `defaultFolders`).
fn default_folders(shell: &dyn Shell) -> Vec<PathBuf> {
    let system = std::env::var_os("SystemRoot")
        .and_then(|r| PathBuf::from(r).ancestors().last().map(Path::to_path_buf));
    let mut list: Vec<PathBuf> = std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .into_iter()
        .collect();
    list.extend(
        global_search::local_drives(shell)
            .into_iter()
            .filter(|d| system.as_ref().is_none_or(|s| !same_path(d, s))),
    );
    list
}

fn same_path(a: &Path, b: &Path) -> bool {
    a.to_string_lossy()
        .trim_end_matches('\\')
        .eq_ignore_ascii_case(b.to_string_lossy().trim_end_matches('\\'))
}

/// The launcher's file source: names from Arke's index, then contents.
pub(crate) struct FileProvider {
    services: Services,
    /// The folders searched; found on a background thread at start (it asks the shell for the
    /// drives, which can stall on a dead network drive). Empty (= the whole index) until then.
    folders: Arc<OnceLock<Vec<PathBuf>>>,
}

impl FileProvider {
    pub(crate) fn new(services: Services) -> Self {
        Self {
            services,
            folders: Arc::new(OnceLock::new()),
        }
    }

    fn folders(&self) -> &[PathBuf] {
        self.folders.get().map_or(&[], Vec::as_slice)
    }
}

impl Provider for FileProvider {
    fn name(&self) -> &'static str {
        "Tệp"
    }

    fn on_start(&self) {
        let (folders, shell) = (Arc::clone(&self.folders), Arc::clone(&self.services.shell));
        crate::platform::spawn_thread("launcher-folders", move || {
            let list = folders.get_or_init(|| default_folders(shell.as_ref()));
            content_index::schedule_startup(list.clone());
        });
    }

    fn on_open(&self, cx: &mut App) {
        ensure_index(cx);
        content_index::refresh_if_stale(self.folders(), content_index::STALE_AFTER);
    }

    fn slow(&self) -> bool {
        true
    }

    fn search(&self, query: &str) -> Vec<Item> {
        static NEVER: AtomicBool = AtomicBool::new(false);
        self.search_cancel(query, &NEVER)
    }

    fn search_cancel(&self, query: &str, cancel: &AtomicBool) -> Vec<Item> {
        if query.trim().is_empty() {
            return Vec::new();
        }
        match search_all(query, self.folders(), SHOWN, cancel) {
            Ok(hits) => hits
                .iter()
                .enumerate()
                .map(|(i, hit)| item(hit, 1000 - i as i32))
                .collect(),
            Err(why) => not_ready_text(why)
                .map(|text| Item {
                    title: text.to_owned(),
                    ..Item::default()
                })
                .into_iter()
                .collect(),
        }
    }

    fn run(&self, item: &Item, _cx: &mut App) -> Outcome {
        if item.id.is_empty() {
            return Outcome::KeepOpen;
        }
        if let Err(error) = open(self.services.shell.as_ref(), &hit_of(item)) {
            log::warn!("launcher: could not open {}: {error}", item.id);
        }
        Outcome::Close
    }

    fn run_alt(&self, item: &Item, cx: &mut App) -> Outcome {
        if !item.id.is_empty() {
            show_in_folder(cx, &self.services, &hit_of(item));
        }
        Outcome::Close
    }
}

/// The row for a hit.
fn item(hit: &FileHit, score: i32) -> Item {
    let content = hit.snippet.is_some();
    Item {
        id: hit.path.to_string_lossy().into_owned(),
        title: hit.name(),
        subtitle: hit.snippet.clone().unwrap_or_else(|| hit.location()),
        icon: Icon::Glyph(if hit.is_dir { "\u{E8B7}" } else { "\u{E8A5}" }.to_owned()),
        group: if content { "Nội dung" } else { "Tệp" }.to_owned(),
        action: "Mở".to_owned(),
        alt_action: "Mở thư mục chứa".to_owned(),
        score: if content { score - 500 } else { score },
        ..Item::default()
    }
}

fn hit_of(item: &Item) -> FileHit {
    let path = PathBuf::from(&item.id);
    FileHit {
        is_dir: path.is_dir(),
        path,
        size: None,
        snippet: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_scope_is_everything() {
        assert!(in_scope(Path::new(r"C:\a\b.txt"), &[]));
    }

    #[test]
    fn scope_is_by_folder_and_ignores_case() {
        let scope = [PathBuf::from(r"C:\Users\Me\"), PathBuf::from(r"D:\")];
        assert!(in_scope(Path::new(r"c:\users\me\docs\a.txt"), &scope));
        assert!(in_scope(Path::new(r"D:\x"), &scope));
        assert!(in_scope(Path::new(r"C:\Users\Me"), &scope));
        assert!(!in_scope(Path::new(r"C:\Users\Meow\a.txt"), &scope));
        assert!(!in_scope(Path::new(r"E:\a.txt"), &scope));
    }

    #[test]
    fn names_match_without_accents() {
        let w = words("hop dong");
        assert_eq!(name_score(&fold("Hợp đồng thuê nhà.docx"), &w), Some(3));
        assert_eq!(name_score(&fold("Mẫu hợp đồng.docx"), &w), Some(2));
        assert_eq!(name_score(&fold("Đồng ý hợp tác.docx"), &w), Some(1));
        assert_eq!(name_score(&fold("Báo cáo.docx"), &w), None);
    }

    #[test]
    fn a_hit_names_its_file_and_folder() {
        let hit = FileHit {
            path: PathBuf::from(r"C:\docs\a.txt"),
            is_dir: false,
            size: Some(1),
            snippet: None,
        };
        assert_eq!(hit.name(), "a.txt");
        assert_eq!(hit.location(), r"C:\docs");
    }
}
