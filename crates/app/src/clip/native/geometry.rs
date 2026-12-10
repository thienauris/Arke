//! Screens and where the panel sits on them. ported from Tinycast EdgeDrop (owner's own
//! project): `format.go` (`ResolveDisplay`, `BladeLayout`) and `native.go` (`DisplayList`).
//! No Win32 here, so it is all testable.

use serde::{Deserialize, Serialize};

use super::config::EdgeConfig;

/// The overlay window's width in logical pixels. It never resizes.
pub(crate) const WINDOW_WIDTH: f64 = 384.0;
/// The panel's own width inside it.
pub(crate) const BLADE_WIDTH: f64 = 270.0;
/// The style picker's size.
pub(crate) const FLYOUT_WIDTH: f64 = 280.0;
pub(crate) const FLYOUT_HEIGHT: f64 = 300.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct RectI {
    pub(crate) x: i32,
    pub(crate) y: i32,
    pub(crate) width: i32,
    pub(crate) height: i32,
}

impl RectI {
    pub(crate) fn contains(&self, px: i32, py: i32) -> bool {
        px >= self.x && px < self.x + self.width && py >= self.y && py < self.y + self.height
    }
}

/// One screen, in physical pixels.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Monitor {
    /// Stable across restarts: a hash of the device name, the same as EdgeDrop stored.
    pub(crate) id: i64,
    pub(crate) bounds: RectI,
    pub(crate) work: RectI,
    /// Physical pixels per logical pixel.
    pub(crate) scale: f64,
    pub(crate) primary: bool,
    pub(crate) name: String,
}

/// FNV-1a 64 of the device name (`\\.\DISPLAY1`), cut to 31 bits.
pub(crate) fn monitor_id(device: &str) -> i64 {
    let hash = device.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
    });
    (hash & 0x7fff_ffff).cast_signed()
}

/// Windows shifts work-area origins by a few pixels after DWM restarts or driver updates.
const TOLERANCE: i32 = 8;

fn roughly(a: RectI, b: RectI) -> bool {
    [a.x - b.x, a.y - b.y, a.width - b.width, a.height - b.height]
        .iter()
        .all(|d| d.abs() <= TOLERANCE)
}

/// The screen to stick to: the saved id, else the saved work area, else (nothing saved) the one
/// nearest `at`, else the primary one.
pub(crate) fn resolve_display<'a>(
    monitors: &'a [Monitor],
    config: &EdgeConfig,
    at: Option<(i32, i32)>,
) -> Option<&'a Monitor> {
    let id = config.stick_display_id;
    if let Some(m) = monitors.iter().find(|m| Some(m.id) == id) {
        return Some(m);
    }
    if let Some(saved) = config.stick_display_work_area {
        let close: Vec<&Monitor> = monitors.iter().filter(|m| roughly(m.work, saved)).collect();
        let same_scale = close.iter().find(|m| {
            config
                .stick_display_scale_factor
                .is_some_and(|s| (m.scale - s).abs() < 1e-6)
        });
        if let Some(m) = same_scale.or_else(|| close.first()) {
            return Some(m);
        }
    }
    if id.is_none()
        && let Some((x, y)) = at
    {
        return monitors.iter().min_by_key(|m| {
            let dx = i64::from(m.work.x + m.work.width / 2 - x);
            let dy = i64::from(m.work.y + m.work.height / 2 - y);
            dx * dx + dy * dy
        });
    }
    monitors.iter().find(|m| m.primary).or_else(|| monitors.first())
}

/// The vertical layout inside the window, in logical pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Blade {
    pub(crate) panel_height: f64,
    pub(crate) mid: f64,
    pub(crate) panel_top: f64,
    pub(crate) panel_bottom: f64,
    pub(crate) trigger_height: f64,
    pub(crate) trigger_top: f64,
    pub(crate) trigger_bottom: f64,
}

pub(crate) fn blade_layout(window_height: f64, config: &EdgeConfig) -> Blade {
    let fraction = if config.panel_height > 0.0 {
        config.panel_height
    } else {
        0.6
    };
    let hot = if config.hot_zone_height > 0.0 {
        config.hot_zone_height
    } else {
        0.25
    };
    let panel = window_height * fraction;
    let (low, high) = (panel / 2.0, window_height - panel / 2.0);
    let mid = low + config.vertical_offset * (high - low);
    let (top, bottom) = (mid - panel / 2.0, mid + panel / 2.0);
    let trigger = panel.min(window_height * hot);
    let (trigger_top, trigger_bottom) = match config.trigger_alignment.as_str() {
        "top" => (top, top + trigger),
        "bottom" => (bottom - trigger, bottom),
        _ => (mid - trigger / 2.0, mid + trigger / 2.0),
    };
    Blade {
        panel_height: panel,
        mid,
        panel_top: top,
        panel_bottom: bottom,
        trigger_height: trigger,
        trigger_top,
        trigger_bottom,
    }
}

