//! The command palette (Alt+Space from any program): ported from Tinycast (owner's own project).
//!
//! `mod.rs` is the plumbing: the [`Provider`] trait other result sources plug into, the list
//! of providers ([`providers`]), and the global key that opens/closes the window. The window
//! itself is `view.rs`.
//!
//! Adding a result source: implement [`Provider`] in its own file and add it to
//! [`providers::all`]. `search` runs on a background thread (never block the UI in it);
//! `run` runs on the UI thread.

pub(crate) mod import;
pub(crate) mod ai;
mod ask;
mod content_index;
mod files;
pub(crate) mod fold;
mod native;
mod quick;
mod providers;
mod tools;
pub(crate) mod settings;
mod sys;
pub(crate) mod apps;
mod text;
mod selftest;
pub(crate) use selftest::{ARG as SELFTEST_ARG, run as run_selftest};
mod view;
mod winpos;

use std::any::Any;
use std::sync::Arc;

use gpui::{App, Entity, Global, WindowHandle};

use crate::explorer::Services;
use crate::global_hotkey::{Backend, SystemBackend};
use crate::commands::canonical;
use crate::platform::hotkey::{Chord, HotkeyError};
use crate::settings::SettingsStore;

/// How a row's icon is drawn.
#[derive(Clone, Debug, Default)]
pub(crate) enum Icon {
    #[default]
    None,
    /// A character of Segoe Fluent Icons / Segoe MDL2 Assets (Tinycast's `Glyph`).
    Glyph(String),
    /// An emoji (drawn with Segoe UI Emoji, not the icon font).
    Emoji(String),
    /// An image file (an app or file icon, PNG).
    File(std::path::PathBuf),
}

/// One result row. Plain data, so a provider can build it on any thread; what Enter does is
/// the provider's [`Provider::run`], told which row it was (`id` is the provider's own).
#[derive(Clone, Debug, Default)]
pub(crate) struct Item {
    /// The provider's own key for the row (a path, a command name...); `run` gets it back.
    pub(crate) id: String,
    pub(crate) title: String,
    /// The dim text at the row's right end ("App", a folder...).
    pub(crate) subtitle: String,
    pub(crate) icon: Icon,
    /// Key chips beside the title (`["Ctrl", "Alt", "←"]`).
    pub(crate) keys: Vec<String>,
    /// The group header the row is listed under; empty uses the provider's name.
    pub(crate) group: String,
    /// Footer text for Enter ("Open app"); empty says "Run".
    pub(crate) action: String,
    /// Footer text for Ctrl+Enter ("Copy only"); empty: the row has no second action.
    pub(crate) alt_action: String,
    /// Higher first, within the provider's rows.
    pub(crate) score: i32,
    /// Index of the provider that produced it (set by the launcher).
    pub(crate) provider: usize,
}

/// What the launcher does after [`Provider::run`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// Close the window (the usual).
    #[default]
    Close,
    /// Stay open (the provider shows its output elsewhere).
    KeepOpen,
    /// Put this text in the search box instead (Tinycast's `Fill`: "yt ", "= ").
    Fill(String),
    /// Run quick action `n` (`ai::QUICK_ACTIONS`) on the text selected in the previous window.
    Quick(usize),
    /// Ask the AI this question; the answer replaces the list (see `ask.rs`).
    Ask(String),
    /// Show a message (title, text) in the answer panel.
    Notice(String, String),
}

/// A source of results. `Send + Sync`: `search` runs on a background thread.
pub(crate) trait Provider: Send + Sync {
    /// The group header for this provider's rows ("App", "Files"...).
    fn name(&self) -> &'static str;
    /// Rows for `query` (as typed, not normalized); an empty query asks for the suggestions
    /// to show on open (usually none, or the most used). Cheap and cancel-friendly: it is
    /// called again on every key press and only the last answer is shown.
    fn search(&self, query: &str) -> Vec<Item>;
    /// Like [`search`](Self::search) for a source that can stop early: `cancel` turns true
    /// when the user typed on and the answer is no longer wanted. The default ignores it.
    fn search_cancel(&self, query: &str, _cancel: &std::sync::atomic::AtomicBool) -> Vec<Item> {
        self.search(query)
    }
    /// A source that can take a noticeable time (files, content): the launcher waits a moment
    /// before asking it, so fast typing does not start a search per key, and shows the other
    /// sources' rows without waiting for it.
    fn slow(&self) -> bool {
        false
    }
    /// Enter on one of this provider's rows.
    fn run(&self, item: &Item, cx: &mut App) -> Outcome;
    /// A prefix that makes this provider the only one asked ("?": the AI, as in Tinycast, so
    /// no file search runs for a question).
    fn exclusive_prefix(&self) -> Option<char> {
        None
    }
    /// Ctrl+Enter on a row that has an `alt_action`.
    fn run_alt(&self, _item: &Item, _cx: &mut App) -> Outcome {
        Outcome::Close
    }
    /// Arke started (once, resident, UI thread): schedule background upkeep.
    fn on_start(&self) {}
    /// The window is about to open: refresh what the provider keeps.
    fn on_open(&self, _cx: &mut App) {}
}

