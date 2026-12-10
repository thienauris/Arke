//! The tools. The numbers are Flameshot's, so `flameshot.ini` (`buttons=`) stays compatible with
//! FlameSharp and Flameshot itself. Order, names and default shortcuts are FlameSharp's.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tool {
    None,
    Pencil,
    Line,
    Arrow,
    Selection,
    Rectangle,
    Circle,
    Marker,
    Move,
    Undo,
    Copy,
    Save,
    Exit,
    Pixelate,
    Redo,
    Pin,
    Text,
    Counter,
    SizeUp,
    SizeDown,
    Invert,
    Accept,
    /// Arke's own: scroll what is under the selection and stitch it into one tall picture. A
    /// bar button only: not in [`TOOLS`], so `buttons=` of flameshot.ini neither lists nor hides it.
    Scroll,
}

impl Tool {
    /// Flameshot's button number (`None` is -1).
    pub fn code(self) -> i32 {
        match self {
            Tool::None => -1,
            Tool::Pencil => 0,
            Tool::Line => 1,
            Tool::Arrow => 2,
            Tool::Selection => 3,
            Tool::Rectangle => 4,
            Tool::Circle => 5,
            Tool::Marker => 6,
            Tool::Move => 8,
            Tool::Undo => 9,
            Tool::Copy => 10,
            Tool::Save => 11,
            Tool::Exit => 12,
            Tool::Pixelate => 15,
            Tool::Redo => 16,
            Tool::Pin => 17,
            Tool::Text => 18,
            Tool::Counter => 19,
            Tool::SizeUp => 20,
            Tool::SizeDown => 21,
            Tool::Invert => 22,
            Tool::Accept => 23,
            // Far from Flameshot's numbers; never written to flameshot.ini.
            Tool::Scroll => 100,
        }
    }

    pub fn from_code(n: i32) -> Option<Tool> {
        TOOLS.iter().map(|t| t.tool).find(|t| t.code() == n)
    }

    pub fn info(self) -> &'static ToolInfo {
        if self == Tool::Scroll {
            return &SCROLL;
        }
        TOOLS.iter().find(|t| t.tool == self).unwrap_or(&TOOLS[0])
    }

    /// A tool that stays selected and draws (Flameshot's `isSelectable`).
    pub fn drawing(self) -> bool {
        self.info().drawing
    }
}

pub struct ToolInfo {
    pub tool: Tool,
    /// Name in the `[Shortcuts]` group of flameshot.ini.
    pub key: &'static str,
    pub name: &'static str,
    pub desc: &'static str,
    /// Phosphor icon file name.
    pub icon: &'static str,
    pub shortcut: &'static str,
    pub drawing: bool,
}

const fn ti(
    tool: Tool,
    key: &'static str,
    name: &'static str,
    desc: &'static str,
    icon: &'static str,
    shortcut: &'static str,
    drawing: bool,
) -> ToolInfo {
    ToolInfo { tool, key, name, desc, icon, shortcut, drawing }
}

/// The "Scrolling capture" button.
pub static SCROLL: ToolInfo = ti(Tool::Scroll, "ARKE_SCROLL", "Scrolling capture", "Capture a scrolling page in the selection", "arrow-line-down", "", false);

/// Flameshot's button order.
pub static TOOLS: [ToolInfo; 21] = [
    ti(Tool::Pencil, "TYPE_PENCIL", "Pencil", "Set the Pencil as the paint tool", "pencil-simple", "P", true),
    ti(Tool::Line, "TYPE_DRAWER", "Line", "Set the Line as the paint tool", "line-segment", "D", true),
    ti(Tool::Arrow, "TYPE_ARROW", "Arrow", "Set the Arrow as the paint tool", "arrow-down-left", "A", true),
    ti(Tool::Selection, "TYPE_SELECTION", "Rectangular Selection", "Set Selection as the paint tool", "selection", "S", true),
    ti(Tool::Rectangle, "TYPE_RECTANGLE", "Rectangle", "Set the Rectangle as the paint tool", "square", "R", true),
    ti(Tool::Circle, "TYPE_CIRCLE", "Circle", "Set the Circle as the paint tool", "circle", "C", true),
    ti(Tool::Marker, "TYPE_MARKER", "Marker", "Set the Marker as the paint tool", "highlighter", "M", true),
    ti(Tool::Text, "TYPE_TEXT", "Text", "Add text to your capture", "text-t", "T", true),
    ti(Tool::Pixelate, "TYPE_PIXELATE", "Pixelate", "Set Pixelate as the paint tool.", "checkerboard", "B", true),
    ti(Tool::Invert, "TYPE_INVERT", "Invert", "Set Inverter as the paint tool", "circle-half", "I", true),
    ti(Tool::Counter, "TYPE_CIRCLECOUNT", "Circle Counter", "Add an autoincrementing counter bubble", "number-circle-one", "", true),
    ti(Tool::Move, "TYPE_MOVESELECTION", "Move", "Move the selection area", "arrows-out-cardinal", "Ctrl+M", true),
    ti(Tool::Undo, "TYPE_UNDO", "Undo", "Undo the last modification", "arrow-counter-clockwise", "Ctrl+Z", false),
    ti(Tool::Redo, "TYPE_REDO", "Redo", "Redo the next modification", "arrow-clockwise", "Ctrl+Shift+Z", false),
    ti(Tool::Copy, "TYPE_COPY", "Copy", "Copy selection to clipboard", "copy", "Ctrl+C", false),
    ti(Tool::Save, "TYPE_SAVE", "Save", "Save screenshot to a file", "floppy-disk", "Ctrl+S", false),
    ti(Tool::Accept, "TYPE_ACCEPT", "Accept", "Accept the capture", "check", "Return", false),
    ti(Tool::Exit, "TYPE_EXIT", "Exit", "Leave the capture screen", "x", "Ctrl+Q", false),
    ti(Tool::Pin, "TYPE_PIN", "Pin Tool", "Pin image on the desktop", "push-pin", "", false),
    ti(Tool::SizeUp, "TYPE_SIZEINCREASE", "Increase Tool Size", "Increase the size of the other tools", "plus", "", false),
    ti(Tool::SizeDown, "TYPE_SIZEDECREASE", "Decrease Tool Size", "Decrease the size of the other tools", "minus", "", false),
];

