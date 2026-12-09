//! The palette source for system actions, window snapping and custom commands, plus the global
//! keys that run them without opening the palette. Ported from Tinycast (owner's own project).

use std::sync::atomic::{AtomicIsize, Ordering};

use gpui::App;

use super::{Action, Entry, LauncherConfig, entries};
use crate::launcher::{Icon, Item, Outcome, Provider};

/// The window that had the focus before the palette opened: what "Nửa trái" acts on.
static TARGET: AtomicIsize = AtomicIsize::new(0);

/// Remembers the focused window. Call it just before the palette window opens.
pub(crate) fn remember_target() {
    #[cfg(windows)]
    TARGET.store(super::snap::foreground(), Ordering::Relaxed);
}

/// Pure: lower-case without Vietnamese accents ("Nửa trái" → "nua trai"), so typing without
/// accents finds it.
pub(crate) fn fold(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'à' | 'á' | 'ạ' | 'ả' | 'ã' | 'â' | 'ầ' | 'ấ' | 'ậ' | 'ẩ' | 'ẫ' | 'ă' | 'ằ' | 'ắ' | 'ặ'
            | 'ẳ' | 'ẵ' => 'a',
            'è' | 'é' | 'ẹ' | 'ẻ' | 'ẽ' | 'ê' | 'ề' | 'ế' | 'ệ' | 'ể' | 'ễ' => 'e',
            'ì' | 'í' | 'ị' | 'ỉ' | 'ĩ' => 'i',
            'ò' | 'ó' | 'ọ' | 'ỏ' | 'õ' | 'ô' | 'ồ' | 'ố' | 'ộ' | 'ổ' | 'ỗ' | 'ơ' | 'ờ' | 'ớ' | 'ợ'
            | 'ở' | 'ỡ' => 'o',
            'ù' | 'ú' | 'ụ' | 'ủ' | 'ũ' | 'ư' | 'ừ' | 'ứ' | 'ự' | 'ử' | 'ữ' => 'u',
            'ỳ' | 'ý' | 'ỵ' | 'ỷ' | 'ỹ' => 'y',
            'đ' => 'd',
            other => other,
        })
        .collect()
}

/// Pure: every word of the query is in the haystack (title + keywords, folded).
pub(crate) fn matches(query: &str, haystack: &str) -> bool {
    let q = fold(query);
    let words: Vec<&str> = q.split_whitespace().collect();
    !words.is_empty() && words.iter().all(|w| haystack.contains(w))
}

/// Pure: `ctrl-alt-left` → `["Ctrl", "Alt", "←"]`, the chips beside a title.
pub(crate) fn chips(stored: &str) -> Vec<String> {
    stored
        .split('-')
        .map(|p| match p {
            "ctrl" => "Ctrl".to_owned(),
            "alt" => "Alt".to_owned(),
            "shift" => "Shift".to_owned(),
            "win" => "Win".to_owned(),
            "left" => "←".to_owned(),
            "right" => "→".to_owned(),
            "up" => "↑".to_owned(),
            "down" => "↓".to_owned(),
            "enter" => "Enter".to_owned(),
            other => other.to_uppercase(),
        })
        .collect()
}

/// The provider.
pub(crate) struct SysProvider {
    config: LauncherConfig,
}

impl SysProvider {
    /// With the default config (Tinycast's keys and starter commands).
    pub(crate) fn new() -> Self {
        Self {
            config: LauncherConfig::default(),
        }
    }
}

fn item(e: &Entry) -> Item {
    Item {
        id: e.id.clone(),
        title: e.title.clone(),
        subtitle: e.group.to_owned(),
        icon: Icon::None,
        keys: e.hotkey.as_deref().map(chips).unwrap_or_default(),
        group: e.group.to_owned(),
        action: match e.action {
            Action::System(_) => "Chạy".to_owned(),
            Action::Window(_) => "Áp dụng cho cửa sổ trước đó".to_owned(),
            Action::Custom(_) => "Chạy lệnh".to_owned(),
        },
        score: 50,
        ..Item::default()
    }
}

impl Provider for SysProvider {
    fn name(&self) -> &'static str {
        "Hệ thống"
    }

    fn search(&self, query: &str) -> Vec<Item> {
        entries(&self.config)
            .iter()
            .filter(|e| matches(query, &fold(&format!("{} {}", e.title, e.keywords))))
            .map(item)
            .collect()
    }

    fn run(&self, item: &Item, _cx: &mut App) -> Outcome {
        if let Some(entry) = entries(&self.config).into_iter().find(|e| e.id == item.id) {
            #[cfg(windows)]
            dispatch(&self.config, &entry, TARGET.load(Ordering::Relaxed), true);
            #[cfg(not(windows))]
            let _ = entry;
        }
        Outcome::Close
    }
}

