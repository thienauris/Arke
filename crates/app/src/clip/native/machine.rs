//! When the panel opens and closes: the edge state machine. ported from Tinycast EdgeDrop
//! (owner's own project): `core.go` (`cursorPoll`, `expireTimers`, open/close).
//!
//! Pure: time and the pointer come in, [`Effect`]s go out. `edge.rs` runs it against the real
//! screen.
//!
//! One difference from EdgeDrop: a panel opened by the key or the tray stays until the pointer
//! has been over it (or the key is pressed again). EdgeDrop closed it 250 ms later when the
//! pointer was elsewhere.

use super::config::EdgeConfig;
use super::geometry::{BLADE_WIDTH, Blade, FLYOUT_HEIGHT};

const KEEP_OPEN: f64 = BLADE_WIDTH - 15.0;
const START_CLOSE: f64 = BLADE_WIDTH + 20.0;
/// With the style picker open the pointer may travel over to it.
const PREVIEW_WIDE: f64 = 740.0;
const BUFFER: f64 = 30.0;
const DWELL_MS: u64 = 40;
const GRACE_MS: u64 = 250;
const SLOW_COOLDOWN_MS: u64 = 800;
const FAST_PROXIMITY: f64 = 250.0;
const FLARE_MS: u64 = 1400;
const HINT_MS: u64 = 300;
const TRIM_MS: u64 = 600;
/// After the position changed (a slider, another screen) the panel stays this long.
const SETTLE_MS: u64 = 1750;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Effect {
    Opened,
    Closed,
    /// The overlay should take the mouse (true) or let clicks through (false).
    Interactive(bool),
    /// Something the view shows changed.
    Redraw,
    /// The style picker should be hidden.
    HideFlyout,
    /// The panel is closed for good: drop what was built for it (thumbnails).
    Trim,
}

/// Timers are milliseconds on the caller's clock; 0 means unset.
#[derive(Debug, Default)]
#[expect(clippy::struct_excessive_bools, reason = "independent facts about the panel")]
pub(super) struct Machine {
    pub(super) open: bool,
    pub(super) interactive: bool,
    /// The pointer is coming: build the cards now, not in the first frame of the animation.
    pub(super) prewarmed: bool,
    /// The copy indicator is up.
    pub(super) flare: bool,
    pub(super) edge_hint: bool,
    pub(super) fullscreen: bool,
    pub(super) flyout: bool,
    /// Files from another program are over the panel.
    pub(super) external_drag: bool,
    /// One of our own cards is being dragged.
    pub(super) internal_drag: bool,
    pub(super) slider_active: bool,
    /// Near the edge or open: poll quickly.
    pub(super) fast: bool,
    /// Opened by key or tray and the pointer has not been over it yet.
    holding: bool,
    hint_fired: bool,
    dwell_start: u64,
    close_at: u64,
    pending_close: u64,
    flare_until: u64,
    hint_until: u64,
    proximity_exit: u64,
    position_changed: u64,
    retract_at: u64,
    trim_at: u64,
    out: Vec<Effect>,
}

impl Machine {
    pub(super) fn take(&mut self) -> Vec<Effect> {
        std::mem::take(&mut self.out)
    }

    /// The overlay window is hidden outright: a topmost window above a full-screen game keeps
    /// Windows composing it, which stutters. The key still opens the panel.
    pub(super) fn hidden(&self, config: &EdgeConfig) -> bool {
        self.fullscreen && config.suppress_in_fullscreen && !self.open
    }

    fn set_interactive(&mut self, on: bool) {
        if self.interactive != on {
            self.interactive = on;
            self.out.push(Effect::Interactive(on));
        }
    }

    fn open_now(&mut self) {
        self.close_at = 0;
        self.dwell_start = 0;
        self.pending_close = 0;
        self.trim_at = 0;
        self.set_interactive(true);
        if self.open {
            return;
        }
        self.open = true;
        self.flare = false;
        self.flare_until = 0;
        self.prewarmed = false;
        self.out.extend([Effect::Opened, Effect::Redraw]);
    }

    /// The pointer opened it (or something dragged over the edge).
    pub(super) fn open(&mut self) {
        self.holding = false;
        self.open_now();
    }

    /// The key or the tray opened it.
    pub(super) fn open_by_request(&mut self) {
        let was = self.open;
        self.open_now();
        if !was {
            self.holding = true;
        }
    }

    pub(super) fn close(&mut self, now: u64) {
        let was = self.open;
        self.open = false;
        self.holding = false;
        self.close_at = 0;
        self.pending_close = 0;
        self.retract_at = 0;
        if self.flyout {
            self.flyout = false;
            self.out.push(Effect::HideFlyout);
        }
        self.set_interactive(false);
        // The rows stay until the closing animation is done.
        self.trim_at = now + TRIM_MS;
        if was {
            self.out.push(Effect::Closed);
        }
        self.out.push(Effect::Redraw);
    }

