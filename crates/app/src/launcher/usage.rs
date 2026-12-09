//! Usage counts: how often each row was opened (ported from Tinycast `search.go`; owner's own
//! project). Small JSON file keyed by title, rewritten whole each time.

use std::collections::HashMap;
use std::path::PathBuf;

use parking_lot::Mutex;

/// Highest count that still adds to the score.
const BONUS_CAP: u32 = 10;

/// Open counts, persisted at `path` (when given).
#[derive(Debug, Default)]
pub(crate) struct Usage {
    path: Option<PathBuf>,
    counts: Mutex<HashMap<String, u32>>,
}

impl Usage {
    /// Loads `path` (missing or broken file = empty).
    pub(crate) fn load(path: PathBuf) -> Self {
        let counts = std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice::<HashMap<String, u32>>(&b).ok())
            .unwrap_or_default();
        Self {
            path: Some(path),
            counts: Mutex::new(counts),
        }
    }

    /// In memory only (tests).
    pub(crate) fn in_memory() -> Self {
        Self::default()
    }

    /// `%LOCALAPPDATA%\Arke\launcher\usage.json`.
    pub(crate) fn default_path() -> Option<PathBuf> {
        let base = std::env::var_os("LOCALAPPDATA")?;
        Some(PathBuf::from(base).join("Arke").join("launcher").join("usage.json"))
    }

    pub(crate) fn count(&self, title: &str) -> u32 {
        self.counts.lock().get(title).copied().unwrap_or(0)
    }

    /// At most +80: lifts a favorite within its match tier, not across tiers.
    pub(crate) fn bonus(&self, title: &str) -> i32 {
        i32::try_from(self.count(title).min(BONUS_CAP) * 8).unwrap_or(0)
    }

    /// Counts one open and saves.
    pub(crate) fn hit(&self, title: &str) {
        let json = {
            let mut c = self.counts.lock();
            *c.entry(title.to_owned()).or_insert(0) += 1;
            self.path.as_ref().and_then(|_| serde_json::to_vec(&*c).ok())
        };
        if let (Some(path), Some(json)) = (&self.path, json) {
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(path, json);
        }
    }

    /// `titles` that were ever opened, most used first (stable), at most `n`.
    pub(crate) fn top<'a>(&self, titles: impl IntoIterator<Item = &'a str>, n: usize) -> Vec<&'a str> {
        let c = self.counts.lock();
        let mut v: Vec<&str> = titles.into_iter().filter(|t| c.contains_key(*t)).collect();
        v.sort_by_key(|t| std::cmp::Reverse(c.get(*t).copied().unwrap_or(0)));
        v.truncate(n);
        v
    }
}
