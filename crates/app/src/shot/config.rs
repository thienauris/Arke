//! Shot's settings: `flameshot.ini`, the same file FlameSharp reads and writes
//! (`%APPDATA%\FlameSharp\flameshot.ini`), so the owner's old configuration keeps working.
//!
//! Qt INI with a `[General]` group and a `[Shortcuts]` group. Tool codes keep Flameshot's numbers.
//! Ported from FlameSharp (owner's own project): `config.go`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

/// Flameshot's tool numbers of the two buttons that start hidden.
pub(crate) const T_SIZE_UP: i32 = 20;
pub(crate) const T_SIZE_DOWN: i32 = 21;

/// A tool button: its number, the name in `[Shortcuts]`, its label, what it does and its default key.
pub(crate) struct Tool {
    pub(crate) code: i32,
    pub(crate) key: &'static str,
    pub(crate) name: &'static str,
    pub(crate) desc: &'static str,
    pub(crate) shortcut: &'static str,
}

const fn tool(
    code: i32,
    key: &'static str,
    name: &'static str,
    desc: &'static str,
    shortcut: &'static str,
) -> Tool {
    Tool { code, key, name, desc, shortcut }
}

/// The tools, in Flameshot's button order.
pub(crate) const TOOLS: [Tool; 21] = [
    tool(0, "TYPE_PENCIL", "Pencil", "Set the Pencil as the paint tool", "P"),
    tool(1, "TYPE_DRAWER", "Line", "Set the Line as the paint tool", "D"),
    tool(2, "TYPE_ARROW", "Arrow", "Set the Arrow as the paint tool", "A"),
    tool(3, "TYPE_SELECTION", "Rectangular Selection", "Set Selection as the paint tool", "S"),
    tool(4, "TYPE_RECTANGLE", "Rectangle", "Set the Rectangle as the paint tool", "R"),
    tool(5, "TYPE_CIRCLE", "Circle", "Set the Circle as the paint tool", "C"),
    tool(6, "TYPE_MARKER", "Marker", "Set the Marker as the paint tool", "M"),
    tool(18, "TYPE_TEXT", "Text", "Add text to your capture", "T"),
    tool(15, "TYPE_PIXELATE", "Pixelate", "Set Pixelate as the paint tool.", "B"),
    tool(22, "TYPE_INVERT", "Invert", "Set Inverter as the paint tool", "I"),
    tool(19, "TYPE_CIRCLECOUNT", "Circle Counter", "Add an autoincrementing counter bubble", ""),
    tool(8, "TYPE_MOVESELECTION", "Move", "Move the selection area", "Ctrl+M"),
    tool(9, "TYPE_UNDO", "Undo", "Undo the last modification", "Ctrl+Z"),
    tool(16, "TYPE_REDO", "Redo", "Redo the next modification", "Ctrl+Shift+Z"),
    tool(10, "TYPE_COPY", "Copy", "Copy selection to clipboard", "Ctrl+C"),
    tool(11, "TYPE_SAVE", "Save", "Save screenshot to a file", "Ctrl+S"),
    tool(23, "TYPE_ACCEPT", "Accept", "Accept the capture", "Return"),
    tool(12, "TYPE_EXIT", "Exit", "Leave the capture screen", "Ctrl+Q"),
    tool(17, "TYPE_PIN", "Pin Tool", "Pin image on the desktop", ""),
    tool(20, "TYPE_SIZEINCREASE", "Increase Tool Size", "Increase the size of the other tools", ""),
    tool(21, "TYPE_SIZEDECREASE", "Decrease Tool Size", "Decrease the size of the other tools", ""),
];

