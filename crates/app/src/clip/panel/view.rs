//! The panel itself: search box, type filter, the list of cards, footer. Ported from Tinycast
//! EdgeDrop (owner's own project): `view.go`, `scroll.go`, `onboarding.go`, drawn with Arke's
//! theme and components.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gpui::{
    AnyElement, App, Bounds, ClickEvent, Context, Div,
    DispatchPhase, Entity, ExternalPaths, FocusHandle, Focusable, KeyBinding, ListAlignment,
    ListState, MouseButton, MouseDownEvent, MouseMoveEvent, ObjectFit, Pixels, Point, Render,
    Rgba, ScrollDelta, ScrollWheelEvent, SharedString, StyledImage as _, Subscription, Window,
    WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions, actions, canvas, div,
    img, list, point, prelude::*, px, size, svg,
};

use super::Open;
use super::dropping::{self, LetGo, SPLIT_ZONE, Spot};
use super::entry::{Backend, Content, Entry, FileRef, Part, Picture};
use super::rows::{self, Filter, Row};
use super::slide::Slide;
use super::{prefs, text, winpos};
use crate::assets::Icon;
use crate::clip::format::{format_bytes, preview_text};
use crate::clip::model::Settings;
use crate::clip::native::{Sfx, play};
use crate::components::{
    Button, ButtonVariant, IconButton, IconButtonSize, Keycap, Segmented, search_frame, segment,
};
use crate::text_input::{InputEvent, TextInput};
use crate::theme::{self, UiFont as _};

actions!(clip_panel, [Up, Down, CopyOnly, PinSelected, RemoveSelected, NextFilter, Dismiss]);

const CONTEXT: &str = "ClipPanel";
/// The panel's width at 100%.
const WIDTH: f32 = 384.;
/// A window that stops drawing is still hidden this long after it was told to close.
const HIDE_ANYWAY: Duration = Duration::from_millis(600);
/// The same for a paste, which wants the other window back now.
const HIDE_NOW: Duration = Duration::from_millis(60);
/// A drag whose end was never reported is forgotten this long after the button came up.
const DRAG_LOST: Duration = Duration::from_millis(600);
/// The pointer may leave a hover-opened panel this long before it closes.
const LEAVE_GRACE: Duration = Duration::from_millis(250);
/// How often a panel opened by the edge looks for the pointer.
const POINTER_EVERY: Duration = Duration::from_millis(50);
/// After opening, losing the activation does not close the panel for this long.
const BLUR_GRACE: Duration = Duration::from_millis(400);
const TOAST: Duration = Duration::from_millis(2600);
/// One notch of the wheel, and how fast the list glides there (share of the way per second).
const WHEEL_STEP: f32 = 50.;
const GLIDE_SPEED: f32 = 14.;
/// The pointer moves this far with the button down: a drag, not a click.
const DRAG_START: f32 = 6.;
/// The panel's own drag, dropped back on it, also arrives as files dropped from outside; that
/// is ignored this long after the drag ended.
const OWN_DROP: Duration = Duration::from_secs(1);

pub(super) fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("up", Up, Some(CONTEXT)),
        KeyBinding::new("down", Down, Some(CONTEXT)),
        KeyBinding::new("ctrl-enter", CopyOnly, Some(CONTEXT)),
        KeyBinding::new("ctrl-p", PinSelected, Some(CONTEXT)),
        KeyBinding::new("ctrl-delete", RemoveSelected, Some(CONTEXT)),
        KeyBinding::new("ctrl-tab", NextFilter, Some(CONTEXT)),
        KeyBinding::new("escape", Dismiss, Some(CONTEXT)),
    ]);
}

/// A drag that may be starting on a card.
struct Press {
    id: String,
    part: Option<Part>,
    at: Point<Pixels>,
}

/// A card, or one part of it, being dragged.
struct Dragging {
    id: String,
    part: Option<Part>,
    /// The card it would merge into.
    over: Option<String>,
    /// Letting go now splits the part off at the edge.
    split_over: bool,
    /// Since when the pointer has been off the panel.
    outside: Option<Instant>,
}

/// Where the last frame laid things out, in the window's logical pixels.
#[derive(Default)]
struct Layout {
    list: Cell<Bounds<Pixels>>,
    cards: RefCell<HashMap<String, Bounds<Pixels>>>,
    /// The rows of unfolded bundles, by card and place in it (the self-test).
    parts: RefCell<HashMap<(String, usize), Bounds<Pixels>>>,
}

/// Reports the bounds of the element it is put in.
fn measure(report: impl FnOnce(Bounds<Pixels>) + 'static) -> impl IntoElement {
    canvas(move |bounds, _, _| report(bounds), |_, (), _, _| {})
        .absolute()
        .top_0()
        .left_0()
        .size_full()
}

pub(super) struct PanelView {
    backend: Rc<dyn Backend>,
    input: Entity<TextInput>,
    items: Vec<Entry>,
    rows: Vec<Row>,
    /// Items that match the filter and the search.
    total: usize,
    list: ListState,
    filter: Filter,
    query: String,
    selected: Option<String>,
    /// The arrow keys moved the selection: its buttons show without the pointer.
    by_keys: bool,
    /// Bundles shown unfolded.
    expanded: HashSet<String>,
    open: Option<Open>,
    /// Bumped on every open and close: it cancels what waits.
    generation: usize,
    slide: Slide,
    /// Closed, and the window is to be hidden once the slide is over.
    hide_pending: bool,
    /// The panel asked for the keyboard (Alt+C, or a click in the search box).
    keyboard: bool,
    opened_at: Instant,
    hwnd: isize,
    previous: isize,
    rect: Option<(i32, i32, i32, i32)>,
    /// What the wheel still has to scroll, and when it last moved.
    glide: f32,
    glided_at: Option<Instant>,
    press: Option<Press>,
    /// The press became a drag, so its release is no click.
    dragged: bool,
    drag: Option<Dragging>,
    drag_ended_at: Option<Instant>,
    layout: Rc<Layout>,
    toast: Option<SharedString>,
    toasts: usize,
    /// Cards laid out since the last open (the self-test).
    drawn: usize,
    _subscriptions: Vec<Subscription>,
}

/// Makes the window, hidden. It is only shown and hidden after that.
pub(super) fn create(
    backend: Rc<dyn Backend>,
    cx: &mut App,
) -> Option<gpui::WindowHandle<PanelView>> {
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            point(px(0.), px(0.)),
            size(px(WIDTH), px(540.)),
        ))),
        titlebar: None,
        focus: false,
        show: false,
        kind: WindowKind::PopUp,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        // The rounded corners and the slide show what is behind.
        window_background: WindowBackgroundAppearance::Transparent,
        ..Default::default()
    };
    cx.open_window(options, move |window, cx| {
        cx.new(|cx| PanelView::new(backend, window, cx))
    })
    .inspect_err(|err| log::warn!("clip: cannot make the window: {err:#}"))
    .ok()
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

