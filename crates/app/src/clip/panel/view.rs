//! The panel itself: search box, type filter, the list of cards, footer. Ported from Tinycast
//! EdgeDrop (owner's own project): `view.go`, `scroll.go`, `onboarding.go`, drawn with Arke's
//! theme and components.
//!
//! It is the content of the overlay window at the screen edge (`clip/native/edge.rs`), which
//! never takes the focus: the keyboard comes only when the search box is clicked.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gpui::{
    Animation, AnimationExt as _, AnyElement, App, AppContext as _, Bounds, ClickEvent, Context,
    Div, DispatchPhase, Entity, ExternalPaths, FocusHandle, Focusable, KeyBinding, ListAlignment,
    ListState, MouseButton, MouseDownEvent, MouseMoveEvent, ObjectFit, Pixels, Point, Render,
    Rgba, ScrollDelta, ScrollWheelEvent, SharedString, StyledImage as _, Subscription, Window,
    WindowBackgroundAppearance, actions, canvas, div, img, list, prelude::*, px, svg,
};

use super::entry::{Backend, Content, Entry, FileRef, Part, Picture};
use super::rows::{self, Filter, Row};
use super::{prefs, text};
use crate::assets::Icon;
use crate::clip::format::{format_bytes, preview_text};
use crate::clip::model::Settings;
use crate::clip::native::{BLADE_WIDTH, Edge, EdgeEvent, Indicator, Sfx, play};
use crate::components::{
    Button, ButtonVariant, IconButton, IconButtonSize, Segmented, search_frame, segment,
};
use crate::text_input::{InputEvent, TextInput};
use crate::theme::{self, UiFont as _};

actions!(clip_panel, [Up, Down, CopyOnly, PinSelected, RemoveSelected, NextFilter, Dismiss]);

const CONTEXT: &str = "ClipPanel";
/// The panel's width, EdgeDrop's; the edge watch uses the same number.
const WIDTH: f32 = BLADE_WIDTH as f32;
const SLIDE: Duration = Duration::from_millis(220);
/// A sub-item dropped this close to the screen edge is split out of its bundle.
const SPLIT_ZONE: f32 = 100.;
const TOAST: Duration = Duration::from_millis(2600);
/// One notch of the wheel, and how fast the list glides there (share of the way per second).
const WHEEL_STEP: f32 = 50.;
const GLIDE_SPEED: f32 = 14.;
/// The pointer moves this far with the button down: a drag, not a click.
const DRAG_START: f32 = 6.;

fn bind_keys(cx: &mut App) {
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

pub(crate) struct PanelView {
    backend: Rc<dyn Backend>,
    edge: Entity<Edge>,
    indicator: Entity<Indicator>,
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
    open: bool,
    /// Sliding away: still drawn.
    leaving: bool,
    /// Bumped on every open and close: it restarts the slide and cancels what waits.
    generation: usize,
    /// The search box was clicked, so the overlay has the keyboard.
    typing: bool,
    /// What the wheel still has to scroll, and when it last moved.
    glide: f32,
    glided_at: Option<Instant>,
    press: Option<Press>,
    /// The press became a drag, so its release is no click.
    dragged: bool,
    /// The part of a bundle being dragged.
    dragging_part: Option<Part>,
    /// Where each card was in the last frame: what a dragged card is dropped on.
    cards: Rc<RefCell<HashMap<String, Bounds<Pixels>>>>,
    toast: Option<SharedString>,
    toasts: usize,
    /// Cards laid out since the last open (the self-test).
    drawn: usize,
    _subscriptions: Vec<Subscription>,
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
        None => frame.child(theme::type_caption(div()).child("Không còn ảnh")),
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
        None => frame.child(glyph(icon.0, theme::icon_lg(), icon.1)),
    }
}

fn one_line(s: impl Into<SharedString>) -> Div {
    div().min_w_0().truncate().child(s.into())
}