/// Shortcuts that are not tool buttons: name, label, default.
pub(crate) const EXTRA_SHORTCUTS: [(&str, &str, &str); 16] = [
    ("TYPE_TOGGLE_PANEL", "Toggle side panel", "Space"),
    ("TYPE_RESIZE_LEFT", "Resize selection left 1px", "Shift+Left"),
    ("TYPE_RESIZE_RIGHT", "Resize selection right 1px", "Shift+Right"),
    ("TYPE_RESIZE_UP", "Resize selection up 1px", "Shift+Up"),
    ("TYPE_RESIZE_DOWN", "Resize selection down 1px", "Shift+Down"),
    ("TYPE_SELECT_ALL", "Select entire screen", "Ctrl+A"),
    ("TYPE_MOVE_LEFT", "Move selection left 1px", "Left"),
    ("TYPE_MOVE_RIGHT", "Move selection right 1px", "Right"),
    ("TYPE_MOVE_UP", "Move selection up 1px", "Up"),
    ("TYPE_MOVE_DOWN", "Move selection down 1px", "Down"),
    ("TYPE_COMMIT_CURRENT_TOOL", "Commit text in text area", "Ctrl+Return"),
    ("TYPE_DELETE_CURRENT_TOOL", "Delete selected drawn object", "Del"),
    ("TYPE_CANCEL", "Cancel current selection", "Ctrl+Backspace"),
    ("TAKE_SCREENSHOT", "Capture the active window", "Print"),
    ("TAKE_REGION_SCREENSHOT", "Capture a region (select with the mouse)", "Ctrl+Print"),
    ("TAKE_SCROLL_SCREENSHOT", "Capture a scrolling page (select an area, then press Enter)", ""),
];

/// The shortcuts that work in every program: window, region, scrolling (none until set).
pub(crate) const GLOBAL_KEYS: [&str; 3] = ["TAKE_SCREENSHOT", "TAKE_REGION_SCREENSHOT", "TAKE_SCROLL_SCREENSHOT"];

/// The default file name pattern.
pub(crate) const DEFAULT_PATTERN: &str = "%F_%H-%M";

/// The default colour palette ("picker" opens the colour picker of the side panel).
pub(crate) const SMALL_PALETTE: &str =
    "picker, #800000, #ff0000, #ffff00, #00ff00, #008000, #00ffff, #0000ff, #ff00ff, #800080";
pub(crate) const LARGE_PALETTE: &str = "picker, #ffffff, #ff0000, #00ff00, #0000ff, #000000, #800000, \
     #008000, #000080, #808080, #00ffff, #ff00ff, #ffff00, #c0c0c0, #008080, #800080, #808000";

/// The default interface colours.
pub(crate) const DEFAULT_UI_COLOR: &str = "#14b8a6";
pub(crate) const DEFAULT_CONTRAST_COLOR: &str = "#0d5c54";

/// Where the file is: `%APPDATA%\FlameSharp\flameshot.ini`; `ARKE_SHOT_INI` overrides it (tests).
#[must_use]
pub(crate) fn config_path() -> PathBuf {
    if let Some(p) = std::env::var_os("ARKE_SHOT_INI") {
        return PathBuf::from(p);
    }
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("USERPROFILE").map(|h| PathBuf::from(h).join("AppData").join("Roaming")))
        .unwrap_or_default();
    base.join("FlameSharp").join("flameshot.ini")
}

/// The file's values: `key` for `[General]`, `Group/key` for the others.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Config {
    path: PathBuf,
    vals: BTreeMap<String, String>,
}

impl Config {
    /// Reads `path`; a missing or unreadable file is an empty configuration.
    #[must_use]
    pub(crate) fn load(path: &Path) -> Self {
        let mut c = Self { path: path.to_owned(), vals: BTreeMap::new() };
        if let Ok(bytes) = std::fs::read(path) {
            c.parse(&String::from_utf8_lossy(&bytes));
        }
        c
    }

    fn parse(&mut self, text: &str) {
        let mut group = "General".to_owned();
        for line in text.replace('\r', "").split('\n') {
            let line = line.trim();
            if line.is_empty() || line.starts_with([';', '#']) {
                continue;
            }
            if line.starts_with('[') && line.ends_with(']') {
                group = line[1..line.len() - 1].to_owned();
                continue;
            }
            let Some((k, v)) = line.split_once('=') else { continue };
            let k = k.trim();
            let v = v.trim().trim_matches('"');
            let key = if group == "General" { k.to_owned() } else { format!("{group}/{k}") };
            self.vals.insert(key, v.to_owned());
        }
    }

