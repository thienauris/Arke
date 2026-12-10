//! What Clip keeps: history items, settings, ids and folders.
//! ported from Tinycast EdgeDrop (owner's own project): `model.go`
//!
//! The JSON is EdgeDrop's (camelCase, item data tagged by `kind`), so its history loads as is.

use std::hash::BuildHasher;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use super::format;

/// One stored picture: `<images>/<image_id>.<ext>`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ImageRef {
    pub image_id: String,
    pub width: u32,
    pub height: u32,
    pub bytes: u64,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub ext: String,
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// The content of an item.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum ItemData {
    Text {
        #[serde(default)]
        text: String,
        /// Rich HTML (a fragment), kept only to paste formatting; at most 64 KB.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        html: Option<String>,
        #[serde(rename = "isUrl", default, skip_serializing_if = "is_false")]
        is_url: bool,
        #[serde(rename = "isColor", default, skip_serializing_if = "is_false")]
        is_color: bool,
    },
    Image(ImageRef),
    ImageCollection {
        #[serde(default)]
        images: Vec<ImageRef>,
    },
    Files {
        #[serde(default)]
        paths: Vec<String>,
    },
}

/// The four kinds of [`ItemData`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ClipKind {
    #[default]
    Text,
    Image,
    ImageCollection,
    Files,
}

impl ItemData {
    /// A text item; whether it is a link or a colour is worked out here.
    pub fn text(text: impl Into<String>, html: Option<String>) -> Self {
        let text = text.into();
        let is_url = format::is_url_text(&text);
        let is_color = format::is_color_hex(&text);
        Self::Text { text, html, is_url, is_color }
    }

    pub fn files<S: Into<String>>(paths: impl IntoIterator<Item = S>) -> Self {
        Self::Files { paths: paths.into_iter().map(Into::into).collect() }
    }

    pub fn kind(&self) -> ClipKind {
        match self {
            Self::Text { .. } => ClipKind::Text,
            Self::Image(_) => ClipKind::Image,
            Self::ImageCollection { .. } => ClipKind::ImageCollection,
            Self::Files { .. } => ClipKind::Files,
        }
    }

    /// Every stored picture of an image or a collection.
    pub fn image_refs(&self) -> &[ImageRef] {
        match self {
            Self::Image(r) => std::slice::from_ref(r),
            Self::ImageCollection { images } => images,
            _ => &[],
        }
    }

    /// The stable, content-based key used for deduplication.
    pub fn signature(&self) -> String {
        match self {
            Self::Text { text, .. } => format!("text|{text}"),
            Self::Image(r) => format!("image|{}", r.image_id),
            Self::ImageCollection { images } => {
                let ids: Vec<&str> = images.iter().map(|r| r.image_id.as_str()).collect();
                format!("image-collection|{}", ids.join(","))
            }
            Self::Files { paths } => format!("files|{}", paths.join("\n")),
        }
    }

    /// An image, a collection, or a bundle made only of image files.
    pub fn is_image_like(&self) -> bool {
        match self {
            Self::Image(_) | Self::ImageCollection { .. } => true,
            Self::Files { paths } => !paths.is_empty() && paths.iter().all(|p| format::is_image_path(p)),
            Self::Text { .. } => false,
        }
    }
}

/// One entry of the history.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipItem {
    pub id: String,
    /// Always `data.kind()`; not stored.
    #[serde(skip)]
    pub kind: ClipKind,
    /// When it was last copied, unix milliseconds.
    #[serde(rename = "capturedAt", default)]
    pub created: i64,
    #[serde(default)]
    pub pinned: bool,
    pub data: ItemData,
    /// How many times this content was copied.
    #[serde(rename = "hitCount", default)]
    pub hits: u32,
}

impl ClipItem {
    pub fn new(data: ItemData) -> Self {
        Self { id: new_id(), kind: data.kind(), created: now_ms(), pinned: false, data, hits: 1 }
    }

    /// Replaces the content, keeping `kind` right.
    pub fn set_data(&mut self, data: ItemData) {
        self.kind = data.kind();
        self.data = data;
    }
}

