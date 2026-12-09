//! What the daemon reads from `flameshot.ini` (the same file FlameSharp and Flameshot use, in
//! `%APPDATA%\FlameSharp`): the two capture keys and the flags that decide whether Windows is
//! asked to give up the Print Screen key. Read only: the Configuration window owns writing.

use std::collections::HashMap;
use std::path::PathBuf;

/// Capture the window in front (Flameshot's `TAKE_SCREENSHOT`).
pub(crate) const KEY_WINDOW: &str = "TAKE_SCREENSHOT";
/// Capture a region (`TAKE_REGION_SCREENSHOT`).
pub(crate) const KEY_REGION: &str = "TAKE_REGION_SCREENSHOT";
const DEFAULT_WINDOW: &str = "Print";
const DEFAULT_REGION: &str = "Ctrl+Print";

/// `%APPDATA%\FlameSharp\flameshot.ini`.
pub(crate) fn config_path() -> PathBuf {
    // `--shot-selftest` points this at a temporary ini with keys nobody uses.
    if let Some(path) = std::env::var_os("ARKE_SHOT_INI") {
        return PathBuf::from(path);
    }
    let base = std::env::var_os("APPDATA").map_or_else(std::env::temp_dir, PathBuf::from);
    base.join("FlameSharp").join("flameshot.ini")
}

/// The parsed file: `[General]` keys as they are, other groups as `Group/key`.
#[derive(Debug, Default)]
pub(crate) struct Ini {
    vals: HashMap<String, String>,
}

impl Ini {
    pub(crate) fn load(path: &std::path::Path) -> Self {
        std::fs::read(path)
            .map(|bytes| Self::parse(&String::from_utf8_lossy(&bytes)))
            .unwrap_or_default()
    }

    pub(crate) fn parse(text: &str) -> Self {
        let mut vals = HashMap::new();
        let mut group = "General".to_owned();
        for line in text.replace('\r', "").lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with([';', '#']) {
                continue;
            }
            if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                name.clone_into(&mut group);
                continue;
            }
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let (k, v) = (k.trim(), v.trim().trim_matches('"'));
            let key = if group == "General" {
                k.to_owned()
            } else {
                format!("{group}/{k}")
            };
            vals.insert(key, v.to_owned());
        }
        Self { vals }
    }

    /// A value as written (`[General]` keys plain, other groups as `Group/key`).
    pub(crate) fn get(&self, key: &str) -> Option<String> {
        self.vals.get(key).cloned()
    }

    pub(crate) fn bool(&self, key: &str, default: bool) -> bool {
        match self.vals.get(key).map(String::as_str) {
            Some("true") => true,
            Some("false") => false,
            _ => default,
        }
    }

    /// The key set for `name` in `[Shortcuts]`; the default when the file says nothing, empty
    /// when the user cleared it.
    pub(crate) fn shortcut(&self, name: &str) -> String {
        match self.vals.get(&format!("Shortcuts/{name}")) {
            Some(v) => v.clone(),
            None => match name {
                KEY_WINDOW => DEFAULT_WINDOW,
                KEY_REGION => DEFAULT_REGION,
                _ => "",
            }
            .to_owned(),
        }
    }
}

/// A Flameshot key (`Ctrl+Print`) in the spelling the global key code reads (`ctrl-print`);
/// `None` when it is empty or not one keystroke the system can register. Unlike the palette's
/// key, Print Screen may stand alone.
pub(crate) fn chord_of(shortcut: &str) -> Option<String> {
    let parts: Vec<String> = shortcut
        .split('+')
        .map(|p| p.trim().to_lowercase())
        .filter(|p| !p.is_empty())
        .collect();
    let (key, mods) = parts.split_last()?;
    let mut out = String::new();
    for m in mods {
        out.push_str(match m.as_str() {
            "ctrl" | "control" => "ctrl-",
            "alt" => "alt-",
            "shift" => "shift-",
            "meta" | "win" | "super" => "win-",
            _ => return None,
        });
    }
    let key = match key.as_str() {
        "return" => "enter",
        "del" => "delete",
        "ins" => "insert",
        "pgup" => "pageup",
        "pgdown" => "pagedown",
        "esc" => "escape",
        "prtsc" | "prtscr" | "printscr" => "print",
        k => k,
    };
    out.push_str(key);
    crate::platform::hotkey::Chord::parse(&out).map(|_| out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_without_a_file() {
        let ini = Ini::default();
        assert_eq!(ini.shortcut(KEY_WINDOW), "Print");
        assert_eq!(ini.shortcut(KEY_REGION), "Ctrl+Print");
        assert!(ini.bool("showDesktopNotification", true));
    }

    #[test]
    fn reads_groups_and_clears() {
        let ini = Ini::parse("[General]\r\nsavePath=\"C:/x\"\r\nignorePrntScrForcesSnipping=true\r\n[Shortcuts]\r\nTAKE_SCREENSHOT=\r\nTAKE_REGION_SCREENSHOT=Ctrl+Alt+S\r\n");
        assert!(ini.bool("ignorePrntScrForcesSnipping", false));
        assert_eq!(ini.shortcut(KEY_WINDOW), "");
        assert_eq!(ini.shortcut(KEY_REGION), "Ctrl+Alt+S");
    }

    #[test]
    fn chords() {
        assert_eq!(chord_of("Print").as_deref(), Some("print"));
        assert_eq!(chord_of("Ctrl+Print").as_deref(), Some("ctrl-print"));
        assert_eq!(chord_of("Ctrl+Shift+F9").as_deref(), Some("ctrl-shift-f9"));
        assert_eq!(chord_of(""), None);
        assert_eq!(chord_of("Ctrl+Nonsense"), None);
    }
}
