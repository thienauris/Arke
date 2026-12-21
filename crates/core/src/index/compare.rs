//! Comparing the index with what is on disk ([`Index::differences`]): after a drive's watcher was
//! closed for a moment, without building the index again.

use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use super::{
    FLAG_DIR, FLAG_HIDDEN, FLAG_PRUNED, Index, Overlay, Seen, descends_into, is_cloud_file,
};
use crate::fs::Fs;
use crate::path::key;

/// The changes recorded since the build, by path key (lowercase).
struct Recorded<'a> {
    added: HashMap<String, (&'a Path, Seen)>,
    /// The added ones of each folder.
    inside: HashMap<String, Vec<&'a Path>>,
    removed: HashSet<String>,
}

impl<'a> Recorded<'a> {
    fn of(overlay: &'a Overlay) -> Self {
        let mut inside: HashMap<String, Vec<&'a Path>> = HashMap::new();
        for path in overlay.added.keys() {
            if let Some(dir) = path.parent() {
                inside.entry(key(dir)).or_default().push(path);
            }
        }
        Self {
            added: overlay
                .added
                .iter()
                .map(|(path, (seen, _))| (key(path), (path.as_path(), *seen)))
                .collect(),
            inside,
            removed: overlay.removed.keys().map(|p| key(p)).collect(),
        }
    }
}

/// A folder's own time isn't compared: it moves with every change inside, and a listing shows it
/// late (NTFS updates the parent's copy when it gets to it).
fn same(a: &Seen, b: &Seen) -> bool {
    let time = |s: &Seen| {
        if s.is_dir {
            0
        } else {
            s.modified.min(u64::from(u32::MAX))
        }
    };
    let rest = |s: &Seen| Seen { modified: 0, ..*s };
    rest(a) == rest(b) && time(a) == time(b)
}

impl Index {
    /// Lists every folder below `root` (one of the index's roots) and hands `differs` each path
    /// that is not as the index with `overlay` has it: new, gone, renamed (also only in case),
    /// or with another size, time or attributes. The caller stats those, so what changes while
    /// this runs does no harm. Folders the index has without their contents, and those
    /// `skipped` says the rules skip, aren't gone into. Returns how many folders were listed.
    ///
    /// One listing at a time and nothing collected but the names of the folder being looked at:
    /// as cheap as it can be without a change journal, since a file written in place changes no
    /// folder.
    ///
    /// # Errors
    /// When `root` can't be listed (locked, unplugged). Other folders that can't be keep what
    /// the index has below them.
    pub(crate) fn differences(
        &self,
        root: &Path,
        overlay: &Overlay,
        fs: &dyn Fs,
        skipped: &dyn Fn(&Path) -> bool,
        cancel: &AtomicBool,
        differs: &mut dyn FnMut(PathBuf),
    ) -> io::Result<usize> {
        let recorded = Recorded::of(overlay);
        let mut listed = 0;
        let mut folders = vec![(root.to_path_buf(), self.resolve(root, cancel))];
        while let Some((dir, node)) = folders.pop() {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            let entries = match fs.read_dir(&dir) {
                Ok(entries) => entries,
                Err(err) if listed == 0 => return Err(err),
                Err(_) => continue,
            };
            listed += 1;
            // What the index has in it, the first of a name (as `resolve` finds it).
            let mut before: HashMap<String, u32> = HashMap::new();
            for &child in node.map_or(&[][..], |id| self.children_ids(id)) {
                before
                    .entry(self.name(&self.nodes[child as usize]).to_lowercase())
                    .or_insert(child);
            }
            let mut here: HashSet<String> = HashSet::new();
            for entry in entries.filter_map(Result::ok) {
                let path = dir.join(&*entry.name);
                let path_key = key(&path);
                let mut was = before.get(&entry.name.to_lowercase()).copied();
                let known = if let Some((spelled, seen)) = recorded.added.get(&path_key) {
                    if spelled.as_os_str() != path.as_os_str() {
                        differs(spelled.to_path_buf());
                    }
                    Some(*seen)
                } else if recorded.removed.contains(&path_key) {
                    was = None;
                    None
                } else {
                    was.map(|id| {
                        let name = self.name(&self.nodes[id as usize]);
                        if *name != *entry.name {
                            // Renamed in letter case only: the old spelling is reported too.
                            differs(dir.join(name));
                        }
                        self.seen(id)
                    })
                };
                if known.is_none_or(|known| !same(&known, &Seen::of(&entry))) {
                    differs(path.clone());
                }
                here.insert(entry.name.to_lowercase());
                let without_contents = was.is_some_and(|id| {
                    let flags = self.nodes[id as usize].flags();
                    flags & FLAG_DIR != 0 && flags & FLAG_PRUNED != 0
                });
                if descends_into(&entry) && !without_contents && !skipped(&path) {
                    folders.push((path, was));
                }
            }
            for (name, &id) in &before {
                if !here.contains(name) {
                    let path = dir.join(self.name(&self.nodes[id as usize]));
                    if !recorded.removed.contains(&key(&path)) {
                        differs(path);
                    }
                }
            }
            for path in recorded.inside.get(&key(&dir)).into_iter().flatten() {
                let gone = path
                    .file_name()
                    .is_some_and(|n| !here.contains(&n.to_string_lossy().to_lowercase()));
                if gone {
                    differs(path.to_path_buf());
                }
            }
        }
        Ok(listed)
    }

    /// Item `id` as a change of it would be recorded.
    fn seen(&self, id: u32) -> Seen {
        let i = id as usize;
        let flags = self.nodes[i].flags();
        Seen {
            is_dir: flags & FLAG_DIR != 0,
            hidden: flags & FLAG_HIDDEN != 0,
            cloud: is_cloud_file(flags),
            attrs: self.attrs[i],
            size: self.size(i),
            modified: u64::from(self.mtimes[i]),
        }
    }
}