    /// The file's text: `[General]` first, the other groups after it, CRLF as FlameSharp writes it.
    #[must_use]
    pub(crate) fn render(&self) -> String {
        let mut groups: BTreeMap<&str, Vec<String>> = BTreeMap::new();
        for (k, v) in &self.vals {
            let (g, name) = k.split_once('/').unwrap_or(("General", k.as_str()));
            groups.entry(g).or_default().push(format!("{name}={v}"));
        }
        let mut out = String::new();
        let mut names: Vec<&str> = vec!["General"];
        names.extend(groups.keys().copied().filter(|g| *g != "General"));
        for g in names {
            let Some(lines) = groups.get(g).filter(|l| !l.is_empty()) else { continue };
            out.push_str(&format!("[{g}]\r\n{}\r\n\r\n", lines.join("\r\n")));
        }
        out
    }

    /// Writes the file (the folder is made).
    pub(crate) fn save(&self) {
        if let Some(dir) = self.path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Err(err) = std::fs::write(&self.path, self.render()) {
            log::warn!("shot: could not write {}: {err}", self.path.display());
        }
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    #[must_use]
    pub(crate) fn get(&self, key: &str) -> Option<&str> {
        self.vals.get(key).map(String::as_str)
    }

    /// Sets and saves, unless nothing changes.
    pub(crate) fn set(&mut self, key: &str, value: &str) {
        if self.vals.get(key).is_some_and(|v| v == value) {
            return;
        }
        self.vals.insert(key.to_owned(), value.to_owned());
        self.save();
    }

    /// Forgets `key` (its default applies again) and saves.
    pub(crate) fn remove(&mut self, key: &str) {
        if self.vals.remove(key).is_some() {
            self.save();
        }
    }

    #[must_use]
    pub(crate) fn flag(&self, key: &str, def: bool) -> bool {
        match self.get(key) {
            Some("true") => true,
            Some("false") => false,
            _ => def,
        }
    }

    pub(crate) fn set_flag(&mut self, key: &str, on: bool) {
        self.set(key, if on { "true" } else { "false" });
    }

    #[must_use]
    pub(crate) fn int(&self, key: &str, def: i32, lo: i32, hi: i32) -> i32 {
        self.get(key)
            .and_then(|v| v.parse::<i32>().ok())
            .filter(|n| (lo..=hi).contains(n))
            .unwrap_or(def)
    }

    pub(crate) fn set_int(&mut self, key: &str, n: i32) {
        self.set(key, &n.to_string());
    }

    #[must_use]
    pub(crate) fn text(&self, key: &str, def: &str) -> String {
        self.get(key).filter(|v| !v.is_empty()).unwrap_or(def).to_owned()
    }

    /// A colour as `#rrggbb` (what is stored may be `#rrggbbaa` or a name).
    #[must_use]
    pub(crate) fn color(&self, key: &str, def: &str) -> String {
        self.get(key)
            .and_then(parse_color)
            .map_or_else(|| def.to_owned(), |c| hex(c))
    }

    /// The opacity of the area outside the selection, 0..=255.
    #[must_use]
    pub(crate) fn opacity(&self) -> i32 {
        self.int("contrastOpacity", 190, 0, 255)
    }

    /// The palette line: what is stored if it holds three colours or more, else the default.
    #[must_use]
    pub(crate) fn user_colors(&self) -> Vec<String> {
        if let Some(v) = self.get("userColors") {
            let out: Vec<String> = v
                .split(',')
                .map(|s| s.trim().to_owned())
                .filter(|s| s == "picker" || parse_color(s).is_some())
                .collect();
            if out.len() >= 3 {
                return out;
            }
        }
        let line = if self.flag("predefinedColorPaletteLarge", false) {
            LARGE_PALETTE
        } else {
            SMALL_PALETTE
        };
        line.split(", ").map(str::to_owned).collect()
    }

    /// The tool codes shown on the toolbar, in toolbar order.
    #[must_use]
    pub(crate) fn buttons(&self) -> Vec<i32> {
        let shown: Vec<i32> = match self.get("buttons").filter(|v| !v.trim().is_empty()) {
            Some(v) => v.split(',').filter_map(|s| s.trim().parse().ok()).collect(),
            None => TOOLS
                .iter()
                .map(|t| t.code)
                .filter(|c| *c != T_SIZE_UP && *c != T_SIZE_DOWN)
                .collect(),
        };
        TOOLS.iter().map(|t| t.code).filter(|c| shown.contains(c)).collect()
    }

    pub(crate) fn set_buttons(&mut self, codes: &[i32]) {
        let line: Vec<String> = codes.iter().map(ToString::to_string).collect();
        self.set("buttons", &line.join(", "));
    }

    /// Turns a tool button on or off.
    pub(crate) fn set_button(&mut self, code: i32, on: bool) {
        let mut shown = self.buttons();
        shown.retain(|c| *c != code);
        if on {
            shown.push(code);
        }
        let ordered: Vec<i32> = TOOLS.iter().map(|t| t.code).filter(|c| shown.contains(c)).collect();
        self.set_buttons(&ordered);
    }

    /// A shortcut in Qt's text (`Ctrl+Shift+Z`); the default when none is stored. A stored empty
    /// value means "no key".
    #[must_use]
    pub(crate) fn shortcut(&self, name: &str) -> String {
        match self.get(&format!("Shortcuts/{name}")) {
            Some("Enter") => "Return".to_owned(),
            Some(v) => v.to_owned(),
            None => default_shortcut(name).to_owned(),
        }
    }

    pub(crate) fn set_shortcut(&mut self, name: &str, key: &str) {
        self.set(&format!("Shortcuts/{name}"), key);
    }

    pub(crate) fn reset_shortcut(&mut self, name: &str) {
        self.remove(&format!("Shortcuts/{name}"));
    }

    /// Another shortcut that already has `key`.
    #[must_use]
    pub(crate) fn holder(&self, key: &str, except: &str) -> Option<&'static str> {
        all_shortcut_names()
            .find(|n| *n != except && self.shortcut(n).eq_ignore_ascii_case(key))
    }

