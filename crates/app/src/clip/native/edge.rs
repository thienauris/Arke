//! The controller: runs the edge state machine against the real screen, owns the overlay
//! window and the global key, pastes and drags. ported from Tinycast EdgeDrop (owner's own
//! project): `core.go`, `main.go`.
//!
//! The panel view gets an [`Entity<Edge>`], observes it to redraw, reads its state and calls its
//! methods; what the Windows part cannot decide itself comes out as [`EdgeEvent`]s.

use std::any::Any;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use gpui::{
    App, AppContext as _, Bounds, Context, Entity, EventEmitter, Global, Render, Window,
    WindowBackgroundAppearance, WindowBounds, WindowHandle, WindowKind, WindowOptions, point, px,
    size,
};

use super::config::EdgeConfig;
use super::drag::{self, DragContent};
use super::geometry::{self, Blade, DisplayEntry, Monitor, RectI};
use super::machine::{Effect, Machine};
use super::overlay::{self, Target};
use super::{dragicon, flyout, sound, system, tray, win};
use crate::global_hotkey::{Backend, SystemBackend};
use crate::platform::hotkey::{Chord, HotkeyError};

const FULLSCREEN_EVERY: u64 = 800;
const GAME_EVERY: Duration = Duration::from_secs(3);
const BATTERY_EVERY: u64 = 5000;
const KEY_RETRY: Duration = Duration::from_secs(30);

/// What the panel (or whoever persists settings) hears from the Windows part.
#[derive(Clone, Debug)]
pub(crate) enum EdgeEvent {
    Opened,
    Closed,
    /// Closed for good: drop thumbnails and rows built for it.
    Trim,
    /// A setting changed (Settings, tray or style picker): save it.
    ConfigChanged(EdgeConfig),
    /// The tray asks for Clip's settings.
    OpenSettings,
    /// The tray asks to delete the history that is not pinned.
    ClearHistory,
    /// One of our cards was let go. `on_panel` is where, if over the overlay: logical pixels
    /// from the sticky edge and from the top. The panel merges or splits from that.
    DragEnded {
        id: String,
        sub_item: bool,
        on_panel: Option<(f32, f32)>,
    },
}

/// What the free functions ([`super::paste_into_previous`], [`super::begin_drag`]) ask for.
pub(super) enum Request {
    Paste,
    Drag {
        id: String,
        content: DragContent,
        sub_item: bool,
    },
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
pub(crate) fn running(cx: &App) -> Option<Entity<Edge>> {
    cx.try_global::<Running>().map(|r| r.0.clone())
}

pub(crate) struct Edge {
    config: EdgeConfig,
    pub(super) machine: Machine,
    started: Instant,
    monitors: Vec<Monitor>,
    display: i64,
    /// The overlay's rectangle in physical pixels.
    rect: RectI,
    scale: f64,
    blade: Blade,
    target: Option<Target>,
    flyout: Option<WindowHandle<flyout::Flyout>>,
    /// The last window in front that is not Clip's: pastes go there.
    previous: isize,
    key: Option<Box<dyn Any>>,
    chord: String,
    key_problem: Option<String>,
    key_presses: Option<flume::Sender<()>>,
    hidden: bool,
    game: bool,
    fullscreen_checked: u64,
    battery_checked: u64,
    battery: bool,
    /// The card being dragged.
    dragging: Option<String>,
    /// Where the pointer is during our drag (logical, from the sticky edge and the top).
    drag_at: Option<(f32, f32)>,
}

impl EventEmitter<EdgeEvent> for Edge {}

/// Makes the overlay window holding the view `panel` builds, and starts watching the edge, the
/// key and the system. Once per process, UI thread. The window never takes the focus.
pub(crate) fn start_edge_watch<V: Render>(
    mut config: EdgeConfig,
    panel: impl FnOnce(Entity<Edge>, &mut Window, &mut gpui::Context<V>) -> V + 'static,
    cx: &mut App,
) -> Option<Entity<Edge>> {
    if let Some(edge) = running(cx) {
        return Some(edge);
    }
    config.clamp();
    sound::set_enabled(config.sound_effects);
    super::set_incognito(config.incognito);
    drag::clean_staging();
    let edge = cx.new(|_| Edge::new(config));
    let (rect, scale) = {
        let e = edge.read(cx);
        (e.rect, e.scale as f32)
    };
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            point(px(rect.x as f32 / scale), px(rect.y as f32 / scale)),
            size(px(geometry::WINDOW_WIDTH as f32), px(rect.height as f32 / scale)),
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
    let for_view = edge.clone();
    let handle = cx
        .open_window(options, move |window, cx| {
            cx.new(|cx| panel(for_view, window, cx))
        })
        .inspect_err(|err| log::warn!("clip: cannot make the overlay window: {err:#}"))
        .ok()?;
    let target = handle
        .update(cx, |_, window, _| overlay::target(window))
        .ok()
        .flatten();
    cx.set_global(Running(edge.clone()));
    edge.update(cx, |edge, cx| edge.start(target, cx));
    Some(edge)
}

impl Edge {
    fn new(config: EdgeConfig) -> Self {
        let mut edge = Self {
            config,
            machine: Machine::default(),
            started: Instant::now(),
            monitors: Vec::new(),
            display: 0,
            rect: RectI { x: 0, y: 0, width: geometry::WINDOW_WIDTH as i32, height: 800 },
            scale: 1.0,
            blade: Blade::default(),
            target: None,
            flyout: None,
            previous: 0,
            key: None,
            chord: String::new(),
            key_problem: None,
            key_presses: None,
            hidden: false,
            game: false,
            fullscreen_checked: 0,
            battery_checked: 0,
            battery: false,
            dragging: None,
            drag_at: None,
        };
        edge.measure();
        edge
    }