/// A card (or one picture/file inside it) being dragged; also what [`super::store::ClipStore::split`] takes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DragRequest {
    pub id: String,
    /// Files of a bundle, when only those are dragged.
    pub paths: Vec<String>,
    /// One picture of a collection, when only that is dragged.
    pub image_id: Option<String>,
    /// Where a split puts the new card: before the old one instead of after it.
    pub before: bool,
}

impl DragRequest {
    pub fn is_subitem(&self) -> bool {
        self.image_id.is_some() || !self.paths.is_empty()
    }
}

/// The chips above the list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Filter {
    #[default]
    All,
    Text,
    Links,
    Images,
    Files,
}

impl Filter {
    pub const ALL: [Self; 5] = [Self::All, Self::Text, Self::Links, Self::Images, Self::Files];

    /// The key EdgeDrop used in `ui-state.json`.
    pub fn key(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Text => "text",
            Self::Links => "link",
            Self::Images => "image",
            Self::Files => "file",
        }
    }

    pub fn matches(self, d: &ItemData) -> bool {
        match self {
            Self::All => true,
            Self::Text => matches!(d, ItemData::Text { is_url: false, .. }),
            Self::Links => matches!(d, ItemData::Text { is_url: true, .. }),
            Self::Images => d.is_image_like(),
            Self::Files => matches!(d, ItemData::Files { .. }) && !d.is_image_like(),
        }
    }
}

/// A rectangle in physical pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RectI {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// `<data dir>/settings.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    /// Off: nothing is recorded, no key, no edge, no indicator. The history stays.
    pub enabled: bool,
    pub hot_zone_height: f64,
    pub hot_zone_width: i32,
    pub history_limit: i64,
    pub panel_height: f64,
    pub incognito: bool,
    pub launch_at_login: bool,
    pub reduce_motion: bool,
    pub clear_unpinned_on_restart: bool,
    pub auto_delete_hours: f64,
    pub ui_style: String,
    pub tutorial_completed: bool,
    /// `"left"` or `"right"`.
    pub stick_position: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stick_display_id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stick_display_work_area: Option<RectI>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stick_display_scale_factor: Option<f64>,
    pub bounce_animation: bool,
    pub suppress_in_fullscreen: bool,
    pub show_copy_indicator: bool,
    /// `"logo"`, `"check"`, `"copy"` or `"sparkle"`.
    pub copy_indicator_style: String,
    pub vertical_offset: f64,
    /// `"top"`, `"center"` or `"bottom"`.
    pub trigger_alignment: String,
    pub show_edge_location_hint: bool,
    pub sound_effects: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_seen_changelog_version: Option<String>,
    pub hover_activation: bool,
    pub font_size_scale: f64,
    pub auto_updates: bool,
    pub language: String,
    pub background_color: String,
    pub custom_colors: Vec<String>,
    /// The global key that shows and hides the panel, as Arke stores shortcuts; empty = none.
    pub hotkey: String,
}

pub const MAX_CUSTOM_COLORS: usize = 12;

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: true,
            hot_zone_height: 0.25,
            hot_zone_width: 3,
            history_limit: 500,
            panel_height: 0.5,
            incognito: false,
            launch_at_login: true,
            reduce_motion: false,
            clear_unpinned_on_restart: false,
            auto_delete_hours: 0.0,
            ui_style: "modern".into(),
            tutorial_completed: false,
            stick_position: "left".into(),
            stick_display_id: None,
            stick_display_work_area: None,
            stick_display_scale_factor: None,
            bounce_animation: false,
            suppress_in_fullscreen: true,
            show_copy_indicator: true,
            copy_indicator_style: "logo".into(),
            vertical_offset: 0.5,
            trigger_alignment: "center".into(),
            show_edge_location_hint: true,
            sound_effects: true,
            last_seen_changelog_version: None,
            hover_activation: true,
            font_size_scale: 1.0,
            auto_updates: true,
            language: "system".into(),
            background_color: "#000000".into(),
            custom_colors: Vec::new(),
            hotkey: "alt-c".into(),
        }
    }
}

