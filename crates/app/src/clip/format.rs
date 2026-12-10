//! Text for the screen, file kinds, and where the blade sits.
//! ported from Tinycast EdgeDrop (owner's own project): `format.go`

use super::model::{self, RectI};

/// One line, at most `max` characters (the last one `…`).
pub fn preview_text(text: &str, max: usize) -> String {
    let single = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if single.chars().count() <= max {
        return single;
    }
    let mut out: String = single.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

pub fn format_bytes(b: u64) -> String {
    if b < 1024 {
        format!("{b} B")
    } else if b < 1024 * 1024 {
        format!("{:.1} KB", b as f64 / 1024.0)
    } else {
        format!("{:.1} MB", b as f64 / (1024.0 * 1024.0))
    }
}

/// "vừa xong", "3m trước", "2h trước", "3d trước", or the date. Times are unix milliseconds.
pub fn relative_time(then: i64, now: i64) -> String {
    let rounded = |v: i64, by: f64| (v as f64 / by).round() as i64;
    // Under a minute stays "just now": a seconds counter only distracts.
    let s = rounded(now - then, 1000.0);
    if s < 60 {
        return "vừa xong".into();
    }
    let m = rounded(s, 60.0);
    if m < 60 {
        return format!("{m}m trước");
    }
    let h = rounded(m, 60.0);
    if h < 24 {
        return format!("{h}h trước");
    }
    let d = rounded(h, 24.0);
    if d < 7 {
        return format!("{d}d trước");
    }
    calendar(then, false).map_or_else(String::new, |t| format!("{}/{}/{}", t.day, t.month, t.year))
}

struct Calendar {
    year: u16,
    month: u16,
    day: u16,
    hour: u16,
    minute: u16,
}

/// The date and time of a unix-milliseconds moment, in UTC or the PC's time zone.
#[cfg(windows)]
fn calendar(ms: i64, local: bool) -> Option<Calendar> {
    use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};

    // 100 ns ticks since 1601.
    let ticks = u64::try_from(ms.checked_add(11_644_473_600_000)?.checked_mul(10_000)?).ok()?;
    let file = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    let mut utc = SYSTEMTIME::default();
    // SAFETY: both pointers are to locals.
    unsafe { FileTimeToSystemTime(&raw const file, &raw mut utc) }.ok()?;
    let mut t = utc;
    if local {
        // SAFETY: both pointers are to locals; no time zone means the current one.
        unsafe { SystemTimeToTzSpecificLocalTime(None, &raw const utc, &raw mut t) }.ok()?;
    }
    Some(Calendar { year: t.wYear, month: t.wMonth, day: t.wDay, hour: t.wHour, minute: t.wMinute })
}

#[cfg(not(windows))]
fn calendar(_ms: i64, _local: bool) -> Option<Calendar> {
    None
}

/// The last part of a path, either slash.
pub fn basename(p: &str) -> &str {
    p.rsplit(['/', '\\']).find(|s| !s.is_empty()).unwrap_or(p)
}

/// The extension in lower case, `""` without one.
pub fn ext_of(p: &str) -> String {
    basename(p).rsplit_once('.').map_or_else(String::new, |(_, e)| e.to_lowercase())
}

const IMAGE_EXTS: [&str; 14] = [
    "png", "jpg", "jpeg", "gif", "webp", "bmp", "svg", "avif", "ico", "tif", "tiff", "jfif",
    "pjpeg", "pjp",
];

pub fn is_image_path(p: &str) -> bool {
    IMAGE_EXTS.contains(&ext_of(p).as_str())
}

/// `^[a-z0-9]{6,12}-[a-z0-9]{6,12}\.[a-z0-9]+$`, any case.
fn is_internal_hash_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    let alnum = |s: &str| s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit());
    let Some((stem, ext)) = lower.rsplit_once('.') else { return false };
    let Some((a, b)) = stem.split_once('-') else { return false };
    let part = |s: &str| (6..=12).contains(&s.len()) && alnum(s);
    !ext.is_empty() && alnum(ext) && part(a) && part(b)
}

/// One of Clip's own picture files.
pub fn is_internal_hash_path(p: &str) -> bool {
    is_internal_hash_name(basename(p)) || model::is_internal_path(p)
}

