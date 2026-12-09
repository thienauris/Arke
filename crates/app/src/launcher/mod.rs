//! The command palette (Alt+Space from any program): ported from Tinycast (owner's own project).
//!
//! `mod.rs` is the plumbing: the [`Provider`] trait other result sources plug into, the list
//! of providers ([`providers`]), and the global key that opens/closes the window. The window
//! itself is `view.rs`.
//!
//! Adding a result source: implement [`Provider`] in its own file and add it to
//! [`providers::all`]. `search` runs on a background thread (never block the UI in it);
//! `run` runs on the UI thread.

mod providers;
mod view;

use std::any::Any;
use std::sync::Arc;

use gpui::{App, Global, WindowHandle};

use crate::global_hotkey::{Backend, SystemBackend};
use crate::platform::hotkey::Chord;

/// Tinycast's default key (`settings.go`: `Hotkey: "Alt+Space"`).
const DEFAULT_KEY: &str = "alt-space";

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
}

/// Holds the providers and the window that is open.
struct Launcher {
    providers: Vec<Arc<dyn Provider>>,
    window: Option<WindowHandle<view::LauncherView>>,
    /// The global key; dropping it gives the key back.
    _key: Option<Box<dyn Any>>,
}

impl Global for Launcher {}

/// Registers the key and the providers. Once per process, UI thread, in the resident Arke.
pub(crate) fn init(cx: &mut App) {
    view::bind_keys(cx);
    let (tx, rx) = flume::bounded::<()>(4);
    let key = Chord::parse(DEFAULT_KEY)
        .ok_or(crate::platform::hotkey::HotkeyError::Unsupported)
        .and_then(|chord| SystemBackend.register(&chord, tx));
    let key = match key {
        Ok(key) => Some(key),
        Err(err) => {
            log::warn!("launcher: {DEFAULT_KEY} not registered: {err}");
            None
        }
    };
    cx.set_global(Launcher {
        providers: providers::all(),
        window: None,
        _key: key,
    });
    cx.spawn(async move |cx| {
        while rx.recv_async().await.is_ok() {
            cx.update(toggle);
        }
    })
    .detach();
}

/// The key: closes the window when it is open, opens it otherwise.
pub(crate) fn toggle(cx: &mut App) {
    if close(cx) {
        return;
    }
    let providers = cx.global::<Launcher>().providers.clone();
    let window = view::open(providers, cx);
    cx.global_mut::<Launcher>().window = window;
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
