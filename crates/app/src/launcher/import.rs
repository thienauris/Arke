//! Takes Tinycast's `settings.json` and `usage.json` (in `%APPDATA%\TinycastWin`) into the launcher's
//! settings, once, the first time Arke runs with the launcher. The files are only read.
//!
//! Ported from Tinycast (owner's own project): the file is the one `settings.go` writes (keys in
//! PascalCase, maybe with a BOM); `usage.json` is a map of an item's title to how often it was opened.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use super::settings::{CustomCommand, LauncherSettings, Quicklink, Snippet};

/// Where Arke keeps how often each launcher item was opened (the same shape as Tinycast's
/// `usage.json`), beside `settings.json`.
pub(crate) const USAGE_FILE: &str = "launcher-usage.json";

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "PascalCase")]
struct TinycastSettings {
    hotkey: Option<String>,
    window_hotkeys: Option<BTreeMap<String, String>>,
    quicklinks: Option<Vec<TcQuicklink>>,
    commands: Option<Vec<TcCommand>>,
    file_search_folders: Option<Vec<String>>,
    snippets: Option<Vec<TcSnippet>>,
    ai: Option<TcAi>,
    content_folders: Option<Vec<String>>,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "PascalCase")]
struct TcQuicklink {
    keyword: String,
    name: String,
    url: String,
}

#[derive(Deserialize)]
#[serde(default, rename_all = "PascalCase")]
struct TcCommand {
    name: String,
    command: String,
    shell: String,
    hotkey: String,
    confirm: bool,
    show_output: bool,
}

impl Default for TcCommand {
    fn default() -> Self {
        Self {
            name: String::new(),
            command: String::new(),
            shell: "powershell".to_owned(),
            hotkey: String::new(),
            confirm: false,
            show_output: false,
        }
    }
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "PascalCase")]
struct TcSnippet {
    name: String,
    keyword: String,
    text: String,
}

#[derive(Deserialize)]
#[serde(default, rename_all = "PascalCase")]
struct TcAi {
    api_key: String,
    model: String,
    images: bool,
}

impl Default for TcAi {
    fn default() -> Self {
        Self {
            api_key: String::new(),
            model: super::settings::DEFAULT_AI_MODEL.to_owned(),
            images: true,
        }
    }
}

/// What an import found.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Imported {
    /// Tinycast's `settings.json` was there and read.
    pub(crate) settings: bool,
    /// Its `usage.json` was copied.
    pub(crate) usage: bool,
}

/// Tinycast's folder, `%APPDATA%\TinycastWin`.
pub(crate) fn tinycast_dir() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("TinycastWin"))
}

/// Reads Tinycast's settings from `text` into `to`, which keeps what Tinycast doesn't say. `false`
/// if the text isn't Tinycast's settings.
pub(crate) fn apply(text: &str, to: &mut LauncherSettings) -> bool {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let Ok(tc) = serde_json::from_str::<TinycastSettings>(text) else {
        return false;
    };
    if let Some(key) = tc.hotkey.filter(|k| !k.trim().is_empty()) {
        to.hotkey = key.trim().to_owned();
    }
    if let Some(keys) = tc.window_hotkeys {
        for (name, key) in keys {
            // A name this version of the launcher doesn't know is left out.
            to.set_window_hotkey(&name, key.trim());
        }
    }
    if let Some(list) = tc.quicklinks {
        to.quicklinks = list
            .into_iter()
            .filter(|l| !l.keyword.is_empty() && !l.url.is_empty())
            .map(|l| Quicklink {
                keyword: l.keyword,
                name: l.name,
                url: l.url,
            })
            .collect();
    }
    if let Some(list) = tc.commands {
        to.commands = list
            .into_iter()
            .filter(|c| !c.name.is_empty() && !c.command.is_empty())
            .map(|c| CustomCommand {
                name: c.name,
                command: c.command,
                shell: if c.shell.is_empty() {
                    "powershell".to_owned()
                } else {
                    c.shell
                },
                hotkey: c.hotkey,
                confirm: c.confirm,
                show_output: c.show_output,
            })
            .collect();
    }
    if let Some(list) = tc.snippets {
        to.snippets = list
            .into_iter()
            .filter(|s| !s.keyword.is_empty())
            .map(|s| Snippet {
                name: s.name,
                keyword: s.keyword,
                text: s.text,
            })
            .collect();
    }
    if let Some(list) = tc.file_search_folders {
        to.file_folders = list;
    }
    if let Some(list) = tc.content_folders {
        to.content_folders = list;
    }
    if let Some(ai) = tc.ai {
        to.ai_key = ai.api_key;
        if !ai.model.is_empty() {
            to.ai_model = ai.model;
        }
        to.ai_images = ai.images;
    }
    true
}