fn glyph(icon: Icon, size: Pixels, color: Rgba) -> impl IntoElement {
    svg()
        .path(icon.path())
        .flex_none()
        .size(size)
        .text_color(color)
}

fn is_bundle(content: &Content) -> bool {
    match content {
        Content::Images(images) => images.len() > 1,
        Content::Files(files) => files.len() > 1,
        _ => false,
    }
}

fn file_icon(path: &std::path::Path) -> (Icon, Rgba) {
    theme::file_glyph(text::file_kind(path)).unwrap_or((Icon::Copy, theme::text_muted()))
}

/// `#RRGGBB` text is shown with its colour.
fn color_of(s: &str) -> Option<u32> {
    let hex = s.trim().strip_prefix('#')?;
    (hex.len() == 6 && hex.chars().all(|c| c.is_ascii_hexdigit()))
        .then(|| u32::from_str_radix(hex, 16).ok())
        .flatten()
}

/// A picture, or a line saying it is gone.
fn picture_box(preview: Option<&PathBuf>, height: Pixels) -> Div {
    let frame = div()
        .h(height)
        .w_full()
        .flex()
        .items_center()
        .justify_center()
        .overflow_hidden()
        .rounded(theme::r_8())
        .bg(theme::wash());
    match preview {
        Some(path) => frame.child(img(path.clone()).size_full().object_fit(ObjectFit::Contain)),
        None => frame.child(theme::type_caption(div()).child("Image is gone")),
    }
}

/// A square with the picture's thumbnail, or the file kind's icon.
fn tile(preview: Option<&PathBuf>, icon: (Icon, Rgba), side: Pixels) -> Div {
    let frame = div()
        .flex_none()
        .size(side)
        .flex()
        .items_center()
        .justify_center()
        .overflow_hidden()
        .rounded(theme::r_8())
        .bg(theme::wash());
    match preview {
        Some(path) => frame.child(img(path.clone()).size_full().object_fit(ObjectFit::Cover)),
        // File type glyphs are drawn for the middle of a page icon, so they get most of the tile.
        None => frame.child(glyph(icon.0, side * 0.8, icon.1)),
    }
}

fn one_line(s: impl Into<SharedString>) -> Div {
    div().min_w_0().truncate().child(s.into())
}

