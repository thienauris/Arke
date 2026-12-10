//! A temporary stand-in for the scrolling itself, so that its self-test (`st_scroll.rs`) builds
//! before `hd/scroll-driver` is merged. Delete this file when it is in.

use image::RgbaImage;

use super::Region;

/// Scrolls what is under `region` (physical pixels on the desktop) to its end and returns the
/// stitched picture. Blocks: not for the UI thread.
pub(crate) fn scroll_capture(_region: Region) -> Result<RgbaImage, String> {
    Err("the scrolling capture is not merged yet (stub)".to_owned())
}