    /// Forgets every option but the shortcuts, as FlameSharp's "Reset" does.
    pub(crate) fn reset_options(&mut self) {
        self.vals.retain(|k, _| k.starts_with("Shortcuts/"));
        self.save();
    }

    /// Replaces everything with the text of an exported file.
    pub(crate) fn replace_with(&mut self, text: &str) {
        self.vals.clear();
        self.parse(text);
        self.save();
    }

    /// The folder screenshots go to: the stored one, or Pictures.
    #[must_use]
    pub(crate) fn save_path(&self) -> String {
        if let Some(p) = self.get("savePath").filter(|p| !p.is_empty() && Path::new(p).is_dir()) {
            return p.to_owned();
        }
        let home = std::env::var("USERPROFILE").unwrap_or_default();
        format!(r"{home}\Pictures")
    }

    /// `png`, `jpg` or `bmp` (what is stored may also be `jpeg`).
    #[must_use]
    pub(crate) fn save_ext(&self) -> String {
        let e = self.text("saveAsFileExtension", "png").trim_start_matches('.').to_lowercase();
        match e.as_str() {
            "jpg" | "jpeg" | "png" | "bmp" => e,
            _ => "png".to_owned(),
        }
    }
}

/// The shortcut names, tools first.
pub(crate) fn all_shortcut_names() -> impl Iterator<Item = &'static str> {
    TOOLS.iter().map(|t| t.key).chain(EXTRA_SHORTCUTS.iter().map(|e| e.0))
}

#[must_use]
pub(crate) fn default_shortcut(name: &str) -> &'static str {
    TOOLS
        .iter()
        .find(|t| t.key == name)
        .map(|t| t.shortcut)
        .or_else(|| EXTRA_SHORTCUTS.iter().find(|e| e.0 == name).map(|e| e.2))
        .unwrap_or("")
}

// ----------------------------------------------------------------------------- the shared copy

static SHARED: OnceLock<Mutex<Config>> = OnceLock::new();

/// Runs `f` on the one configuration of this process (read from the file the first time).
pub(crate) fn with<R>(f: impl FnOnce(&mut Config) -> R) -> R {
    let cell = SHARED.get_or_init(|| Mutex::new(Config::load(&config_path())));
    let mut guard = cell.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    f(&mut guard)
}

/// Reads the file again (after an import, or another program wrote it).
pub(crate) fn reload() {
    with(|c| *c = Config::load(&config_path()));
}

// ----------------------------------------------------------------------------- colours

