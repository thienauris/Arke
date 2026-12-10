//! The launcher's settings: the global key, where files and their contents are searched, the
//! quicklinks, snippets and custom commands, the window-arranging keys, the AI key, and which
//! sources the bar searches. Stored in `settings.json` under `launcher` (one more field of
//! [`crate::settings::Settings`]).
//!
//! Ported from Tinycast (owner's own project): the shapes and defaults are those of its
//! `settings.go`, `search.go`, `snippets.go`, `commands.go` and `windows.go`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// The AI model Tinycast starts with.
pub(crate) const DEFAULT_AI_MODEL: &str = "gemini-flash-lite-latest";

/// A word that opens a web address or a folder; `{query}` in the address is what is typed after it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Quicklink {
    pub(crate) keyword: String,
    pub(crate) name: String,
    pub(crate) url: String,
}

/// Text that is typed out from a keyword; `{date}` and `{time}` are filled in.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Snippet {
    pub(crate) name: String,
    pub(crate) keyword: String,
    pub(crate) text: String,
}

/// A command line run from the bar.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct CustomCommand {
    pub(crate) name: String,
    pub(crate) command: String,
    /// `powershell` or `cmd`.
    pub(crate) shell: String,
    /// A global key that runs it without the bar; empty: none.
    pub(crate) hotkey: String,
    /// Ask before running.
    pub(crate) confirm: bool,
    /// Show what it printed.
    pub(crate) show_output: bool,
}

impl Default for CustomCommand {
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

/// The window actions, in the order Tinycast lists them: the name in the file, the English words
/// the bar finds it by, and its default key.
pub(crate) const WINDOW_ACTIONS: [(&str, &str, &str); 17] = [
    ("LeftHalf", "left half", "Ctrl+Alt+Left"),
    ("RightHalf", "right half", "Ctrl+Alt+Right"),
    ("TopHalf", "top half", "Ctrl+Alt+Up"),
    ("BottomHalf", "bottom half", "Ctrl+Alt+Down"),
    ("TopLeft", "top left quarter", "Ctrl+Alt+U"),
    ("TopRight", "top right quarter", "Ctrl+Alt+I"),
    ("BottomLeft", "bottom left quarter", "Ctrl+Alt+J"),
    ("BottomRight", "bottom right quarter", "Ctrl+Alt+K"),
    ("LeftThird", "left third", "Ctrl+Alt+D"),
    ("CenterThird", "center third", "Ctrl+Alt+F"),
    ("RightThird", "right third", "Ctrl+Alt+G"),
    ("LeftTwoThirds", "left two thirds", "Ctrl+Alt+E"),
    ("RightTwoThirds", "right two thirds", "Ctrl+Alt+T"),
    ("Maximize", "maximize fill", "Ctrl+Alt+Enter"),
    ("AlmostMaximize", "almost maximize", ""),
    ("Center", "center", "Ctrl+Alt+C"),
    ("NextDisplay", "next display monitor screen", "Ctrl+Alt+Win+Right"),
];

/// What the bar can search or do, each on or off on its own page row.
pub(crate) const SOURCES: [&str; 10] = [
    "apps", "files", "content", "windows", "quicklinks", "snippets", "commands", "emoji", "units",
    "ai",
];

/// The launcher's settings.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct LauncherSettings {
    /// Keys of the window actions that differ from [`WINDOW_ACTIONS`]' defaults (a name, then its key;
    /// an empty key turns the action's key off).
    pub(crate) window_hotkeys: BTreeMap<String, String>,
    pub(crate) quicklinks: Vec<Quicklink>,
    pub(crate) snippets: Vec<Snippet>,
    pub(crate) commands: Vec<CustomCommand>,
    /// Folders the file search covers (environment variables allowed).
    pub(crate) file_folders: Vec<String>,
    /// Folders whose files' contents are searched.
    pub(crate) content_folders: Vec<String>,
    /// The Gemini API key; empty: the AI is off (the `GEMINI_API_KEY` variable still works).
    pub(crate) ai_key: String,
    pub(crate) ai_model: String,
    /// The AI may describe images.
    pub(crate) ai_images: bool,
    /// Sources turned off, by their [`SOURCES`] name. A list, so a source added later is on.
    pub(crate) sources_off: Vec<String>,
    /// Tinycast's settings and usage were looked for (and taken, if there) once: never again.
    pub(crate) imported: bool,
}