impl PanelView {
    pub(crate) fn new(
        backend: Rc<dyn Backend>,
        edge: Entity<Edge>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        bind_keys(cx);
        let input = cx.new(|cx| TextInput::new("Tìm trong Clip…", cx));
        let typing = cx.subscribe_in(&input, window, |this, input, event, window, cx| match event {
            InputEvent::Changed => {
                this.query = input.read(cx).text().to_owned();
                this.rebuild(true, cx);
            }
            InputEvent::Confirm => this.activate_selected(window, cx),
            InputEvent::Cancel => this.close(cx),
        });
        let events = cx.subscribe_in(&edge, window, |this, _, event, window, cx| match event {
            EdgeEvent::Opened => this.shown(window, cx),
            EdgeEvent::Closed => this.hidden(cx),
            EdgeEvent::Trim => this.trim(cx),
            EdgeEvent::DragEnded {
                id,
                sub_item,
                on_panel,
            } => this.drag_ended(id, *sub_item, *on_panel, window, cx),
            _ => {}
        });
        let moved = cx.observe(&edge, |_, _, cx| cx.notify());
        // Using another window while typing in the panel closes it.
        let blur = cx.observe_window_activation(window, |this, window, cx| {
            if this.typing && this.open && !window.is_window_active() {
                this.typing = false;
                this.close(cx);
            }
        });
        let indicator = cx.new(|cx| Indicator::new(edge.clone(), cx));
        Self {
            backend,
            edge,
            indicator,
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
            open: false,
            leaving: false,
            generation: 0,
            typing: false,
            glide: 0.,
            glided_at: None,
            press: None,
            dragged: false,
            dragging_part: None,
            cards: Rc::default(),
            toast: None,
            toasts: 0,
            drawn: 0,
            _subscriptions: vec![typing, events, moved, blur],
        }
    }

