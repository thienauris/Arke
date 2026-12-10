//! What the pointer at the screen edge means: when to open the panel, when to hint where the
//! strip is, how long the copy indicator stays. ported from Tinycast EdgeDrop (owner's own
//! project): `core.go` (`cursorPoll`, `expireTimers`). The open panel closes itself
//! (`clip/panel`); this only closes it when a full-screen app comes up.
//!
//! Pure: time and the pointer come in, answers go out.

use crate::clip::format::Blade;
use crate::clip::model::Settings;

/// How far past the edge (on a neighbouring screen) still counts as at the edge.
const BUFFER: f64 = 30.0;
const DWELL_MS: u64 = 40;
const SLOW_COOLDOWN_MS: u64 = 800;
const FAST_PROXIMITY: f64 = 250.0;
const FLARE_MS: u64 = 1400;
const HINT_MS: u64 = 300;
/// The indicator's window stays this long after it, for the way back in.
const LINGER_MS: u64 = 450;

/// Timers are milliseconds on the caller's clock; 0 means unset.
#[derive(Debug, Default)]
#[expect(clippy::struct_excessive_bools, reason = "independent facts")]
pub(super) struct Machine {
    pub(super) fullscreen: bool,
    /// The copy indicator is up.
    pub(super) flare: bool,
    pub(super) hint: bool,
    /// The pointer is near the edge: poll quickly.
    pub(super) fast: bool,
    hint_fired: bool,
    dwell_start: u64,
    flare_until: u64,
    hint_until: u64,
    linger_until: u64,
    proximity_exit: u64,
}

impl Machine {
    /// A full-screen app or game is in front and Clip should stay out of its way.
    pub(super) fn quiet(&self, s: &Settings) -> bool {
        self.fullscreen && s.suppress_in_fullscreen
    }

    /// A new copy (or a style was picked): raise the indicator.
    pub(super) fn flare(&mut self, now: u64, s: &Settings) {
        if !s.show_copy_indicator {
            return;
        }
        self.flare = true;
        self.flare_until = now + FLARE_MS;
    }

    /// Returns whether an open panel should close.
    pub(super) fn set_fullscreen(&mut self, active: bool, s: &Settings) -> bool {
        let was = std::mem::replace(&mut self.fullscreen, active);
        active && !was && s.suppress_in_fullscreen && s.hover_activation
    }

    /// Ends what has run out; whether anything shown changed.
    pub(super) fn expire(&mut self, now: u64) -> bool {
        let mut changed = false;
        if self.flare && now >= self.flare_until {
            self.flare = false;
            self.linger_until = now + LINGER_MS;
            changed = true;
        }
        if self.hint && now >= self.hint_until {
            self.hint = false;
            changed = true;
        }
        changed
    }

    /// Whether the indicator's window should be on screen. It is hidden otherwise: a topmost
    /// window over a game keeps Windows composing it, which stutters.
    pub(super) fn indicator_wanted(&self, now: u64, s: &Settings) -> bool {
        !self.quiet(s) && (self.flare || self.hint || now < self.linger_until)
    }

    fn adapt_speed(&mut self, now: u64, distance: f64) {
        if distance <= FAST_PROXIMITY {
            self.proximity_exit = 0;
            self.fast = true;
        } else if self.fast {
            if self.proximity_exit == 0 {
                self.proximity_exit = now;
            } else if now - self.proximity_exit >= SLOW_COOLDOWN_MS {
                self.fast = false;
                self.proximity_exit = 0;
            }
        }
    }

    /// Whether the pointer is close enough to the edge for the panel to matter.
    pub(super) fn near_edge(x: f64, s: &Settings) -> bool {
        x >= -BUFFER && x <= f64::from(s.hot_zone_width) + 25.0
    }

    /// The pointer: `x` from the sticky edge, `y` from the top, logical pixels. Returns
    /// whether to open the panel now.
    pub(super) fn pointer(
        &mut self,
        now: u64,
        (x, y): (f64, f64),
        s: &Settings,
        blade: &Blade,
        panel_open: bool,
    ) -> bool {
        if self.quiet(s) {
            self.dwell_start = 0;
            return false;
        }
        self.adapt_speed(now, x);
        let near = Self::near_edge(x, s);
        if !near {
            self.hint_fired = false;
        }
        if panel_open || !s.hover_activation {
            self.dwell_start = 0;
            return false;
        }
        let in_zone = y >= blade.trigger_top && y <= blade.trigger_bottom;
        if near && !in_zone && s.show_edge_location_hint && !self.hint_fired {
            self.hint_fired = true;
            self.hint = true;
            self.hint_until = now + HINT_MS;
        }
        // Opening: rest in the trigger strip.
        if x >= -BUFFER && x <= f64::from(s.hot_zone_width) && in_zone {
            self.hint = false;
            if self.dwell_start == 0 {
                self.dwell_start = now;
            } else if now - self.dwell_start >= DWELL_MS {
                self.dwell_start = 0;
                return true;
            }
            return false;
        }
        self.dwell_start = 0;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clip::format::blade_layout;

    fn setup() -> (Machine, Settings, Blade) {
        let blade = blade_layout(1000.0, 0.5, 0.5, 0.25, "center");
        (Machine::default(), Settings::default(), blade)
    }

    #[test]
    fn resting_in_the_strip_opens() {
        let (mut m, s, b) = setup();
        assert!(!m.pointer(100, (1.0, 500.0), &s, &b, false), "one sample is not a rest");
        assert!(m.pointer(150, (1.0, 500.0), &s, &b, false));
        assert!(!m.pointer(200, (1.0, 500.0), &s, &b, true), "already open");
    }

    #[test]
    fn passing_by_does_not_open() {
        let (mut m, s, b) = setup();
        m.pointer(100, (1.0, 500.0), &s, &b, false);
        m.pointer(110, (400.0, 500.0), &s, &b, false);
        assert!(!m.pointer(200, (1.0, 500.0), &s, &b, false), "the rest starts over");
    }

    #[test]
    fn outside_the_strip_only_hints_once() {
        let (mut m, s, b) = setup();
        assert!(!m.pointer(100, (1.0, 20.0), &s, &b, false));
        assert!(m.hint && m.indicator_wanted(100, &s));
        assert!(m.expire(500));
        assert!(!m.pointer(600, (1.0, 20.0), &s, &b, false));
        assert!(!m.hint, "not again until the pointer has left");
    }

    #[test]
    fn full_screen_hides_everything_and_closes_the_panel() {
        let (mut m, s, b) = setup();
        m.flare(10, &s);
        assert!(m.set_fullscreen(true, &s));
        assert!(!m.set_fullscreen(true, &s), "only when it starts");
        assert!(!m.indicator_wanted(20, &s));
        m.pointer(100, (1.0, 500.0), &s, &b, false);
        assert!(!m.pointer(200, (1.0, 500.0), &s, &b, false));
    }

    #[test]
    fn the_indicator_goes_away_and_can_be_turned_off() {
        let (mut m, mut s, _) = setup();
        m.flare(10, &s);
        assert!(m.flare);
        m.expire(10 + FLARE_MS);
        assert!(!m.flare);
        assert!(m.indicator_wanted(20 + FLARE_MS, &s), "while it slides back");
        assert!(!m.indicator_wanted(10 + FLARE_MS + LINGER_MS, &s));
        s.show_copy_indicator = false;
        m.flare(5000, &s);
        assert!(!m.flare);
    }
}