/// The file's name; Clip's own pictures are called "Chụp màn hình 5/9, 15:04".
pub fn image_display_name(path: &str, created: i64) -> String {
    if !is_internal_hash_path(path) {
        return basename(path).to_owned();
    }
    match calendar(created, true) {
        Some(t) => format!("Chụp màn hình {}/{}, {}:{:02}", t.day, t.month, t.hour, t.minute),
        None => "Chụp màn hình".into(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileKind {
    Pdf,
    Word,
    Excel,
    Powerpoint,
    Archive,
    Text,
    Code,
    Audio,
    Video,
    Image,
    File,
}

impl FileKind {
    pub fn of(path: &str) -> Self {
        match ext_of(path).as_str() {
            "pdf" => Self::Pdf,
            "doc" | "docx" | "docm" | "odt" | "rtf" | "pages" => Self::Word,
            "xls" | "xlsx" | "xlsm" | "csv" | "ods" | "numbers" => Self::Excel,
            "ppt" | "pptx" | "pptm" | "odp" | "key" => Self::Powerpoint,
            "zip" | "rar" | "7z" | "tar" | "gz" | "bz2" | "xz" | "iso" | "dmg" => Self::Archive,
            "txt" | "md" | "markdown" | "log" | "rtf2" => Self::Text,
            "js" | "ts" | "jsx" | "tsx" | "json" | "html" | "css" | "scss" | "py" | "java"
            | "c" | "cpp" | "cs" | "go" | "rs" | "rb" | "php" | "sh" | "yml" | "yaml" | "xml"
            | "sql" | "vue" | "svelte" => Self::Code,
            "mp3" | "wav" | "flac" | "aac" | "ogg" | "m4a" | "wma" => Self::Audio,
            "mp4" | "mkv" | "avi" | "mov" | "wmv" | "flv" | "webm" | "m4v" => Self::Video,
            e if IMAGE_EXTS.contains(&e) => Self::Image,
            _ => Self::File,
        }
    }

    /// EdgeDrop's colour for the kind, `0xRRGGBB`.
    pub fn color(self) -> u32 {
        match self {
            Self::Pdf => 0xE53935,
            Self::Word => 0x2B579A,
            Self::Excel => 0x217346,
            Self::Powerpoint => 0xD24726,
            Self::Archive => 0xB0621A,
            Self::Code => 0x26A69A,
            Self::Audio | Self::Video => 0x8E44AD,
            Self::Image => 0xE91E63,
            Self::Text | Self::File => 0x9AA0A6,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Pdf => "PDF",
            Self::Word => "Word",
            Self::Excel => "Excel",
            Self::Powerpoint => "Slide",
            Self::Archive => "Tệp nén",
            Self::Text => "Văn bản",
            Self::Code => "Mã",
            Self::Audio => "Âm thanh",
            Self::Video => "Video",
            Self::Image => "Hình ảnh",
            Self::File => "Tệp",
        }
    }

    /// The lucide icon's name.
    pub fn icon(self) -> &'static str {
        match self {
            Self::Pdf | Self::Word | Self::Text => "file-text",
            Self::Excel => "file-spreadsheet",
            Self::Powerpoint => "presentation",
            Self::Archive => "file-archive",
            Self::Code => "file-code",
            Self::Audio => "music",
            Self::Video => "video",
            Self::Image => "image",
            Self::File => "file",
        }
    }
}

pub fn is_url_text(s: &str) -> bool {
    let lower = s.to_lowercase();
    ["http://", "https://", "www."].iter().any(|p| lower.starts_with(p))
        && !s.contains(char::is_whitespace)
        && s.len() > 4
}

/// `#rgb`, `#rrggbb` or `#rrggbbaa`.
pub fn is_color_hex(s: &str) -> bool {
    s.strip_prefix('#')
        .is_some_and(|h| matches!(h.len(), 3 | 6 | 8) && h.bytes().all(|b| b.is_ascii_hexdigit()))
}

// ---- geometry

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Monitor {
    pub id: i64,
    pub bounds: RectI,
    pub work_area: RectI,
    pub scale: f64,
    pub is_primary: bool,
    pub friendly: String,
}

/// Windows shifts work area origins by a few pixels after DWM restarts and driver updates.
const STICK_TOLERANCE: i32 = 8;

fn bounds_match(a: RectI, b: RectI) -> bool {
    [a.x - b.x, a.y - b.y, a.width - b.width, a.height - b.height]
        .iter()
        .all(|d| d.abs() <= STICK_TOLERANCE)
}

/// The monitor the blade belongs on: the saved id, else the saved work area (roughly), else,
/// with nothing saved, the one nearest the window at `current`, else the primary one.
pub fn resolve_display(
    monitors: &[Monitor],
    id: Option<i64>,
    saved_work_area: Option<RectI>,
    saved_scale: Option<f64>,
    current: Option<(i32, i32)>,
) -> Option<&Monitor> {
    if let Some(m) = id.and_then(|id| monitors.iter().find(|m| m.id == id)) {
        return Some(m);
    }
    if let Some(saved) = saved_work_area {
        let near: Vec<&Monitor> =
            monitors.iter().filter(|m| bounds_match(m.work_area, saved)).collect();
        if let Some(&first) = near.first() {
            let same_scale = near
                .iter()
                .copied()
                .find(|m| saved_scale.is_some_and(|s| (m.scale - s).abs() < 1e-6));
            return Some(same_scale.unwrap_or(first));
        }
    }
    if id.is_none()
        && let Some((x, y)) = current
    {
        return monitors.iter().min_by_key(|m| {
            let w = m.work_area;
            let dx = i64::from(w.x + w.width / 2 - x);
            let dy = i64::from(w.y + w.height / 2 - y);
            dx * dx + dy * dy
        });
    }
    monitors.iter().find(|m| m.is_primary).or_else(|| monitors.first())
}

/// The vertical layout of the blade inside its window, logical pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Blade {
    pub panel_h: f64,
    pub mid_y: f64,
    pub panel_top: f64,
    pub panel_bottom: f64,
    pub trigger_h: f64,
    pub trigger_top: f64,
    pub trigger_bottom: f64,
}

pub fn blade_layout(
    window_h: f64,
    panel_fraction: f64,
    vertical_offset: f64,
    hot_zone: f64,
    alignment: &str,
) -> Blade {
    let panel_fraction = if panel_fraction > 0.0 { panel_fraction } else { 0.6 };
    let hot_zone = if hot_zone > 0.0 { hot_zone } else { 0.25 };
    let panel_h = window_h * panel_fraction;
    let (min_y, max_y) = (panel_h / 2.0, window_h - panel_h / 2.0);
    let mid_y = min_y + vertical_offset * (max_y - min_y);
    let (panel_top, panel_bottom) = (mid_y - panel_h / 2.0, mid_y + panel_h / 2.0);
    let trigger_h = panel_h.min(window_h * hot_zone);
    let (trigger_top, trigger_bottom) = match alignment {
        "top" => (panel_top, panel_top + trigger_h),
        "bottom" => (panel_bottom - trigger_h, panel_bottom),
        _ => (mid_y - trigger_h / 2.0, mid_y + trigger_h / 2.0),
    };
    Blade { panel_h, mid_y, panel_top, panel_bottom, trigger_h, trigger_top, trigger_bottom }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_and_previews() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(2048), "2.0 KB");
        assert_eq!(format_bytes(3 * 1024 * 1024), "3.0 MB");
        assert_eq!(preview_text("a  b\n c", 100), "a b c");
        assert_eq!(preview_text("ééééé", 3), "éé…");
    }

    #[test]
    fn times() {
        let now = 1_700_000_000_000;
        assert_eq!(relative_time(now - 59_000, now), "vừa xong");
        assert_eq!(relative_time(now - 3 * 60_000, now), "3m trước");
        assert_eq!(relative_time(now - 2 * 3_600_000, now), "2h trước");
        assert_eq!(relative_time(now - 3 * 86_400_000, now), "3d trước");
        // 2023-11-14 22:13:20 UTC, seen a month later.
        assert_eq!(relative_time(now, now + 30 * 86_400_000), "14/11/2023");
    }

    #[test]
    fn paths_and_kinds() {
        assert_eq!(basename(r"C:\x\y\file.PDF"), "file.PDF");
        assert_eq!(ext_of(r"C:\x\y\file.PDF"), "pdf");
        assert_eq!(ext_of("noext"), "");
        assert_eq!(FileKind::of("a/b/report.docx"), FileKind::Word);
        assert_eq!(FileKind::of("noext"), FileKind::File);
        assert!(is_internal_hash_path("m1abc23x-k9z8y7w6.png"));
        assert!(!is_internal_hash_path("photo-2024.png"));
        assert_eq!(image_display_name(r"C:\x\photo.png", 0), "photo.png");
        assert!(image_display_name("m1abc23x-k9z8y7w6.png", 0).starts_with("Chụp màn hình"));
    }

    #[test]
    fn links_and_colours() {
        assert!(is_url_text("https://x.y/z"));
        assert!(!is_url_text("http://a b"));
        assert!(is_color_hex("#AABBCCDD"));
        assert!(!is_color_hex("#ggg"));
    }

    #[test]
    fn blade() {
        let l = blade_layout(1000.0, 0.5, 0.5, 0.25, "center");
        assert_eq!((l.panel_h, l.mid_y, l.trigger_top), (500.0, 500.0, 375.0));
        assert_eq!(blade_layout(1000.0, 0.5, 1.0, 0.25, "bottom").trigger_bottom, 1000.0);
    }

    #[test]
    fn display_tiers() {
        let monitor = |id, x, is_primary| {
            let r = RectI { x, y: 0, width: 1920, height: 1000 };
            Monitor { id, bounds: r, work_area: r, scale: 1.0, is_primary, friendly: String::new() }
        };
        let ds = [monitor(1, 0, true), monitor(2, 1920, false)];
        let id = |m: Option<&Monitor>| m.map(|m| m.id);
        assert_eq!(id(resolve_display(&ds, Some(2), None, None, None)), Some(2));
        assert_eq!(id(resolve_display(&ds, None, None, None, Some((3000, 10)))), Some(2));
        assert_eq!(id(resolve_display(&ds, Some(5), None, None, Some((3000, 10)))), Some(1));
        assert_eq!(id(resolve_display(&ds, Some(5), Some(ds[1].work_area), Some(1.0), None)), Some(2));
        assert_eq!(id(resolve_display(&[], None, None, None, None)), None);
    }
}
