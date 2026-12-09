//! System actions, custom shell commands and window snapping for the command palette.
//!
//! Ported from Tinycast (owner's own project): `native.go`, `commands.go`, `windows.go`.
//!
//! [`provider::SysProvider`] plugs them into the palette. The pieces don't depend on its look: [`entries`] gives every action with its title, search words and default hotkey, [`run`]
//! does one, and [`hotkeys`] registers the global keys (window snapping and custom commands work
//! without opening the palette, like in Tinycast).

// The palette shell wires these in; until then the items are only reached by tests.
#![allow(dead_code, reason = "wired in by the palette shell (tc-shell)")]

pub(super) mod custom;
pub(super) mod hotkeys;
pub(super) mod provider;
pub(super) mod snap;
pub(super) mod system;

use std::collections::HashMap;

pub(super) use provider::{SysProvider, remember_target};
#[cfg(windows)]
pub(super) use provider::init;

use custom::CustomCommand;
use snap::SnapAction;
use system::SysAction;

/// What an entry does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    /// Lock, sleep, restart, shut down, dark mode...
    System(SysAction),
    /// Move the previous window.
    Window(SnapAction),
    /// The custom command at this index of the configured list.
    Custom(usize),
}

/// One row the palette can show.
#[derive(Clone, Debug)]
pub(crate) struct Entry {
    /// Stable id: also the key of a hotkey override in [`LauncherConfig::hotkeys`].
    pub(crate) id: String,
    /// Shown title (Vietnamese, as in Tinycast).
    pub(crate) title: String,
    /// Group header: "Hệ thống", "Quản lý cửa sổ", "Lệnh".
    pub(crate) group: &'static str,
    /// Extra words the search matches (English and unaccented Vietnamese).
    pub(crate) keywords: String,
    /// The global key in the app's stored spelling (`ctrl-alt-left`), if any.
    pub(crate) hotkey: Option<String>,
    /// What running it does.
    pub(crate) action: Action,
    /// Ask "Yes/No" before running.
    pub(crate) confirm: Option<String>,
}

/// The user's choices for this part of the palette, read from `settings.launcher`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LauncherConfig {
    /// Hotkey overrides by entry id (`"win:LeftHalf"`); an empty string turns the key off.
    pub(crate) hotkeys: HashMap<String, String>,
    /// The custom commands, in order.
    pub(crate) commands: Vec<CustomCommand>,
}

impl Default for LauncherConfig {
    /// Tinycast's keys and starter commands.
    fn default() -> Self {
        Self {
            hotkeys: HashMap::new(),
            commands: custom::defaults(),
        }
    }
}

impl LauncherConfig {
    /// From the settings page's fields (`launcher.window_hotkeys`, `launcher.commands`).
    pub(crate) fn from_settings(s: &super::settings::LauncherSettings) -> Self {
        Self {
            hotkeys: s
                .window_hotkeys
                .iter()
                .map(|(name, key)| (format!("win:{name}"), key.clone()))
                .collect(),
            commands: s
                .commands
                .iter()
                .map(|c| CustomCommand {
                    name: c.name.clone(),
                    command: c.command.clone(),
                    shell: custom::Shell::from_name(&c.shell),
                    hotkey: c.hotkey.clone(),
                    confirm: c.confirm,
                    show_output: c.show_output,
                })
                .collect(),
        }
    }
}

/// Every action, in the order Tinycast lists them.
pub(crate) fn entries(config: &LauncherConfig) -> Vec<Entry> {
    let mut out = Vec::new();
    for a in SysAction::ALL {
        let id = format!("sys:{}", a.id());
        out.push(Entry {
            hotkey: hotkey_for(config, &id, None),
            id,
            title: a.title().into(),
            group: "Hệ thống",
            keywords: a.keywords().into(),
            action: Action::System(*a),
            confirm: a.confirm().map(Into::into),
        });
    }
    for a in SnapAction::ALL {
        let id = format!("win:{}", a.id());
        out.push(Entry {
            hotkey: hotkey_for(config, &id, a.default_hotkey()),
            id,
            title: a.title().into(),
            group: "Quản lý cửa sổ",
            keywords: format!("window cua so {}", a.keywords()),
            action: Action::Window(*a),
            confirm: None,
        });
    }
    for (i, c) in config.commands.iter().enumerate() {
        if c.name.is_empty() || c.command.is_empty() {
            continue;
        }
        let id = format!("cmd:{i}");
        out.push(Entry {
            hotkey: hotkey_for(config, &id, (!c.hotkey.is_empty()).then_some(c.hotkey.as_str())),
            id,
            title: c.name.clone(),
            group: "Lệnh",
            keywords: format!("command lenh {}", c.shell.name()),
            action: Action::Custom(i),
            confirm: c.confirm.then(|| format!("Chạy \"{}\"?", c.name)),
        });
    }
    out
}

/// The key of an entry: the user's override (empty = off), else the default, converted to the
/// app's spelling. `None` when the key can't be read.
fn hotkey_for(config: &LauncherConfig, id: &str, default: Option<&str>) -> Option<String> {
    let spec = config.hotkeys.get(id).map(String::as_str).or(default)?;
    hotkeys::to_stored(spec)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_settings_page_fields() {
        let mut s = super::super::settings::LauncherSettings::default();
        s.window_hotkeys.insert("LeftHalf".into(), "Ctrl+Shift+H".into());
        s.commands[0].shell = "CMD".into();
        let config = LauncherConfig::from_settings(&s);
        assert_eq!(config.hotkeys["win:LeftHalf"], "Ctrl+Shift+H");
        assert_eq!(config.commands[0].shell, custom::Shell::Cmd);
        assert_eq!(config.commands.len(), s.commands.len());
    }

    #[test]
    fn lists_the_snap_actions_with_rectangle_keys() {
        let all = entries(&LauncherConfig::default());
        let left = all.iter().find(|e| e.title == "Nửa trái").unwrap();
        assert_eq!(left.hotkey.as_deref(), Some("ctrl-alt-left"));
        let next = all.iter().find(|e| e.id == "win:NextDisplay").unwrap();
        assert_eq!(next.hotkey.as_deref(), Some("ctrl-alt-win-right"));
        let almost = all.iter().find(|e| e.id == "win:AlmostMaximize").unwrap();
        assert_eq!(almost.hotkey, None);
    }

    #[test]
    fn an_override_wins_and_empty_turns_the_key_off() {
        let mut config = LauncherConfig::default();
        config.hotkeys.insert("win:LeftHalf".into(), "Ctrl+Shift+H".into());
        config.hotkeys.insert("win:Maximize".into(), String::new());
        let all = entries(&config);
        let get = |id: &str| all.iter().find(|e| e.id == id).unwrap().hotkey.clone();
        assert_eq!(get("win:LeftHalf").as_deref(), Some("ctrl-shift-h"));
        assert_eq!(get("win:Maximize"), None);
    }

    #[test]
    fn dangerous_actions_ask_first() {
        let all = entries(&LauncherConfig::default());
        let shutdown = all.iter().find(|e| e.id == "sys:shutdown").unwrap();
        assert!(shutdown.confirm.is_some());
        let lock = all.iter().find(|e| e.id == "sys:lock").unwrap();
        assert!(lock.confirm.is_none());
    }
}
