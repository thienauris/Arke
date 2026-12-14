//! The panel sliding in and out: its content moves inside a window that stays put. Ported from
//! Tinycast EdgeDrop (owner's own project): `view.go` (`tween`).
//!
//! The position comes from the clock, not from counting frames, and moves whatever Windows'
//! "Animation effects" setting says, as EdgeDrop's blade does. The clock starts only once the
//! window is on screen and has drawn one frame: that first frame lays out the whole list, and
//! would otherwise eat the start of the motion.

use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

const IN: Duration = Duration::from_millis(200);
const OUT: Duration = Duration::from_millis(180);

/// How many times slower the slide is made: the self-test slows it to catch more frames.
static SLOWER: AtomicU32 = AtomicU32::new(1);

pub(super) fn slow_down(by: u32) {
    SLOWER.store(by.max(1), Ordering::Relaxed);
}

#[derive(Debug, Default)]
pub(super) struct Slide {
    /// How much of the panel shows: 0 none, 1 all. It goes from `from` to `to`.
    from: f32,
    to: f32,
    start: Option<Instant>,
    /// The window has drawn a frame since it appeared.
    drawn: bool,
    /// The last frame, at `to`, has been drawn.
    arrived: bool,
    /// When the frames of this motion were drawn (for the frame log).
    frames: Vec<Instant>,
}

/// What to draw now.
#[derive(Debug, PartialEq)]
pub(super) struct Frame {
    pub(super) shown: f32,
    /// Another frame is needed.
    pub(super) moving: bool,
}

impl Slide {
    /// From nothing, in a window that is not on screen yet.
    pub(super) fn appear() -> Self {
        Self {
            to: 1.,
            ..Self::default()
        }
    }

    /// Toward `to` from wherever it is now, in a window that is on screen.
    pub(super) fn head(&mut self, to: f32, now: Instant) {
        *self = Self {
            from: self.shown(now),
            to,
            start: Some(now),
            drawn: true,
            ..Self::default()
        };
    }

    /// Gone at once (a paste): one empty frame, so the window does not come back later
    /// showing the old one.
    pub(super) fn vanish(&mut self) {
        *self = Self {
            drawn: true,
            ..Self::default()
        };
    }

    fn time(&self) -> Duration {
        (if self.to > self.from { IN } else { OUT }) * SLOWER.load(Ordering::Relaxed)
    }

    fn progress(&self, now: Instant) -> f32 {
        if self.from == self.to {
            return 1.;
        }
        self.start.map_or(0., |start| {
            (now.saturating_duration_since(start).as_secs_f32() / self.time().as_secs_f32()).min(1.)
        })
    }

    fn shown(&self, now: Instant) -> f32 {
        let t = self.progress(now);
        // Coming in: quick, then settling. Going out: easing both ways.
        let eased = if self.to > self.from {
            1. - (1. - t).powi(3)
        } else {
            t * t * (3. - 2. * t)
        };
        self.from + (self.to - self.from) * eased
    }

    /// A frame is being drawn at `now`; `visible`: the window is on screen.
    pub(super) fn frame(&mut self, now: Instant, visible: bool) -> Frame {
        if self.arrived {
            return Frame {
                shown: self.to,
                moving: false,
            };
        }
        if self.start.is_none() && self.from != self.to {
            if visible && self.drawn {
                self.start = Some(now);
            }
            self.drawn |= visible;
        }
        if self.start.is_some() {
            self.frames.push(now);
        }
        let done = self.progress(now) >= 1.;
        // The frame at the end is still to be put on screen: one more after it.
        self.arrived = done;
        Frame {
            shown: self.shown(now),
            moving: true,
        }
    }

    /// The motion just finished, in words, once: how many frames and the time between them.
    pub(super) fn report(&mut self) -> Option<String> {
        if !self.arrived || self.frames.len() < 2 {
            return None;
        }
        let frames = std::mem::take(&mut self.frames);
        let gaps: Vec<f32> = frames
            .windows(2)
            .map(|w| w[1].duration_since(w[0]).as_secs_f32() * 1000.)
            .collect();
        let worst = gaps.iter().copied().fold(0., f32::max);
        let listed: Vec<String> = gaps.iter().map(|g| format!("{g:.1}")).collect();
        Some(format!(
            "slide {}: {} frames, longest gap {worst:.1} ms, gaps {}",
            if self.to > 0.5 { "in" } else { "out" },
            frames.len(),
            listed.join(" ")
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(start: Instant, n: u64) -> Instant {
        start + Duration::from_millis(n)
    }

    #[test]
    fn the_clock_starts_after_the_first_frame_on_screen() {
        let t = Instant::now();
        let mut s = Slide::appear();
        assert_eq!(s.frame(t, false), Frame { shown: 0., moving: true });
        // The first frame on screen is slow; the motion has not begun.
        assert_eq!(s.frame(ms(t, 80), true).shown, 0.);
        assert_eq!(s.frame(ms(t, 200), true).shown, 0.);
        let half = s.frame(ms(t, 300), true).shown;
        assert!(half > 0.5 && half < 1., "{half}");
        assert_eq!(s.frame(ms(t, 400), true), Frame { shown: 1., moving: true });
        assert_eq!(s.frame(ms(t, 416), true), Frame { shown: 1., moving: false });
    }

    #[test]
    fn it_follows_the_clock_however_few_frames_there_are() {
        let t = Instant::now();
        let mut s = Slide::appear();
        s.frame(t, true);
        s.frame(t, true);
        assert_eq!(s.frame(ms(t, 500), true).shown, 1.);
    }

    #[test]
    fn turning_back_starts_where_it_was() {
        let t = Instant::now();
        let mut s = Slide::appear();
        s.frame(t, true);
        s.frame(t, true);
        let at = s.frame(ms(t, 60), true).shown;
        s.head(0., ms(t, 60));
        assert!((s.frame(ms(t, 60), true).shown - at).abs() < 1e-3);
        assert_eq!(s.frame(ms(t, 400), true).shown, 0.);
    }

    #[test]
    fn vanishing_draws_one_empty_frame_and_stops() {
        let mut s = Slide::appear();
        s.vanish();
        let t = Instant::now();
        assert_eq!(s.frame(t, true), Frame { shown: 0., moving: true });
        assert_eq!(s.frame(t, true), Frame { shown: 0., moving: false });
    }

    #[test]
    fn the_report_names_the_longest_gap() {
        let t = Instant::now();
        let mut s = Slide::appear();
        s.frame(t, true);
        for n in [16, 32, 52, 240, 256] {
            s.frame(ms(t, n), true);
        }
        let report = s.report().unwrap_or_default();
        assert!(report.starts_with("slide in: "), "{report}");
        assert!(report.contains("longest gap 188.0 ms"), "{report}");
        assert_eq!(s.report(), None, "only once");
    }
}