/// `"#abc"`, `"abc"`, `"#AABBCC"`, `"aabbcc"` → `"#AABBCC"`; anything else is `None`.
pub fn normalize_hex(s: &str) -> Option<String> {
    let h = s.trim().trim_start_matches('#');
    if !h.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let full: String = match h.len() {
        3 => h.chars().flat_map(|c| [c, c]).collect(),
        6 => h.to_owned(),
        _ => return None,
    };
    Some(format!("#{}", full.to_ascii_uppercase()))
}

impl Settings {
    pub fn is_right(&self) -> bool {
        self.stick_position == "right"
    }

    /// The history cap as the store takes it.
    pub fn limit(&self) -> usize {
        usize::try_from(self.history_limit.max(1)).unwrap_or(1)
    }

    /// Brings every value into range.
    pub fn clamp(&mut self) {
        let finite_or = |v: f64, d: f64| if v.is_finite() { v } else { d };
        self.hot_zone_height = finite_or(self.hot_zone_height, 0.25).clamp(0.2, 0.6);
        self.history_limit = self.history_limit.clamp(50, 2000);
        if !(self.auto_delete_hours >= 0.0) {
            self.auto_delete_hours = 0.0;
        }
        self.vertical_offset = finite_or(self.vertical_offset, 0.5).clamp(0.0, 1.0);
        if !["modern", "compact"].contains(&self.ui_style.as_str()) {
            self.ui_style = "modern".into();
        }
        if !["top", "center", "bottom"].contains(&self.trigger_alignment.as_str()) {
            self.trigger_alignment = "center".into();
        }
        if self.language.trim().is_empty() {
            self.language = "system".into();
        }
        if !["left", "right"].contains(&self.stick_position.as_str()) {
            self.stick_position = "left".into();
        }
        if !["logo", "check", "copy", "sparkle"].contains(&self.copy_indicator_style.as_str()) {
            self.copy_indicator_style = "logo".into();
        }
        if self.hot_zone_width <= 0 {
            self.hot_zone_width = 3;
        }
        if !(0.3..=1.0).contains(&self.panel_height) {
            self.panel_height = 0.5;
        }
        if !(0.5..=2.0).contains(&self.font_size_scale) {
            self.font_size_scale = 1.0;
        }
        self.background_color = normalize_hex(&self.background_color).unwrap_or_else(|| "#000000".into());
        let mut colors: Vec<String> = Vec::new();
        for c in self.custom_colors.iter().filter_map(|c| normalize_hex(c)) {
            if !colors.contains(&c) {
                colors.push(c);
            }
        }
        let extra = colors.len().saturating_sub(MAX_CUSTOM_COLORS);
        colors.drain(..extra);
        self.custom_colors = colors;
    }

    /// Reads `dir/settings.json` over the defaults; a bad file never takes the app down.
    pub fn load(dir: &Path) -> Self {
        let mut s: Self = std::fs::read(dir.join("settings.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        s.clamp();
        s
    }

    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        let json = serde_json::to_vec_pretty(self)?;
        std::fs::create_dir_all(dir)?;
        std::fs::write(dir.join("settings.json"), json)
    }
}

// ---- ids

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

pub fn to_base36(mut n: u64) -> String {
    let mut out = Vec::new();
    loop {
        out.push(b"0123456789abcdefghijklmnopqrstuvwxyz"[(n % 36) as usize]);
        n /= 36;
        if n == 0 {
            break;
        }
    }
    out.iter().rev().map(|&b| char::from(b)).collect()
}

/// Timestamp in base36, a dash, a random base36 part.
pub fn new_id() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    // `RandomState` is seeded from the system's random source.
    let random = std::collections::hash_map::RandomState::new()
        .hash_one(COUNTER.fetch_add(1, Ordering::Relaxed));
    let lo = 36u64.pow(7);
    format!("{}-{}", to_base36(now_ms() as u64), to_base36(lo + random % (lo * 35)))
}

/// An id derived from the content (FNV-1a 64), so identical pictures collapse into one item.
pub fn content_id(bytes: &[u8]) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{}-{}", to_base36(h), to_base36(bytes.len() as u64))
}

// ---- folders