    fn start(&mut self, target: Option<Target>, cx: &mut Context<Self>) {
        self.target = target;
        if let Some(target) = target {
            target.present(self.rect, true, cx);
        }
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
                if this.update(cx, |edge, cx| edge.toggle(cx)).is_err() {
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
                if this.update(cx, |edge, cx| edge.sync_key(true).then(|| cx.notify())).is_err() {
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

        cx.spawn(async move |this, cx| {
            loop {
                let game = cx.background_executor().spawn(async { win::game_running() }).await;
                if this.update(cx, |edge, _| edge.game = game).is_err() {
                    break;
                }
                cx.background_executor().timer(GAME_EVERY).await;
            }
        })
        .detach();

        cx.spawn(async move |this, cx| {
            loop {
                let Ok(wait) = this.update(cx, |edge, cx| edge.tick(cx)) else {
                    break;
                };
                cx.background_executor().timer(wait).await;
            }
        })
        .detach();
        self.publish_tray();
    }

    fn now(&self) -> u64 {
        // Never 0: the state machine reads that as "unset".
        self.started.elapsed().as_millis() as u64 + 1
    }

    /// Looks at the screens again and works out where the overlay goes.
    fn measure(&mut self) {
        self.monitors = win::monitors();
        let at = self.target.map(|_| (self.rect.x, self.rect.y));
        if let Some(m) = geometry::resolve_display(&self.monitors, &self.config, at) {
            self.display = m.id;
            self.scale = m.scale.max(0.5);
            self.rect = geometry::window_rect(m, self.config.is_right());
        }
        self.blade = geometry::blade_layout(f64::from(self.rect.height) / self.scale, &self.config);
    }

    fn reposition(&mut self, cx: &mut Context<Self>) {
        self.measure();
        if let Some(target) = self.target {
            target.place(self.rect, cx);
        }
        if let Some(handle) = self.flyout {
            let at = self.flyout_rect();
            cx.defer(move |cx| flyout::place(handle, at, cx));
        }
        self.publish_tray();
        cx.notify();
    }

    fn publish_tray(&self) {
        tray::publish(&self.config, &self.displays());
    }

    /// One poll; returns how long until the next.
    fn tick(&mut self, cx: &mut Context<Self>) -> Duration {
        let now = self.now();
        self.machine.expire(now);
        self.track_foreground();
        if now.saturating_sub(self.fullscreen_checked) >= FULLSCREEN_EVERY {
            self.fullscreen_checked = now;
            let active = self.game || win::fullscreen_app_active();
            self.machine.set_fullscreen(now, active, &self.config);
        }
        if now.saturating_sub(self.battery_checked) >= BATTERY_EVERY {
            self.battery_checked = now;
            self.battery = win::on_battery();
        }
        if let Some((x, y)) = win::cursor().and_then(|(px, py)| self.local(px, py)) {
            if self.machine.internal_drag {
                let at = Some((x as f32, y as f32));
                if at != self.drag_at {
                    self.drag_at = at;
                    cx.notify();
                }
            }
            self.machine.pointer(now, x, y, &self.config, &self.blade);
        }
        self.apply(cx);
        Duration::from_millis(if self.hidden {
            100
        } else if self.machine.fast {
            16
        } else if self.battery {
            60
        } else {
            35
        })
    }

    /// A screen point as logical pixels from the sticky edge and the overlay's top; `None`
    /// when it is far away.
    fn local(&self, px: i32, py: i32) -> Option<(f64, f64)> {
        let from_edge = if self.config.is_right() {
            self.rect.x + self.rect.width - px
        } else {
            px - self.rect.x
        };
        let from_top = py - self.rect.y;
        let near = |v: i32| (-5000..=15000).contains(&v);
        (near(from_edge) && near(from_top)).then(|| {
            (
                f64::from(from_edge) / self.scale,
                f64::from(from_top) / self.scale,
            )
        })
    }

    /// Does what the state machine decided.
    fn apply(&mut self, cx: &mut Context<Self>) {
        for effect in self.machine.take() {
            match effect {
                Effect::Opened => {
                    sound::play(sound::Sfx::ExpandOpen);
                    cx.emit(EdgeEvent::Opened);
                }
                Effect::Closed => {
                    sound::play(sound::Sfx::ExpandClose);
                    self.release_keyboard(cx);
                    cx.emit(EdgeEvent::Closed);
                    self.reposition(cx);
                }
                Effect::Interactive(on) => {
                    if let Some(target) = self.target {
                        target.set_click_through(!on, cx);
                    }
                    cx.notify();
                }
                Effect::Redraw => cx.notify(),
                Effect::HideFlyout => self.close_flyout(cx),
                Effect::Trim => cx.emit(EdgeEvent::Trim),
            }
        }
        let hidden = self.machine.hidden(&self.config);
        if hidden != self.hidden {
            self.hidden = hidden;
            log::info!("clip: overlay {}", if hidden { "hidden (full screen)" } else { "back" });
            if let Some(target) = self.target {
                target.set_visible(!hidden, cx);
            }
        }
    }

    fn is_clip_window(&self, hwnd: isize) -> bool {
        self.target.is_some_and(|t| t.0 == hwnd)
            || (win::own_window(hwnd)
                && matches!(win::class_name(hwnd).as_str(), "ArkeTray" | "ArkeClipSystem"))
    }

    fn track_foreground(&mut self) {
        let front = win::foreground();
        if front == 0 || self.is_clip_window(front) {
            return;
        }
        // Clicking the tray icon puts the taskbar in front; nothing is pasted into that.
        if matches!(
            win::class_name(front).as_str(),
            "Shell_TrayWnd" | "NotifyIconOverflowWindow" | "TopLevelWindowForOverflowXamlIsland"
        ) {
            return;
        }
        self.previous = front;
    }

    fn handle(&mut self, request: Request, cx: &mut Context<Self>) {
        match request {
            Request::Paste => self.paste(cx),
            Request::Drag { id, content, sub_item } => self.drag(id, content, sub_item, cx),
        }
    }

    /// The clipboard holds the item already: close, give the focus back, type Ctrl+V.
    fn paste(&mut self, cx: &mut Context<Self>) {
        let previous = self.previous;
        self.close(cx);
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

    fn drag(&mut self, id: String, content: DragContent, sub_item: bool, cx: &mut Context<Self>) {
        if self.machine.internal_drag {
            return;
        }
        self.machine.internal_drag = true;
        self.dragging = Some(id.clone());
        cx.notify();
        let scale = self.scale.max(1.0) as f32;
        let colors = dragicon::Colors::current();
        cx.spawn(async move |this, cx| {
            let ready = cx
                .background_executor()
                .spawn(async move {
                    let content = drag::stage(content)?;
                    let image = dragicon::compose(&content, scale, colors);
                    Some((content, image))
                })
                .await;
            if let Some((content, image)) = ready {
                // Here, in a task of the UI thread, nothing holds the app borrowed: Windows'
                // drag loop may dispatch whatever it likes.
                drag::run(&content, image.as_ref());
            }
            let _ = this.update(cx, |edge, cx| edge.drag_ended(id, sub_item, cx));
        })
        .detach();
    }

    fn drag_ended(&mut self, id: String, sub_item: bool, cx: &mut Context<Self>) {
        self.machine.internal_drag = false;
        self.machine.external_drag = false;
        self.dragging = None;
        self.drag_at = None;
        let on_panel = win::cursor()
            .filter(|&(x, y)| self.rect.contains(x, y))
            .and_then(|(x, y)| self.local(x, y))
            .map(|(x, y)| (x as f32, y as f32));
        cx.emit(EdgeEvent::DragEnded { id, sub_item, on_panel });
        cx.notify();
    }

    /// Registers, replaces or gives back the key to match the setting; `retry` tries again one
    /// that failed. Whether anything changed.
    fn sync_key(&mut self, retry: bool) -> bool {
        let wanted = self.config.hotkey.clone();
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
                        "{shown} đang bị ứng dụng khác dùng (có thể là EdgeDrop trong Tinycast). Tắt ứng dụng đó hoặc đổi phím. Arke thử lại mỗi 30 giây."
                    )
                } else {
                    format!("Không đăng ký được phím {shown} cho Clip. Đổi phím khác.")
                });
            }
        }
        true
    }

    fn system(&mut self, event: system::Event, cx: &mut Context<Self>) {
        match event {
            system::Event::Screens => self.reposition(cx),
            system::Event::Away => {
                super::set_away(true);
                self.close(cx);
            }
            system::Event::Back => {
                super::set_away(false);
                // What is on the clipboard now is old news.
                super::suppress_capture(Duration::from_millis(1500));
                self.reposition(cx);
            }
        }
    }

    // ---- what the panel, Settings and the tray call

    pub(crate) fn config(&self) -> &EdgeConfig {
        &self.config
    }

    /// Takes new settings, applies what changed and reports them ([`EdgeEvent::ConfigChanged`]).
    pub(crate) fn set_config(&mut self, mut config: EdgeConfig, cx: &mut Context<Self>) {
        config.clamp();
        if config == self.config {
            return;
        }
        let old = std::mem::replace(&mut self.config, config);
        let new = self.config.clone();
        sound::set_enabled(new.sound_effects);
        if old.incognito != new.incognito {
            super::set_incognito(new.incognito);
        }
        let moved_screen = old.stick_position != new.stick_position
            || old.stick_display_id != new.stick_display_id;
        let moved = moved_screen
            || old.vertical_offset != new.vertical_offset
            || old.panel_height != new.panel_height
            || old.hot_zone_height != new.hot_zone_height
            || old.trigger_alignment != new.trigger_alignment;
        if moved {
            self.machine.position_changed(self.now());
            self.reposition(cx);
        }
        if moved_screen {
            self.machine.pop_up(self.now(), 1500);
        }
        if old.hotkey != new.hotkey {
            self.sync_key(false);
        }
        self.publish_tray();
        if let Some(flyout) = self.flyout {
            cx.defer(move |cx| {
                let _ = flyout.update(cx, |_, _, cx| cx.notify());
            });
        }
        cx.emit(EdgeEvent::ConfigChanged(new));
        self.apply(cx);
        cx.notify();
    }

    /// Sticks to another screen, remembering its shape so a restart can find it again.
    pub(crate) fn set_display(&mut self, id: i64, cx: &mut Context<Self>) {
        let Some(m) = self.monitors.iter().find(|m| m.id == id) else {
            return;
        };
        let mut config = self.config.clone();
        config.stick_display_id = Some(id);
        config.stick_display_work_area = Some(m.work);
        config.stick_display_scale_factor = Some(m.scale);
        self.set_config(config, cx);
    }

    pub(crate) fn displays(&self) -> Vec<DisplayEntry> {
        geometry::display_list(&self.monitors, self.display)
    }

    /// Why the global key does not work, for Settings; `None` while it does.
    pub(crate) fn hotkey_problem(&self) -> Option<&str> {
        self.key_problem.as_deref()
    }

    pub(crate) fn is_open(&self) -> bool {
        self.machine.open
    }

    /// The pointer is coming: worth building the cards now.
    pub(crate) fn is_prewarmed(&self) -> bool {
        self.machine.prewarmed
    }

    pub(crate) fn is_flaring(&self) -> bool {
        self.machine.flare
    }

    pub(crate) fn edge_hint(&self) -> bool {
        self.machine.edge_hint
    }

    /// Where the panel and the trigger strip are, in the overlay's logical pixels.
    pub(crate) fn blade(&self) -> Blade {
        self.blade
    }

    /// The card being dragged and where the pointer is (from the sticky edge, from the top).
    /// While this is `Some`, a drop GPUI reports on the panel is our own: ignore it there.
    pub(crate) fn dragging(&self) -> Option<(&str, Option<(f32, f32)>)> {
        self.dragging.as_deref().map(|id| (id, self.drag_at))
    }

    /// Opens it and keeps it open until the pointer has visited (tray, command palette).
    pub(crate) fn open(&mut self, cx: &mut Context<Self>) {
        self.machine.open_by_request();
        self.apply(cx);
    }

    pub(crate) fn close(&mut self, cx: &mut Context<Self>) {
        self.machine.close(self.now());
        self.apply(cx);
    }

    pub(crate) fn toggle(&mut self, cx: &mut Context<Self>) {
        self.machine.toggle(self.now());
        self.apply(cx);
    }

    pub(crate) fn pointer_entered(&mut self) {
        self.machine.cancel_close();
    }

    pub(crate) fn pointer_left(&mut self) {
        self.machine.schedule_close(self.now());
    }

    /// Files from another program entered (true) or left the panel.
    pub(crate) fn set_external_drag(&mut self, on: bool, cx: &mut Context<Self>) {
        let on = on && !self.machine.internal_drag;
        self.machine.external_drag = on;
        if on {
            self.machine.open();
        }
        self.apply(cx);
    }

    /// A slider of the panel is being dragged: do not close.
    pub(crate) fn set_slider_active(&mut self, on: bool) {
        self.machine.slider_active = on;
        if !on {
            self.machine.position_changed(self.now());
        }
    }

    /// A new copy went into the history: raise the indicator.
    pub(crate) fn captured(&mut self, cx: &mut Context<Self>) {
        self.machine.flare(self.now(), &self.config);
        self.apply(cx);
    }

    /// Gives the panel the keyboard (a text box in it): the window never takes it by itself.
    pub(crate) fn take_keyboard(&mut self, cx: &App) {
        if let Some(target) = self.target {
            // Deferred: activating sends messages that borrow the app again.
            cx.foreground_executor()
                .spawn(async move { win::activate(target.0) })
                .detach();
        }
    }

    pub(crate) fn release_keyboard(&mut self, cx: &App) {
        let previous = self.previous;
        if self.target.is_some_and(|t| t.0 == win::foreground()) && previous != 0 {
            cx.foreground_executor()
                .spawn(async move { win::activate(previous) })
                .detach();
        }
    }

    /// The open panel in physical screen pixels, for the self-test's pictures.
    pub(in crate::clip) fn panel_rect(&self) -> (i32, i32, i32, i32) {
        let width = (geometry::BLADE_WIDTH * self.scale).round() as i32;
        let left = if self.config.is_right() {
            self.rect.x + self.rect.width - width
        } else {
            self.rect.x
        };
        (
            left,
            self.rect.y + (self.blade.panel_top * self.scale).round() as i32,
            width,
            (self.blade.panel_height * self.scale).round() as i32,
        )
    }

    /// The overlay's window handle, for the self-test.
    pub(in crate::clip) fn hwnd(&self) -> isize {
        self.target.map_or(0, |t| t.0)
    }

    // ---- the style picker

    pub(crate) fn style_picker_open(&self) -> bool {
        self.machine.flyout
    }

    pub(crate) fn set_style_picker(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.machine.flyout == on {
            return;
        }
        self.machine.flyout = on;
        if on {
            let at = self.flyout_rect();
            let scale = self.scale as f32;
            let edge = cx.entity();
            cx.defer(move |cx| {
                if let Some(handle) = flyout::open(edge.clone(), at, scale, cx) {
                    edge.update(cx, |edge, cx| {
                        // Closed again before the window was made.
                        if edge.machine.flyout {
                            edge.flyout = Some(handle);
                        } else {
                            cx.defer(move |cx| flyout::close(handle, cx));
                        }
                    });
                }
            });
        } else {
            self.close_flyout(cx);
        }
        cx.notify();
    }

    pub(crate) fn pick_style(&mut self, style: &str, cx: &mut Context<Self>) {
        let mut config = self.config.clone();
        style.clone_into(&mut config.copy_indicator_style);
        self.set_config(config, cx);
        self.captured(cx);
    }

    fn flyout_rect(&self) -> RectI {
        geometry::flyout_rect(self.rect, self.scale, &self.blade, self.config.is_right())
    }

    fn close_flyout(&mut self, cx: &mut Context<Self>) {
        if let Some(handle) = self.flyout.take() {
            // Deferred: the request may come from a click inside that very window.
            cx.defer(move |cx| flyout::close(handle, cx));
        }
    }

    /// The overlay as Windows has it, for the self-test.
    pub(super) fn window_facts(&self) -> Option<(overlay::Facts, RectI, isize)> {
        self.target.map(|t| (overlay::facts(t), self.rect, t.0))
    }
}