    pub(super) fn toggle(&mut self, now: u64) {
        if self.open {
            self.close(now);
        } else {
            self.open_by_request();
        }
    }

    /// The style picker first, then the panel.
    fn close_staged(&mut self, now: u64) {
        if self.flyout {
            self.flyout = false;
            self.out.push(Effect::HideFlyout);
            self.pending_close = now + 300;
            return;
        }
        self.close(now);
    }

    fn held_open(&self) -> bool {
        self.slider_active || (self.external_drag && !self.internal_drag)
    }

    pub(super) fn schedule_close(&mut self, now: u64) {
        if self.held_open() || self.close_at != 0 {
            return;
        }
        let mut delay = GRACE_MS;
        if self.position_changed != 0 && now.saturating_sub(self.position_changed) < SETTLE_MS {
            delay = delay.max(SETTLE_MS - (now - self.position_changed));
        }
        self.close_at = now + delay;
    }

    pub(super) fn cancel_close(&mut self) {
        self.close_at = 0;
        self.pending_close = 0;
        self.position_changed = 0;
    }

    pub(super) fn position_changed(&mut self, now: u64) {
        self.position_changed = now;
    }

    /// Shows the panel for a moment to point out a new screen or edge.
    pub(super) fn pop_up(&mut self, now: u64, ms: u64) {
        let was = self.open;
        self.open();
        if !was {
            self.retract_at = now + ms;
        }
    }

    /// A new copy was captured (or a style was picked): raise the indicator.
    pub(super) fn flare(&mut self, now: u64, config: &EdgeConfig) {
        if !config.show_copy_indicator {
            return;
        }
        self.flare_until = now + FLARE_MS;
        self.flare = true;
        self.out.push(Effect::Redraw);
    }

    pub(super) fn set_fullscreen(&mut self, now: u64, active: bool, config: &EdgeConfig) {
        let was = std::mem::replace(&mut self.fullscreen, active);
        if active && !was && config.suppress_in_fullscreen && config.hover_activation && self.open {
            self.close(now);
        }
        if active != was {
            self.out.push(Effect::Redraw);
        }
    }

    pub(super) fn expire(&mut self, now: u64) {
        let due = |at: &mut u64| {
            let hit = *at != 0 && now >= *at;
            if hit {
                *at = 0;
            }
            hit
        };
        if due(&mut self.flare_until) {
            self.flare = false;
            self.out.push(Effect::Redraw);
        }
        if due(&mut self.hint_until) {
            self.edge_hint = false;
            self.out.push(Effect::Redraw);
        }
        if due(&mut self.pending_close) && self.open {
            self.close(now);
        }
        if due(&mut self.close_at) && self.open && !self.held_open() {
            self.close_staged(now);
        }
        if due(&mut self.retract_at) {
            self.close(now);
        }
        if due(&mut self.trim_at) && !self.open {
            self.prewarmed = false;
            self.out.extend([Effect::Trim, Effect::Redraw]);
        }
    }