impl Default for LauncherSettings {
    fn default() -> Self {
        Self {
            window_hotkeys: BTreeMap::new(),
            quicklinks: default_quicklinks(),
            snippets: default_snippets(),
            commands: default_commands(),
            file_folders: vec!["%USERPROFILE%".to_owned()],
            content_folders: vec!["%USERPROFILE%".to_owned()],
            ai_key: String::new(),
            ai_model: DEFAULT_AI_MODEL.to_owned(),
            ai_images: true,
            sources_off: Vec::new(),
            imported: false,
        }
    }
}

fn q(keyword: &str, name: &str, url: &str) -> Quicklink {
    Quicklink {
        keyword: keyword.to_owned(),
        name: name.to_owned(),
        url: url.to_owned(),
    }
}

/// Tinycast's starting quicklinks.
pub(crate) fn default_quicklinks() -> Vec<Quicklink> {
    vec![
        q("g", "Google", "https://www.google.com/search?q={query}"),
        q("yt", "YouTube", "https://www.youtube.com/results?search_query={query}"),
        q("gh", "GitHub", "https://github.com/search?q={query}"),
        q("w", "Wikipedia", "https://en.wikipedia.org/w/index.php?search={query}"),
        q("map", "Google Maps", "https://www.google.com/maps/search/{query}"),
        q("dich", "Google Translate", "https://translate.google.com/?sl=auto&tl=vi&text={query}"),
        q("dl", "Downloads folder", r"%USERPROFILE%\Downloads"),
    ]
}

/// Tinycast's starting snippets.
pub(crate) fn default_snippets() -> Vec<Snippet> {
    let s = |name: &str, keyword: &str, text: &str| Snippet {
        name: name.to_owned(),
        keyword: keyword.to_owned(),
        text: text.to_owned(),
    };
    vec![
        s("Today's date", "date", "{date}"),
        s("Current time", "time", "{time}"),
        s("Email signature", "sig", "Best regards,\n<Your name>"),
    ]
}

/// Tinycast's starting commands.
pub(crate) fn default_commands() -> Vec<CustomCommand> {
    let c = |name: &str, command: &str, shell: &str, confirm: bool, show_output: bool| {
        CustomCommand {
            name: name.to_owned(),
            command: command.to_owned(),
            shell: shell.to_owned(),
            confirm,
            show_output,
            ..CustomCommand::default()
        }
    };
    vec![
        c("Flush DNS cache", "ipconfig /flushdns", "cmd", false, true),
        c(
            "IP address",
            "Get-NetIPAddress -AddressFamily IPv4 | Where-Object IPAddress -notlike '127.*' | ForEach-Object { \"$($_.InterfaceAlias): $($_.IPAddress)\" }",
            "powershell",
            false,
            true,
        ),
        c(
            "Restart Explorer",
            "Stop-Process -Name explorer -Force",
            "powershell",
            true,
            false,
        ),
    ]
}

/// The names the starting entries had while they were Vietnamese, and their English ones.
const RENAMED: [(&str, &str); 8] = [
    ("Google D\u{1ecb}ch", "Google Translate"),
    ("Th\u{1b0} m\u{1ee5}c Downloads", "Downloads folder"),
    ("Ng\u{e0}y h\u{f4}m nay", "Today's date"),
    ("Gi\u{1edd} hi\u{1ec7}n t\u{1ea1}i", "Current time"),
    ("Ch\u{1eef} k\u{fd} email", "Email signature"),
    ("Xo\u{e1} cache DNS", "Flush DNS cache"),
    ("\u{110}\u{1ecb}a ch\u{1ec9} IP", "IP address"),
    ("Kh\u{1edf}i \u{111}\u{1ed9}ng l\u{1ea1}i Explorer", "Restart Explorer"),
];
/// The starting signature's old text and its English one.
const OLD_SIGNATURE: (&str, &str) = (
    "Tr\u{e2}n tr\u{1ecd}ng,\n<T\u{ea}n c\u{1ee7}a b\u{1ea1}n>",
    "Best regards,\n<Your name>",
);

