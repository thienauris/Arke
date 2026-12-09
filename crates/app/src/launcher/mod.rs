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
mod providers;
pub(crate) mod settings;
mod sys;
mod view;

use std::any::Any;
use std::sync::Arc;

use gpui::{App, Entity, Global, WindowHandle};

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
    /// The dim text at the row's right end ("Ứng dụng", a folder...).
    pub(crate) subtitle: String,
    pub(crate) icon: Icon,
    /// Key chips beside the title (`["Ctrl", "Alt", "←"]`).
    pub(crate) keys: Vec<String>,
    /// The group header the row is listed under; empty uses the provider's name.
    pub(crate) group: String,
    /// Footer text for Enter ("Mở ứng dụng"); empty says "Chạy".
    pub(crate) action: String,
    /// Footer text for Ctrl+Enter ("Chỉ copy"); empty: the row has no second action.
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
}

/// A source of results. `Send + Sync`: `search` runs on a background thread.
pub(crate) trait Provider: Send + Sync {
    /// The group header for this provider's rows ("Ứng dụng", "Tệp"...).
    fn name(&self) -> &'static str;
    /// Rows for `query` (as typed, not normalized); an empty query asks for the suggestions
    /// to show on open (usually none, or the most used). Cheap and cancel-friendly: it is
    /// called again on every key press and only the last answer is shown.
    fn search(&self, query: &str) -> Vec<Item>;
    /// Enter on one of this provider's rows.
    fn run(&self, item: &Item, cx: &mut App) -> Outcome;
    /// Ctrl+Enter on a row that has an `alt_action`.
    fn run_alt(&self, _item: &Item, _cx: &mut App) -> Outcome {
        Outcome::Close
    }
}

/// Key chips of a spelling like Tinycast's settings: `"Ctrl+Alt+Left"` -> `["Ctrl", "Alt", "←"]`.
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
    /// The user was told the key failed (once per key, until it works).
    warned: bool,
}

impl Global for Launcher {}

/// Registers the providers and keeps the key in step with `launcher.hotkey`. Once per
/// process, UI thread, in the resident Arke.
pub(crate) fn init(cx: &mut App) {
    view::bind_keys(cx);
    #[cfg(windows)]
    sys::init(cx);
    let (tx, rx) = flume::bounded::<()>(4);
    cx.set_global(Launcher {
        providers: providers::all(),
        window: None,
        key: None,
        chord: None,
        warned: false,
    });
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
    let wanted = canonical(&store.read(cx).settings.launcher.arke_key());
    let launcher = cx.global_mut::<Launcher>();
    if launcher.chord == wanted && (launcher.key.is_some() || !retry) {
        return;
    }
    // The old key goes first: the new one may differ in its modifiers only.
    launcher.key = None;
    if launcher.chord != wanted {
        launcher.warned = false;
    }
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
            launcher.warned = false;
            log::info!("launcher: {wanted} registered");
        }
        Err(err) => {
            log::warn!("launcher: {wanted} not registered: {err}");
            // Said once, not at every retry.
            if !std::mem::replace(&mut launcher.warned, true) {
                notice(&wanted, &err);
            }
        }
    }
}

/// Tells the user, in words, why the key does not work.
fn notice(chord: &str, err: &HotkeyError) {
    let shown = chips(&chord.replace('-', "+")).join("+");
    let text = if matches!(err, HotkeyError::Taken) {
        format!(
            "{shown} đang bị ứng dụng khác dùng (có thể là Tinycast). Tắt ứng dụng đó hoặc đổi phím.

Arke thử lại mỗi 30 giây."
        )
    } else {
        format!("Không đăng ký được phím {shown} cho bảng lệnh. Đổi phím trong Settings > Launcher.")
    };
    #[cfg(windows)]
    {
        use windows::Win32::UI::WindowsAndMessaging::{
            MB_ICONWARNING, MB_OK, MB_SETFOREGROUND, MB_TOPMOST, MessageBoxW,
        };
        use windows::core::PCWSTR;
        // On its own thread: the box waits for a click and must not hold up the UI.
        let _ = std::thread::Builder::new()
            .name("launcher-notice".into())
            .spawn(move || {
                let text: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
                let title: Vec<u16> = "Arke".encode_utf16().chain(Some(0)).collect();
                // SAFETY: both buffers end in NUL and outlive the call.
                unsafe {
                    MessageBoxW(
                        None,
                        PCWSTR(text.as_ptr()),
                        PCWSTR(title.as_ptr()),
                        MB_OK | MB_ICONWARNING | MB_SETFOREGROUND | MB_TOPMOST,
                    );
                }
            });
    }
    #[cfg(not(windows))]
    log::warn!("{text}");
}

/// The key: closes the window when it is open, opens it otherwise.
pub(crate) fn toggle(cx: &mut App) {
    if close(cx) {
        return;
    }
    sys::remember_target();
    let providers = cx.global::<Launcher>().providers.clone();
    let window = view::open(providers, cx);
    cx.global_mut::<Launcher>().window = window;
}

/// Shows `items` as fixed text rows (Enter copies one), opening the window when it is closed:
/// a custom command's output, an AI answer. Typing in the box goes back to searching.
pub(crate) fn show_fixed(items: Vec<Item>, cx: &mut App) {
    if cx.global::<Launcher>().window.is_none() {
        let providers = cx.global::<Launcher>().providers.clone();
        let window = view::open(providers, cx);
        cx.global_mut::<Launcher>().window = window;
    }
    if let Some(handle) = cx.global::<Launcher>().window {
        let _ = handle.update(cx, |view, _, cx| view.show_fixed(items, cx));
    }
}

/// Closes the window if there is one; whether there was.
pub(crate) fn close(cx: &mut App) -> bool {
    let Some(handle) = cx.global_mut::<Launcher>().window.take() else {
        return false;
    };
    // A window that closed itself (lost focus) is already gone: the update just fails.
    handle
        .update(cx, |_, window, _| window.remove_window())
        .is_ok()
}

/// The window closed by itself (focus went elsewhere).
fn forget(cx: &mut App) {
    if cx.has_global::<Launcher>() {
        cx.global_mut::<Launcher>().window = None;
    }
}