/// `#rgb`, `#rrggbb`, `#rrggbbaa` (Flameshot writes alpha last) or a few names, as `[r, g, b, a]`.
#[must_use]
pub(crate) fn parse_color(s: &str) -> Option<[u8; 4]> {
    let s = s.trim();
    let named = match s.to_ascii_lowercase().as_str() {
        "white" => "#ffffff",
        "black" => "#000000",
        "red" => "#ff0000",
        "green" => "#008000",
        "blue" => "#0000ff",
        "yellow" => "#ffff00",
        "cyan" => "#00ffff",
        "magenta" => "#ff00ff",
        "gray" => "#808080",
        _ => s,
    };
    let h = named.strip_prefix('#')?;
    let h: String = if h.len() == 3 { h.chars().flat_map(|c| [c, c]).collect() } else { h.to_owned() };
    if (h.len() != 6 && h.len() != 8) || !h.is_ascii() {
        return None;
    }
    let n = u32::from_str_radix(&h, 16).ok()?;
    Some(if h.len() == 8 {
        [(n >> 24) as u8, (n >> 16) as u8, (n >> 8) as u8, n as u8]
    } else {
        [(n >> 16) as u8, (n >> 8) as u8, n as u8, 255]
    })
}

/// `#rrggbb`.
#[must_use]
pub(crate) fn hex(c: [u8; 4]) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

// ----------------------------------------------------------------------------- keys

/// A key as Qt's portable text, from the name GPUI gives it and its modifiers. `None` for a key
/// that has no spelling (a lone modifier, an unnamed key).
#[must_use]
pub(crate) fn shortcut_text(
    (ctrl, alt, shift, win): (bool, bool, bool, bool),
    key: &str,
) -> Option<String> {
    let name: String = match key {
        "enter" => "Return".into(),
        "space" => "Space".into(),
        "backspace" => "Backspace".into(),
        "delete" => "Del".into(),
        "insert" => "Ins".into(),
        "home" => "Home".into(),
        "end" => "End".into(),
        "pageup" => "PgUp".into(),
        "pagedown" => "PgDown".into(),
        "left" => "Left".into(),
        "right" => "Right".into(),
        "up" => "Up".into(),
        "down" => "Down".into(),
        "tab" => "Tab".into(),
        "escape" => "Esc".into(),
        "print" | "printscreen" | "snapshot" => "Print".into(),
        k if k.chars().count() == 1 => {
            let c = k.chars().next()?;
            if c.is_ascii_alphabetic() {
                c.to_ascii_uppercase().to_string()
            } else if c.is_ascii_digit() || "-=,./;'[]\\`".contains(c) {
                c.to_string()
            } else {
                return None;
            }
        }
        k if k.starts_with('f') && k[1..].parse::<u8>().is_ok_and(|n| (1..=12).contains(&n)) => {
            k.to_ascii_uppercase()
        }
        _ => return None,
    };
    let mut parts: Vec<&str> = Vec::new();
    if ctrl {
        parts.push("Ctrl");
    }
    if alt {
        parts.push("Alt");
    }
    if shift {
        parts.push("Shift");
    }
    if win {
        parts.push("Meta");
    }
    parts.push(&name);
    Some(parts.join("+"))
}

/// Qt's text of a global key as the app's own spelling (`Ctrl+Print` is `ctrl-print`).
#[must_use]
pub(crate) fn to_chord(text: &str) -> Option<String> {
    let mut out = Vec::new();
    for part in text.split('+') {
        out.push(match part {
            "Ctrl" => "ctrl".to_owned(),
            "Alt" => "alt".to_owned(),
            "Shift" => "shift".to_owned(),
            "Meta" => "win".to_owned(),
            "Print" => "print".to_owned(),
            "Return" => "enter".to_owned(),
            "Del" => "delete".to_owned(),
            "Ins" => "insert".to_owned(),
            "PgUp" => "pageup".to_owned(),
            "PgDown" => "pagedown".to_owned(),
            "Esc" => "escape".to_owned(),
            other => other.to_lowercase(),
        });
    }
    (!out.is_empty()).then(|| out.join("-"))
}

// ----------------------------------------------------------------------------- file names

