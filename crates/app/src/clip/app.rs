//! Clip wired up: the history, the clipboard watcher, the overlay window with the panel in it,
//! and the settings. ported from Tinycast EdgeDrop (owner's own project): `main.go`, the
//! clipboard and settings parts of `core.go`.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{App, AppContext as _, Entity, Global};

use super::model::{self, RectI, Settings};
use super::native::{self, Edge, EdgeConfig, EdgeEvent};
use super::panel::{Hooks, PanelView, StoreBackend, prefs};
use super::store::ClipStore;
use super::{clipboard, images};
use crate::explorer::Services;

/// How often items past their age are deleted.
const PRUNE_EVERY: Duration = Duration::from_secs(60);

/// The running Clip. Dropping the watcher would stop it, so it is kept here.
pub(super) struct Clip {
    pub(super) store: Rc<RefCell<ClipStore>>,
    pub(super) edge: Entity<Edge>,
    pub(super) view: Entity<PanelView>,
    watcher: Option<clipboard::Watcher>,
}

impl Global for Clip {}

/// Starts Clip in the resident Arke. Once per process, UI thread.
pub(crate) fn init(cx: &mut App, services: &Services) {
    let services = services.clone();
    let open_settings: Rc<dyn Fn(&mut App)> =
        Rc::new(move |cx| crate::api_host::open_clip_settings(cx, &services));
    if !start(open_settings, cx) {
        log::warn!("clip: not started");
    }
}

/// The settings as the Windows part reads them.
pub(crate) fn edge_config(s: &Settings) -> EdgeConfig {
    EdgeConfig {
        hot_zone_height: s.hot_zone_height,
        hot_zone_width: i64::from(s.hot_zone_width),
        panel_height: s.panel_height,
        vertical_offset: s.vertical_offset,
        trigger_alignment: s.trigger_alignment.clone(),
        stick_position: s.stick_position.clone(),
        stick_display_id: s.stick_display_id,
        stick_display_work_area: s.stick_display_work_area.map(|r| native::RectI {
            x: r.x,
            y: r.y,
            width: r.width,
            height: r.height,
        }),
        stick_display_scale_factor: s.stick_display_scale_factor,
        hover_activation: s.hover_activation,
        suppress_in_fullscreen: s.suppress_in_fullscreen,
        show_copy_indicator: s.show_copy_indicator,
        copy_indicator_style: s.copy_indicator_style.clone(),
        show_edge_location_hint: s.show_edge_location_hint,
        sound_effects: s.sound_effects,
        incognito: s.incognito,
        ..EdgeConfig::default()
    }
}

/// What the tray or the style picker changed, back into the settings.
fn take_config(s: &mut Settings, c: &EdgeConfig) {
    s.stick_position.clone_from(&c.stick_position);
    s.stick_display_id = c.stick_display_id;
    s.stick_display_work_area = c.stick_display_work_area.map(|r| RectI {
        x: r.x,
        y: r.y,
        width: r.width,
        height: r.height,
    });
    s.stick_display_scale_factor = c.stick_display_scale_factor;
    s.hover_activation = c.hover_activation;
    s.incognito = c.incognito;
    s.copy_indicator_style.clone_from(&c.copy_indicator_style);
}

