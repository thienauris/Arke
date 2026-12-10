//! "Scrolling capture" as the user sees it: the region comes from the overlay, the driver and the
//! stitcher (`shot/scroll/`) make the long picture while a small indicator outside the region
//! counts the frames, and the result opens in the editor, which scrolls and zooms.
//!
//! * `settings`: the options of Settings > Shot, kept in `flameshot.ini`.
//! * `backend`: the one place that talks to the driver and the stitcher.
//! * `indicator`: the little window shown while the page scrolls.
//! * `editor`: the window of the finished picture.

mod backend;
pub(crate) mod editor;
pub(crate) mod indicator;
pub(crate) mod settings;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gpui::App;

use super::{MonitorInfo, Region};

/// One capture at a time: two would fight over the wheel.
static RUNNING: AtomicBool = AtomicBool::new(false);
/// How long a message stays up when nothing could be captured.
const ERROR_SHOWN: Duration = Duration::from_secs(4);

/// Scrolls what is under `region` (physical pixels on the desktop) and opens the long picture
/// in the editor. The overlay that chose the region must be closing.
pub(crate) fn start(region: Region, monitors: &[MonitorInfo], cx: &mut App) {
    let monitor = monitors
        .iter()
        .max_by_key(|m| {
            let i = m.bounds.intersect(&region);
            i64::from(i.w) * i64::from(i.h)
        })
        .cloned();
    let Some(monitor) = monitor else {
        log::warn!("shot: scrolling capture: no monitor");
        return;
    };
    if RUNNING.swap(true, Ordering::SeqCst) {
        log::info!("shot: a scrolling capture is already running");
        return;
    }
    let settings = settings::Settings::from_config();
    log::info!("shot: scrolling capture of {}x{}+{}+{} ({settings:?})", region.w, region.h, region.x, region.y);
    let progress = Arc::new(backend::Progress::default());
    let (tx, rx) = flume::bounded(1);
    let handle = backend::start(region, &settings, Arc::clone(&progress), move |result| {
        let _ = tx.send(result);
    });
    cx.spawn(async move |cx| {
        let shown = cx.update(|cx| {
            let stop: Arc<dyn Fn() + Send + Sync> = Arc::new(move || handle.cancel());
            indicator::open(region, &monitor, progress, stop, indicator::Mode::Live, cx)
        });
        let result = rx.recv_async().await;
        cx.update(|cx| match result {
            Ok(Ok(done)) => {
                indicator::close(shown, cx);
                log::info!(
                    "shot: scrolling capture done: {}x{}, {} frames, {}",
                    done.image.width(),
                    done.image.height(),
                    done.frames,
                    done.why
                );
                editor::open(Arc::new(done.image), monitor, cx);
            }
            Ok(Err(message)) => {
                log::warn!("shot: scrolling capture failed: {message}");
                indicator::fail(shown, message, ERROR_SHOWN, cx);
            }
            Err(_) => {
                log::warn!("shot: the scrolling capture ended without a result");
                indicator::close(shown, cx);
            }
        });
        RUNNING.store(false, Ordering::SeqCst);
    })
    .detach();
}