impl PanelView {
    fn new(backend: Rc<dyn Backend>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| TextInput::new("Search Clip...", cx));
        let typing = cx.subscribe_in(&input, window, |this, input, event, window, cx| match event {
            InputEvent::Changed => {
                this.query = input.read(cx).text().to_owned();
                this.rebuild(true, cx);
            }
            InputEvent::Confirm => this.activate_selected(window, cx),
            InputEvent::Cancel => this.close(window, cx),
        });
        let blur = cx.observe_window_activation(window, |this, window, cx| {
            if matches!(this.open, Some(Open::Key | Open::Hover))
                && !window.is_window_active()
                && this.opened_at.elapsed() > BLUR_GRACE
                && this.had_keyboard()
            {
                this.close(window, cx);
            }
        });
        Self {
            backend,
            input,
            items: Vec::new(),
            rows: Vec::new(),
            total: 0,
            list: ListState::new(0, ListAlignment::Top, px(600.)),
            filter: Filter::All,
            query: String::new(),
            selected: None,
            by_keys: false,
            expanded: HashSet::new(),
            open: None,
            generation: 0,
            slide: Slide::default(),
            hide_pending: false,
            keyboard: false,
            opened_at: Instant::now(),
            hwnd: winpos::hwnd(window).unwrap_or(0),
            previous: 0,
            rect: None,
            glide: 0.,
            glided_at: None,
            press: None,
            dragged: false,
            drag: None,
            drag_ended_at: None,
            layout: Rc::default(),
            toast: None,
            toasts: 0,
            drawn: 0,
            _subscriptions: vec![typing, blur],
        }
    }

    /// Whether the panel has had the keyboard: losing it then closes it.
    const fn had_keyboard(&self) -> bool {
        self.keyboard
    }

    /// Something is being typed in the search box.
    fn typing(&self) -> bool {
        self.keyboard && !self.query.trim().is_empty() && winpos::foreground() == self.hwnd
    }

    pub(super) const fn is_open(&self) -> bool {
        self.open.is_some()
    }

    pub(super) fn screen_rect(&self) -> Option<(i32, i32, i32, i32)> {
        self.open.and(self.rect)
    }

    pub(super) fn open(&mut self, how: Open, window: &mut Window, cx: &mut Context<Self>) {
        // Light or dark, accent and font as the rest of Arke; the window stays see-through.
        crate::workspace::apply_theme(window, cx);
        window.set_background_appearance(WindowBackgroundAppearance::Transparent);
        if self.open.is_some() {
            if how == Open::Key {
                self.open = Some(how);
                self.take_keyboard(window, cx);
            }
            cx.notify();
            return;
        }
        // Before the work of opening: Arke with no window runs throttled.
        crate::resident::panel_on_screen(true);
        let s = prefs::get(cx);
        let place = winpos::place(f32::from(theme::scaled_px(WIDTH)), &s);
        self.previous = winpos::foreground();
        self.rect = Some(place.rect);
        // Still on its way out: it turns back from where it is.
        if winpos::visible(self.hwnd) {
            self.slide.head(1., Instant::now());
        } else {
            self.slide = Slide::appear();
        }
        self.hide_pending = false;
        self.keyboard = how == Open::Key;
        self.open = Some(how);
        self.drag = None;
        self.generation += 1;
        self.opened_at = Instant::now();
        self.drawn = 0;
        self.by_keys = how == Open::Key;
        self.items = self.backend.items();
        self.selected = None;
        self.rebuild(true, cx);
        window.resize(size(px(place.width), px(place.height)));
        winpos::show(cx, self.hwnd, place.rect, how == Open::Key);
        if how == Open::Key {
            window.focus(&self.input.focus_handle(cx), cx);
        } else if how == Open::Hover {
            self.watch_pointer(place.rect, s.is_right(), window, cx);
        }
        cx.notify();
    }

    fn take_keyboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.keyboard = true;
        winpos::focus(cx, self.hwnd);
        window.focus(&self.input.focus_handle(cx), cx);
    }

    /// Slides out, then hides the window.
    pub(super) fn close(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if self.open.take().is_none() {
            return;
        }
        self.generation += 1;
        self.slide.head(0., Instant::now());
        self.hide_after(HIDE_ANYWAY, cx);
    }

    /// Hides at once (a paste: the other window needs the focus back now), after one empty
    /// frame.
    fn close_now(&mut self, cx: &mut Context<Self>) {
        self.open = None;
        self.generation += 1;
        self.slide.vanish();
        self.hide_after(HIDE_NOW, cx);
    }

    /// The window is hidden when the slide has been drawn to its end, or after `at_most`.
    fn hide_after(&mut self, at_most: Duration, cx: &mut Context<Self>) {
        self.hide_pending = true;
        let generation = self.generation;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(at_most).await;
            let _ = this.update(cx, |this, cx| {
                if this.generation == generation {
                    this.finish_hide(cx);
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn finish_hide(&mut self, cx: &mut Context<Self>) {
        if self.hide_pending && self.open.is_none() {
            self.hide_pending = false;
            self.put_away(cx);
        }
    }

    fn put_away(&mut self, cx: &mut Context<Self>) {
        winpos::hide(cx, self.hwnd, self.previous);
        crate::resident::panel_on_screen(false);
        self.query.clear();
        self.input.update(cx, |input, cx| input.set_text("", cx));
        self.expanded.clear();
        self.toast = None;
        self.press = None;
        self.glide = 0.;
        cx.notify();
    }

    pub(super) fn history_changed(&mut self, cx: &mut Context<Self>) {
        if self.open.is_none() {
            return;
        }
        self.reload(cx);
    }

    /// Reads the history again; a new item at the head brings the list back to the top.
    fn reload(&mut self, cx: &mut Context<Self>) {
        let head = |items: &[Entry]| items.first().map(|e| (e.id.clone(), e.created));
        let before = head(&self.items);
        self.items = self.backend.items();
        let moved = before != head(&self.items);
        self.rebuild(moved, cx);
    }

    fn rebuild(&mut self, to_top: bool, cx: &mut Context<Self>) {
        let s = prefs::get(cx);
        let (rows, total) = rows::build(
            &self.items,
            self.filter,
            &self.query,
            prefs::pinned_open(self.filter.key()),
            !s.tutorial_completed,
        );
        let top = self.list.logical_scroll_top();
        self.rows = rows;
        self.total = total;
        self.list.reset(self.rows.len());
        if to_top {
            self.glide = 0.;
        } else {
            self.list.scroll_to(top);
        }
        let listed = self.selected.as_deref().is_some_and(|id| {
            self.rows
                .iter()
                .any(|r| matches!(r, Row::Card(i) if self.items.get(*i).is_some_and(|e| e.id == id)))
        });
        if to_top || !listed {
            self.selected = rows::step(&self.rows, &self.items, None, 0).map(str::to_owned);
        }
        cx.notify();
    }

    pub(super) fn set_filter(&mut self, filter: Filter, cx: &mut Context<Self>) {
        self.filter = filter;
        self.rebuild(true, cx);
    }

    /// The self-test types in the search box.
    pub(super) fn set_query(&mut self, query: &str, cx: &mut Context<Self>) {
        self.input
            .update(cx, |input, cx| input.set_text(query.to_owned(), cx));
        self.query = query.to_owned();
        self.rebuild(true, cx);
    }

    /// The self-test unfolds a bundle.
    pub(super) fn unfold(&mut self, id: &str, cx: &mut Context<Self>) {
        self.expanded.insert(id.to_owned());
        self.selected = Some(id.to_owned());
        self.rebuild(false, cx);
    }

    /// Items listed, and cards laid out since the panel opened.
    pub(super) const fn counts(&self) -> (usize, usize) {
        (self.total, self.drawn)
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let next = rows::step(&self.rows, &self.items, self.selected.as_deref(), by)
            .map(str::to_owned);
        self.by_keys = true;
        if let Some(row) = self.rows.iter().position(
            |r| matches!(r, Row::Card(i) if self.items.get(*i).map(|e| &e.id) == next.as_ref()),
        ) {
            self.glide = 0.;
            self.list.scroll_to_reveal_item(row);
        }
        self.selected = next;
        cx.notify();
    }

    fn entry(&self, id: &str) -> Option<&Entry> {
        self.items.iter().find(|e| e.id == id)
    }

    /// Enter or a click: pastes the item; a folded bundle unfolds first.
    fn activate(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bundle) = self.entry(id).map(|e| is_bundle(&e.content)) else {
            return;
        };
        if bundle && !self.expanded.contains(id) {
            play(Sfx::CardOpen);
            self.unfold(id, cx);
            return;
        }
        self.paste(id, None, window, cx);
    }

    fn activate_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.selected.clone() {
            self.activate(&id, window, cx);
        }
    }

    fn paste(&mut self, id: &str, part: Option<&Part>, _: &mut Window, cx: &mut Context<Self>) {
        self.close_now(cx);
        self.backend.paste(id, part, cx);
    }

    fn copy(&mut self, id: &str, part: Option<&Part>, cx: &mut Context<Self>) {
        play(Sfx::ButtonClick);
        self.backend.copy(id, part, cx);
        self.say("Copied", cx);
        self.reload(cx);
    }

    fn remove(&mut self, id: &str, cx: &mut Context<Self>) {
        play(Sfx::Delete);
        // The selection moves to the neighbour, so Ctrl+Delete can be pressed again.
        if self.selected.as_deref() == Some(id) {
            let next = rows::step(&self.rows, &self.items, Some(id), 1)
                .filter(|n| *n != id)
                .or_else(|| rows::step(&self.rows, &self.items, Some(id), -1))
                .map(str::to_owned);
            self.selected = next;
        }
        self.backend.remove(id, cx);
        self.items = self.backend.items();
        self.rebuild(false, cx);
    }

    fn toggle_pin(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(pinned) = self.entry(id).map(|e| e.pinned) else {
            return;
        };
        play(if pinned { Sfx::ToggleOff } else { Sfx::ToggleOn });
        self.backend.set_pinned(id, !pinned, cx);
        self.say(if pinned { "Unpinned" } else { "Pinned" }, cx);
        self.items = self.backend.items();
        self.rebuild(false, cx);
    }

    /// Everything unpinned; with a filter or a search, only what is listed (pinned ones too, as
    /// EdgeDrop does for a filter).
    fn clear(&mut self, cx: &mut Context<Self>) {
        play(Sfx::Delete);
        let needle = !self.query.trim().is_empty();
        if self.filter == Filter::All && !needle {
            self.backend.clear_unpinned(cx);
        } else {
            let (all, _) = rows::build(&self.items, self.filter, &self.query, true, false);
            for row in all {
                if let Row::Card(i) = row
                    && let Some(e) = self.items.get(i)
                {
                    self.backend.remove(&e.id, cx);
                }
            }
        }
        self.reload(cx);
    }

    fn say(&mut self, what: &'static str, cx: &mut Context<Self>) {
        self.toasts += 1;
        let serial = self.toasts;
        self.toast = Some(what.into());
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TOAST).await;
            let _ = this.update(cx, |this, cx| {
                if this.toasts == serial {
                    this.toast = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// A panel opened by the edge closes once the pointer has been away from it for a moment.
    /// The pointer is asked for from the system, as EdgeDrop does: GPUI hears nothing of a
    /// pointer that left the window, or never got into it (a taskbar on that edge).
    fn watch_pointer(
        &mut self,
        rect: (i32, i32, i32, i32),
        right: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let generation = self.generation;
        cx.spawn_in(window, async move |this, cx| {
            let mut away: Option<Instant> = None;
            let mut released: Option<Instant> = None;
            loop {
                cx.background_executor().timer(POINTER_EVERY).await;
                let go_on = this.update_in(cx, |this, window, cx| {
                    if this.generation != generation || this.open != Some(Open::Hover) {
                        return false;
                    }
                    if this.drag.is_none() || winpos::button_down() {
                        released = None;
                    } else if released.get_or_insert_with(Instant::now).elapsed() >= DRAG_LOST {
                        this.drag = None;
                        cx.notify();
                    }
                    // While dragging, `drag_moved` watches instead; while typing, it stays.
                    let near = this.drag.is_some()
                        || this.typing()
                        || winpos::cursor().is_none_or(|at| winpos::keeps_open(rect, right, at));
                    if near {
                        away = None;
                    } else if away.get_or_insert_with(Instant::now).elapsed() >= LEAVE_GRACE {
                        this.close(window, cx);
                        return false;
                    }
                    true
                });
                if !matches!(go_on, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    /// The wheel: notches glide, a touchpad's pixels move at once.
    fn wheel(&mut self, delta: ScrollDelta, cx: &mut Context<Self>) {
        match delta {
            ScrollDelta::Pixels(p) => {
                self.glide = 0.;
                self.list.scroll_by(-p.y);
            }
            // Windows reports three lines a notch.
            ScrollDelta::Lines(l) => self.glide -= l.y / 3. * WHEEL_STEP,
        }
        cx.notify();
    }

    /// A frame's step of the glide.
    fn glide_step(&mut self, window: &mut Window) {
        if self.glide.abs() < 0.5 {
            self.glide = 0.;
            self.glided_at = None;
            return;
        }
        let now = Instant::now();
        let dt = self
            .glided_at
            .map_or(1. / 60., |t| now.duration_since(t).as_secs_f32().min(0.1));
        self.glided_at = Some(now);
        let step = self.glide * (1. - (-GLIDE_SPEED * dt).exp());
        self.list.scroll_by(px(step));
        self.glide -= step;
        window.request_animation_frame();
    }

    fn pressed(&mut self, id: &str, part: Option<Part>, at: Point<Pixels>) {
        self.dragged = false;
        self.drag = None;
        self.press = Some(Press {
            id: id.to_owned(),
            part,
            at,
        });
    }

    fn moved(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if event.pressed_button != Some(MouseButton::Left) {
            self.press = None;
            return;
        }
        let far = self.press.as_ref().is_some_and(|p| {
            f32::from(event.position.x - p.at.x).abs() > DRAG_START
                || f32::from(event.position.y - p.at.y).abs() > DRAG_START
        });
        if far && let Some(p) = self.press.take() {
            self.dragged = true;
            self.start_drag(&p.id, p.part.clone(), cx);
            self.backend.begin_drag(&p.id, p.part.as_ref(), cx);
        }
    }

    // ---------------------------------------------------------------- dragging

    fn start_drag(&mut self, id: &str, part: Option<Part>, cx: &mut Context<Self>) {
        self.drag = Some(Dragging {
            id: id.to_owned(),
            part,
            over: None,
            split_over: false,
            outside: None,
        });
        cx.notify();
    }

    /// The point of the panel under the screen point `at`; `None` off the panel.
    fn spot(&self, at: (i32, i32), window: &Window, cx: &App) -> Option<Spot> {
        let (x, y) = winpos::to_client(self.hwnd, at)?;
        let scale = window.scale_factor();
        let (x, y) = (px(x as f32 / scale), px(y as f32 / scale));
        let size = window.viewport_size();
        if x < px(0.) || y < px(0.) || x >= size.width || y >= size.height {
            return None;
        }
        let here = point(x, y);
        // A card scrolled partly under the header is only there where the list shows it.
        let card = self.layout.list.get().contains(&here).then(|| {
            self.layout
                .cards
                .borrow()
                .iter()
                .find(|(_, bounds)| bounds.contains(&here))
                .map(|(id, _)| id.clone())
        });
        let from_edge = if prefs::get(cx).is_right() {
            size.width - x
        } else {
            x
        };
        Some(Spot {
            from_edge: f32::from(from_edge),
            card: card.flatten(),
        })
    }

    /// The pointer, in screen pixels, while one of our cards is dragged: lights up what
    /// letting go would do, and closes the panel once the drag has left it.
    pub(super) fn drag_moved(&mut self, at: (i32, i32), window: &mut Window, cx: &mut Context<Self>) {
        if self.drag.is_none() || self.open.is_none() {
            return;
        }
        let spot = self.spot(at, window, cx);
        let closes = self.open != Some(Open::Probe);
        let Some(drag) = self.drag.as_mut() else {
            return;
        };
        let before = (drag.over.take(), drag.split_over);
        drag.split_over = false;
        let mut left = false;
        match spot {
            Some(spot) => {
                drag.outside = None;
                if let LetGo::Merge(card) = dropping::decide(&drag.id, drag.part.is_some(), &spot) {
                    drag.over = Some(card);
                }
                drag.split_over = drag.part.is_some() && spot.from_edge <= SPLIT_ZONE;
            }
            None => {
                left = drag.outside.get_or_insert_with(Instant::now).elapsed() >= LEAVE_GRACE;
            }
        }
        if before != (drag.over.clone(), drag.split_over) {
            cx.notify();
        }
        if left && closes {
            self.close(window, cx);
        }
    }

    /// The button was let go at `at` (or the drag was given up with Esc: `cancelled`).
    pub(super) fn drag_ended(
        &mut self,
        at: (i32, i32),
        cancelled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(drag) = self.drag.take() else {
            return;
        };
        self.drag_ended_at = Some(Instant::now());
        cx.notify();
        if self.open.is_none() {
            return;
        }
        let Some(spot) = self.spot(at, window, cx) else {
            // It went somewhere else; a panel the pointer opened is done with.
            if self.open == Some(Open::Hover) {
                self.close(window, cx);
            }
            return;
        };
        if cancelled {
            return;
        }
        match dropping::decide(&drag.id, drag.part.is_some(), &spot) {
            LetGo::Keep => return,
            LetGo::Split => match &drag.part {
                Some(part) => self.backend.split(&drag.id, part, cx),
                None => return,
            },
            LetGo::Merge(target) => {
                if let Some(why) = self.backend.merge(&drag.id, &target, cx) {
                    self.say(why, cx);
                }
            }
        }
        self.items = self.backend.items();
        self.rebuild(false, cx);
    }

    /// The screen point in the middle of a card, or of a part of an unfolded one (the
    /// self-test).
    pub(super) fn point_of(&self, id: &str, part: Option<usize>, window: &Window) -> Option<(i32, i32)> {
        let bounds = match part {
            Some(n) => self.layout.parts.borrow().get(&(id.to_owned(), n)).copied(),
            None => self.layout.cards.borrow().get(id).copied(),
        }?;
        let scale = window.scale_factor();
        let middle = bounds.center();
        winpos::to_screen(
            self.hwnd,
            (
                (f32::from(middle.x) * scale).round() as i32,
                (f32::from(middle.y) * scale).round() as i32,
            ),
        )
    }

    /// The bar at the screen edge while a part is dragged: letting go there splits it off.
    fn split_zone(&self, right: bool) -> Option<Div> {
        let drag = self.drag.as_ref().filter(|d| d.part.is_some())?;
        let over = drag.split_over;
        Some(
            div()
                .absolute()
                .top_0()
                .h_full()
                .w(px(SPLIT_ZONE))
                .when(right, |d| d.right_0().justify_end())
                .when(!right, |d| d.left_0())
                .flex()
                .items_center()
                .when(over, |d| d.bg(theme::signal_wash()))
                .child(
                    div()
                        .flex_none()
                        .mx(theme::s_2())
                        .w(px(if over { 5. } else { 3. }))
                        .h(gpui::relative(if over { 0.6 } else { 0.45 }))
                        .rounded(theme::R_FULL)
                        .bg(theme::signal()),
                ),
        )
    }

    // ---------------------------------------------------------------- drawing

    fn header(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.input.focus_handle(cx).is_focused(window);
        let typed = !self.query.is_empty();
        let backend = Rc::clone(&self.backend);
        div()
            .flex_none()
            .px(theme::s_12())
            .pt(theme::s_12())
            .flex()
            .items_center()
            .gap(theme::s_8())
            .child(
                search_frame(focused, typed)
                    .flex_1()
                    .min_w_0()
                    .child(glyph(Icon::Search, theme::icon(), theme::text_subtle()))
                    .child(div().flex_1().min_w_0().child(self.input.clone()))
                    .when(typed, |d| {
                        d.child(
                            IconButton::new("clip-clear-search", Icon::Close, "Clear search")
                                .size(IconButtonSize::Small)
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.set_query("", cx);
                                })),
                        )
                    })
                    // The panel opened by the pointer has no keyboard until the box is
                    // clicked. It still closes when the pointer leaves, unless something
                    // has been typed.
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _: &MouseDownEvent, window, cx| {
                            this.opened_at = Instant::now();
                            this.take_keyboard(window, cx);
                        }),
                    ),
            )
            .child(
                IconButton::new("clip-settings", Icon::Settings, "Clip settings").on_click(
                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                        play(Sfx::ButtonClick);
                        this.close_now(cx);
                        let backend = Rc::clone(&backend);
                        cx.defer(move |cx| backend.open_settings(cx));
                    }),
                ),
            )
    }

    fn chips(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let chips: Vec<_> = Filter::EVERY
            .into_iter()
            .enumerate()
            .map(|(ix, filter)| {
                let on = self.filter == filter;
                segment(div().id(("clip-filter", ix)), on, theme::text_muted())
                    .flex_1()
                    .h(theme::h_ctl_sm())
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_size(theme::fs_12())
                    .child(filter.label())
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        play(Sfx::ButtonClick);
                        this.set_filter(filter, cx);
                    }))
            })
            .collect();
        div()
            .flex_none()
            .px(theme::s_12())
            .py(theme::s_8())
            .child(Segmented::new().children(chips))
    }

    fn row(&mut self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(row) = self.rows.get(ix).copied() else {
            return div().into_any_element();
        };
        let content = match row {
            Row::Intro => self.intro(cx),
            Row::Empty => self.empty(),
            Row::PinnedHeader { count, open } => self.pinned_header(count, open, cx),
            Row::RecentLabel => theme::type_panel_label(div())
                .pt(theme::s_4())
                .px(theme::s_4())
                .child("Recent")
                .into_any_element(),
            Row::Card(item) => {
                self.drawn += 1;
                self.card(ix, item, cx)
            }
        };
        div()
            .w_full()
            .px(theme::s_12())
            .pb(theme::s_8())
            .child(content)
            .into_any_element()
    }

    /// The first-run notes (EdgeDrop's eight slides, in one card).
    fn intro(&self, cx: &mut Context<Self>) -> AnyElement {
        let tips = [
            "Everything you copy (text, links, images, files) lands here.",
            "Click an item to paste it into the window you were using.",
            "Rest the pointer on the screen edge or press Alt+C to open.",
            "Pin what you use often; drag images and files out into other apps.",
        ];
        div()
            .p(theme::s_12())
            .flex()
            .flex_col()
            .gap(theme::s_6())
            .rounded(theme::r_12())
            .bg(theme::signal_wash())
            .border_1()
            .border_color(theme::signal_line())
            .child(theme::type_dialog_title(div()).child("Welcome to Clip"))
            .children(tips.map(|tip| theme::type_detail(div()).child(tip)))
            .child(
                div().flex().justify_end().child(
                    Button::new("clip-intro-ok", "Got it")
                        .variant(ButtonVariant::Primary)
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            prefs::update(cx, |s: &mut Settings| s.tutorial_completed = true);
                            this.rebuild(true, cx);
                        })),
                ),
            )
            .into_any_element()
    }

    fn empty(&self) -> AnyElement {
        let (title, hint) = if !self.query.trim().is_empty() {
            ("No results", "Try another word or change the filter.")
        } else {
            match self.filter {
                Filter::All => ("Clip is empty", "Copy something and it will show up here."),
                Filter::Text => ("No text yet", "Copy some text to see it here."),
                Filter::Links => ("No links yet", "Copy a web address to see it here."),
                Filter::Images => ("No images yet", "Copy or capture an image to see it here."),
                Filter::Files => ("No files yet", "Copy files in Arke or Explorer."),
            }
        };
        div()
            .py(theme::s_32())
            .flex()
            .flex_col()
            .items_center()
            .gap(theme::s_8())
            .child(glyph(Icon::Paste, theme::icon_empty(), theme::text_subtle()))
            .child(theme::type_dialog_title(div()).child(title))
            .child(theme::type_caption(div()).child(hint))
            .into_any_element()
    }

    fn pinned_header(&self, count: usize, open: bool, cx: &mut Context<Self>) -> AnyElement {
        let turn = if open { std::f32::consts::FRAC_PI_2 } else { 0. };
        theme::type_panel_label(div())
            .id("clip-pinned")
            .h(theme::h_ctl_sm())
            .px(theme::s_4())
            .flex()
            .items_center()
            .gap(theme::s_6())
            .rounded(theme::r_8())
            .cursor_pointer()
            .hover(|s| s.bg(theme::wash()))
            .child(glyph(Icon::Pin, theme::icon_sm(), theme::text_muted()))
            .child(format!("Pinned · {count}"))
            .child(div().flex_1())
            .child(
                svg()
                    .path(Icon::ChevronRight.path())
                    .size(theme::icon_sm())
                    .text_color(theme::text_subtle())
                    .with_transformation(gpui::Transformation::rotate(gpui::radians(turn))),
            )
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                play(if open { Sfx::ExpandClose } else { Sfx::ExpandOpen });
                prefs::set_pinned_open(this.filter.key(), !open);
                this.rebuild(false, cx);
            }))
            .into_any_element()
    }

    fn card(&self, ix: usize, item: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(e) = self.items.get(item) else {
            return div().into_any_element();
        };
        let id = e.id.clone();
        let bundle = is_bundle(&e.content);
        let unfolded = bundle && self.expanded.contains(&id);
        let selected = self.selected.as_deref() == Some(id.as_str());
        let group = SharedString::from(format!("clip-card-{ix}"));
        let kind = match &e.content {
            Content::Text { is_url: true, .. } => (Icon::Link, theme::text_muted()),
            Content::Text { .. } => (Icon::Copy, theme::text_muted()),
            Content::Image(_) | Content::Images(_) => (Icon::Image, theme::text_muted()),
            Content::Files(files) => files
                .first()
                .map_or((Icon::Copy, theme::text_muted()), |f| file_icon(&f.path)),
        };
        let body = match &e.content {
            Content::Text { text, is_url: true } => div()
                .text_size(theme::fs_13())
                .text_color(theme::signal())
                .child(one_line(text.clone()))
                .into_any_element(),
            Content::Text { text, .. } => {
                let words = div()
                    .flex_1()
                    .min_w_0()
                    .text_size(theme::fs_13())
                    .line_clamp(3)
                    .child(preview_text(text, 160));
                div()
                    .flex()
                    .items_center()
                    .gap(theme::s_8())
                    .when_some(color_of(text), |d, color| {
                        d.child(
                            div()
                                .flex_none()
                                .size(theme::h_ctl_sm())
                                .rounded(theme::r_4())
                                .border_1()
                                .border_color(theme::line_strong())
                                .bg(gpui::rgb(color)),
                        )
                    })
                    .child(words)
                    .into_any_element()
            }
            Content::Image(p) => picture_box(p.preview.as_ref(), picture_height(p)).into_any_element(),
            Content::Images(images) if unfolded => self.unfolded_images(&id, images, cx),
            Content::Files(files) if unfolded => self.unfolded_files(&id, files, cx),
            Content::Images(images) => stack(
                images
                    .iter()
                    .map(|p| (p.preview.as_ref(), (Icon::Image, theme::text_muted()))),
                format!("+{} more", images.len().saturating_sub(1)),
            ),
            Content::Files(files) => match files.as_slice() {
                [one] => single_file(one),
                many => stack(
                    many.iter()
                        .map(|f| (f.preview.as_ref(), file_icon(&f.path))),
                    format!("{} and {} more", text::file_name(&many[0].path), many.len() - 1),
                ),
            },
        };
        let meta = theme::type_caption(div())
            .flex()
            .items_center()
            .gap(theme::s_6())
            // Plain text needs no mark, as in EdgeDrop.
            .when(!matches!(e.content, Content::Text { is_url: false, .. }), |d| {
                let side = match e.content {
                    Content::Files(_) => theme::icon_lg(),
                    _ => theme::icon_sm(),
                };
                d.child(glyph(kind.0, side, kind.1))
            })
            .child(one_line(text::meta(e, now_ms())))
            .child(div().flex_1())
            .when(e.pinned, |d| {
                d.child(glyph(Icon::Pin, theme::icon_sm(), theme::signal()))
            });
        let actions = (!unfolded).then(|| {
            self.actions(ix, e, cx)
                .absolute()
                .top(theme::s_6())
                .right(theme::s_6())
                .when(!(selected && self.by_keys), |d| {
                    d.invisible().group_hover(group.clone(), |s| s.visible())
                })
        });
        let press_id = id.clone();
        let click_id = id.clone();
        let draggable = !matches!(e.content, Content::Text { .. }) && !unfolded;
        let target = self.drag.as_ref().is_some_and(|d| d.over.as_ref() == Some(&id));
        let layout = Rc::clone(&self.layout);
        let measured = id.clone();
        div()
            .id(("clip-card", ix))
            .group(group)
            .relative()
            .p(theme::s_12())
            .flex()
            .flex_col()
            .gap(theme::s_8())
            .rounded(theme::r_12())
            // No outline of its own: the card is told apart by its fill. The border stays, clear,
            // so the selected card's line does not move the content.
            .border_1()
            .border_color(theme::clear())
            .cursor_pointer()
            .bg(theme::surface())
            .when(selected && !target, |d| d.border_color(theme::signal_line()))
            .when(!selected && !target, |d| d.hover(|s| s.bg(theme::overlay())))
            .when(target, |d| d.border_color(theme::signal()).bg(theme::signal_wash()))
            .child(measure(move |bounds| {
                layout.cards.borrow_mut().insert(measured, bounds);
            }))
            .child(body)
            .child(meta)
            .children(actions)
            .when(draggable, |d| {
                d.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, _, _| {
                        this.pressed(&press_id, None, event.position);
                    }),
                )
            })
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                if std::mem::take(&mut this.dragged) {
                    return;
                }
                this.selected = Some(click_id.clone());
                this.activate(&click_id, window, cx);
            }))
            .into_any_element()
    }

    /// Pin, open (a link), copy, delete.
    fn actions(&self, ix: usize, e: &Entry, cx: &mut Context<Self>) -> Div {
        let link = match &e.content {
            Content::Text { text, is_url: true } => Some(text.clone()),
            _ => None,
        };
        let (pin_id, copy_id, remove_id) = (e.id.clone(), e.id.clone(), e.id.clone());
        div()
            .flex()
            .gap(theme::s_2())
            .p(theme::s_2())
            .rounded(theme::r_8())
            .bg(theme::overlay())
            .border_1()
            .border_color(theme::line())
            .shadow(theme::elev_float())
            .child(
                IconButton::new(
                    ("clip-pin", ix),
                    Icon::Pin,
                    if e.pinned { "Unpin" } else { "Pin" },
                )
                .size(IconButtonSize::Compact)
                .selected(e.pinned)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    this.toggle_pin(&pin_id, cx);
                })),
            )
            .when_some(link, |d, url| {
                d.child(
                    IconButton::new(("clip-open", ix), Icon::External, "Open link")
                        .size(IconButtonSize::Compact)
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            cx.stop_propagation();
                            let url = if url.starts_with("www.") {
                                format!("https://{url}")
                            } else {
                                url.clone()
                            };
                            play(Sfx::ButtonClick);
                            this.close_now(cx);
                            cx.open_url(&url);
                        })),
                )
            })
            .child(
                IconButton::new(("clip-copy", ix), Icon::Copy, "Copy only")
                    .size(IconButtonSize::Compact)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.copy(&copy_id, None, cx);
                    })),
            )
            .child(
                IconButton::new(("clip-remove", ix), Icon::Trash, "Delete")
                    .size(IconButtonSize::Compact)
                    .danger(true)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.remove(&remove_id, cx);
                    })),
            )
    }

    /// The head of an unfolded bundle: fold it again, copy or delete the whole.
    fn bundle_head(&self, id: &str, count: usize, cx: &mut Context<Self>) -> Div {
        let (fold, pin, copy, remove) = (id.to_owned(), id.to_owned(), id.to_owned(), id.to_owned());
        div()
            .flex()
            .items_center()
            .gap(theme::s_4())
            .child(
                IconButton::new("clip-fold", Icon::ChevronRight, "Collapse")
                    .size(IconButtonSize::Compact)
                    .turn(-std::f32::consts::FRAC_PI_2)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        play(Sfx::CardClose);
                        this.expanded.remove(&fold);
                        this.rebuild(false, cx);
                    })),
            )
            .child(theme::type_panel_label(div()).child(item_count(count)))
            .child(div().flex_1())
            .child(
                IconButton::new("clip-bundle-pin", Icon::Pin, "Pin")
                    .size(IconButtonSize::Compact)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.toggle_pin(&pin, cx);
                    })),
            )
            .child(
                IconButton::new("clip-bundle-copy", Icon::Copy, "Copy all")
                    .size(IconButtonSize::Compact)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.copy(&copy, None, cx);
                    })),
            )
            .child(
                IconButton::new("clip-bundle-remove", Icon::Trash, "Delete all")
                    .size(IconButtonSize::Compact)
                    .danger(true)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.remove(&remove, cx);
                    })),
            )
    }

    fn unfolded_images(&self, id: &str, images: &[Picture], cx: &mut Context<Self>) -> AnyElement {
        let rows: Vec<_> = images
            .iter()
            .enumerate()
            .map(|(n, p)| {
                self.part_row(
                    n,
                    id,
                    Part::Image(p.id.clone()),
                    tile(p.preview.as_ref(), (Icon::Image, theme::text_muted()), theme::h_ctl()),
                    (format!("Image · {} × {}", p.width, p.height), format_bytes(p.bytes)),
                    cx,
                )
            })
            .collect();
        div()
            .flex()
            .flex_col()
            .gap(theme::s_4())
            .child(self.bundle_head(id, images.len(), cx))
            .children(rows)
            .into_any_element()
    }

    fn unfolded_files(&self, id: &str, files: &[FileRef], cx: &mut Context<Self>) -> AnyElement {
        let rows: Vec<_> = files
            .iter()
            .enumerate()
            .map(|(n, f)| {
                self.part_row(
                    n,
                    id,
                    Part::File(f.path.clone()),
                    tile(f.preview.as_ref(), file_icon(&f.path), theme::h_ctl()),
                    (
                        text::file_name(&f.path),
                        f.bytes.map(format_bytes).unwrap_or_default(),
                    ),
                    cx,
                )
            })
            .collect();
        div()
            .flex()
            .flex_col()
            .gap(theme::s_4())
            .child(self.bundle_head(id, files.len(), cx))
            .children(rows)
            .into_any_element()
    }

    /// One file or image of an unfolded bundle: click pastes it alone.
    fn part_row(
        &self,
        n: usize,
        id: &str,
        part: Part,
        picture: Div,
        (title, sub): (String, String),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let group = SharedString::from(format!("clip-part-{n}"));
        let (paste_id, copy_id, split_id, press_id) =
            (id.to_owned(), id.to_owned(), id.to_owned(), id.to_owned());
        let (paste_part, copy_part, split_part, press_part) =
            (part.clone(), part.clone(), part.clone(), part);
        let layout = Rc::clone(&self.layout);
        let measured = (id.to_owned(), n);
        div()
            .id(("clip-part", n))
            .group(group.clone())
            .relative()
            .child(measure(move |bounds| {
                layout.parts.borrow_mut().insert(measured, bounds);
            }))
            .p(theme::s_4())
            .flex()
            .items_center()
            .gap(theme::s_8())
            .rounded(theme::r_8())
            .cursor_pointer()
            .hover(|s| s.bg(theme::wash_strong()))
            .child(picture)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(one_line(title).text_size(theme::fs_13()))
                    .child(theme::type_caption(div()).child(sub)),
            )
            .child(
                div()
                    .flex()
                    .gap(theme::s_2())
                    .invisible()
                    .group_hover(group, |s| s.visible())
                    .child(
                        IconButton::new(("clip-part-copy", n), Icon::Copy, "Copy only")
                            .size(IconButtonSize::Compact)
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                cx.stop_propagation();
                                this.copy(&copy_id, Some(&copy_part), cx);
                            })),
                    )
                    .child(
                        IconButton::new(("clip-part-split", n), Icon::Split, "Split into its own item")
                            .size(IconButtonSize::Compact)
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                cx.stop_propagation();
                                this.backend.split(&split_id, &split_part, cx);
                                this.reload(cx);
                            })),
                    ),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.pressed(&press_id, Some(press_part.clone()), event.position);
                }),
            )
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                cx.stop_propagation();
                if std::mem::take(&mut this.dragged) {
                    return;
                }
                this.paste(&paste_id, Some(&paste_part), window, cx);
            }))
            .into_any_element()
    }

    fn list_area(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity();
        let wheel = cx.entity().downgrade();
        let top = self.list.logical_scroll_top();
        let scrolled = top.item_ix > 0 || top.offset_in_item > px(50.);
        let layout = Rc::clone(&self.layout);
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(measure(move |bounds| layout.list.set(bounds)))
            .child(
                list(self.list.clone(), move |ix, _, cx| {
                    this.update(cx, |this, cx| this.row(ix, cx))
                })
                .size_full(),
            )
            // Takes the wheel before the list does, to glide instead of jumping.
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, (), window, _| {
                        window.on_mouse_event(move |event: &ScrollWheelEvent, phase, _, cx| {
                            if phase == DispatchPhase::Capture && bounds.contains(&event.position) {
                                cx.stop_propagation();
                                let _ = wheel.update(cx, |this, cx| this.wheel(event.delta, cx));
                            }
                        });
                    },
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .when(scrolled, |d| {
                d.child(
                    div()
                        .absolute()
                        .right(theme::s_16())
                        .bottom(theme::s_8())
                        .rounded(theme::r_8())
                        .bg(theme::overlay())
                        .border_1()
                        .border_color(theme::line())
                        .shadow(theme::elev_float())
                        .child(
                            IconButton::new("clip-top", Icon::ArrowUp, "Back to top").on_click(
                                cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.glide = 0.;
                                    this.list.scroll_to(gpui::ListOffset::default());
                                    cx.notify();
                                }),
                            ),
                        ),
                )
            })
    }

    fn footer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let narrowed = self.filter != Filter::All || !self.query.trim().is_empty();
        div()
            .flex_none()
            .h(theme::h_ctx())
            .px(theme::s_12())
            .flex()
            .items_center()
            .gap(theme::s_6())
            .border_t_1()
            .border_color(theme::line())
            .child(theme::type_detail(div()).child(item_count(self.total)))
            .child(div().flex_1())
            .child(Keycap::new("Enter"))
            .child(theme::type_caption(div()).child("Paste"))
            .child(Keycap::new("Esc"))
            .child(theme::type_caption(div()).child("Close"))
            .child(
                Button::new(
                    "clip-clear",
                    if narrowed { "Delete these" } else { "Clear all" },
                )
                .variant(ButtonVariant::QuietDanger)
                .icon(Icon::Trash)
                .disabled(self.total == 0)
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.clear(cx))),
            )
    }
}

