//! The options of the scrolling capture (Settings > Shot > Scrolling capture), kept in `flameshot.ini`
//! beside Flameshot's own, under names it does not use.

use std::time::Duration;

use crate::shot::config::{self, Config};
use crate::shot::scroll::driver::{Method, Options};

pub(crate) const METHOD_KEY: &str = "scrollMethod";
pub(crate) const AMOUNT_KEY: &str = "scrollAmount";
pub(crate) const DELAY_KEY: &str = "scrollDelay";
pub(crate) const TOP_KEY: &str = "scrollToTop";
pub(crate) const HEIGHT_KEY: &str = "scrollMaxHeight";
pub(crate) const CUT_KEY: &str = "scrollCutSides";

/// The ways of scrolling: the word in the file, the label, what the driver is told.
pub(crate) const METHODS: [(&str, &str, Method); 4] = [
    ("wheel", "Mouse wheel", Method::Wheel),
    ("message", "Wheel (window message)", Method::WheelMessage),
    ("pagedown", "Page Down key", Method::PageDown),
    ("arrow", "Down arrow key", Method::ArrowDown),
];

/// (default, lowest, highest) of the numbers. Steps per frame: 0 lets the driver choose by the
/// region's height.
pub(crate) const AMOUNT: (i32, i32, i32) = (0, 0, 20);
/// Wait after each scroll, ms.
pub(crate) const DELAY: (i32, i32, i32) = (200, 0, 5000);
/// The tallest picture, pixels.
pub(crate) const HEIGHT: (i32, i32, i32) = (16_000, 500, 100_000);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Settings {
    /// Index into [`METHODS`].
    pub(crate) method: usize,
    pub(crate) amount: u32,
    pub(crate) delay_ms: u64,
    pub(crate) to_top: bool,
    pub(crate) max_height: u32,
    /// Leave out what does not scroll left and right of the page (a sidebar, the taskbar),
    /// instead of keeping it once.
    pub(crate) cut_sides: bool,
}

impl Settings {
    pub(crate) fn from_config() -> Self {
        config::with(|c| Self::read(c))
    }

    /// What `c` says; anything missing or out of range is the default.
    pub(crate) fn read(c: &Config) -> Self {
        let word = c.text(METHOD_KEY, METHODS[0].0);
        let int = |key: &str, (def, lo, hi): (i32, i32, i32)| c.int(key, def, lo, hi).unsigned_abs();
        Self {
            method: METHODS.iter().position(|m| m.0 == word).unwrap_or(0),
            amount: int(AMOUNT_KEY, AMOUNT),
            delay_ms: u64::from(int(DELAY_KEY, DELAY)),
            to_top: c.flag(TOP_KEY, true),
            max_height: int(HEIGHT_KEY, HEIGHT),
            cut_sides: c.flag(CUT_KEY, false),
        }
    }

    pub(crate) fn options(&self) -> Options {
        Options {
            method: METHODS.get(self.method).map_or(Method::Wheel, |m| m.2),
            amount: self.amount,
            start_at_top: self.to_top,
            delay: Duration::from_millis(self.delay_ms),
            max_height: self.max_height,
            // The height is the limit that matters; this one only ends a page that never does.
            max_steps: 600,
            ..Options::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(name: &str, text: &str) -> Config {
        let path = std::env::temp_dir().join(format!("shot-scroll-{name}-{}.ini", std::process::id()));
        let _ = std::fs::write(&path, text);
        let c = Config::load(&path);
        let _ = std::fs::remove_file(&path);
        c
    }

    #[test]
    fn defaults() {
        let s = Settings::read(&Config::default());
        assert_eq!(s, Settings { method: 0, amount: 0, delay_ms: 200, to_top: true, max_height: 16_000, cut_sides: false });
    }

    #[test]
    fn reads_the_file_and_ignores_nonsense() {
        let s = Settings::read(&config(
            "read",
            "[General]\r\nscrollMethod=pagedown\r\nscrollAmount=3\r\nscrollDelay=999999\r\nscrollToTop=false\r\nscrollMaxHeight=4000\r\n",
        ));
        assert_eq!(s, Settings { method: 2, amount: 3, delay_ms: 200, to_top: false, max_height: 4000, cut_sides: false });
        assert_eq!(s.options().method, Method::PageDown);
        assert!(!s.options().start_at_top);
    }
}
