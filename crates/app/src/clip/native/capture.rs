//! The clipboard watcher's end: what is copied goes into the history, old items expire.
//! ported from Tinycast EdgeDrop (owner's own project): `core.go` (`watchClipboard`), `main.go`.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use gpui::Context;

use super::edge::Edge;
use crate::clip::clipboard;
use crate::clip::store::ClipStore;

const PRUNE_EVERY: Duration = Duration::from_secs(60);

/// The history, shared with the panel. UI thread only.
pub(crate) type History = Rc<RefCell<ClipStore>>;

/// Starts watching; the watcher is `None` when Windows refuses.
pub(super) fn start(history: &History, cx: &mut Context<Edge>) -> Option<clipboard::Watcher> {
    let (tx, rx) = flume::unbounded();
    let images = history.borrow().images_dir();
    let watcher = clipboard::watch_in(images, tx)
        .inspect_err(|err| log::warn!("clip: cannot watch the clipboard: {err}"))
        .ok()?;
    cx.spawn(async move |this, cx| {
        while let Ok(data) = rx.recv_async().await {
            let kept = this.update(cx, |edge, cx| {
                let Some(history) = edge.history.clone() else {
                    return;
                };
                {
                    let mut store = history.borrow_mut();
                    store.prune_expired(edge.settings().auto_delete_hours);
                    store.add(data);
                }
                edge.history_changed(cx);
                edge.captured(cx);
            });
            if kept.is_err() {
                break;
            }
        }
    })
    .detach();
    cx.spawn(async move |this, cx| {
        loop {
            cx.background_executor().timer(PRUNE_EVERY).await;
            let alive = this.update(cx, |edge, cx| {
                let hours = edge.settings().auto_delete_hours;
                let pruned = edge
                    .history
                    .as_ref()
                    .is_some_and(|h| h.borrow_mut().prune_expired(hours));
                if pruned {
                    edge.history_changed(cx);
                }
            });
            if alive.is_err() {
                break;
            }
        }
    })
    .detach();
    Some(watcher)
}