/// Key chips of a spelling like Tinycast's settings: `"Ctrl+Alt+Left"` -> `["Ctrl", "Alt", "←"]`.
/// Bytes the content index holds in memory (the memory report).
pub(crate) fn content_memory() -> usize {
    content_index::memory_bytes()
}

pub(crate) fn chips(spec: &str) -> Vec<String> {
    spec.split('+')
        .map(str::trim)
        .filter(|k| !k.is_empty())
        .map(|k| match k.to_lowercase().as_str() {
            "left" => "←".to_owned(),
            "right" => "→".to_owned(),
            "up" => "↑".to_owned(),
            "down" => "↓".to_owned(),
            "backspace" => "⌫".to_owned(),
            "control" => "Ctrl".to_owned(),
            lower => {
                let mut c = lower.chars();
                c.next().map_or_else(String::new, |f| {
                    f.to_uppercase().chain(c).collect::<String>()
                })
            }
        })
        .collect()
}

/// Holds the providers and the window that is open.
struct Launcher {
    providers: Vec<Arc<dyn Provider>>,
    window: Option<WindowHandle<view::LauncherView>>,
    /// The global key; dropping it gives the key back.
    key: Option<Box<dyn Any>>,
    /// The key asked for now (stored spelling).
    chord: Option<String>,
    /// Why the key asked for is not registered (`hotkey_status`).
    status: Option<String>,
    /// The window that was in front when the key was pressed (quick actions act on it).
    previous: usize,
}

impl Global for Launcher {}

/// Registers the providers and keeps the key in step with `launcher_hotkey`. Once per
/// process, UI thread, in the resident Arke.
pub(crate) fn init(cx: &mut App, services: &Services) {
    view::bind_keys(cx);
    #[cfg(windows)]
    sys::init(cx);
    let (tx, rx) = flume::bounded::<()>(4);
    cx.set_global(Launcher {
        providers: providers::all(services),
        window: None,
        key: None,
        chord: None,
        status: None,
        previous: 0,
    });
    for provider in &cx.global::<Launcher>().providers {
        provider.on_start();
    }
    // The window is made now, hidden, and only shown and hidden after: opening is the key
    // press plus one `SetWindowPos`.
    let providers = cx.global::<Launcher>().providers.clone();
    let window = view::create(providers, cx);
    cx.global_mut::<Launcher>().window = window;
    cx.spawn(async move |cx| {
        while rx.recv_async().await.is_ok() {
            cx.update(toggle);
        }
    })
    .detach();
    let store = SettingsStore::global(cx);
    sync(&store, &tx, false, cx);
    {
        let (store, tx) = (store.clone(), tx.clone());
        cx.observe(&store, move |store, cx| sync(&store, &tx, false, cx))
            .detach();
    }
    // A key another program holds (Tinycast also uses Alt+Space) is tried again, so it is
    // taken as soon as that program lets go.
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(RETRY).await;
            cx.update(|cx| sync(&store, &tx, true, cx));
        }
    })
    .detach();
}

/// How often a key that could not be registered is tried again.
const RETRY: std::time::Duration = std::time::Duration::from_secs(30);

/// Registers, replaces or gives back the key to match the setting. `retry`: try again a key
/// that failed before.
fn sync(store: &Entity<SettingsStore>, tx: &flume::Sender<()>, retry: bool, cx: &mut App) {
    tools::sync(&store.read(cx).settings.launcher);
    files::sync(&store.read(cx).settings.launcher);
    let wanted = canonical(&store.read(cx).settings.launcher_hotkey);
    let launcher = cx.global_mut::<Launcher>();
    if launcher.chord == wanted && (launcher.key.is_some() || !retry) {
        return;
    }
    // The old key goes first: the new one may differ in its modifiers only.
    launcher.key = None;
    launcher.status = None;
    launcher.chord.clone_from(&wanted);
    let Some(wanted) = wanted else {
        return;
    };
    let result = Chord::parse(&wanted)
        .filter(Chord::has_command_modifier)
        .ok_or(HotkeyError::Unsupported)
        .and_then(|chord| SystemBackend.register(&chord, tx.clone()));
    let launcher = cx.global_mut::<Launcher>();
    match result {
        Ok(key) => {
            launcher.key = Some(key);
            launcher.status = None;
            log::info!("launcher: {wanted} registered");
        }
        Err(err) => {
            log::warn!("launcher: {wanted} not registered: {err}");
            launcher.status = Some(explain(&wanted, &err));
        }
    }
}

