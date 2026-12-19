//! Typing settings, at `%APPDATA%\Arke\ime\settings.json`.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::engine::{self, Method, Tone};

/// The shortcut that switches Vietnamese/English. `vk == 0` is a tap of the modifiers alone
/// (Ctrl+Shift pressed and released with no other key in between).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Shortcut {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub win: bool,
    /// Windows virtual-key code of the key, or 0 for the modifiers alone.
    pub vk: u32,
}

impl Default for Shortcut {
    fn default() -> Self {
        Self { ctrl: true, shift: true, alt: false, win: false, vk: 0 }
    }
}

impl Shortcut {
    /// No modifier and no key: the shortcut is off.
    pub fn is_none(&self) -> bool {
        !(self.ctrl || self.shift || self.alt || self.win) && self.vk == 0
    }

    /// As shown to the user: `Ctrl + Shift`, `Alt + Z`.
    pub fn label(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if self.ctrl {
            parts.push("Ctrl".into());
        }
        if self.alt {
            parts.push("Alt".into());
        }
        if self.shift {
            parts.push("Shift".into());
        }
        if self.win {
            parts.push("Win".into());
        }
        if self.vk != 0 {
            parts.push(vk_name(self.vk));
        }
        if parts.is_empty() { "None".into() } else { parts.join(" + ") }
    }
}

/// A key's name for a shortcut label.
pub fn vk_name(vk: u32) -> String {
    match vk {
        0x30..=0x39 | 0x41..=0x5A => char::from_u32(vk).map(String::from).unwrap_or_default(),
        0x70..=0x87 => format!("F{}", vk - 0x6F),
        0x20 => "Space".into(),
        0x09 => "Tab".into(),
        0x0D => "Enter".into(),
        0x1B => "Esc".into(),
        0x08 => "Backspace".into(),
        0x14 => "Caps Lock".into(),
        0xC0 => "`".into(),
        0xBA => ";".into(),
        0xBB => "=".into(),
        0xBC => ",".into(),
        0xBD => "-".into(),
        0xBE => ".".into(),
        0xBF => "/".into(),
        0xDB => "[".into(),
        0xDC => "\\".into(),
        0xDD => "]".into(),
        0xDE => "'".into(),
        other => format!("Key {other}"),
    }
}

/// One shortcut of the abbreviations list.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Abbreviation {
    /// What is typed: letters and digits.
    pub short: String,
    /// What it becomes when the word ends.
    pub full: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ImeOpts {
    /// Vietnamese typing is on (the keyboard hook runs). Off until the user turns it on.
    pub enabled: bool,
    /// The mode typing starts in: Vietnamese (true) or English.
    pub vietnamese: bool,
    pub method: Method,
    pub tone: Tone,
    /// `cc` → ch, `nn` → ng and the other doubled consonants.
    pub quick_telex: bool,
    /// An English word typed in Vietnamese mode gets its keys back when the word ends.
    pub restore_english: bool,
    /// Escape gives back the keys of the word being typed.
    pub escape_restores: bool,
    /// Switches Vietnamese/English.
    pub shortcut: Shortcut,
    /// Each app keeps the mode it was last switched to.
    pub per_app: bool,
    /// The remembered modes: program file name in lower case (`chrome.exe`) → Vietnamese.
    pub app_modes: BTreeMap<String, bool>,
    /// Programs Vietnamese typing never touches (file names, lower case).
    pub blacklist: Vec<String>,
    /// English while a full-screen app (a game) is in front.
    pub off_in_fullscreen: bool,
    /// Ask browsers (through UI Automation) whether the focused box of a web page is a password
    /// box, and leave those alone. Off by default: asking can slow a browser down.
    pub detect_web_passwords: bool,
    /// Expand the abbreviations.
    pub abbreviations_on: bool,
    pub abbreviations: Vec<Abbreviation>,
}

impl Default for ImeOpts {
    fn default() -> Self {
        Self {
            enabled: false,
            vietnamese: true,
            method: Method::Telex,
            tone: Tone::Old,
            quick_telex: false,
            restore_english: true,
            escape_restores: true,
            shortcut: Shortcut::default(),
            per_app: true,
            app_modes: BTreeMap::new(),
            blacklist: Vec::new(),
            off_in_fullscreen: true,
            detect_web_passwords: false,
            abbreviations_on: false,
            abbreviations: Vec::new(),
        }
    }
}

impl ImeOpts {
    /// What the engine session types with.
    pub fn engine_options(&self) -> engine::Options {
        engine::Options {
            method: self.method,
            tone: self.tone,
            quick_telex: self.quick_telex,
            restore_english: self.restore_english,
            escape_restores: self.escape_restores,
            abbreviations: if self.abbreviations_on {
                self.abbreviations.iter().map(|a| (a.short.clone(), a.full.clone())).collect()
            } else {
                Vec::new()
            },
        }
    }

    /// Reads the settings file; defaults when it is missing or broken.
    pub fn load() -> Self {
        path()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    /// Writes the settings file (through a temporary file).
    pub fn save(&self) -> std::io::Result<()> {
        let Some(path) = path() else {
            return Err(std::io::Error::other("no %APPDATA%"));
        };
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let json = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, json)?;
        std::fs::rename(&tmp, &path)
    }
}

/// `%APPDATA%\Arke\ime\settings.json`.
pub fn path() -> Option<PathBuf> {
    arke_platform::paths::roaming_file("ime").map(|d| d.join("settings.json"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_until_the_user_turns_it_on() {
        let opts = ImeOpts::default();
        assert!(!opts.enabled);
        assert!(opts.vietnamese && opts.restore_english && opts.off_in_fullscreen);
        assert!(!opts.detect_web_passwords);
        assert_eq!(opts.shortcut.label(), "Ctrl + Shift");
    }

    #[test]
    fn a_file_from_an_older_build_keeps_what_it_has() {
        let opts: ImeOpts =
            serde_json::from_str(r#"{"enabled":true,"method":"vni","unknown":1}"#).unwrap();
        assert!(opts.enabled);
        assert_eq!(opts.method, Method::Vni);
        assert_eq!(opts.tone, Tone::Old);
        let back: ImeOpts = serde_json::from_str(&serde_json::to_string(&opts).unwrap()).unwrap();
        assert_eq!(back, opts);
    }

    #[test]
    fn abbreviations_reach_the_engine_only_when_on() {
        let mut opts = ImeOpts::default();
        opts.abbreviations.push(Abbreviation { short: "vn".into(), full: "Việt Nam".into() });
        assert!(opts.engine_options().abbreviations.is_empty());
        opts.abbreviations_on = true;
        assert_eq!(opts.engine_options().abbreviations.len(), 1);
    }

    #[test]
    fn shortcut_labels() {
        let s = Shortcut { ctrl: false, shift: false, alt: true, win: false, vk: 0x5A };
        assert_eq!(s.label(), "Alt + Z");
        let none = Shortcut { ctrl: false, shift: false, alt: false, win: false, vk: 0 };
        assert!(none.is_none());
        assert_eq!(none.label(), "None");
    }
}
