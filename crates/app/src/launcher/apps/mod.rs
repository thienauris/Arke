//! Apps provider: Start Menu / Store apps found by name (ported from Tinycast `native.go`
//! `scanApps`, `palette.go` `setApps`/`search`/`rescanIfStale`; owner's own project).
//!
//! The catalog is scanned in the background (and again when older than [`STALE_AFTER`]),
//! icons are loaded afterwards, and a query only filters memory.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;

use gpui::App;

use super::{Icon, Item, Outcome, Provider};
use super::text::{SCATTERED_MAX, is_uninstall_shortcut, match_item, norm, rune_len};
use arke_launcher_tools::Usage;

#[cfg(windows)]
mod scan_windows;

/// RGBA (straight alpha) icon, before it is written as a PNG.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct IconImage {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) rgba: Vec<u8>,
}

impl IconImage {
    /// Writes the icon as a PNG (what the palette draws).
    fn save_png(&self, path: &std::path::Path) -> bool {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        image::RgbaImage::from_raw(self.width, self.height, self.rgba.clone())
            .is_some_and(|img| img.save_with_format(path, image::ImageFormat::Png).is_ok())
    }
}

/// `%LOCALAPPDATA%\Arke\launcher\icons`.
fn default_icon_dir() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")?;
    Some(PathBuf::from(base).join("Arke").join("launcher").join("icons"))
}

/// File name of the PNG of an app id (the id may be a path or contain `!`).
fn icon_file_name(id: &str) -> String {
    use sha2::{Digest, Sha256};
    let h = Sha256::digest(id.as_bytes());
    let mut s: String = h.iter().take(12).map(|b| format!("{b:02x}")).collect();
    s.push_str(".png");
    s
}

/// Rescan when the catalog is older than this (Tinycast: 10 minutes).
pub(crate) const STALE_AFTER: Duration = Duration::from_secs(10 * 60);
/// Rows returned for a query.
const MAX_ROWS: usize = 50;
/// Rows of the empty query ("Frequent").
const TOP_ROWS: usize = 8;
const KIND: &str = "App";

/// One scanned app: display name and what opens it (AppUserModelID, or a `.lnk` path).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AppEntry {
    pub(crate) name: String,
    pub(crate) id: String,
}

/// An app in the catalog.
#[derive(Debug, Clone)]
pub(crate) struct AppItem {
    pub(crate) title: String,
    pub(crate) id: String,
    /// `norm`ed title.
    pub(crate) key: String,
    pub(crate) icon: Option<PathBuf>,
}

/// Scan result → catalog: drops uninstall shortcuts, URLs and same-name duplicates (first wins),
/// keeps icons already loaded for the same id.
pub(crate) fn build_catalog(list: Vec<AppEntry>, old: &[AppItem]) -> Vec<AppItem> {
    let icons: HashMap<&str, &PathBuf> = old
        .iter()
        .filter_map(|a| a.icon.as_ref().map(|i| (a.id.as_str(), i)))
        .collect();
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for e in list {
        if e.name.trim().is_empty()
            || is_uninstall_shortcut(&e.name)
            || e.id.starts_with("http")
            || !seen.insert(e.name.clone())
        {
            continue;
        }
        let icon = icons.get(e.id.as_str()).map(|p| (*p).clone());
        out.push(AppItem {
            key: norm(&e.name),
            title: e.name,
            id: e.id,
            icon,
        });
    }
    out
}

/// A match in the catalog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Ranked {
    pub(crate) index: usize,
    /// Score with the usage bonus.
    pub(crate) score: i32,
    /// Only a scattered match.
    pub(crate) weak: bool,
}

/// Ranking of `search` in Tinycast: strong matches before weak ones, then by score (with the
/// usage bonus), then shorter title; at most 50; scattered matches are dropped when anything
/// matches for real (they only help with typos). Empty query → most used apps.
pub(crate) fn rank(raw: &str, apps: &[AppItem], usage: &Usage) -> Vec<Ranked> {
    let q = norm(raw.trim());
    if q.is_empty() {
        let mut used: Vec<(u32, usize)> = apps
            .iter()
            .enumerate()
            .filter_map(|(i, a)| Some((usage.count(&a.title)?, i)))
            .collect();
        used.sort_by(|a, b| b.0.cmp(&a.0));
        used.truncate(TOP_ROWS);
        return used
            .into_iter()
            .map(|(_, index)| Ranked { index, score: 0, weak: false })
            .collect();
    }
    let mut rk: Vec<Ranked> = apps
        .iter()
        .enumerate()
        .filter_map(|(index, a)| {
            let s = match_item(&q, &a.key, "");
            (s > 0).then(|| Ranked {
                index,
                score: s + usage.bonus(&a.title),
                weak: s <= SCATTERED_MAX,
            })
        })
        .collect();
    rk.sort_by(|a, b| {
        a.weak
            .cmp(&b.weak)
            .then(b.score.cmp(&a.score))
            .then(rune_len(&apps[a.index].title).cmp(&rune_len(&apps[b.index].title)))
    });
    rk.truncate(MAX_ROWS);
    if rk.iter().any(|r| !r.weak) {
        rk.retain(|r| !r.weak);
    }
    rk
}

