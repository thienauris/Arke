//! Clip's settings as the panel and Settings see them: `settings.json` in Clip's folder
//! (`model::Settings`, EdgeDrop's own format), read once and written on every change. Which
//! pinned groups are unfolded is in `ui-state.json` beside it, as in EdgeDrop.

use std::collections::HashMap;

use gpui::{App, Global, Subscription};

use crate::clip::model::{self, Settings};
use crate::settings::SettingsStore;

struct Prefs(Settings);

impl Global for Prefs {}

fn load() -> Settings {
    model::data_dir().map_or_else(Settings::default, |dir| Settings::load(&dir))
}

pub(crate) fn get(cx: &App) -> Settings {
    cx.try_global::<Prefs>()
        .map_or_else(load, |p| p.0.clone())
}

/// Reads the settings once, so that [`get`] (asked on every frame of the slide) never goes
/// to the disk.
pub(super) fn prime(cx: &mut App) {
    if !cx.has_global::<Prefs>() {
        cx.set_global(Prefs(load()));
    }
}

/// Changes the settings: saved at once, and everything showing them redraws.
pub(crate) fn update(cx: &mut App, f: impl FnOnce(&mut Settings)) {
    let mut settings = get(cx);
    f(&mut settings);
    settings.clamp();
    if let Some(dir) = model::data_dir()
        && let Err(err) = settings.save(&dir)
    {
        log::warn!("clip: saving the settings: {err}");
    }
    cx.set_global(Prefs(settings));
    // The Settings page follows Arke's own settings store.
    if cx.has_global::<crate::settings::GlobalSettings>() {
        SettingsStore::global(cx).update(cx, |_, cx| cx.notify());
    }
}

/// Calls `f` after every change made with [`update`] (the edge watcher and the tray).
pub(crate) fn observe(cx: &mut App, f: impl FnMut(&mut App) + 'static) -> Subscription {
    cx.observe_global::<Prefs>(f)
}

fn state_file() -> Option<std::path::PathBuf> {
    model::data_dir().map(|dir| dir.join("ui-state.json"))
}

/// `filter -> folded`, as EdgeDrop writes it.
fn folded() -> HashMap<String, bool> {
    state_file()
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// Whether the pinned group of filter `key` is unfolded; folded until opened.
pub(super) fn pinned_open(key: &str) -> bool {
    folded().get(key) == Some(&false)
}

pub(super) fn set_pinned_open(key: &str, open: bool) {
    let mut state = folded();
    state.insert(key.to_owned(), !open);
    let Some(path) = state_file() else { return };
    let written = serde_json::to_vec(&state).map_err(std::io::Error::from).and_then(|json| {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&path, json)
    });
    if let Err(err) = written {
        log::warn!("clip: saving the panel's state: {err}");
    }
}
