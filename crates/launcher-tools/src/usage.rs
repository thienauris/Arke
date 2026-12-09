//! Ported from Tinycast (owner's own project): the usage counters of search.go.

use std::collections::HashMap;
use std::path::PathBuf;

use parking_lot::Mutex;

use crate::item::Item;

/// How often each row was opened; lifts favorites inside their match tier, never across tiers.
#[derive(Default)]
pub struct Usage {
    counts: Mutex<HashMap<String, u32>>,
    path: Option<PathBuf>,
}

impl Usage {
    /// Counters kept in memory only.
    pub fn in_memory() -> Self {
        Self::default()
    }

    /// Loads `path` (a small JSON map) if it exists; rewrites it whole on every hit.
    pub fn load(path: PathBuf) -> Self {
        let counts = std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        Self { counts: Mutex::new(counts), path: Some(path) }
    }

    /// At most +80.
    pub fn bonus(&self, title: &str) -> i32 {
        let n = self.counts.lock().get(title).copied().unwrap_or(0);
        i32::try_from(n.min(10)).unwrap_or(10) * 8
    }

    /// Counts one opening of a tracked row.
    pub fn hit(&self, item: &Item) {
        if !item.tracked {
            return;
        }
        let mut counts = self.counts.lock();
        *counts.entry(item.title.clone()).or_insert(0) += 1;
        if let (Some(path), Ok(bytes)) = (&self.path, serde_json::to_vec(&*counts)) {
            // A lost counter is not worth bothering anyone about.
            let _ = std::fs::write(path, bytes);
        }
    }

    /// The most used of `items`, best first.
    pub fn top(&self, items: &[Item], n: usize) -> Vec<Item> {
        let counts = self.counts.lock();
        let mut res: Vec<(u32, &Item)> = items
            .iter()
            .filter_map(|i| counts.get(&i.title).map(|c| (*c, i)))
            .collect();
        res.sort_by(|a, b| b.0.cmp(&a.0));
        res.into_iter().take(n).map(|(_, i)| i.clone()).collect()
    }
}