/// Why the key does not work, in words, for the Settings page.
fn explain(chord: &str, err: &HotkeyError) -> String {
    let shown = chips(&chord.replace('-', "+")).join("+");
    if matches!(err, HotkeyError::Taken) {
        format!(
            "Another app is using {shown} (maybe Tinycast). Close that app or choose another key. Arke tries again every 30 seconds."
        )
    } else {
        format!("Couldn't register {shown} for the launcher. Choose another key.")
    }
}

/// The warning to show beside the key box in Settings > Launcher: `Some` while the key asked
/// for is not registered. Never a pop-up (it must not take the focus from a game); the page
/// redraws when it changes (`cx.observe_global::<Launcher>`, see [`observe_status`]).
pub(crate) fn hotkey_status(cx: &App) -> Option<String> {
    cx.try_global::<Launcher>()?.status.clone()
}

/// Calls `f` when [`hotkey_status`] may have changed.
pub(crate) fn observe_status(
    cx: &mut App,
    f: impl FnMut(&mut App) + 'static,
) -> gpui::Subscription {
    let mut f = f;
    cx.observe_global::<Launcher>(move |cx| f(cx))
}

/// The key: hides the window when it shows, shows it otherwise.
pub(crate) fn toggle(cx: &mut App) {
    if close(cx) {
        return;
    }
    cx.global_mut::<Launcher>().previous = native::foreground();
    open(cx);
}

/// Shows the window (it was made at startup). False when there is none.
fn open(cx: &mut App) -> bool {
    let started = std::time::Instant::now();
    let Some(handle) = cx.global::<Launcher>().window else {
        return false;
    };
    sys::remember_target();
    tools::remember_foreground(); // before the window takes the focus: pastes go back there
    let providers = cx.global::<Launcher>().providers.clone();
    for provider in &providers {
        let t = std::time::Instant::now();
        provider.on_open(cx);
        if t.elapsed() > std::time::Duration::from_millis(5) {
            log::info!("launcher: {}.on_open took {:?}", provider.name(), t.elapsed());
        }
    }
    let shown = handle
        .update(cx, |view, window, cx| view.open(window, cx))
        .is_ok();
    log::info!("launcher: opened in {:?}", started.elapsed());
    shown
}

/// Shows `items` as fixed text rows (Enter copies one), opening the window when it is closed:
/// a custom command's output, an AI answer. Typing in the box goes back to searching.
pub(crate) fn show_fixed(items: Vec<Item>, cx: &mut App) {
    let Some(handle) = cx.global::<Launcher>().window else {
        return;
    };
    let visible = handle.update(cx, |view, _, _| view.visible()).unwrap_or(false);
    if !visible {
        open(cx);
    }
    let _ = handle.update(cx, |view, _, cx| view.show_fixed(items, cx));
}

/// The window that was in front before the palette opened.
pub(crate) fn previous_window(cx: &App) -> usize {
    cx.global::<Launcher>().previous
}

/// Opens the palette already showing `answer` (a quick action's result).
fn open_with_answer(answer: ask::Answer, cx: &mut App) {
    let Some(handle) = cx.global::<Launcher>().window else {
        return;
    };
    let visible = handle.update(cx, |view, _, _| view.visible()).unwrap_or(false);
    if !visible {
        open(cx);
    }
    let _ = handle.update(cx, |view, _, cx| view.show_answer(answer, cx));
}

/// The providers to ask for `query`: all, unless it starts with a provider's exclusive prefix.
pub(crate) fn searchable(providers: &[Arc<dyn Provider>], query: &str) -> Vec<usize> {
    let first = query.chars().next();
    let only = providers
        .iter()
        .position(|p| first.is_some() && p.exclusive_prefix() == first);
    match only {
        Some(i) => vec![i],
        None => (0..providers.len()).collect(),
    }
}

/// Hides the window if it shows; whether it did.
pub(crate) fn close(cx: &mut App) -> bool {
    let Some(handle) = cx.global::<Launcher>().window else {
        return false;
    };
    handle
        .update(cx, |view, window, cx| {
            let was = view.visible();
            if was {
                view.hide(window, cx);
            }
            was
        })
        .unwrap_or(false)
}