/// `%APPDATA%\Arke\clip` (the portable `data\clip`); `ARKE_CLIP_DIR` overrides it (self-tests).
pub fn data_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("ARKE_CLIP_DIR") {
        return Some(PathBuf::from(dir));
    }
    crate::paths::roaming_file("clip")
}

/// Where EdgeDrop kept its history.
pub fn edgedrop_dir() -> Option<PathBuf> {
    crate::paths::roaming_root().map(|r| r.join("edge-drop-desktop"))
}

pub fn images_dir(data: &Path) -> PathBuf {
    data.join("images")
}

/// Files made for a drag; emptied at start ([`clean_temp`]).
pub fn temp_dir(data: &Path) -> PathBuf {
    data.join("temp")
}

/// Removes the drag files left over from the last run.
pub fn clean_temp(data: &Path) {
    let Ok(entries) = std::fs::read_dir(temp_dir(data)) else { return };
    for entry in entries.flatten() {
        // A file still in use stays until the next start.
        let _ = std::fs::remove_file(entry.path());
    }
}

/// A file inside Clip's (or EdgeDrop's) own folders, not one of the user's.
pub fn is_internal_path(p: &str) -> bool {
    let lower = p.to_lowercase().replace('/', "\\");
    if let Some(dir) = data_dir() {
        let root = dir.to_string_lossy().to_lowercase().replace('/', "\\");
        if lower.starts_with(&format!("{root}\\")) {
            return true;
        }
    }
    ["edge-drop", "edge-drop-desktop", "edge-drop-slint", "edge-drop-avalonia", "arke\\clip"]
        .iter()
        .any(|app| {
            lower.contains(&format!("{app}\\images")) || lower.contains(&format!("{app}\\temp"))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_and_settings_clamp() {
        assert_eq!(normalize_hex("#abc").as_deref(), Some("#AABBCC"));
        assert_eq!(normalize_hex("111827").as_deref(), Some("#111827"));
        assert_eq!(normalize_hex(" #0b0B0f ").as_deref(), Some("#0B0B0F"));
        for bad in ["#12345", "#GGGGGG", "#11223344", ""] {
            assert_eq!(normalize_hex(bad), None, "{bad}");
        }
        let mut s = Settings {
            background_color: "nope".into(),
            custom_colors: ["#abc", "zzz", "#AABBCC", "123456"].map(String::from).to_vec(),
            history_limit: 9,
            ..Settings::default()
        };
        s.clamp();
        assert_eq!(s.background_color, "#000000");
        assert_eq!(s.custom_colors, ["#AABBCC", "#123456"]);
        assert_eq!(s.history_limit, 50);
    }

    #[test]
    fn edgedrop_settings_load_over_the_defaults() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("settings.json"),
            r#"{"historyLimit":120,"stickPosition":"right","isUnknown":1,"stickDisplayWorkArea":{"x":0,"y":0,"width":1920,"height":1040}}"#,
        )
        .unwrap();
        let s = Settings::load(dir.path());
        assert_eq!(s.history_limit, 120);
        assert!(s.is_right() && s.hover_activation);
        assert_eq!(s.stick_display_work_area.unwrap().width, 1920);
        s.save(dir.path()).unwrap();
        assert_eq!(Settings::load(dir.path()), s);
    }

    #[test]
    fn ids() {
        assert_eq!(to_base36(0), "0");
        assert_eq!(to_base36(35), "z");
        assert_eq!(to_base36(36), "10");
        assert_ne!(new_id(), new_id());
        assert_eq!(content_id(b"abc"), content_id(b"abc"));
        assert_ne!(content_id(b"abc"), content_id(b"abd"));
    }

    #[test]
    fn filters() {
        let link = ItemData::text("https://x.y/z", None);
        let text = ItemData::text("hello", None);
        let pictures = ItemData::files(["C:\\a.png", "C:\\b.JPG"]);
        let docs = ItemData::files(["C:\\a.png", "C:\\b.pdf"]);
        assert!(Filter::Links.matches(&link) && !Filter::Text.matches(&link));
        assert!(Filter::Text.matches(&text));
        assert!(Filter::Images.matches(&pictures) && !Filter::Files.matches(&pictures));
        assert!(Filter::Files.matches(&docs) && !Filter::Images.matches(&docs));
    }
}