/// Shortcuts that are not tool buttons: (name in `[Shortcuts]`, description, default).
pub static EXTRA_SHORTCUTS: [(&str, &str, &str); 16] = [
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

/// Tools that need no per-object data are the buttons; `default_buttons` is what shows when
/// flameshot.ini has no `buttons=` line: every tool but the two size buttons.
pub fn default_buttons() -> Vec<Tool> {
    TOOLS.iter().map(|t| t.tool).filter(|t| !matches!(t, Tool::SizeUp | Tool::SizeDown)).collect()
}

/// `buttons=` of flameshot.ini ("0, 1, 2, ...") in toolbar order; empty or unreadable gives the default.
pub fn parse_buttons(s: &str) -> Vec<Tool> {
    let wanted: Vec<i32> = s.split(',').filter_map(|p| p.trim().parse().ok()).collect();
    if wanted.is_empty() {
        return default_buttons();
    }
    TOOLS.iter().map(|t| t.tool).filter(|t| wanted.contains(&t.code())).collect()
}

pub fn format_buttons(b: &[Tool]) -> String {
    b.iter().map(|t| t.code().to_string()).collect::<Vec<_>>().join(", ")
}

/// The size a tool starts with (and the key it is kept under in flameshot.ini).
pub fn size_key(t: Tool) -> (&'static str, i32) {
    match t {
        Tool::Text => ("drawFontSize", 8),
        Tool::Rectangle => ("drawRectangleSize", 1),
        Tool::Marker => ("drawMarkerSize", 5),
        Tool::Pixelate => ("drawPixelateSize", 2),
        Tool::Counter => ("drawCircleCounterSize", 1),
        _ => ("drawThickness", 3),
    }
}

// ------------------------------------------------------------ shortcuts

/// A parsed Qt shortcut ("Ctrl+Shift+Z", "Return", "Print").
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shortcut {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub meta: bool,
    /// Lowercase key name as GPUI writes it: "a", "enter", "escape", "delete", "left", "f5", ...
    pub key: String,
}

fn key_name(name: &str) -> Option<String> {
    let lower = name.trim().to_lowercase();
    let mapped = match lower.as_str() {
        "return" | "enter" => "enter",
        "esc" | "escape" => "escape",
        "del" | "delete" => "delete",
        "ins" | "insert" => "insert",
        "pgup" | "pageup" => "pageup",
        "pgdown" | "pagedown" => "pagedown",
        "space" => "space",
        "backspace" => "backspace",
        "tab" => "tab",
        "home" | "end" | "left" | "right" | "up" | "down" => return Some(lower.clone()),
        "print" | "printscreen" => "printscreen",
        "-" | "=" | "," | "." | "/" | ";" | "'" | "[" | "]" | "\\" | "`" => return Some(lower.clone()),
        _ => "",
    };
    if !mapped.is_empty() {
        return Some(mapped.to_string());
    }
    if lower.chars().count() == 1 {
        let c = lower.chars().next()?;
        if c.is_ascii_alphanumeric() {
            return Some(lower.clone());
        }
    }
    if let Some(n) = lower.strip_prefix('f').and_then(|n| n.parse::<u32>().ok()) {
        if (1..=24).contains(&n) {
            return Some(lower.clone());
        }
    }
    None
}

impl Shortcut {
    pub fn parse(s: &str) -> Option<Shortcut> {
        let s = s.trim();
        if s.is_empty() {
            return None;
        }
        let mut parts: Vec<&str> = s.split('+').collect();
        if s.ends_with("++") {
            // "Ctrl++": the key is "+"
            parts.truncate(parts.len() - 2);
            parts.push("+");
        }
        let (name, mods) = parts.split_last()?;
        let mut sc = Shortcut { ctrl: false, shift: false, alt: false, meta: false, key: String::new() };
        for m in mods {
            match m.trim().to_lowercase().as_str() {
                "ctrl" | "control" => sc.ctrl = true,
                "shift" => sc.shift = true,
                "alt" => sc.alt = true,
                "meta" | "win" | "super" => sc.meta = true,
                _ => return None,
            }
        }
        sc.key = if *name == "+" { "+".to_string() } else { key_name(name)? };
        Some(sc)
    }

    /// `key` is GPUI's `Keystroke::key`; the modifiers are what was held (Shift only counts for
    /// the key shortcuts that name it, as in FlameSharp).
    pub fn matches(&self, key: &str, ctrl: bool, shift: bool, alt: bool, meta: bool) -> bool {
        self.key == key.to_lowercase() && self.ctrl == ctrl && self.shift == shift && self.alt == alt && self.meta == meta
    }
}

/// "Return" shows as "Enter" in tooltips.
pub fn display_shortcut(s: &str) -> String {
    s.replace("Return", "Enter")
}

/// Whether a key press runs a shortcut: tools first (the toolbar's, then hidden drawing tools
/// that keep theirs), then the extra actions. `lookup` maps a `[Shortcuts]` name to its text
/// (the user's override or the default).
pub fn find_tool_shortcut(
    buttons: &[Tool],
    lookup: &dyn Fn(&str) -> String,
    key: &str,
    ctrl: bool,
    shift: bool,
    alt: bool,
    meta: bool,
) -> Option<Tool> {
    let hit = |t: Tool| {
        Shortcut::parse(&lookup(t.info().key)).map(|s| s.matches(key, ctrl, shift, alt, meta)).unwrap_or(false)
    };
    if let Some(t) = buttons.iter().copied().find(|t| hit(*t)) {
        return Some(t);
    }
    TOOLS.iter().map(|t| t.tool).find(|t| t.drawing() && hit(*t))
}

pub fn find_extra_shortcut(
    lookup: &dyn Fn(&str) -> String,
    key: &str,
    ctrl: bool,
    shift: bool,
    alt: bool,
    meta: bool,
) -> Option<&'static str> {
    EXTRA_SHORTCUTS.iter().map(|e| e.0).find(|name| {
        Shortcut::parse(&lookup(name)).map(|s| s.matches(key, ctrl, shift, alt, meta)).unwrap_or(false)
    })
}