/// `strftime` for the file name pattern, from seconds since 1970 in local time (the same
/// specifiers FlameSharp has).
#[must_use]
pub(crate) fn strftime(pattern: &str, local_secs: i64) -> String {
    const MONTHS: [&str; 12] = [
        "January", "February", "March", "April", "May", "June", "July", "August", "September",
        "October", "November", "December",
    ];
    const DAYS: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
    let days = local_secs.div_euclid(86_400);
    let secs = local_secs.rem_euclid(86_400);
    let (hour, minute, second) = (secs / 3600, secs / 60 % 60, secs % 60);
    let (year, month, day) = civil_from_days(days);
    // 1970-01-01 was a Thursday: Monday = 0.
    let wd = usize::try_from((days + 3).rem_euclid(7)).unwrap_or(0);
    let yday = days - days_from_civil(year, 1, 1) + 1;
    let h12 = if hour % 12 == 0 { 12 } else { hour % 12 };
    // ISO week: the week of the year's first Thursday is week 1.
    let week = {
        let w = (yday - (wd as i64 + 1) + 10) / 7;
        if w < 1 {
            let prev = days_from_civil(year - 1, 12, 31);
            let (pwd, pyday) = ((prev + 3).rem_euclid(7), prev - days_from_civil(year - 1, 1, 1) + 1);
            (pyday - (pwd + 1) + 10) / 7
        } else if w == 53 && {
            let dec31_wd = (days_from_civil(year, 12, 31) + 3).rem_euclid(7);
            dec31_wd < 3
        } {
            1
        } else {
            w
        }
    };
    let mut out = String::new();
    let chars: Vec<char> = pattern.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] != '%' || i + 1 >= chars.len() {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        i += 1;
        let mon = usize::try_from(month - 1).unwrap_or(0);
        match chars[i] {
            'Y' => out.push_str(&year.to_string()),
            'y' => out.push_str(&format!("{:02}", year.rem_euclid(100))),
            'C' => out.push_str(&format!("{:02}", year.div_euclid(100))),
            'm' => out.push_str(&format!("{month:02}")),
            'd' => out.push_str(&format!("{day:02}")),
            'e' => out.push_str(&format!("{day:2}")),
            'H' => out.push_str(&format!("{hour:02}")),
            'I' => out.push_str(&format!("{h12:02}")),
            'M' => out.push_str(&format!("{minute:02}")),
            'S' => out.push_str(&format!("{second:02}")),
            'j' => out.push_str(&format!("{yday:03}")),
            'u' => out.push_str(&(wd + 1).to_string()),
            'V' => out.push_str(&format!("{week:02}")),
            'b' | 'h' => out.push_str(&MONTHS[mon][..3]),
            'B' => out.push_str(MONTHS[mon]),
            'a' => out.push_str(&DAYS[wd][..3]),
            'A' => out.push_str(DAYS[wd]),
            'p' => out.push_str(if hour < 12 { "AM" } else { "PM" }),
            'r' => out.push_str(&format!("{h12:02}:{minute:02}:{second:02} {}", if hour < 12 { "AM" } else { "PM" })),
            'F' => out.push_str(&format!("{year}-{month:02}-{day:02}")),
            'D' => out.push_str(&format!("{month:02}/{day:02}/{:02}", year.rem_euclid(100))),
            'T' => out.push_str(&format!("{hour:02}:{minute:02}:{second:02}")),
            'R' => out.push_str(&format!("{hour:02}:{minute:02}")),
            '%' => out.push('%'),
            other => {
                out.push('%');
                out.push(other);
            }
        }
        i += 1;
    }
    out
}

/// The file name (without extension) a pattern gives now, with what Windows doesn't allow replaced.
#[must_use]
pub(crate) fn parsed_pattern(pattern: &str, local_secs: i64) -> String {
    let pattern = if pattern.is_empty() { DEFAULT_PATTERN } else { pattern };
    let s = strftime(pattern.trim_end_matches('%'), local_secs);
    s.chars()
        .map(|c| match c {
            '/' => '\u{2044}',
            ':' => '-',
            '<' | '>' | '"' | '\\' | '|' | '?' | '*' => '_',
            c => c,
        })
        .collect()
}

/// Local seconds since 1970 now.
#[must_use]
pub(crate) fn local_now() -> i64 {
    let utc = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0));
    utc + crate::platform::sys::clock().utc_offset
}

/// Days since 1970-01-01 to (year, month, day).
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// (year, month, day) to days since 1970-01-01.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}
