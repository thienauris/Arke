//! The palette source for system actions, window snapping and custom commands, plus the global
//! keys that run them without opening the palette. Ported from Tinycast (owner's own project).

use std::sync::{LazyLock, Mutex};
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

/// The settings in effect (`settings.launcher`), kept current by [`init`].
static CONFIG: Mutex<Option<LauncherConfig>> = Mutex::new(None);

fn config() -> LauncherConfig {
    CONFIG
        .lock()
        .map(|c| c.clone().unwrap_or_default())
        .unwrap_or_default()
}

/// The provider.
pub(crate) struct SysProvider;

impl SysProvider {
    /// Reads the settings on every search.
    pub(crate) const fn new() -> Self {
        Self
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
        entries(&config())
            .iter()
            .filter(|e| matches(query, &fold(&format!("{} {}", e.title, e.keywords))))
            .map(item)
            .collect()
    }

    fn run(&self, item: &Item, _cx: &mut App) -> Outcome {
        let config = config();
        if let Some(entry) = entries(&config).into_iter().find(|e| e.id == item.id) {
            #[cfg(windows)]
            dispatch(&config, &entry, TARGET.load(Ordering::Relaxed), true);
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

/// Pure: a result as fixed rows: the head (Enter copies everything), then one row per line
/// (Enter copies the line). Tinycast's `execute`.
pub(crate) fn output_items(outcome: &super::custom::Outcome) -> Vec<Item> {
    use super::custom::Status;
    let glyph = match outcome.status {
        Status::Ok => "\u{E73E}",      // CheckMark
        Status::Warning => "\u{E7BA}", // Warning
        Status::Failed => "\u{EA39}",  // ErrorBadge
    };
    let mut items = vec![Item {
        id: outcome.body.clone(),
        title: outcome.head.clone(),
        icon: Icon::Glyph(glyph.to_owned()),
        action: "Copy toàn bộ".to_owned(),
        ..Item::default()
    }];
    items.extend(super::custom::body_lines(&outcome.body).into_iter().map(|line| Item {
        id: line.to_owned(),
        title: line.to_owned(),
        action: "Copy dòng này".to_owned(),
        ..Item::default()
    }));
    items
}

/// Rows waiting for the UI thread, sent by the thread a command ran on.
static OUTPUT: LazyLock<(flume::Sender<Vec<Item>>, flume::Receiver<Vec<Item>>)> =
    LazyLock::new(flume::unbounded);

/// A result worth seeing goes into the palette, which opens for it (Tinycast: "the palette
/// opens only when there is output to see or an error").
#[cfg(windows)]
fn show_result(outcome: super::custom::Outcome) {
    if outcome.show {
        let _ = OUTPUT.0.send(output_items(&outcome));
    }
}

/// The global keys now registered: dropping them gives the keys back.
#[cfg(windows)]
#[derive(Default)]
struct Keys {
    registrations: Option<super::hotkeys::Registrations>,
    by_id: std::collections::HashMap<u32, Entry>,
}

#[cfg(windows)]
static KEYS: Mutex<Keys> = Mutex::new(Keys {
    registrations: None,
    by_id: std::collections::HashMap::new(),
});

#[cfg(windows)]
static KEY_PRESSES: LazyLock<(flume::Sender<u32>, flume::Receiver<u32>)> =
    LazyLock::new(|| flume::bounded(8));

/// Registers the global keys of window snapping and custom commands for `config` (they act on
/// the focused window without opening the palette), giving back the old ones first.
#[cfg(windows)]
fn register_keys(config: &LauncherConfig) {
    use crate::platform::hotkey::Chord;

    let Ok(mut keys) = KEYS.lock() else {
        return;
    };
    keys.registrations = None; // the same chord may come back
    keys.by_id.clear();
    let mut chords = Vec::new();
    for (n, entry) in entries(config).into_iter().enumerate() {
        let Some(chord) = entry.hotkey.as_deref().and_then(Chord::parse) else {
            continue;
        };
        let id = u32::try_from(n + 1).unwrap_or(0);
        chords.push((id, chord));
        keys.by_id.insert(id, entry);
    }
    match super::hotkeys::register_all(chords, KEY_PRESSES.0.clone()) {
        Ok((registrations, failed)) => {
            for (id, err) in failed {
                let title = keys.by_id.get(&id).map_or("?", |e| e.title.as_str());
                log::warn!("launcher: key of \"{title}\" not registered: {err}");
            }
            keys.registrations = Some(registrations);
        }
        Err(err) => log::warn!("launcher: keys not registered: {err}"),
    }
}

/// Follows `settings.launcher` (commands and window keys), registers the keys and shows command
/// output in the palette. Once per process, UI thread.
#[cfg(windows)]
pub(crate) fn init(cx: &mut App) {
    use gpui::Entity;

    use crate::settings::SettingsStore;

    let follow = |store: &Entity<SettingsStore>, cx: &mut App| {
        let wanted = LauncherConfig::from_settings(&store.read(cx).settings.launcher);
        let Ok(mut current) = CONFIG.lock() else {
            return;
        };
        if current.as_ref() == Some(&wanted) {
            return;
        }
        *current = Some(wanted.clone());
        drop(current);
        register_keys(&wanted);
    };
    let store = SettingsStore::global(cx);
    follow(&store, cx);
    cx.observe(&store, move |store, cx| follow(&store, cx)).detach();

    // A key press: do what its entry says, on this thread's own thread (never the UI).
    let spawned = std::thread::Builder::new()
        .name("launcher-keys".into())
        .spawn(|| {
            while let Ok(id) = KEY_PRESSES.1.recv() {
                let entry = KEYS.lock().ok().and_then(|k| k.by_id.get(&id).cloned());
                if let Some(entry) = entry {
                    let target = super::snap::foreground();
                    dispatch(&config(), &entry, target, entry.confirm.is_some());
                }
            }
        });
    if let Err(err) = spawned {
        log::warn!("launcher: keys thread: {err}");
    }

    let rows = OUTPUT.1.clone();
    cx.spawn(async move |cx| {
        while let Ok(items) = rows.recv_async().await {
            cx.update(|cx| crate::launcher::show_fixed(items, cx));
        }
    })
    .detach();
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
    fn output_shows_a_head_then_one_row_per_line() {
        let outcome = super::super::custom::CustomCommand {
            name: "IP".into(),
            command: "x".into(),
            ..Default::default()
        }
        .describe(0, "a\n\nb", "");
        let rows = output_items(&{
            let mut o = outcome;
            o.show = true;
            o
        });
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].title, "IP");
        assert_eq!(rows[0].id, "a\n\nb");
        assert_eq!(rows[2].id, "b");
    }

    #[test]
    fn search_lists_the_snap_actions() {
        let rows = SysProvider::new().search("nua trai");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].title, "Nửa trái");
        assert!(SysProvider::new().search("").is_empty());
    }
}