    fn adapt_speed(&mut self, now: u64, distance: f64) {
        if distance <= FAST_PROXIMITY || self.open {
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

    /// Whether the pointer is on the panel; elsewhere the wide window lets clicks through.
    fn wants_mouse(&self, x: f64, y: f64, blade: &Blade) -> bool {
        if self.external_drag || self.internal_drag || self.slider_active {
            return true;
        }
        // Slack so the edge of a shadow does not flicker the hit state.
        let m = 4.0;
        x >= -BUFFER
            && x <= BLADE_WIDTH + m
            && y >= blade.panel_top - m
            && y <= blade.panel_bottom + m
    }

    /// The pointer: `x` from the sticky edge of the window, `y` from its top, logical pixels.
    pub(super) fn pointer(&mut self, now: u64, x: f64, y: f64, config: &EdgeConfig, blade: &Blade) {
        if config.suppress_in_fullscreen && self.fullscreen && !self.open {
            return;
        }
        self.adapt_speed(now, x);
        let hot = config.hot_zone_width as f64;
        let near_edge = x >= -BUFFER && x <= hot + 25.0;
        let in_zone = y >= blade.trigger_top && y <= blade.trigger_bottom;
        if !near_edge {
            self.hint_fired = false;
        }
        if near_edge && !self.open && config.hover_activation {
            // Dropped again 0.6 s after the pointer leaves without opening.
            self.trim_at = now + TRIM_MS;
            if !self.prewarmed {
                self.prewarmed = true;
                self.out.push(Effect::Redraw);
            }
        }
        if near_edge
            && !in_zone
            && !self.open
            && config.hover_activation
            && config.show_edge_location_hint
            && !self.hint_fired
        {
            self.hint_fired = true;
            self.hint_until = now + HINT_MS;
            self.edge_hint = true;
            self.out.push(Effect::Redraw);
        }
        // Opening: rest in the trigger strip.
        if x >= -BUFFER && x <= hot && in_zone && !self.open && config.hover_activation {
            if self.hint_until != 0 {
                self.hint_until = 0;
                self.edge_hint = false;
            }
            self.cancel_close();
            if self.dwell_start == 0 {
                self.dwell_start = now;
            } else if now - self.dwell_start >= DWELL_MS {
                self.open();
            }
            return;
        }
        self.dwell_start = 0;
        if !self.open {
            return;
        }
        let over = self.wants_mouse(x, y, blade);
        self.set_interactive(over);

        let (keep, start) = if self.flyout {
            (PREVIEW_WIDE - 15.0, PREVIEW_WIDE + 20.0)
        } else {
            (KEEP_OPEN, START_CLOSE)
        };
        let inside_y = if self.flyout && x > KEEP_OPEN {
            let top = blade.panel_top + (blade.panel_height - FLYOUT_HEIGHT) / 2.0;
            y >= top - 24.0 && y <= top + FLYOUT_HEIGHT + 24.0
        } else {
            (y - blade.mid).abs() <= blade.panel_height / 2.0 + 24.0
        };
        if x >= -BUFFER && x <= keep && inside_y {
            self.holding = false;
            self.cancel_close();
            return;
        }
        if !self.holding && (x > start || x < -BUFFER || !inside_y) {
            self.schedule_close(now);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::geometry::blade_layout;
    use super::*;

    fn setup() -> (Machine, EdgeConfig, Blade) {
        let c = EdgeConfig::default();
        let b = blade_layout(1000.0, &c);
        (Machine::default(), c, b)
    }

    #[test]
    fn resting_at_the_edge_opens_and_leaving_closes() {
        let (mut m, c, b) = setup();
        m.pointer(100, 1.0, 500.0, &c, &b);
        assert!(!m.open, "one sample is not a rest");
        m.pointer(150, 1.0, 500.0, &c, &b);
        assert!(m.open);
        assert!(m.take().contains(&Effect::Opened));
        m.pointer(200, 600.0, 500.0, &c, &b);
        m.expire(300);
        assert!(m.open, "the grace period");
        m.expire(451);
        assert!(!m.open);
        let effects = m.take();
        assert!(effects.contains(&Effect::Closed));
        assert!(effects.contains(&Effect::Interactive(false)));
        m.expire(2000);
        assert!(m.take().contains(&Effect::Trim));
    }

    #[test]
    fn coming_back_in_time_keeps_it_open() {
        let (mut m, c, b) = setup();
        m.open();
        m.pointer(100, 600.0, 500.0, &c, &b);
        m.pointer(200, 100.0, 500.0, &c, &b);
        m.expire(1000);
        assert!(m.open);
    }

    #[test]
    fn opened_by_key_waits_for_the_pointer() {
        let (mut m, c, b) = setup();
        m.toggle(10);
        m.pointer(100, 900.0, 500.0, &c, &b);
        m.expire(5000);
        assert!(m.open, "the pointer was never over it");
        assert!(!m.interactive, "clicks elsewhere pass through");
        m.pointer(5100, 100.0, 500.0, &c, &b);
        assert!(m.interactive);
        m.pointer(5200, 900.0, 500.0, &c, &b);
        m.expire(5600);
        assert!(!m.open);
    }

    #[test]
    fn full_screen_hides_and_ignores_the_edge() {
        let (mut m, c, b) = setup();
        m.set_fullscreen(10, true, &c);
        assert!(m.hidden(&c));
        m.pointer(100, 1.0, 500.0, &c, &b);
        m.pointer(200, 1.0, 500.0, &c, &b);
        assert!(!m.open);
        m.toggle(300);
        assert!(m.open && !m.hidden(&c), "the key still opens it");
    }

    #[test]
    fn a_full_screen_app_closes_the_panel() {
        let (mut m, c, _) = setup();
        m.open();
        m.set_fullscreen(10, true, &c);
        assert!(!m.open);
    }

    #[test]
    fn outside_the_strip_only_hints() {
        let (mut m, c, b) = setup();
        m.pointer(100, 1.0, 20.0, &c, &b);
        m.pointer(200, 1.0, 20.0, &c, &b);
        assert!(m.edge_hint && !m.open);
        m.expire(500);
        assert!(!m.edge_hint);
    }

    #[test]
    fn the_indicator_goes_away_and_can_be_turned_off() {
        let (mut m, mut c, _) = setup();
        m.flare(10, &c);
        assert!(m.flare);
        m.expire(10 + FLARE_MS);
        assert!(!m.flare);
        c.show_copy_indicator = false;
        m.flare(5000, &c);
        assert!(!m.flare);
    }

    #[test]
    fn a_drag_from_elsewhere_holds_it_open() {
        let (mut m, c, b) = setup();
        m.open();
        m.external_drag = true;
        m.pointer(100, 900.0, 500.0, &c, &b);
        m.expire(5000);
        assert!(m.open);
    }
}