/// Does what the entry says. `ask` = confirm first (not for a key the user pressed on purpose
/// for a command that has no confirm flag). Window actions act on `target`. Never blocks the
/// caller: dialogs and commands run on threads of their own.
#[cfg(windows)]
fn dispatch(config: &LauncherConfig, entry: &Entry, target: isize, ask: bool) {
    let action = entry.action.clone();
    let question = entry.confirm.clone().filter(|_| ask);
    let command = match action {
        Action::Custom(i) => config.commands().get(i).cloned(),
        _ => None,
    };
    std::thread::spawn(move || {
        if let Some(q) = question {
            if !super::system::confirm(&q) {
                return;
            }
        }
        match action {
            Action::System(a) => super::system::run(a),
            Action::Window(w) => super::snap::apply(w, target),
            Action::Custom(_) => {
                if let Some(c) = command {
                    super::custom::spawn(c, show_result);
                }
            }
        }
    });
}

/// A result worth seeing. The palette view has no output list yet, so a message box shows it.
#[cfg(windows)]
fn show_result(outcome: super::custom::Outcome) {
    if !outcome.show {
        return;
    }
    let body: Vec<&str> = super::custom::body_lines(&outcome.body).into_iter().take(30).collect();
    super::system::notify(&format!("{}\n\n{}", outcome.head, body.join("\n")));
}

/// Registers the global keys of window snapping and custom commands (they act on the focused
/// window without opening the palette). Once per process; the keys live until the process ends.
#[cfg(windows)]
pub(crate) fn start_hotkeys() {
    use std::collections::HashMap;

    use crate::platform::hotkey::Chord;

    let config = LauncherConfig::default();
    let all = entries(&config);
    let mut keys = Vec::new();
    let mut by_id: HashMap<u32, Entry> = HashMap::new();
    for (n, entry) in all.into_iter().enumerate() {
        let Some(chord) = entry.hotkey.as_deref().and_then(Chord::parse) else {
            continue;
        };
        let id = u32::try_from(n + 1).unwrap_or(0);
        keys.push((id, chord));
        by_id.insert(id, entry);
    }
    let (tx, rx) = flume::bounded::<u32>(8);
    match super::hotkeys::register_all(keys, tx) {
        Ok((registrations, failed)) => {
            for (id, err) in failed {
                let title = by_id.get(&id).map_or("?", |e| e.title.as_str());
                log::warn!("launcher: key of \"{title}\" not registered: {err}");
            }
            let spawned = std::thread::Builder::new()
                .name("launcher-keys".into())
                .spawn(move || {
                    let _keep = registrations; // gives the keys back if this thread ever ends
                    while let Ok(id) = rx.recv() {
                        if let Some(entry) = by_id.get(&id) {
                            let target = super::snap::foreground();
                            dispatch(&config, entry, target, entry.confirm.is_some());
                        }
                    }
                });
            if let Err(err) = spawned {
                log::warn!("launcher: keys thread: {err}");
            }
        }
        Err(err) => log::warn!("launcher: keys not registered: {err}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_without_accents_finds_vietnamese_titles() {
        assert_eq!(fold("Nửa trái"), "nua trai");
        assert!(matches("nua trai", &fold("Nửa trái window cua so left half")));
        assert!(matches("khoa", &fold("Khoá máy lock")));
        assert!(matches("DONG", &fold("Đồng bộ")));
        assert!(!matches("", "anything"));
        assert!(!matches("zzz", "nua trai"));
    }

    #[test]
    fn english_keywords_work_too() {
        let hay = fold("Nửa trái window cua so left half");
        assert!(matches("left half", &hay));
        assert!(matches("left", &hay));
    }

    #[test]
    fn chips_show_arrows() {
        assert_eq!(chips("ctrl-alt-left"), vec!["Ctrl", "Alt", "←"]);
        assert_eq!(chips("ctrl-alt-win-right"), vec!["Ctrl", "Alt", "Win", "→"]);
        assert_eq!(chips("ctrl-alt-u"), vec!["Ctrl", "Alt", "U"]);
    }

    #[test]
    fn search_lists_the_snap_actions() {
        let rows = SysProvider::new().search("nua trai");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].title, "Nửa trái");
        assert!(SysProvider::new().search("").is_empty());
    }
}