#[derive(Default)]
struct State {
    apps: Vec<AppItem>,
    scanned_at: Option<Instant>,
    scanning: bool,
}

/// Scans the machine: list of apps (blocking, off the UI thread).
pub(crate) type Scanner = fn() -> Vec<AppEntry>;
/// Loads the icon for an app id at the given pixel size.
pub(crate) type IconLoader = fn(&str, u32) -> Option<IconImage>;
/// Opens an app id.
pub(crate) type Opener = fn(&str);

/// Apps as a palette provider.
pub(crate) struct AppsProvider {
    state: Arc<Mutex<State>>,
    usage: Arc<Usage>,
    scan: Scanner,
    icon: IconLoader,
    open: Opener,
    icon_px: u32,
    icon_dir: Option<PathBuf>,
}

impl AppsProvider {
    /// The real thing: Windows scan, shell icons, ShellExecute; usage file in `%LOCALAPPDATA%`.
    pub(crate) fn new() -> Self {
        // The file the Tinycast import writes and the other providers count in.
        let usage = arke_platform::paths::roaming_file(super::import::USAGE_FILE)
            .map_or_else(Usage::in_memory, Usage::load);
        Self::with(Arc::new(usage), platform_scan, platform_icon, platform_open, platform_icon_px(), default_icon_dir())
    }

    /// Everything injectable (tests).
    pub(crate) fn with(usage: Arc<Usage>, scan: Scanner, icon: IconLoader, open: Opener, icon_px: u32, icon_dir: Option<PathBuf>) -> Self {
        Self {
            state: Arc::new(Mutex::new(State::default())),
            usage,
            scan,
            icon,
            open,
            icon_px,
            icon_dir,
        }
    }

    /// Scans now on this thread and loads the icons (tests, first start).
    pub(crate) fn scan_blocking(&self) {
        Self::run_scan(&self.state, self.scan, self.icon, self.icon_px, self.icon_dir.as_deref());
    }

    fn run_scan(state: &Mutex<State>, scan: Scanner, icon: IconLoader, icon_px: u32, icon_dir: Option<&std::path::Path>) {
        let list = scan();
        let missing: Vec<(String, String)> = {
            let mut s = state.lock();
            s.apps = build_catalog(list, &s.apps);
            s.scanned_at = Some(Instant::now());
            s.scanning = false;
            s.apps
                .iter()
                .filter(|a| a.icon.is_none())
                .map(|a| (a.title.clone(), a.id.clone()))
                .collect()
        };
        for (title, id) in missing {
            let Some(dir) = icon_dir else { continue };
            let path = dir.join(icon_file_name(&id));
            let ready = path.exists() || icon(&id, icon_px).is_some_and(|img| img.save_png(&path));
            if ready {
                let mut s = state.lock();
                if let Some(a) = s.apps.iter_mut().find(|a| a.title == title) {
                    a.icon = Some(path);
                }
            }
        }
    }

    /// Number of apps in the catalog.
    pub(crate) fn len(&self) -> usize {
        self.state.lock().apps.len()
    }

    /// No app scanned yet.
    pub(crate) fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// An app as other features list it: name, what opens it, and its icon once loaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AppChoice {
    pub(crate) title: String,
    /// An AppUserModelID, or the path of a `.lnk`.
    pub(crate) id: String,
    pub(crate) icon: Option<PathBuf>,
}

impl AppsProvider {
    /// The apps matching `query`, best first (at most 60); with no query, all of them by name.
    /// For pickers such as Gestures' "Open app" (they share this catalog and its icons).
    pub(crate) fn choices(&self, query: &str) -> Vec<AppChoice> {
        self.refresh_if_stale();
        let s = self.state.lock();
        let pick = |a: &AppItem| AppChoice { title: a.title.clone(), id: a.id.clone(), icon: a.icon.clone() };
        if query.trim().is_empty() {
            let mut all: Vec<AppChoice> = s.apps.iter().map(pick).collect();
            all.sort_by_key(|a| a.title.to_lowercase());
            return all;
        }
        rank(query, &s.apps, &self.usage)
            .iter()
            .take(60)
            .map(|r| pick(&s.apps[r.index]))
            .collect()
    }

