//! Catching up after a drive's watcher was closed for a moment: something locked the volume, or
//! asked to and was refused (chkdsk, a backup, a disk tool), and changes made meanwhile were not
//! seen. Only that drive is looked at, by comparing it with the index
//! ([`Index::differences`](crate::index::Index::differences)); the other drives kept their
//! watchers and nothing is built again.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use super::{RELIST_COST_FACTOR, ROOT_RETRY, Rebuild, Shared, spawn};

/// Looked at once the watcher has stayed open this long: such requests come in bursts.
#[cfg(not(test))]
const QUIET: Duration = Duration::from_secs(5);
#[cfg(test)]
const QUIET: Duration = Duration::from_millis(20);
/// But no later than this after the first of them.
#[cfg(not(test))]
const LONGEST: Duration = Duration::from_mins(1);
#[cfg(test)]
const LONGEST: Duration = Duration::from_millis(200);
/// A drive looked at a moment ago waits [`RELIST_COST_FACTOR`] times what that took, at most this
/// long.
#[cfg(not(test))]
const GAP_MAX: Duration = Duration::from_mins(10);
#[cfg(test)]
const GAP_MAX: Duration = Duration::from_millis(50);
/// Asked again this often while a rebuild runs or resources are tight.
#[cfg(not(test))]
const RETRY: Duration = Duration::from_secs(1);
#[cfg(test)]
const RETRY: Duration = Duration::from_millis(5);
/// Longest wait for resources ([`super::IndexOptions::can_build`]): this needs little memory, and
/// until it is done search misses what changed.
const PATIENCE: Duration = Duration::from_mins(5);
/// Changed paths handed over at a time.
const BATCH: usize = 4096;

/// The drives to look at (by their place in the service's roots).
#[derive(Default)]
pub(super) struct CatchUps {
    waiting: HashMap<usize, Waiting>,
    /// When each may be looked at again.
    not_before: HashMap<usize, Instant>,
    /// The one being looked at.
    active: Option<usize>,
    /// The thread runs.
    running: bool,
    /// Drives looked at so far.
    pub(super) done: u64,
}

struct Waiting {
    first: Instant,
    last: Instant,
    times: u32,
}

impl CatchUps {
    /// Every change made while a watcher was closed has been looked for.
    pub(super) fn is_done(&self) -> bool {
        self.waiting.is_empty() && self.active.is_none()
    }

    /// The drive due first, and when.
    fn next(&self) -> Option<(usize, Instant)> {
        self.waiting
            .iter()
            .map(|(&root, w)| {
                let due = (w.last + QUIET).min(w.first + LONGEST);
                let after = self.not_before.get(&root).copied();
                (root, after.map_or(due, |after| due.max(after)))
            })
            .min_by_key(|&(_, due)| due)
    }
}

impl Shared {
    /// The watcher of root `root` was closed and is open again.
    pub(super) fn on_reopened(self: &Arc<Self>, root: usize) {
        if self.stopped.load(Ordering::Relaxed) {
            return;
        }
        let now = Instant::now();
        let mut catch_ups = self.catch_ups.lock();
        let waiting = catch_ups.waiting.entry(root).or_insert(Waiting {
            first: now,
            last: now,
            times: 0,
        });
        waiting.last = now;
        waiting.times += 1;
        if std::mem::replace(&mut catch_ups.running, true) {
            return;
        }
        drop(catch_ups);
        let weak = Arc::downgrade(self);
        spawn("index-catch-up", &self.opts.thread_init, move || {
            Self::catch_up(&weak);
        });
    }

    /// The thread of [`Self::on_reopened`]: looks at the drives as they come due, and ends when
    /// none is left.
    fn catch_up(weak: &Weak<Self>) {
        loop {
            let Some(shared) = weak.upgrade() else {
                return;
            };
            if shared.stopped.load(Ordering::Relaxed) {
                return;
            }
            let now = Instant::now();
            let mut catch_ups = shared.catch_ups.lock();
            let Some((root, due)) = catch_ups.next() else {
                catch_ups.running = false;
                return;
            };
            // Not while a walk or a merge makes a new index: it may have been past the changed
            // folders already, so its result is the one to compare.
            let wait = if due > now {
                due - now
            } else if shared.building.load(Ordering::Acquire)
                || (now < due + PATIENCE && !(shared.opts.can_build)())
            {
                RETRY
            } else {
                Duration::ZERO
            };
            if wait > Duration::ZERO {
                drop(catch_ups);
                drop(shared);
                std::thread::sleep(wait);
                continue;
            }
            let times = catch_ups.waiting.remove(&root).map_or(0, |w| w.times);
            catch_ups.active = Some(root);
            drop(catch_ups);
            let result = shared.compare_with_disk(root);
            let took = now.elapsed();
            if shared.stopped.load(Ordering::Relaxed) {
                return;
            }
            let name = shared.opts.roots[root].display();
            let mut catch_ups = shared.catch_ups.lock();
            catch_ups.active = None;
            let gap = match result {
                Ok((folders, changes)) => {
                    catch_ups.done += 1;
                    log::info!(
                        "global search: {name} was closed to the folder watch ({times}x); \
                         {folders} folders compared, {changes} changes, {:.1} s",
                        took.as_secs_f32()
                    );
                    took.saturating_mul(RELIST_COST_FACTOR).min(GAP_MAX)
                }
                Err(err) => {
                    log::info!("global search: {name} can't be listed, trying later: {err}");
                    let at = Instant::now();
                    catch_ups.waiting.entry(root).or_insert(Waiting {
                        first: at,
                        last: at,
                        times,
                    });
                    ROOT_RETRY
                }
            };
            catch_ups.not_before.insert(root, Instant::now() + gap);
        }
    }

    /// Hands every path below root `root` that is not as the index has it to the thread that
    /// stats changes, as if the watcher had reported it. Returns the folders listed and the paths
    /// handed over.
    fn compare_with_disk(self: &Arc<Self>, root: usize) -> io::Result<(usize, usize)> {
        let root = &self.opts.roots[root];
        let Some(index) = self.index.read().clone() else {
            // The first build is still to come.
            return Ok((0, 0));
        };
        if !index.has_children() {
            self.request_build(Rebuild::WatchOverflow);
            return Ok((0, 0));
        }
        let overlay = self.overlay.lock().under(root);
        let batch: RefCell<Vec<PathBuf>> = RefCell::new(Vec::new());
        let changes = Cell::new(0usize);
        let hand_over = || {
            let paths = batch.take();
            changes.set(changes.get() + paths.len());
            self.enqueue(paths.into_iter().map(|p| (p, false)));
        };
        let skipped = |dir: &Path| {
            // A path inside is asked about: the folder itself is recorded.
            let Some(folder) = self.skipped_folder_of(&dir.join("_")) else {
                return false;
            };
            self.skipped.lock().mark(&folder);
            true
        };
        let folders = index.differences(
            root,
            &overlay,
            self.fs.as_ref(),
            &skipped,
            &self.stopped,
            &mut |path| {
                batch.borrow_mut().push(path);
                let full = batch.borrow().len() >= BATCH;
                if full {
                    hand_over();
                }
            },
        )?;
        hand_over();
        Ok((folders, changes.get()))
    }
}
