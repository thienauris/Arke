//! Temporary stand-ins for the scrolling capture, so that its self-test (`st_scroll.rs`) builds
//! before the real parts are merged. The stitcher comes from `hd/scroll-stitch`, the function
//! that scrolls and captures a region from `hd/scroll-driver`. Delete this file when both are in.

use image::RgbaImage;

use super::Region;

/// What `push` made of a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Progress {
    /// New rows were added.
    Added,
    /// Nothing new: the page did not move (the end).
    Unchanged,
}

/// Builds the long picture from frames of the same region, top to bottom.
#[derive(Default)]
pub(crate) struct Stitcher {
    first: Option<RgbaImage>,
}

impl Stitcher {
    pub(crate) fn push(&mut self, frame: RgbaImage) -> Progress {
        if self.first.is_some() {
            return Progress::Unchanged;
        }
        self.first = Some(frame);
        Progress::Added
    }

    pub(crate) fn finish(self) -> RgbaImage {
        self.first.unwrap_or_else(|| RgbaImage::new(1, 1))
    }
}

/// Scrolls what is under `region` (physical pixels on the desktop) to its end and returns the
/// stitched picture. Blocks: not for the UI thread.
pub(crate) fn scroll_capture(_region: Region) -> Result<RgbaImage, String> {
    Err("the scrolling capture is not merged yet (stub)".to_owned())
}
