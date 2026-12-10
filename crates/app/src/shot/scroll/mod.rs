//! Scrolling capture: scroll what is under a region, grab frame after frame (`driver.rs`), and
//! stitch them into one tall picture (`stitch.rs`).

mod columns;
pub(crate) mod driver;
pub(crate) mod pick;
pub(super) mod st_driver;
pub(super) mod st_real;
pub(crate) mod stitch;
pub(crate) mod stitch_selftest;
