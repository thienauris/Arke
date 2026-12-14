//! The controller: watches the pointer at the screen edge, owns the global key and the
//! indicator's window, keeps the history fed, pastes and drags. ported from Tinycast EdgeDrop
//! (owner's own project): `core.go`, `main.go`.
//!
//! The panel is another window with its own life; it is reached through [`Host`].

use std::any::Any;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use gpui::{
    App, AppContext as _, Bounds, Context, Entity, Global, WindowBackgroundAppearance,
    WindowBounds, WindowHandle, WindowKind, WindowOptions, point, px, size,
};

use super::capture::{self, History};
use super::drag::{self, DragContent};
use super::geometry::{self, Spot};
use super::indicator::Indicator;
use super::machine::Machine;
use super::overlay::{self, Target};
use super::{dragicon, flyout, sound, system, tray, win};
use crate::clip::clipboard;
use crate::clip::format::Monitor;
use crate::clip::model::{self, RectI, Settings};
use crate::global_hotkey::{Backend, SystemBackend};
use crate::platform::hotkey::{Chord, HotkeyError};

/// How often a full-screen app is looked for, and every how many of those a game.
const FULLSCREEN_EVERY: Duration = Duration::from_millis(800);
const GAME_EVERY: u32 = 4;
/// A poll that holds the UI thread longer than this is logged: it can make a frame late.
const SLOW_POLL: Duration = Duration::from_millis(8);
const BATTERY_EVERY: u64 = 5000;
const KEY_RETRY: Duration = Duration::from_secs(30);

/// What the Windows part asks of the rest of Clip. All called on the UI thread.
#[derive(Clone, Copy)]
pub(crate) struct Host {
    /// The pointer rested at the edge: show the panel without taking the focus.
    pub(crate) open_hover: fn(&mut App),
    /// The tray: show the panel with the keyboard.
    pub(crate) open: fn(&mut App),
    /// The global key.
    pub(crate) toggle: fn(&mut App),
    pub(crate) close: fn(&mut App),
    pub(crate) is_open: fn(&mut App) -> bool,
    /// The history changed.
    pub(crate) refresh: fn(&mut App),
    pub(crate) settings: fn(&App) -> Settings,
    /// Saves settings changed from the tray or the style picker.
    pub(crate) update_settings: fn(Settings, &mut App),
    /// Arke's Settings on the Clip page.
    pub(crate) open_settings: fn(&mut App),
    /// A drag started with [`super::begin_drag`] is at this screen point.
    pub(crate) drag_moved: fn((i32, i32), &mut App),
    /// It ended there; `true` when it was given up (Esc, or nothing left to drag).
    pub(crate) drag_ended: fn((i32, i32), bool, &mut App),
}

/// What [`super::paste_into_previous`] and [`super::begin_drag`] ask for.
pub(super) enum Request {
    Paste,
    Drag(DragContent),
}

static REQUESTS: OnceLock<flume::Sender<Request>> = OnceLock::new();

pub(super) fn request(request: Request) {
    match REQUESTS.get() {
        Some(tx) => {
            let _ = tx.try_send(request);
        }
        None => log::warn!("clip: not running"),
    }
}

struct Running(Entity<Edge>);

impl Global for Running {}

/// The running controller.
pub(super) fn running(cx: &App) -> Option<Entity<Edge>> {
    cx.try_global::<Running>().map(|r| r.0.clone())
}

pub(crate) struct Edge {
    pub(super) host: Host,
    /// `None` in the self-test.
    pub(super) history: Option<History>,
    settings: Settings,
    pub(super) machine: Machine,
    started: Instant,
    monitors: Vec<Monitor>,
    spot: Spot,
    /// The indicator's window, there only while it is shown (see [`Edge::sync_indicator`]).
    indicator: Option<(WindowHandle<Indicator>, Target)>,
    indicator_shown: bool,
    flyout: Option<WindowHandle<flyout::Flyout>>,
    flyout_wanted: bool,
    watcher: Option<clipboard::Watcher>,
    /// Locked or asleep.
    away: bool,
    /// The last window in front that is not Clip's: pastes go there.
    previous: isize,
    key: Option<Box<dyn Any>>,
    chord: String,
    key_problem: Option<String>,
    key_presses: Option<flume::Sender<()>>,
    /// A full-screen app or a game is there, as last looked for (off the UI thread).
    full_screen: bool,
    battery_checked: u64,
    battery: bool,
    dragging: bool,
}