impl LauncherSettings {
    /// Gives starting entries saved under their old Vietnamese names the English ones; what the
    /// user named is left alone. `true` if anything changed.
    pub(crate) fn rename_old_defaults(&mut self) -> bool {
        let mut changed = false;
        let names = self
            .quicklinks
            .iter_mut()
            .map(|l| &mut l.name)
            .chain(self.snippets.iter_mut().map(|s| &mut s.name))
            .chain(self.commands.iter_mut().map(|c| &mut c.name));
        for name in names {
            if let Some((_, new)) = RENAMED.iter().find(|(old, _)| name.as_str() == *old) {
                *name = (*new).to_owned();
                changed = true;
            }
        }
        for s in &mut self.snippets {
            if s.text == OLD_SIGNATURE.0 {
                s.text = OLD_SIGNATURE.1.to_owned();
                changed = true;
            }
        }
        changed
    }

    /// Whether the bar uses `source` (a [`SOURCES`] name).
    pub(crate) fn source_on(&self, source: &str) -> bool {
        !self.sources_off.iter().any(|s| s == source)
    }

    pub(crate) fn set_source(&mut self, source: &str, on: bool) {
        self.sources_off.retain(|s| s != source);
        if !on {
            self.sources_off.push(source.to_owned());
        }
    }

    /// The key of window action `name`: the user's, else the default; empty: none.
    pub(crate) fn window_hotkey(&self, name: &str) -> String {
        self.window_hotkeys.get(name).cloned().unwrap_or_else(|| {
            WINDOW_ACTIONS
                .iter()
                .find(|(n, _, _)| *n == name)
                .map(|(_, _, k)| (*k).to_owned())
                .unwrap_or_default()
        })
    }

    /// Sets the key of window action `name`; the default is not stored. `false` for a name that
    /// isn't an action.
    pub(crate) fn set_window_hotkey(&mut self, name: &str, key: &str) -> bool {
        let Some((n, _, default)) = WINDOW_ACTIONS.iter().find(|(n, _, _)| n.eq_ignore_ascii_case(name))
        else {
            return false;
        };
        if key == *default {
            self.window_hotkeys.remove(*n);
        } else {
            self.window_hotkeys.insert((*n).to_owned(), key.to_owned());
        }
        true
    }

    /// Adds a quicklink from a line `keyword | name | address`; `false` if the line is not that or the
    /// keyword is taken. The name may be left out (`keyword | address`).
    pub(crate) fn add_quicklink(&mut self, line: &str) -> bool {
        let parts = split_line(line);
        let (keyword, name, url) = match parts.as_slice() {
            [k, u] => (*k, *k, *u),
            [k, n, u] => (*k, *n, *u),
            _ => return false,
        };
        if keyword.is_empty() || url.is_empty() || self.quicklinks.iter().any(|l| l.keyword == keyword)
        {
            return false;
        }
        self.quicklinks.push(q(keyword, name, url));
        true
    }

    /// Adds a snippet from `keyword | name | text` (`\n` in the text is a new line).
    pub(crate) fn add_snippet(&mut self, line: &str) -> bool {
        let parts = split_line(line);
        let [keyword, name, text] = parts.as_slice() else {
            return false;
        };
        if keyword.is_empty() || text.is_empty() || self.snippets.iter().any(|s| s.keyword == *keyword)
        {
            return false;
        }
        self.snippets.push(Snippet {
            name: (*name).to_owned(),
            keyword: (*keyword).to_owned(),
            text: text.replace("\\n", "\n"),
        });
        true
    }

    /// Adds a command from `name | command` or `name | shell | command` (`shell` is `cmd` or
    /// `powershell`).
    pub(crate) fn add_command(&mut self, line: &str) -> bool {
        let parts = split_line(line);
        let (name, shell, command) = match parts.as_slice() {
            [n, c] => (*n, "powershell", *c),
            [n, s, c] if matches!(s.to_ascii_lowercase().as_str(), "cmd" | "powershell") => {
                (*n, *s, *c)
            }
            _ => return false,
        };
        if name.is_empty() || command.is_empty() || self.commands.iter().any(|c| c.name == name) {
            return false;
        }
        self.commands.push(CustomCommand {
            name: name.to_owned(),
            command: command.to_owned(),
            shell: shell.to_ascii_lowercase(),
            ..CustomCommand::default()
        });
        true
    }
}

/// The parts of a line separated by `|`, each trimmed, at most three: the last keeps any further
/// `|` (a command line or an address may hold one).
fn split_line(line: &str) -> Vec<&str> {
    line.splitn(3, '|').map(str::trim).collect()
}

