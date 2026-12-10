//! Where Clip's small windows go and what the pointer's position means. ported from Tinycast
//! EdgeDrop (owner's own project): `core.go` (`reposition`), `native.go` (`DisplayList`).
//! The screen choice and the blade's layout are `clip/format.rs`'s. No Win32 here.

use crate::clip::format::{self, Blade, Monitor};
use crate::clip::model::{RectI, Settings};

/// The window the indicator is drawn in, logical pixels wide.
pub(super) const INDICATOR_WIDTH: f64 = 75.0;
/// The style picker's size.
pub(super) const FLYOUT_WIDTH: f64 = 280.0;
pub(super) const FLYOUT_HEIGHT: f64 = 300.0;
/// Its distance from the edge: clear of the indicator, so the choice can be seen.
const FLYOUT_INSET: f64 = INDICATOR_WIDTH + 21.0;

/// FNV-1a 64 of the device name (`\\.\DISPLAY1`), cut to 31 bits: the ids EdgeDrop saved.
pub(super) fn monitor_id(device: &str) -> i64 {
    let hash = device.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
    });
    (hash & 0x7fff_ffff).cast_signed()
}

/// The chosen screen and the layout along its edge.
#[derive(Clone, Debug, Default)]
pub(super) struct Spot {
    pub(super) display: i64,
    pub(super) work: RectI,
    pub(super) scale: f64,
    pub(super) right: bool,
    /// Logical pixels from the top of the work area.
    pub(super) blade: Blade,
}

impl Spot {
    pub(super) fn new(monitors: &[Monitor], s: &Settings) -> Self {
        let chosen = format::resolve_display(
            monitors,
            s.stick_display_id,
            s.stick_display_work_area,
            s.stick_display_scale_factor,
            None,
        );
        let (display, work, scale) = chosen.map_or(
            (0, RectI { x: 0, y: 0, width: 1920, height: 1040 }, 1.0),
            |m| (m.id, m.work_area, m.scale.max(0.5)),
        );
        let blade = format::blade_layout(
            f64::from(work.height) / scale,
            s.panel_height,
            s.vertical_offset,
            s.hot_zone_height,
            &s.trigger_alignment,
        );
        Self { display, work, scale, right: s.is_right(), blade }
    }

    fn physical(&self, logical: f64) -> i32 {
        (logical * self.scale).round() as i32
    }

    /// A screen point as logical pixels from the sticky edge and from the top; `None` when it
    /// is far away.
    pub(super) fn local(&self, px: i32, py: i32) -> Option<(f64, f64)> {
        let from_edge = if self.right {
            self.work.x + self.work.width - px
        } else {
            px - self.work.x
        };
        let from_top = py - self.work.y;
        let near = |v: i32| (-5000..=15000).contains(&v);
        (near(from_edge) && near(from_top)).then(|| {
            (
                f64::from(from_edge) / self.scale,
                f64::from(from_top) / self.scale,
            )
        })
    }

    fn against_edge(&self, inset: f64, width: f64, top: f64, height: f64) -> RectI {
        let (inset, width) = (self.physical(inset), self.physical(width));
        let x = if self.right {
            self.work.x + self.work.width - inset - width
        } else {
            self.work.x + inset
        };
        RectI {
            x,
            y: self.work.y + self.physical(top),
            width,
            height: self.physical(height),
        }
    }

    /// The indicator's window: beside the trigger strip.
    pub(super) fn indicator(&self) -> RectI {
        self.against_edge(0.0, INDICATOR_WIDTH, self.blade.trigger_top, self.blade.trigger_h)
    }

    /// The style picker: a little in from the edge, centred on the panel's place.
    pub(super) fn flyout(&self) -> RectI {
        let top = self.blade.panel_top + (self.blade.panel_h - FLYOUT_HEIGHT) / 2.0;
        self.against_edge(FLYOUT_INSET, FLYOUT_WIDTH, top.max(0.0), FLYOUT_HEIGHT)
    }
}

/// A screen as the tray menu lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct DisplayEntry {
    pub(super) id: i64,
    pub(super) label: String,
    pub(super) current: bool,
}

pub(super) fn display_list(monitors: &[Monitor], current: i64) -> Vec<DisplayEntry> {
    monitors
        .iter()
        .enumerate()
        .map(|(i, m)| {
            let friendly = m.friendly.trim();
            let name = match (friendly.is_empty(), m.is_primary) {
                (true, true) => "Màn hình chính".to_owned(),
                (true, false) => format!("Màn hình {}", i + 1),
                (false, true) => format!("{friendly} (chính)"),
                (false, false) => friendly.to_owned(),
            };
            DisplayEntry {
                id: m.id,
                label: format!("{name} {}×{}", m.bounds.width, m.bounds.height),
                current: m.id == current,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen() -> Monitor {
        let bounds = RectI { x: 0, y: 0, width: 2880, height: 1800 };
        Monitor {
            id: 7,
            bounds,
            work_area: RectI { height: 1500, ..bounds },
            scale: 1.5,
            is_primary: true,
            friendly: String::new(),
        }
    }

    #[test]
    fn the_indicator_hugs_the_chosen_edge_at_150_percent() {
        let mut s = Settings::default();
        let left = Spot::new(&[screen()], &s);
        // 1000 logical high: the strip is 375 to 625.
        assert_eq!(left.indicator(), RectI { x: 0, y: 563, width: 113, height: 375 });
        assert_eq!(left.local(3, 750), Some((2.0, 500.0)));
        s.stick_position = "right".into();
        let right = Spot::new(&[screen()], &s);
        assert_eq!(right.indicator().x, 2880 - 113);
        assert_eq!(right.local(2877, 750), Some((2.0, 500.0)));
        assert!(right.flyout().x + right.flyout().width < right.indicator().x);
    }

    #[test]
    fn monitor_ids_match_edge_drop() {
        // Go: fnv.New64a() over the device name, & 0x7fffffff.
        assert_eq!(monitor_id(""), (0xcbf2_9ce4_8422_2325_u64 & 0x7fff_ffff) as i64);
        assert_ne!(monitor_id(r"\\.\DISPLAY1"), monitor_id(r"\\.\DISPLAY2"));
    }
}
