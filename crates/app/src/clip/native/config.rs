//! The settings the Windows part reads. ported from Tinycast EdgeDrop (owner's own project):
//! `model.go` (`Settings`).
//!
//! Field names serialize as EdgeDrop wrote them, so its `settings.json` loads into this as it is
//! (fields that belong to the history or the panel are ignored).

use serde::{Deserialize, Serialize};

use super::geometry::RectI;

/// The look of the copy indicator.
pub(crate) const STYLES: [(&str, &str); 4] = [
    ("logo", "Logo"),
    ("check", "Dấu tích"),
    ("copy", "Sao chép"),
    ("sparkle", "Lấp lánh"),
];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
#[expect(clippy::struct_excessive_bools, reason = "one flag per switch in Settings")]
pub(crate) struct EdgeConfig {
    /// Height of the strip that opens the panel, as a share of the screen (0.2 to 0.6).
    pub(crate) hot_zone_height: f64,
    /// Its width in logical pixels.
    pub(crate) hot_zone_width: i64,
    /// Height of the panel, as a share of the screen (0.3 to 1).
    pub(crate) panel_height: f64,
    /// Where the panel sits along the edge: 0 top, 1 bottom.
    pub(crate) vertical_offset: f64,
    /// Where the strip sits along the panel: `top`, `center`, `bottom`.
    pub(crate) trigger_alignment: String,
    /// `left` or `right`.
    pub(crate) stick_position: String,
    pub(crate) stick_display_id: Option<i64>,
    pub(crate) stick_display_work_area: Option<RectI>,
    pub(crate) stick_display_scale_factor: Option<f64>,
    /// Resting the pointer at the edge opens the panel.
    pub(crate) hover_activation: bool,
    /// Hide while a full-screen app or a game is in front.
    pub(crate) suppress_in_fullscreen: bool,
    pub(crate) show_copy_indicator: bool,
    /// One of [`STYLES`].
    pub(crate) copy_indicator_style: String,
    /// A short mark when the pointer touches the edge outside the strip.
    pub(crate) show_edge_location_hint: bool,
    pub(crate) sound_effects: bool,
    /// Watching the clipboard is paused.
    pub(crate) incognito: bool,
    /// The global key, as Arke stores shortcuts (`alt-c`); empty means none.
    pub(crate) hotkey: String,
}

impl Default for EdgeConfig {
    fn default() -> Self {
        Self {
            hot_zone_height: 0.25,
            hot_zone_width: 3,
            panel_height: 0.5,
            vertical_offset: 0.5,
            trigger_alignment: "center".into(),
            stick_position: "left".into(),
            stick_display_id: None,
            stick_display_work_area: None,
            stick_display_scale_factor: None,
            hover_activation: true,
            suppress_in_fullscreen: true,
            show_copy_indicator: true,
            copy_indicator_style: "logo".into(),
            show_edge_location_hint: true,
            sound_effects: true,
            incognito: false,
            hotkey: "alt-c".into(),
        }
    }
}

impl EdgeConfig {
    pub(crate) fn is_right(&self) -> bool {
        self.stick_position == "right"
    }

    /// Puts every value in its allowed range.
    pub(crate) fn clamp(&mut self) {
        let finite = |v: f64, or: f64| if v.is_finite() { v } else { or };
        self.hot_zone_height = finite(self.hot_zone_height, 0.25).clamp(0.2, 0.6);
        if self.hot_zone_width <= 0 {
            self.hot_zone_width = 3;
        }
        if !(0.3..=1.0).contains(&self.panel_height) {
            self.panel_height = 0.5;
        }
        self.vertical_offset = finite(self.vertical_offset, 0.5).clamp(0.0, 1.0);
        if !matches!(self.trigger_alignment.as_str(), "top" | "center" | "bottom") {
            self.trigger_alignment = "center".into();
        }
        if !matches!(self.stick_position.as_str(), "left" | "right") {
            self.stick_position = "left".into();
        }
        if !STYLES.iter().any(|(s, _)| *s == self.copy_indicator_style) {
            self.copy_indicator_style = "logo".into();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_edge_drop_settings_and_clamps() {
        let json = r##"{"hotZoneHeight":0.9,"stickPosition":"right","copyIndicatorStyle":"nope",
            "stickDisplayId":42,"stickDisplayWorkArea":{"x":0,"y":0,"width":1920,"height":1032},
            "historyLimit":500,"backgroundColor":"#000000","soundEffects":false}"##;
        let mut c: EdgeConfig = serde_json::from_str(json).unwrap_or_default();
        c.clamp();
        assert!(c.is_right());
        assert_eq!(c.hot_zone_height, 0.6);
        assert_eq!(c.copy_indicator_style, "logo");
        assert_eq!(c.stick_display_id, Some(42));
        assert!(!c.sound_effects);
        assert_eq!(c.hotkey, "alt-c", "a key EdgeDrop never wrote keeps its default");
    }
}