/// The overlay window's rectangle on `monitor`: a full-height strip on the chosen side of the
/// work area.
pub(crate) fn window_rect(monitor: &Monitor, right: bool) -> RectI {
    let width = (WINDOW_WIDTH * monitor.scale).round() as i32;
    let x = if right {
        monitor.work.x + monitor.work.width - width
    } else {
        monitor.work.x
    };
    RectI {
        x,
        y: monitor.work.y,
        width,
        height: monitor.work.height,
    }
}

/// The style picker's rectangle: beside the panel, centred on it.
pub(crate) fn flyout_rect(window: RectI, scale: f64, blade: &Blade, right: bool) -> RectI {
    let width = (FLYOUT_WIDTH * scale).round() as i32;
    let height = (FLYOUT_HEIGHT * scale).round() as i32;
    let beside = ((BLADE_WIDTH + 12.0) * scale).round() as i32;
    let x = if right {
        window.x + window.width - beside - width
    } else {
        window.x + beside
    };
    let top = blade.panel_top + (blade.panel_height - FLYOUT_HEIGHT) / 2.0;
    RectI {
        x,
        y: window.y + (top * scale).round() as i32,
        width,
        height,
    }
}

/// A screen as the tray menu and Settings list it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DisplayEntry {
    pub(crate) id: i64,
    pub(crate) label: String,
    pub(crate) current: bool,
}

pub(crate) fn display_list(monitors: &[Monitor], current: i64) -> Vec<DisplayEntry> {
    monitors
        .iter()
        .enumerate()
        .map(|(i, m)| {
            let friendly = m.name.trim();
            let name = match (friendly.is_empty(), m.primary) {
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

    fn monitor(id: i64, x: i32, scale: f64, primary: bool) -> Monitor {
        let bounds = RectI { x, y: 0, width: 2880, height: 1800 };
        Monitor {
            id,
            bounds,
            work: RectI { height: 1728, ..bounds },
            scale,
            primary,
            name: String::new(),
        }
    }

    #[test]
    fn display_is_found_by_id_then_area_then_nearest() {
        let list = [monitor(1, 0, 1.5, true), monitor(2, 2880, 1.0, false)];
        let mut c = EdgeConfig {
            stick_display_id: Some(2),
            ..EdgeConfig::default()
        };
        assert_eq!(resolve_display(&list, &c, None).map(|m| m.id), Some(2));
        // The id changed (a new cable): the saved work area still finds it.
        c.stick_display_id = Some(99);
        c.stick_display_work_area = Some(RectI { x: 2883, y: 0, width: 2880, height: 1728 });
        assert_eq!(resolve_display(&list, &c, None).map(|m| m.id), Some(2));
        // Gone altogether: the primary.
        c.stick_display_work_area = None;
        assert_eq!(resolve_display(&list, &c, Some((4000, 10))).map(|m| m.id), Some(1));
        // Nothing saved: where the window already is.
        c.stick_display_id = None;
        assert_eq!(resolve_display(&list, &c, Some((4000, 10))).map(|m| m.id), Some(2));
    }

    #[test]
    fn window_hugs_the_chosen_edge_at_150_percent() {
        let m = monitor(1, 0, 1.5, true);
        assert_eq!(window_rect(&m, false), RectI { x: 0, y: 0, width: 576, height: 1728 });
        assert_eq!(window_rect(&m, true).x, 2880 - 576);
    }

    #[test]
    fn blade_and_trigger_follow_offset_and_alignment() {
        let mut c = EdgeConfig::default();
        let b = blade_layout(1000.0, &c);
        assert_eq!((b.panel_top, b.panel_bottom), (250.0, 750.0));
        assert_eq!((b.trigger_top, b.trigger_bottom), (375.0, 625.0));
        c.vertical_offset = 0.0;
        c.trigger_alignment = "top".into();
        let b = blade_layout(1000.0, &c);
        assert_eq!((b.panel_top, b.trigger_top, b.trigger_bottom), (0.0, 0.0, 250.0));
    }

    #[test]
    fn monitor_ids_match_edge_drop() {
        // Go: fnv.New64a() over the device name, & 0x7fffffff.
        assert_eq!(monitor_id(""), (0xcbf2_9ce4_8422_2325_u64 & 0x7fff_ffff) as i64);
        assert_ne!(monitor_id(r"\\.\DISPLAY1"), monitor_id(r"\\.\DISPLAY2"));
    }
}
