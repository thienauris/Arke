//! Clip wired up in the resident Arke: the history, the panel over it, and the Windows part
//! (edge, key, clipboard watcher, tray) that drives the panel.
//! ported from Tinycast EdgeDrop (owner's own project): `main.go`.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{App, Global};

use super::images;
use super::native::{self, Host};
use super::panel::{self, Hooks, Open, StoreBackend};
use super::store::ClipStore;
use crate::explorer::Services;

/// The history, kept for the self-test.
pub(super) struct Clip {
    pub(super) store: Rc<RefCell<ClipStore>>,
}

impl Global for Clip {}

/// What Settings opens in; the self-test has none.
struct SettingsHost(Services);

impl Global for SettingsHost {}

fn open_settings(cx: &mut App) {
    if let Some(services) = cx.try_global::<SettingsHost>().map(|h| h.0.clone()) {
        crate::api_host::open_clip_settings(cx, &services);
    }
}

/// Starts Clip in the resident Arke. Once per process, UI thread.
pub(crate) fn init(cx: &mut App, services: &Services) {
    cx.set_global(SettingsHost(services.clone()));
    if !start(cx) {
        log::warn!("clip: not started");
    }
}

/// Opens the history (the first run takes over EdgeDrop's), makes the panel and starts
/// watching. False when it cannot.
pub(super) fn start(cx: &mut App) -> bool {
    let Some(store) = ClipStore::open_default() else {
        return false;
    };
    let pictures = store.images_dir();
    if !native::diag("no-backfill") {
        cx.background_executor()
            .spawn(async move {
                images::backfill_thumbs(&pictures);
            })
            .detach();
    }
    let history = Rc::new(RefCell::new(store));
    let hooks = Hooks {
        paste: native::paste_into_previous,
        begin_drag: native::begin_drag,
        open_settings: Box::new(open_settings),
    };
    if !native::diag("no-panel")
        && !panel::init(Rc::new(StoreBackend::new(Rc::clone(&history), hooks)), cx)
    {
        return false;
    }
    cx.set_global(Clip {
        store: Rc::clone(&history),
    });
    let host = Host {
        open_hover: |cx| panel::open(Open::Hover, cx),
        open: |cx| panel::open(Open::Key, cx),
        toggle: panel::toggle,
        close: |cx| {
            panel::close(cx);
        },
        is_open: panel::is_open,
        refresh: panel::refresh,
        settings: panel::prefs::get,
        update_settings: |new, cx| panel::prefs::update(cx, |s| *s = new),
        open_settings,
        drag_moved: panel::drag_moved,
        drag_ended: panel::drag_ended,
    };
    if native::diag("no-native") {
        return true;
    }
    native::start(host, Some(history), cx);
    panel::prefs::observe(cx, native::settings_changed).detach();
    log::info!("clip: started");
    true
}
