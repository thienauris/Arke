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

    /// How often the row with this title was opened; `None` when never.
    pub fn count(&self, title: &str) -> Option<u32> {
        self.counts.lock().get(title).copied()
    }

    /// At most +80.
    pub fn bonus(&self, title: &str) -> i32 {
        let n = self.counts.lock().get(title).copied().unwrap_or(0);
        i32::try_from(n.min(10)).unwrap_or(10) * 8
    }

    /// Counts one opening of a tracked row.
    pub fn hit(&self, item: &Item) {
        if item.tracked {
            self.hit_title(&item.title);
        }
    }

    /// Counts one opening of the row with this title.
    pub fn hit_title(&self, title: &str) {
        let mut counts = self.counts.lock();
        *counts.entry(title.to_owned()).or_insert(0) += 1;
        if let (Some(path), Ok(bytes)) = (&self.path, serde_json::to_vec(&*counts)) {
            // A lost counter is not worth bothering anyone about.
            let _ = std::fs::write(path, bytes);
        }
    }

    /// [`Usage::top`] with scores that keep that order when the rows are mixed with other
    /// providers' (all of them below a real match).
    pub fn ranked(&self, items: &[Item], n: usize) -> Vec<Item> {
        let mut top = self.top(items, n);
        for (i, it) in top.iter_mut().enumerate() {
            it.score = 50 - i32::try_from(i).unwrap_or(0);
        }
        top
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn most_used_first_and_persisted() {
        let path = std::env::temp_dir().join(format!("arke-usage-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let u = Usage::load(path.clone());
        let a = Item::new("a", "k", crate::item::Action::None, "");
        let b = Item::new("b", "k", crate::item::Action::None, "");
        u.hit(&b);
        u.hit(&b);
        u.hit(&a);
        let top = u.ranked(&[a.clone(), b.clone(), Item::new("c", "k", crate::item::Action::None, "")], 8);
        assert_eq!(top.iter().map(|i| i.title.as_str()).collect::<Vec<_>>(), ["b", "a"]);
        assert!(top[0].score > top[1].score);
        assert_eq!(Usage::load(path.clone()).bonus("b"), 16);
        let _ = std::fs::remove_file(path);
    }
}