fn item_count(n: usize) -> String {
    format!("{n} item{}", if n == 1 { "" } else { "s" })
}

/// The picture keeps its shape, between a strip and 180 px.
fn picture_height(p: &Picture) -> Pixels {
    let inner = WIDTH - 50.;
    let h = if p.width == 0 {
        120.
    } else {
        (inner * p.height as f32 / p.width as f32).clamp(40., 180.)
    };
    theme::scaled_px(h)
}

fn single_file(f: &FileRef) -> AnyElement {
    let name = text::file_name(&f.path);
    if let Some(preview) = &f.preview {
        return div()
            .flex()
            .flex_col()
            .gap(theme::s_4())
            .child(picture_box(Some(preview), theme::scaled_px(120.)))
            .child(one_line(name).text_size(theme::fs_13()))
            .into_any_element();
    }
    let sub = match f.bytes {
        Some(b) => format!("{} · {}", text::kind_name(&f.path), format_bytes(b)),
        None => f.path.to_string_lossy().into_owned(),
    };
    div()
        .flex()
        .items_center()
        .gap(theme::s_12())
        .child(tile(None, file_icon(&f.path), theme::h_bar()))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(one_line(name).text_size(theme::fs_13()))
                .child(theme::type_caption(one_line(sub))),
        )
        .into_any_element()
}