/// Opens the history, makes the overlay and starts watching. False when it cannot.
pub(super) fn start(open_settings: Rc<dyn Fn(&mut App)>, cx: &mut App) -> bool {
    let Some(dir) = model::data_dir() else {
        return false;
    };
    // Reads the history; the first run takes over EdgeDrop's.
    let mut store = ClipStore::open(dir.clone());
    let settings = prefs::get(cx);
    store.set_limit(settings.limit());
    if settings.clear_unpinned_on_restart {
        store.clear_unpinned();
    }
    store.prune_expired(settings.auto_delete_hours);
    model::clean_temp(&dir);
    let pictures = store.images_dir();
    cx.background_executor()
        .spawn(async move {
            images::backfill_thumbs(&pictures);
        })
        .detach();
    let store = Rc::new(RefCell::new(store));

    let hooks = Hooks {
        paste: native::paste_into_previous,
        begin_drag: native::begin_drag_piece,
        open_settings: Rc::clone(&open_settings),
    };
    let backend = Rc::new(StoreBackend::new(Rc::clone(&store), hooks));
    let made: Rc<RefCell<Option<Entity<PanelView>>>> = Rc::default();
    let keep = Rc::clone(&made);
    let edge = native::start_edge_watch(
        edge_config(&settings),
        move |edge, window, cx| {
            *keep.borrow_mut() = Some(cx.entity());
            PanelView::new(backend, edge, window, cx)
        },
        cx,
    );
    let (Some(edge), Some(view)) = (edge, made.borrow_mut().take()) else {
        return false;
    };

    let (tx, copies) = flume::unbounded();
    let watcher = clipboard::watch(tx)
        .inspect_err(|err| log::warn!("clip: cannot watch the clipboard: {err}"))
        .ok();
    if let Some(watcher) = &watcher {
        watcher.set_paused(settings.incognito);
    }
    cx.set_global(Clip {
        store,
        edge: edge.clone(),
        view,
        watcher,
    });

    cx.spawn(async move |cx| {
        while let Ok(data) = copies.recv_async().await {
            cx.update(|cx| {
                if !native::capture_allowed() {
                    return;
                }
                let hours = prefs::get(cx).auto_delete_hours;
                let clip = cx.global::<Clip>();
                let (store, edge, view) = (
                    Rc::clone(&clip.store),
                    clip.edge.clone(),
                    clip.view.clone(),
                );
                {
                    let mut store = store.borrow_mut();
                    store.prune_expired(hours);
                    store.add(data);
                }
                view.update(cx, |view, cx| view.history_changed(cx));
                edge.update(cx, |edge, cx| edge.captured(cx));
            });
        }
    })
    .detach();

    cx.subscribe(&edge, move |_, event, cx| match event {
        EdgeEvent::ConfigChanged(config) => {
            let mut wanted = prefs::get(cx);
            take_config(&mut wanted, config);
            if wanted != prefs::get(cx) {
                prefs::update(cx, |s| take_config(s, config));
            }
        }
        EdgeEvent::OpenSettings => {
            let open = Rc::clone(&open_settings);
            cx.defer(move |cx| open(cx));
        }
        EdgeEvent::ClearHistory => {
            let clip = cx.global::<Clip>();
            let (store, view) = (Rc::clone(&clip.store), clip.view.clone());
            store.borrow_mut().clear_unpinned();
            clipboard::clear();
            view.update(cx, |view, cx| view.history_changed(cx));
        }
        _ => {}
    })
    .detach();

    // A change in Settings or in the panel reaches the edge, the history and the watcher.
    prefs::observe(cx, |cx| {
        let s = prefs::get(cx);
        let clip = cx.global::<Clip>();
        if let Some(watcher) = &clip.watcher {
            watcher.set_paused(s.incognito);
        }
        let (store, edge, view) = (
            Rc::clone(&clip.store),
            clip.edge.clone(),
            clip.view.clone(),
        );
        let dropped = {
            let mut store = store.borrow_mut();
            let over = store.set_limit(s.limit());
            store.prune_expired(s.auto_delete_hours) || over
        };
        if dropped {
            view.update(cx, |view, cx| view.history_changed(cx));
        }
        edge.update(cx, |edge, cx| edge.set_config(edge_config(&s), cx));
    })
    .detach();

    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(PRUNE_EVERY).await;
            cx.update(|cx| {
                let hours = prefs::get(cx).auto_delete_hours;
                let clip = cx.global::<Clip>();
                let (store, view) = (Rc::clone(&clip.store), clip.view.clone());
                if store.borrow_mut().prune_expired(hours) {
                    view.update(cx, |view, cx| view.history_changed(cx));
                }
            });
        }
    })
    .detach();
    log::info!("clip: started, data in {}", dir.display());
    true
}