/// Tinycast's spelling of a key (`Ctrl+Alt+Left`) in the one Arke stores (`ctrl-alt-left`).
pub(crate) fn to_arke_key(key: &str) -> String {
    key.split('+')
        .map(|part| part.trim().to_lowercase())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}

/// A list of folders written on one line, separated by `;`.
pub(crate) fn folders_to_line(folders: &[String]) -> String {
    folders.join("; ")
}

/// The folders on a line written with [`folders_to_line`]: trimmed, no empty ones, no repeats.
pub(crate) fn folders_from_line(line: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for part in line.split(';') {
        let part = part.trim().trim_matches('"');
        if !part.is_empty() && !out.iter().any(|f| f.eq_ignore_ascii_case(part)) {
            out.push(part.to_owned());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_tinycast_defaults() {
        let s = LauncherSettings::default();
        assert_eq!(s.quicklinks.len(), 7);
        assert_eq!(s.window_hotkey("LeftHalf"), "Ctrl+Alt+Left");
        assert_eq!(s.window_hotkey("AlmostMaximize"), "");
        assert!(s.source_on("files"));
    }

    #[test]
    fn a_missing_launcher_key_reads_as_defaults() {
        let s: LauncherSettings = serde_json::from_str(r#"{"ai_key":"k"}"#).unwrap();
        assert_eq!(s.ai_key, "k");
        assert_eq!(s.quicklinks, default_quicklinks());
    }

    #[test]
    fn old_default_names_become_english_and_others_stay() {
        let mut s = LauncherSettings::default();
        assert!(!s.rename_old_defaults());
        s.commands[0].name = "Xo\u{e1} cache DNS".to_owned();
        s.snippets[2].text = OLD_SIGNATURE.0.to_owned();
        s.quicklinks[0].name = "My search".to_owned();
        assert!(s.rename_old_defaults());
        assert_eq!(s.commands[0].name, "Flush DNS cache");
        assert_eq!(s.snippets, default_snippets());
        assert_eq!(s.quicklinks[0].name, "My search");
    }

    #[test]
    fn sources_turn_off_and_on() {
        let mut s = LauncherSettings::default();
        s.set_source("emoji", false);
        s.set_source("emoji", false);
        assert!(!s.source_on("emoji"));
        assert_eq!(s.sources_off.len(), 1);
        s.set_source("emoji", true);
        assert!(s.source_on("emoji"));
    }

    #[test]
    fn a_window_key_equal_to_its_default_is_not_stored() {
        let mut s = LauncherSettings::default();
        assert!(s.set_window_hotkey("lefthalf", "Ctrl+Alt+H"));
        assert_eq!(s.window_hotkey("LeftHalf"), "Ctrl+Alt+H");
        assert!(s.set_window_hotkey("LeftHalf", "Ctrl+Alt+Left"));
        assert!(s.window_hotkeys.is_empty());
        assert!(!s.set_window_hotkey("Nope", "x"));
    }

    #[test]
    fn lines_add_entries() {
        let mut s = LauncherSettings::default();
        assert!(s.add_quicklink("so | Stack Overflow | https://stackoverflow.com/search?q={query}"));
        assert!(!s.add_quicklink("so | again | https://x"), "keyword taken");
        assert!(!s.add_quicklink("only one part"));
        assert!(s.add_snippet("addr | Địa chỉ | 1 Đường A\\nHà Nội"));
        assert_eq!(s.snippets.last().unwrap().text, "1 Đường A\nHà Nội");
        assert!(s.add_command("Ping | cmd | ping 1.1.1.1 | more"));
        assert_eq!(s.commands.last().unwrap().command, "ping 1.1.1.1 | more");
        assert!(s.add_command("Whoami | whoami"));
        assert_eq!(s.commands.last().unwrap().shell, "powershell");
    }

    #[test]
    fn keys_are_respelled_for_arke() {
        assert_eq!(to_arke_key("Alt+Space"), "alt-space");
        assert_eq!(to_arke_key(" Ctrl + Alt+Win+Right "), "ctrl-alt-win-right");
    }

    #[test]
    fn folder_lines_round_trip() {
        let line = folders_to_line(&["D:\\a".to_owned(), "E:\\".to_owned()]);
        assert_eq!(folders_from_line(&line), ["D:\\a", "E:\\"]);
        assert_eq!(folders_from_line(" \"D:\\a\" ;; d:\\A ;"), ["D:\\a"]);
    }
}