    /// The icon file of any program or shortcut by its path (or an AppUserModelID): the file
    /// when it was made already, else `None` and it is being made in the background (ask again
    /// in a moment).
    pub(crate) fn icon_for(&self, id: &str) -> Option<PathBuf> {
        static PENDING: std::sync::OnceLock<Mutex<std::collections::HashSet<String>>> = std::sync::OnceLock::new();
        let path = self.icon_dir.as_ref()?.join(icon_file_name(id));
        if path.exists() {
            return Some(path);
        }
        let pending = PENDING.get_or_init(Mutex::default);
        if pending.lock().insert(id.to_owned()) {
            let (load, px, id) = (self.icon, self.icon_px, id.to_owned());
            let target = path;
            let _ = std::thread::Builder::new().name("launcher-icon".into()).spawn(move || {
                if let Some(img) = load(&id, px) {
                    let _ = img.save_png(&target);
                }
                if let Some(p) = PENDING.get() {
                    p.lock().remove(&id);
                }
            });
        }
        None
    }

    /// The app with this id, when the catalog has it.
    pub(crate) fn find(&self, id: &str) -> Option<AppChoice> {
        let s = self.state.lock();
        s.apps
            .iter()
            .find(|a| a.id == id)
            .map(|a| AppChoice { title: a.title.clone(), id: a.id.clone(), icon: a.icon.clone() })
    }
}

impl Default for AppsProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl Provider for AppsProvider {
    fn name(&self) -> &'static str {
        KIND
    }

    /// Strong matches score 600+, scattered ones stay below that (usage bonus included), so
    /// the launcher's merge keeps real matches first.
    /// The catalog is scanned at start, so the first key press already finds apps.
    fn on_start(&self) {
        self.refresh_if_stale();
    }

    /// An old catalog is refreshed in the background as the window opens.
    fn on_open(&self, _cx: &mut App) {
        self.refresh_if_stale();
    }

    fn search(&self, query: &str) -> Vec<Item> {
        self.refresh_if_stale();
        let s = self.state.lock();
        let empty = query.trim().is_empty();
        rank(query, &s.apps, &self.usage)
            .iter()
            .map(|r| {
                let a = &s.apps[r.index];
                Item {
                    id: a.id.clone(),
                    title: a.title.clone(),
                    subtitle: KIND.into(),
                    icon: a.icon.clone().map_or(Icon::None, Icon::File),
                    group: if empty { "Frequent".into() } else { String::new() },
                    action: "Open app".into(),
                    score: if r.weak { r.score.min(SCATTERED_MAX) } else { r.score },
                    ..Item::default()
                }
            })
            .collect()
    }

    fn run(&self, item: &Item, _cx: &mut App) -> Outcome {
        (self.open)(&item.id);
        self.usage.hit_title(&item.title);
        Outcome::Close
    }
}

impl AppsProvider {
    /// Rescans in the background when the catalog is older than [`STALE_AFTER`] (or empty).
    pub(crate) fn refresh_if_stale(&self) {
        {
            let mut s = self.state.lock();
            let fresh = s.scanned_at.is_some_and(|t| t.elapsed() < STALE_AFTER);
            if fresh || s.scanning {
                return;
            }
            s.scanning = true;
        }
        let (state, scan, icon, px, dir) =
            (Arc::clone(&self.state), self.scan, self.icon, self.icon_px, self.icon_dir.clone());
        let spawned = std::thread::Builder::new()
            .name("launcher-apps-scan".into())
            .spawn(move || Self::run_scan(&state, scan, icon, px, dir.as_deref()));
        if spawned.is_err() {
            self.state.lock().scanning = false;
        }
    }
}

// ---- platform glue ----

#[cfg(windows)]
use scan_windows::{icon_px as platform_icon_px, load_icon as platform_icon, open as platform_open, scan as platform_scan};

#[cfg(not(windows))]
fn platform_scan() -> Vec<AppEntry> {
    Vec::new()
}
#[cfg(not(windows))]
fn platform_icon(_id: &str, _px: u32) -> Option<IconImage> {
    None
}
#[cfg(not(windows))]
fn platform_open(_id: &str) {}
#[cfg(not(windows))]
fn platform_icon_px() -> u32 {
    32
}

#[cfg(test)]
mod tests;