/// Starts Clip's Windows part: the edge watch, the key, the clipboard watcher (when there is a
/// history), the tray menu. Once per process, UI thread. Opens no window that takes the focus.
pub(crate) fn start(host: Host, history: Option<History>, cx: &mut App) {
    if running(cx).is_some() {
        return;
    }
    let mut settings = (host.settings)(cx);
    settings.clamp();
    sound::set_enabled(settings.sound_effects);
    if let Some(history) = &history {
        if let Some(dir) = model::data_dir() {
            model::clean_temp(&dir);
        }
        let mut store = history.borrow_mut();
        if settings.clear_unpinned_on_restart {
            store.clear_unpinned();
        }
        store.prune_expired(settings.auto_delete_hours);
        store.set_limit(settings.limit());
    }
    let monitors = win::monitors();
    let spot = Spot::new(&monitors, &settings);
    let edge = cx.new(|_| Edge {
        host,
        history,
        settings,
        machine: Machine::default(),
        started: Instant::now(),
        monitors,
        spot,
        indicator: None,
        indicator_shown: false,
        flyout: None,
        flyout_wanted: false,
        watcher: None,
        away: false,
        previous: 0,
        key: None,
        chord: String::new(),
        key_problem: None,
        key_presses: None,
        full_screen: false,
        battery_checked: 0,
        battery: false,
        dragging: false,
    });
    cx.set_global(Running(edge.clone()));
    edge.update(cx, |edge, cx| edge.begin(cx));
}

/// The indicator's window, shown at once. Made when there is something to show and closed
/// after: a hidden layered window that stays keeps the UI thread busy (about 90% of a core, idle).
fn open_indicator(edge: &Entity<Edge>, cx: &mut App) -> Option<(WindowHandle<Indicator>, Target)> {
    let spot = edge.read(cx).spot.clone();
    let at = spot.indicator();
    let scale = spot.scale as f32;
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            point(px(at.x as f32 / scale), px(at.y as f32 / scale)),
            size(px(at.width as f32 / scale), px(at.height as f32 / scale)),
        ))),
        titlebar: None,
        focus: false,
        show: false,
        kind: WindowKind::PopUp,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        ..Default::default()
    };
    let view = edge.clone();
    #[cfg(windows)]
    gpui_windows::frameless_next_window();
    let handle = cx
        .open_window(options, move |_, cx| cx.new(|cx| Indicator::new(view, cx)))
        .inspect_err(|err| log::warn!("clip: cannot make the indicator's window: {err:#}"))
        .ok()?;
    let target = handle
        .update(cx, |_, window, cx| {
            let target = overlay::target(window);
            if let Some(target) = target {
                target.prepare(at, true, cx);
                target.set_visible(true, cx);
            }
            target
        })
        .ok()
        .flatten();
    if target.is_none() {
        let _ = handle.update(cx, |_, window, _| window.remove_window());
    }
    target.map(|target| (handle, target))
}