/// Imports from `from` (Tinycast's folder) into `to`, copying `usage.json` into `arke_dir` unless Arke
/// already has one. Reads the disk: background thread.
pub(crate) fn import_from(from: &Path, arke_dir: &Path, to: &mut LauncherSettings) -> Imported {
    let mut found = Imported::default();
    if let Ok(bytes) = std::fs::read(from.join("settings.json")) {
        found.settings = apply(&String::from_utf8_lossy(&bytes), to);
    }
    let target = arke_dir.join(USAGE_FILE);
    if !target.exists()
        && let Ok(bytes) = std::fs::read(from.join("usage.json"))
        && serde_json::from_slice::<BTreeMap<String, u32>>(&bytes).is_ok()
    {
        found.usage = std::fs::write(&target, bytes).is_ok();
    }
    found
}

/// The first-run import: once per settings file, from `%APPDATA%\TinycastWin`. Whatever is found
/// (or not) the launcher is marked as imported, so the next start doesn't look again and what the
/// user then changes isn't overwritten. `true` if `launcher` changed and wants saving.
pub(crate) fn first_run(launcher: &mut LauncherSettings, arke_dir: &Path) -> bool {
    if launcher.imported {
        return false;
    }
    if let Some(dir) = tinycast_dir() {
        let found = import_from(&dir, arke_dir, launcher);
        log::info!("launcher: Tinycast import from {}: {found:?}", dir.display());
    }
    launcher.imported = true;
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\u{feff}{\n  \"Hotkey\": \"Ctrl+Space\",\n  \"WindowHotkeys\": {\"LeftHalf\": \"Ctrl+Alt+H\", \"RightHalf\": \"Ctrl+Alt+Right\", \"Bogus\": \"x\"},\n  \"Quicklinks\": [{\"Keyword\": \"so\", \"Name\": \"SO\", \"Url\": \"https://stackoverflow.com/search?q={query}\"}, {\"Keyword\": \"\", \"Name\": \"x\", \"Url\": \"y\"}],\n  \"Commands\": [{\"Name\": \"Ping\", \"Command\": \"ping 1.1.1.1\", \"Confirm\": true}],\n  \"FileSearchFolders\": [\"D:\\\\dev\", \"E:\\\\\"],\n  \"Snippets\": [{\"Name\": \"Mail\", \"Keyword\": \"mail\", \"Text\": \"a@b.c\"}],\n  \"Ai\": {\"ApiKey\": \"KEY\", \"Model\": \"m\", \"Images\": false},\n  \"ContentFolders\": null\n}";

    #[test]
    fn a_tinycast_file_is_taken() {
        let mut l = LauncherSettings::default();
        assert!(apply(SAMPLE, &mut l));
        assert_eq!(l.hotkey, "Ctrl+Space");
        assert_eq!(l.window_hotkey("LeftHalf"), "Ctrl+Alt+H");
        assert_eq!(l.window_hotkeys.len(), 1, "a default key isn't stored, nor a bogus name");
        assert_eq!(l.quicklinks.len(), 1);
        assert_eq!(l.commands[0].shell, "powershell");
        assert!(l.commands[0].confirm);
        assert_eq!(l.file_folders, ["D:\\dev", "E:\\"]);
        assert_eq!(l.content_folders, ["%USERPROFILE%"], "null keeps ours");
        assert_eq!(l.snippets[0].keyword, "mail");
        assert_eq!((l.ai_key.as_str(), l.ai_model.as_str(), l.ai_images), ("KEY", "m", false));
    }

    #[test]
    fn a_file_that_is_not_json_changes_nothing() {
        let mut l = LauncherSettings::default();
        assert!(!apply("{ nope", &mut l));
        assert_eq!(l, LauncherSettings::default());
    }

    #[test]
    fn the_import_reads_and_copies_once() {
        let base = std::env::temp_dir().join(format!("arke-tc-import-{}", std::process::id()));
        let (from, to) = (base.join("tc"), base.join("arke"));
        std::fs::create_dir_all(&from).unwrap();
        std::fs::create_dir_all(&to).unwrap();
        std::fs::write(from.join("settings.json"), SAMPLE).unwrap();
        std::fs::write(from.join("usage.json"), r#"{"Chrome": 4}"#).unwrap();
        let mut l = LauncherSettings::default();
        let found = import_from(&from, &to, &mut l);
        assert_eq!(found, Imported { settings: true, usage: true });
        assert!(to.join(USAGE_FILE).exists());
        // Arke's own usage is kept.
        std::fs::write(from.join("usage.json"), r#"{"Chrome": 9}"#).unwrap();
        assert!(!import_from(&from, &to, &mut l).usage);
        assert_eq!(
            std::fs::read_to_string(to.join(USAGE_FILE)).unwrap(),
            r#"{"Chrome": 4}"#
        );
        // No Tinycast: nothing found.
        assert_eq!(
            import_from(&base.join("none"), &to, &mut LauncherSettings::default()),
            Imported::default()
        );
        let _ = std::fs::remove_dir_all(&base);
    }
}