/// A shortcut's default text, for `lookup` when flameshot.ini has no override.
pub fn default_shortcut(name: &str) -> &'static str {
    if let Some(t) = TOOLS.iter().find(|t| t.key == name) {
        return t.shortcut;
    }
    EXTRA_SHORTCUTS.iter().find(|e| e.0 == name).map(|e| e.2).unwrap_or("")
}

// ---------------------------------------------------------------- colors

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

pub fn parse_color(s: &str) -> Option<Rgb> {
    let s = s.trim();
    let named = match s.to_lowercase().as_str() {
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
    let h: String = if h.len() == 3 { h.chars().flat_map(|c| [c, c]).collect() } else { h.to_string() };
    if h.len() != 6 && h.len() != 8 || !h.is_ascii() {
        return None;
    }
    let n = u32::from_str_radix(&h, 16).ok()?;
    if h.len() == 8 {
        // Flameshot writes #RRGGBBAA
        return Some(Rgb((n >> 24) as u8, (n >> 16) as u8, (n >> 8) as u8));
    }
    Some(Rgb((n >> 16) as u8, (n >> 8) as u8, n as u8))
}

pub fn color_hex(c: Rgb) -> String {
    format!("#{:02x}{:02x}{:02x}", c.0, c.1, c.2)
}

pub fn is_dark(c: Rgb) -> bool {
    0.30 * c.0 as f64 / 255.0 + 0.59 * c.1 as f64 / 255.0 + 0.11 * c.2 as f64 / 255.0 <= 0.5
}

pub const SMALL_PALETTE: [&str; 10] =
    ["picker", "#800000", "#ff0000", "#ffff00", "#00ff00", "#008000", "#00ffff", "#0000ff", "#ff00ff", "#800080"];
pub const LARGE_PALETTE: [&str; 17] = [
    "picker", "#ffffff", "#ff0000", "#00ff00", "#0000ff", "#000000", "#800000", "#008000", "#000080", "#808080", "#00ffff",
    "#ff00ff", "#ffff00", "#c0c0c0", "#008080", "#800080", "#808000",
];
