//! The one place that talks to the driver (`shot/scroll/driver.rs`) and the stitcher
//! (`shot/scroll/stitch.rs`): starts a capture, counts what it makes, hands back the picture.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use image::RgbaImage;

use super::settings::Settings;
use crate::shot::Region;
use crate::shot::scroll::driver::{self, Error, Handle, Pushed, Stop};
use crate::shot::scroll::stitch;

/// How far the capture has got; the indicator reads it.
#[derive(Debug, Default)]
pub(crate) struct Progress {
    pub(crate) frames: AtomicU32,
    pub(crate) height: AtomicU32,
}

/// A finished capture.
pub(super) struct Done {
    pub(super) image: RgbaImage,
    pub(super) frames: u32,
    /// Why it ended, for the log.
    pub(super) why: String,
}

/// The stitcher, counting for the indicator.
struct Counted {
    inner: stitch::Stitcher,
    progress: Arc<Progress>,
}

impl driver::Sink for Counted {
    fn push(&mut self, frame: &RgbaImage) -> Pushed {
        let pushed = driver::Sink::push(&mut self.inner, frame);
        if matches!(pushed, Pushed::Added(_) | Pushed::Full) {
            self.progress.frames.fetch_add(1, Ordering::Relaxed);
            self.progress.height.store(self.inner.height(), Ordering::Relaxed);
        }
        pushed
    }

    fn height(&self) -> u32 {
        self.inner.height()
    }
}

/// Captures on the driver's own thread and calls `done` there; the message of a failure is for
/// the user.
pub(super) fn start(
    region: Region,
    settings: &Settings,
    progress: Arc<Progress>,
    done: impl FnOnce(Result<Done, String>) + Send + 'static,
) -> Handle {
    let stitcher = Counted {
        inner: stitch::Stitcher::with_max_height(settings.max_height).cut_sides(settings.cut_sides),
        progress,
    };
    driver::start(region, None, settings.options(), stitcher, move |result| {
        done(match result {
            Ok(outcome) => finish(outcome.stitcher.inner.finish(), outcome.frames, outcome.stop),
            Err(Error::NoTarget) => Err("Không tìm thấy cửa sổ nào để cuộn trong vùng chọn".to_owned()),
            Err(Error::EmptyRegion) => Err("Vùng chọn trống".to_owned()),
        });
    })
}

fn finish(image: RgbaImage, frames: u32, stop: Stop) -> Result<Done, String> {
    if image.width() == 0 || image.height() == 0 {
        return Err(format!("Chưa chụp được khung nào ({stop:?})"));
    }
    Ok(Done { image, frames, why: format!("{stop:?}") })
}