impl Edge {
    fn begin(&mut self, cx: &mut Context<Self>) {
        self.track_foreground();

        let (tx, requests) = flume::bounded::<Request>(8);
        let _ = REQUESTS.set(tx);
        cx.spawn(async move |this, cx| {
            while let Ok(request) = requests.recv_async().await {
                if this.update(cx, |edge, cx| edge.handle(request, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();

        let (tx, presses) = flume::bounded::<()>(4);
        self.key_presses = Some(tx);
        cx.spawn(async move |this, cx| {
            while presses.recv_async().await.is_ok() {
                if this.update(cx, |edge, cx| (edge.host.toggle)(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        self.sync_key(false);
        // A key another program holds (EdgeDrop itself uses Alt+C) is tried again, so it is
        // taken as soon as that program lets go.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(KEY_RETRY).await;
                let alive = this.update(cx, |edge, cx| {
                    if edge.sync_key(true) {
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();

        let (tx, events) = flume::unbounded::<system::Event>();
        system::listen(tx);
        cx.spawn(async move |this, cx| {
            while let Ok(event) = events.recv_async().await {
                if this.update(cx, |edge, cx| edge.system(event, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();

        // Both questions can take a while (one asks Explorer, one lists every process), so
        // neither is asked on the UI thread.
        cx.spawn(async move |this, cx| {
            let mut game = false;
            let mut turn = 0_u32;
            loop {
                let look_for_game = turn % GAME_EVERY == 0;
                turn = turn.wrapping_add(1);
                let (screen, running) = cx
                    .background_executor()
                    .spawn(async move {
                        (
                            win::fullscreen_app_active(),
                            look_for_game.then(win::game_running),
                        )
                    })
                    .await;
                game = running.unwrap_or(game);
                if this.update(cx, |edge, _| edge.full_screen = screen || game).is_err() {
                    break;
                }
                cx.background_executor().timer(FULLSCREEN_EVERY).await;
            }
        })
        .detach();

        cx.spawn(async move |this, cx| {
            loop {
                let Ok(wait) = this.update(cx, |edge, cx| {
                    let started = Instant::now();
                    let wait = edge.tick(cx);
                    if started.elapsed() > SLOW_POLL {
                        log::info!("clip: slow poll: {:?}", started.elapsed());
                    }
                    wait
                }) else {
                    break;
                };
                cx.background_executor().timer(wait).await;
            }
        })
        .detach();

        if let Some(history) = self.history.clone() {
            self.watcher = capture::start(&history, cx);
            self.sync_pause();
        }
        self.publish_tray();
    }

    fn now(&self) -> u64 {
        // Never 0: the state machine reads that as "unset".
        self.started.elapsed().as_millis() as u64 + 1
    }

    pub(super) fn settings(&self) -> &Settings {
        &self.settings
    }

    /// One poll; returns how long until the next.
    fn tick(&mut self, cx: &mut Context<Self>) -> Duration {
        if !self.settings.enabled {
            return Duration::from_millis(500);
        }
        let now = self.now();
        let mut changed = self.machine.expire(now);
        self.track_foreground();
        let active = self.full_screen;
        if active != self.machine.fullscreen {
            log::info!("clip: full-screen app or game: {active}");
            if self.machine.set_fullscreen(active, &self.settings) {
                (self.host.close)(cx);
            }
        }
        if now.saturating_sub(self.battery_checked) >= BATTERY_EVERY {
            self.battery_checked = now;
            self.battery = win::on_battery();
        }
        if self.dragging {
            // The panel lights up what letting go would do.
            if let Some(at) = win::cursor() {
                (self.host.drag_moved)(at, cx);
            }
        } else if let Some(at) = win::cursor().and_then(|(x, y)| self.spot.local(x, y)) {
            // Asking the panel costs a window update: only when the answer matters.
            let open = Machine::near_edge(at.0, &self.settings) && (self.host.is_open)(cx);
            let hint = self.machine.hint;
            if self.machine.pointer(now, at, &self.settings, &self.spot.blade, open) {
                sound::play(sound::Sfx::ExpandOpen);
                (self.host.open_hover)(cx);
            }
            changed |= hint != self.machine.hint;
        }
        if changed {
            cx.notify();
        }
        self.sync_indicator(cx);
        Duration::from_millis(if self.machine.quiet(&self.settings) {
            100
        } else if self.machine.fast {
            16
        } else if self.battery {
            60
        } else {
            35
        })
    }

    /// Shows or hides the indicator's window.
    fn sync_indicator(&mut self, cx: &mut Context<Self>) {
        let wanted = self.settings.enabled
            && self.machine.indicator_wanted(self.now(), &self.settings);
        if wanted == self.indicator_shown {
            return;
        }
        self.indicator_shown = wanted;
        if wanted {
            let edge = cx.entity();
            cx.defer(move |cx| {
                let still = edge.read(cx).indicator_shown && edge.read(cx).indicator.is_none();
                if still && let Some(made) = open_indicator(&edge, cx) {
                    edge.update(cx, |edge, _| edge.indicator = Some(made));
                }
            });
        } else if let Some((handle, _)) = self.indicator.take() {
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, _| window.remove_window());
            });
        }
    }

    fn track_foreground(&mut self) {
        let front = win::foreground();
        if front == 0 {
            return;
        }
        let class = win::class_name(front);
        // Not Clip's own windows (nor any of Arke's popups and its tray), and not the taskbar:
        // clicking the tray icon puts it in front.
        let ours = win::own_window(front) && (win::is_tool_window(front) || class == "ArkeTray");
        let taskbar = matches!(
            class.as_str(),
            "Shell_TrayWnd" | "NotifyIconOverflowWindow" | "TopLevelWindowForOverflowXamlIsland"
        );
        if !ours && !taskbar {
            self.previous = front;
        }
    }

    fn handle(&mut self, request: Request, cx: &mut Context<Self>) {
        match request {
            Request::Paste => self.paste(cx),
            Request::Drag(content) => self.drag(content, cx),
        }
    }

    /// The clipboard holds the item already: close, give the focus back, type Ctrl+V.
    fn paste(&mut self, cx: &mut Context<Self>) {
        let previous = self.previous;
        (self.host.close)(cx);
        cx.spawn(async move |_, cx| {
            // A moment for the panel to let go of the focus, if it had it.
            cx.background_executor().timer(Duration::from_millis(60)).await;
            let front = win::foreground();
            if previous != 0 && front != previous && win::own_window(front) {
                win::activate(previous);
                cx.background_executor().timer(Duration::from_millis(60)).await;
            }
            win::send_paste();
        })
        .detach();
    }

    fn drag(&mut self, content: DragContent, cx: &mut Context<Self>) {
        if self.dragging {
            return;
        }
        self.dragging = true;
        let scale = self.spot.scale.max(1.0) as f32;
        let colors = dragicon::Colors::current();
        let temp = model::data_dir().map_or_else(
            || std::env::temp_dir().join("arke-clip-drag"),
            |d| model::temp_dir(&d),
        );
        cx.spawn(async move |this, cx| {
            let ready = cx
                .background_executor()
                .spawn(async move {
                    let content = drag::stage(content, &temp)?;
                    let image = dragicon::compose(&content, scale, colors);
                    Some((content, image))
                })
                .await;
            let mut cancelled = true;
            if let Some((content, image)) = ready {
                // Here, in a task of the UI thread, nothing holds the app borrowed: Windows'
                // drag loop may dispatch whatever it likes.
                drag::run(&content, image.as_ref());
                cancelled = win::escape_down();
            }
            let _ = this.update(cx, |edge, cx| {
                edge.dragging = false;
                let at = win::cursor().unwrap_or((i32::MIN, i32::MIN));
                (edge.host.drag_ended)(at, cancelled, cx);
            });
        })
        .detach();
    }

    /// Registers, replaces or gives back the key to match the setting; `retry` tries again one
    /// that failed. Whether anything changed.
    fn sync_key(&mut self, retry: bool) -> bool {
        let wanted = if self.settings.enabled {
            self.settings.hotkey.clone()
        } else {
            String::new()
        };
        if self.chord == wanted && (self.key.is_some() || wanted.is_empty() || !retry) {
            return false;
        }
        // The old key goes first: the new one may differ in its modifiers only.
        self.key = None;
        self.key_problem = None;
        self.chord.clone_from(&wanted);
        let Some(presses) = self.key_presses.clone() else {
            return false;
        };
        if wanted.is_empty() {
            return true;
        }
        let registered = Chord::parse(&wanted)
            .filter(Chord::has_command_modifier)
            .ok_or(HotkeyError::Unsupported)
            .and_then(|chord| SystemBackend.register(&chord, presses));
        match registered {
            Ok(key) => {
                self.key = Some(key);
                log::info!("clip: {wanted} registered");
            }
            Err(err) => {
                log::warn!("clip: {wanted} not registered: {err}");
                let shown = crate::launcher::chips(&wanted.replace('-', "+")).join("+");
                self.key_problem = Some(if matches!(err, HotkeyError::Taken) {
                    format!(
                        "Another app is using {shown} (maybe EdgeDrop in Tinycast). Close that app or choose another key. Arke tries again every 30 seconds."
                    )
                } else {
                    format!("Couldn't register {shown} for Clip. Choose another key.")
                });
            }
        }
        true
    }

    /// Nothing is recorded while Clip is off, paused by the user, locked or asleep.
    fn sync_pause(&self) {
        if let Some(watcher) = &self.watcher {
            watcher.set_paused(!self.settings.enabled || self.settings.incognito || self.away);
        }
    }

    fn system(&mut self, event: system::Event, cx: &mut Context<Self>) {
        match event {
            system::Event::Screens => self.reposition(cx),
            system::Event::Away => {
                self.away = true;
                self.sync_pause();
                (self.host.close)(cx);
            }
            system::Event::Back => {
                self.away = false;
                self.sync_pause();
                self.reposition(cx);
            }
        }
    }

    /// Looks at the screens again and moves Clip's windows.
    fn reposition(&mut self, cx: &mut Context<Self>) {
        self.monitors = win::monitors();
        self.spot = Spot::new(&self.monitors, &self.settings);
        if let Some((_, target)) = self.indicator {
            target.place(self.spot.indicator(), cx);
        }
        if let Some(handle) = self.flyout {
            let at = self.spot.flyout();
            cx.defer(move |cx| flyout::place(handle, at, cx));
        }
        self.publish_tray();
        cx.notify();
    }

    fn publish_tray(&self) {
        if !self.settings.enabled {
            return tray::withdraw();
        }
        let displays = geometry::display_list(&self.monitors, self.spot.display);
        tray::publish(&self.settings, &displays);
    }

    /// Reads the settings again and applies what changed.
    pub(super) fn reload(&mut self, cx: &mut Context<Self>) {
        let mut new = (self.host.settings)(cx);
        new.clamp();
        if new == self.settings {
            return;
        }
        let old = std::mem::replace(&mut self.settings, new);
        sound::set_enabled(self.settings.sound_effects);
        self.sync_pause();
        if old.hotkey != self.settings.hotkey || old.enabled != self.settings.enabled {
            self.sync_key(false);
        }
        let hours = self.settings.auto_delete_hours;
        let limit = self.settings.limit();
        let trimmed = self.history.as_ref().is_some_and(|h| {
            let mut store = h.borrow_mut();
            let pruned = store.prune_expired(hours);
            store.set_limit(limit) || pruned
        });
        if trimmed {
            self.history_changed(cx);
        }
        // A new edge or screen: show where Clip now is.
        let moved = old.stick_position != self.settings.stick_position
            || old.stick_display_id != self.settings.stick_display_id;
        self.reposition(cx);
        if moved {
            self.captured(cx);
        }
        if !self.settings.enabled {
            (self.host.close)(cx);
            self.set_style_picker(false, cx);
        }
        self.sync_indicator(cx);
        if let Some(flyout) = self.flyout {
            cx.defer(move |cx| {
                let _ = flyout.update(cx, |_, _, cx| cx.notify());
            });
        }
    }

    /// Tells the panel, after the history changed here.
    pub(super) fn history_changed(&self, cx: &mut Context<Self>) {
        (self.host.refresh)(cx);
    }

    /// A new copy went into the history: raise the indicator.
    pub(super) fn captured(&mut self, cx: &mut Context<Self>) {
        self.machine.flare(self.now(), &self.settings);
        self.sync_indicator(cx);
        cx.notify();
    }

    /// The tray's "delete history": everything that is not pinned, and the clipboard.
    pub(super) fn clear_history(&mut self, cx: &mut Context<Self>) {
        if let Some(history) = &self.history {
            history.borrow_mut().clear_unpinned();
            clipboard::clear();
            self.history_changed(cx);
        }
    }

    /// The settings that stick to the screen of this id (with its shape, so a restart can
    /// find it again).
    pub(super) fn on_display(&self, id: i64) -> Option<Settings> {
        let m = self.monitors.iter().find(|m| m.id == id)?;
        let mut settings = self.settings.clone();
        settings.stick_display_id = Some(id);
        settings.stick_display_work_area = Some(m.work_area);
        settings.stick_display_scale_factor = Some(m.scale);
        Some(settings)
    }

    /// Why the global key does not work, for Settings; `None` while it does.
    pub(super) fn key_problem(&self) -> Option<&str> {
        self.key_problem.as_deref()
    }

    pub(super) fn right_side(&self) -> bool {
        self.spot.right
    }

    // ---- the style picker

    pub(super) fn set_style_picker(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.flyout_wanted == on {
            return;
        }
        self.flyout_wanted = on;
        if on {
            let at = self.spot.flyout();
            let scale = self.spot.scale as f32;
            let edge = cx.entity();
            cx.defer(move |cx| {
                if let Some(handle) = flyout::open(edge.clone(), at, scale, cx) {
                    edge.update(cx, |edge, cx| {
                        // Closed again before the window was made.
                        if edge.flyout_wanted {
                            edge.flyout = Some(handle);
                        } else {
                            cx.defer(move |cx| flyout::close(handle, cx));
                        }
                    });
                }
            });
        } else if let Some(handle) = self.flyout.take() {
            // Deferred: the request may come from a click inside that very window.
            cx.defer(move |cx| flyout::close(handle, cx));
        }
    }

    pub(super) fn style_picker_open(&self) -> bool {
        self.flyout.is_some()
    }

    /// The indicator's window as Windows has it and where it should be, for the self-test.
    pub(super) fn indicator_facts(&self) -> Option<(overlay::Facts, RectI)> {
        self.indicator.map(|(_, t)| (overlay::facts(t), self.spot.indicator()))
    }
}