    /// The edge opened the panel: read the history and slide in.
    fn shown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Light or dark, accent and font as the rest of Arke; the window stays see-through.
        crate::workspace::apply_theme(window, cx);
        window.set_background_appearance(WindowBackgroundAppearance::Transparent);
        self.open = true;
        self.leaving = false;
        self.generation += 1;
        self.drawn = 0;
        self.items = self.backend.items();
        self.selected = None;
        self.rebuild(true, cx);
    }

    /// The edge closed the panel: slide away, then forget what was typed.
    fn hidden(&mut self, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.open) {
            return;
        }
        self.leaving = true;
        self.typing = false;
        self.generation += 1;
        let generation = self.generation;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SLIDE).await;
            let _ = this.update(cx, |this, cx| {
                if this.generation == generation {
                    this.put_away(cx);
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn put_away(&mut self, cx: &mut Context<Self>) {
        self.leaving = false;
        self.query.clear();
        self.input.update(cx, |input, cx| input.set_text("", cx));
        self.expanded.clear();
        self.toast = None;
        self.press = None;
        self.glide = 0.;
        cx.notify();
    }

    /// Closed for good: drop the rows, and with them the thumbnails.
    fn trim(&mut self, cx: &mut Context<Self>) {
        if self.open {
            return;
        }
        self.items = Vec::new();
        self.rows = Vec::new();
        self.total = 0;
        self.list.reset(0);
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.edge.update(cx, |edge, cx| edge.close(cx));
    }

    fn take_keyboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.typing = true;
        self.edge.update(cx, |edge, cx| edge.take_keyboard(cx));
        window.focus(&self.input.focus_handle(cx), cx);
    }

    /// One of our cards was let go over the overlay: onto another card they merge; a part
    /// dropped by the edge or on empty space is split out.
    fn drag_ended(
        &mut self,
        id: &str,
        sub_item: bool,
        on_panel: Option<(f32, f32)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let part = self.dragging_part.take();
        let Some((from_edge, y)) = on_panel else {
            return;
        };
        let split = part.filter(|_| sub_item);
        if split.is_none() || from_edge > SPLIT_ZONE {
            if from_edge > WIDTH {
                return;
            }
            let width = f32::from(window.viewport_size().width);
            let x = if prefs::get(cx).is_right() {
                width - from_edge
            } else {
                from_edge
            };
            let at = gpui::point(px(x), px(y));
            let target = self
                .cards
                .borrow()
                .iter()
                .find(|(_, bounds)| bounds.contains(&at))
                .map(|(target, _)| target.clone());
            if let Some(target) = target {
                // Dropped on itself: it stays as it is.
                if target != id {
                    if let Some(why) = self.backend.merge(id, &target, cx) {
                        self.say(why, cx);
                    }
                    self.reload(cx);
                }
                return;
            }
        }
        if let Some(part) = split {
            self.backend.split(id, &part, cx);
            self.reload(cx);
        }
    }

    pub(crate) fn history_changed(&mut self, cx: &mut Context<Self>) {
        if !self.open {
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

    pub(in crate::clip) fn set_filter(&mut self, filter: Filter, cx: &mut Context<Self>) {
        self.filter = filter;
        self.rebuild(true, cx);
    }

    /// The self-test types in the search box.
    pub(in crate::clip) fn set_query(&mut self, query: &str, cx: &mut Context<Self>) {
        self.input
            .update(cx, |input, cx| input.set_text(query.to_owned(), cx));
        self.query = query.to_owned();
        self.rebuild(true, cx);
    }

    /// The self-test unfolds a bundle.
    pub(in crate::clip) fn unfold(&mut self, id: &str, cx: &mut Context<Self>) {
        self.expanded.insert(id.to_owned());
        self.selected = Some(id.to_owned());
        self.rebuild(false, cx);
    }

    /// Items listed, and cards laid out since the panel opened.
    pub(in crate::clip) const fn counts(&self) -> (usize, usize) {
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
        self.close(cx);
        self.backend.paste(id, part, cx);
    }

    fn copy(&mut self, id: &str, part: Option<&Part>, cx: &mut Context<Self>) {
        self.backend.copy(id, part, cx);
        self.say("Đã copy", cx);
        self.reload(cx);
    }

    fn remove(&mut self, id: &str, cx: &mut Context<Self>) {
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
        self.say(if pinned { "Đã bỏ ghim" } else { "Đã ghim" }, cx);
        self.items = self.backend.items();
        self.rebuild(false, cx);
    }

    /// Everything unpinned; with a filter or a search, only what is listed (pinned ones too, as
    /// EdgeDrop does for a filter).
    fn clear(&mut self, cx: &mut Context<Self>) {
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
            self.dragging_part.clone_from(&p.part);
            self.backend.begin_drag(&p.id, p.part.as_ref(), cx);
        }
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
                            IconButton::new("clip-clear-search", Icon::Close, "Xoá ô tìm")
                                .size(IconButtonSize::Small)
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.set_query("", cx);
                                })),
                        )
                    })
                    // The panel opened by the pointer has no keyboard until the box is clicked.
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _: &MouseDownEvent, window, cx| {
                            this.take_keyboard(window, cx);
                        }),
                    ),
            )
            .child(
                IconButton::new("clip-settings", Icon::Settings, "Cài đặt Clip").on_click(
                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.close(cx);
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
                .child("Gần đây")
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
            "Mọi thứ bạn copy (chữ, link, ảnh, file) nằm ở đây.",
            "Bấm vào một mục để dán vào cửa sổ đang dùng.",
            "Rê chuột vào mép màn hình hoặc nhấn Alt+C để mở.",
            "Ghim mục hay dùng; kéo ảnh, file ra ngoài để thả vào app khác.",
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
            .child(theme::type_dialog_title(div()).child("Chào mừng đến với Clip"))
            .children(tips.map(|tip| theme::type_detail(div()).child(tip)))
            .child(
                div().flex().justify_end().child(
                    Button::new("clip-intro-ok", "Đã hiểu")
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
            ("Không tìm thấy", "Thử từ khác hoặc đổi bộ lọc.")
        } else {
            match self.filter {
                Filter::All => ("Clip đang trống", "Copy thứ gì đó, nó sẽ hiện ở đây."),
                Filter::Text => ("Chưa có đoạn chữ nào", "Copy một đoạn chữ để thấy ở đây."),
                Filter::Links => ("Chưa có link nào", "Copy một địa chỉ web để thấy ở đây."),
                Filter::Images => ("Chưa có ảnh nào", "Copy hoặc chụp một ảnh để thấy ở đây."),
                Filter::Files => ("Chưa có file nào", "Copy file trong Arke hoặc Explorer."),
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
            .child(format!("Đã ghim · {count}"))
            .child(div().flex_1())
            .child(
                svg()
                    .path(Icon::ChevronRight.path())
                    .size(theme::icon_sm())
                    .text_color(theme::text_subtle())
                    .with_transformation(gpui::Transformation::rotate(gpui::radians(turn))),
            )
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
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
            Content::Text { .. } => (Icon::FtText, theme::text_muted()),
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
                format!("{} ảnh", images.len()),
            ),
            Content::Files(files) => match files.as_slice() {
                [one] => single_file(one),
                many => stack(
                    many.iter()
                        .map(|f| (f.preview.as_ref(), file_icon(&f.path))),
                    format!("{} và {} file nữa", text::file_name(&many[0].path), many.len() - 1),
                ),
            },
        };
        let meta = theme::type_caption(div())
            .flex()
            .items_center()
            .gap(theme::s_6())
            .child(glyph(kind.0, theme::icon_sm(), kind.1))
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
        let cards = Rc::clone(&self.cards);
        let card_id = id.clone();
        div()
            .id(("clip-card", ix))
            .group(group)
            .relative()
            .child(
                canvas(
                    move |bounds, _, _| {
                        cards.borrow_mut().insert(card_id.clone(), bounds);
                    },
                    |_, (), _, _| (),
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .p(theme::s_12())
            .flex()
            .flex_col()
            .gap(theme::s_8())
            .rounded(theme::r_12())
            .border_1()
            .cursor_pointer()
            .bg(theme::surface())
            .when(selected, |d| d.border_color(theme::signal_line()))
            .when(!selected, |d| {
                d.border_color(theme::line())
                    .hover(|s| s.border_color(theme::line_strong()))
            })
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
                    if e.pinned { "Bỏ ghim" } else { "Ghim" },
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
                    IconButton::new(("clip-open", ix), Icon::External, "Mở link")
                        .size(IconButtonSize::Compact)
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            cx.stop_propagation();
                            let url = if url.starts_with("www.") {
                                format!("https://{url}")
                            } else {
                                url.clone()
                            };
                            this.close(cx);
                            cx.open_url(&url);
                        })),
                )
            })
            .child(
                IconButton::new(("clip-copy", ix), Icon::Copy, "Chỉ copy")
                    .size(IconButtonSize::Compact)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.copy(&copy_id, None, cx);
                    })),
            )
            .child(
                IconButton::new(("clip-remove", ix), Icon::Trash, "Xoá")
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
                IconButton::new("clip-fold", Icon::ChevronRight, "Thu gọn")
                    .size(IconButtonSize::Compact)
                    .turn(-std::f32::consts::FRAC_PI_2)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.expanded.remove(&fold);
                        this.rebuild(false, cx);
                    })),
            )
            .child(theme::type_panel_label(div()).child(format!("{count} mục")))
            .child(div().flex_1())
            .child(
                IconButton::new("clip-bundle-pin", Icon::Pin, "Ghim")
                    .size(IconButtonSize::Compact)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.toggle_pin(&pin, cx);
                    })),
            )
            .child(
                IconButton::new("clip-bundle-copy", Icon::Copy, "Copy tất cả")
                    .size(IconButtonSize::Compact)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.copy(&copy, None, cx);
                    })),
            )
            .child(
                IconButton::new("clip-bundle-remove", Icon::Trash, "Xoá tất cả")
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
                    (format!("Ảnh · {} × {}", p.width, p.height), format_bytes(p.bytes)),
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
        div()
            .id(("clip-part", n))
            .group(group.clone())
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
                        IconButton::new(("clip-part-copy", n), Icon::Copy, "Chỉ copy")
                            .size(IconButtonSize::Compact)
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                cx.stop_propagation();
                                this.copy(&copy_id, Some(&copy_part), cx);
                            })),
                    )
                    .child(
                        IconButton::new(("clip-part-split", n), Icon::Split, "Tách thành mục riêng")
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
        div()
            .relative()
            .flex_1()
            .min_h_0()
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
                            IconButton::new("clip-top", Icon::ArrowUp, "Lên đầu").on_click(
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
            .child(theme::type_detail(div()).child(format!("{} mục", self.total)))
            .child(div().flex_1())
            .child(
                Button::new(
                    "clip-clear",
                    if narrowed { "Xoá các mục này" } else { "Xoá hết" },
                )
                .variant(ButtonVariant::QuietDanger)
                .icon(Icon::Trash)
                .disabled(self.total == 0)
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.clear(cx))),
            )
    }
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
        let root = div()
            .size_full()
            .relative()
            .overflow_hidden()
            .ui_font()
            .text_color(theme::text())
            .child(self.indicator.clone());
        if !self.open && !self.leaving {
            return root;
        }
        self.glide_step(window);
        self.cards.borrow_mut().clear();
        let right = prefs::get(cx).is_right();
        let at = self.edge.read(cx).blade();
        // The corners against the screen edge are pushed past it, so only the free ones round.
        let tuck = f32::from(theme::r_12());
        let width = f32::from(window.viewport_size().width);
        let open = self.open;
        let blade = div()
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
            .on_action(cx.listener(|this, _: &Dismiss, _, cx| this.close(cx)))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| this.moved(event, cx)))
            // Files dragged from Explorer are saved into Clip; our own cards are not.
            .drag_over::<ExternalPaths>(|style, _, _, _| style.bg(theme::signal_wash()))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                if this.edge.read(cx).dragging().is_some() {
                    return;
                }
                this.backend.add_files(paths.paths(), cx);
                this.say("Đã lưu vào Clip", cx);
                this.reload(cx);
            }))
            .absolute()
            .top(px(at.panel_top as f32))
            .h(px(at.panel_height as f32))
            .w(px(WIDTH + tuck))
            .when(right, |d| d.pr(px(tuck)))
            .when(!right, |d| d.pl(px(tuck)))
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(theme::r_12())
            .bg(theme::frame_solid())
            .border_1()
            .border_color(theme::line_strong())
            .child(self.header(window, cx))
            .child(self.chips(cx))
            .child(self.list_area(cx))
            .child(self.footer(cx))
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
            .with_animation(
                ("clip-slide", self.generation),
                Animation::new(SLIDE).with_easing(gpui::ease_out_quint()),
                move |el, t| {
                    let shown = if open { t } else { 1. - t };
                    let away = (1. - shown) * (WIDTH + tuck);
                    // From the sticky edge of the overlay.
                    el.left(px(if right {
                        width - WIDTH + away
                    } else {
                        -tuck - away
                    }))
                },
            );
        root.child(blade)
    }
}
