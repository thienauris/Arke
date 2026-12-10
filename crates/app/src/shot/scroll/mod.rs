//! Scrolling capture: scroll what is under a region, grab it frame by frame, stitch the frames
//! into one tall picture. `driver.rs` scrolls and grabs; it hands the frames to a
//! [`driver::Stitcher`].

pub(crate) mod driver;
pub(super) mod st_driver;