/// A folded bundle: its first few as overlapping tiles, and what it holds.
fn stack<'a>(
    parts: impl Iterator<Item = (Option<&'a PathBuf>, (Icon, Rgba))>,
    caption: String,
) -> AnyElement {
    let tiles: Vec<_> = parts.take(4).collect();
    let side = theme::scaled_px(72.);
    let step = theme::scaled_px(48.);
    div()
        .flex()
        .flex_col()
        .gap(theme::s_6())
        .child(
            div().relative().h(side).children(tiles.into_iter().enumerate().map(
                |(n, (preview, icon))| {
                    tile(preview, icon, side)
                        .absolute()
                        .top_0()
                        .left(step * n as f32)
                        .bg(theme::overlay())
                        .border_1()
                        .border_color(theme::line_strong())
                        .shadow(theme::elev_float())
                },
            )),
        )
        .child(one_line(caption).text_size(theme::fs_13()))
        .into_any_element()
}

impl Focusable for PanelView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.focus_handle(cx)
    }
}

impl Render for PanelView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let started = Instant::now();
        self.glide_step(window);
        // Only what this frame lays out can be dropped on.
        self.layout.cards.borrow_mut().clear();
        self.layout.parts.borrow_mut().clear();
        let right = prefs::get(cx).is_right();
        // The corners against the screen edge are pushed past it, so only the free ones round.
        let tuck = f32::from(theme::r_12());
        let width = f32::from(window.viewport_size().width);
        // The window stays where it is; only what is in it moves, once per screen refresh.
        let slide = self.slide.frame(Instant::now(), winpos::visible(self.hwnd));
        if slide.moving {
            window.request_animation_frame();
        } else if self.hide_pending {
            let this = cx.entity();
            cx.defer(move |cx| this.update(cx, |this, cx| this.finish_hide(cx)));
        }
        if let Some(report) = self.slide.report() {
            log::info!("clip panel: {report}");
        }
        let away = (1. - slide.shown) * width;
        let blade = div()
            .absolute()
            .top_0()
            .h_full()
            .w(px(width + tuck))
            .when(right, |d| d.pr(px(tuck)))
            .when(!right, |d| d.pl(px(tuck)))
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(theme::r_12())
            .bg(theme::frame_solid())
            .child(self.header(window, cx))
            .child(self.chips(cx))
            .child(self.list_area(cx))
            .child(self.footer(cx))
            .left(px(if right { away } else { -tuck - away }));
        if started.elapsed() > Duration::from_millis(10) {
            log::info!("clip panel: slow render: {:?}", started.elapsed());
        }
        div()
            .id("clip-panel")
            .key_context(CONTEXT)
            .on_action(cx.listener(|this, _: &Up, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(|this, _: &Down, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &CopyOnly, _, cx| {
                if let Some(id) = this.selected.clone() {
                    this.copy(&id, None, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &PinSelected, _, cx| {
                if let Some(id) = this.selected.clone() {
                    this.toggle_pin(&id, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &RemoveSelected, _, cx| {
                if let Some(id) = this.selected.clone() {
                    this.remove(&id, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &NextFilter, _, cx| {
                let at = Filter::EVERY.iter().position(|f| *f == this.filter);
                let next = Filter::EVERY[(at.unwrap_or(0) + 1) % Filter::EVERY.len()];
                this.set_filter(next, cx);
            }))
            .on_action(cx.listener(|this, _: &Dismiss, window, cx| this.close(window, cx)))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| this.moved(event, cx)))
            // Files dragged from Explorer are saved into Clip.
            .when(self.drag.is_none(), |d| {
                d.drag_over::<ExternalPaths>(|style, _, _, _| style.bg(theme::signal_wash()))
            })
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                // Our own card let go on the panel: `drag_ended` deals with it.
                if this.drag.is_some() || this.drag_ended_at.is_some_and(|t| t.elapsed() < OWN_DROP) {
                    return;
                }
                this.backend.add_files(paths.paths(), cx);
                this.say("Saved to Clip", cx);
                this.reload(cx);
            }))
            .size_full()
            .relative()
            .overflow_hidden()
            .ui_font()
            .text_color(theme::text())
            .child(blade)
            .children(self.split_zone(right))
            .when_some(self.toast.clone(), |d, toast| {
                d.child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom(theme::h_ctx() + theme::s_8())
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .px(theme::s_16())
                                .py(theme::s_6())
                                .rounded(theme::R_FULL)
                                .bg(theme::overlay())
                                .border_1()
                                .border_color(theme::line_strong())
                                .shadow(theme::elev_float())
                                .text_size(theme::fs_13())
                                .child(toast),
                        ),
                )
            })
    }
}
