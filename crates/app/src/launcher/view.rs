//! The palette window: search box, list, footer. Sizes and colours are Tinycast's
//! (`palette.go`): 720 wide, 60 for the box, 452 for the list, 42 for the footer.
//! Ported from Tinycast (owner's own project).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui::{
    App, Bounds, ClickEvent, Context, Entity, FocusHandle, Focusable, KeyBinding, Render, Rgba, ScrollHandle, Subscription, Window, WindowBounds, WindowKind, WindowOptions,
    actions, div, img, point, prelude::*, px, rgba, size,
};

use super::winpos::Mode;
use super::{Icon, Item, Outcome, Provider};
use crate::components::Keycap;
use crate::text_input::{InputEvent, TextInput};
use crate::theme::UiFont as _;

actions!(launcher, [Up, Down, RunAlt]);

const CONTEXT: &str = "Launcher";
const WIDTH: f32 = 720.;
const QUERY_H: f32 = 60.;
const RESULTS_H: f32 = 452.;
const FOOTER_H: f32 = 42.;
/// Just the search bar: its row plus the 1 px border above and below (`queryH + 2`).
const COLLAPSED_H: f32 = QUERY_H + 2.;
/// Slow sources wait this long after a key before they start, so fast typing starts one search.
const SLOW_WAIT: Duration = Duration::from_millis(80);
/// After opening, losing the activation does not hide the window for this long.
const GRACE: Duration = Duration::from_millis(400);
const ROW_H: f32 = 42.;
/// `Item::provider` of a row made by [`LauncherView::show_fixed`]: Enter copies its `id`.
const FIXED: usize = usize::MAX;
const ICON_FONT: &str = "Segoe Fluent Icons";

pub(super) fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("up", Up, Some(CONTEXT)),
        KeyBinding::new("down", Down, Some(CONTEXT)),
        KeyBinding::new("ctrl-enter", RunAlt, Some(CONTEXT)),
    ]);
}

/// Tinycast's `argb(0xAARRGGBB)`.
fn argb(v: u32) -> Rgba {
    rgba((v << 8) | (v >> 24))
}

/// A row of the list: a group header or a result.
enum Row {
    Header(String),
    Item(Item),
}

pub(super) struct LauncherView {
    providers: Vec<Arc<dyn Provider>>,
    input: Entity<TextInput>,
    rows: Vec<Row>,
    /// What each provider answered last, by provider index. An answer stays until the
    /// provider's next one arrives, so the list does not jump to empty while a slow source
    /// (files) catches up (Tinycast keeps the old list the same way).
    slots: Vec<Vec<Item>>,
    /// The rows are fixed text (`show_fixed`), not the providers' answers.
    fixed: bool,
    selected: usize,
    scroll: ScrollHandle,
    /// Bumped per search; an answer from an older one is dropped.
    generation: u64,
    /// Tells the searches of the last key press to stop.
    cancel: Arc<AtomicBool>,
    scrollbar: crate::scrollbar::ScrollbarDrag,
    /// The AI answer shown in place of the list (`ask.rs`).
    answer: Option<super::ask::Answer>,
    visible: bool,
    opened_at: Instant,
    /// The window height asked for last (logical px).
    applied: f32,
    target: Option<super::winpos::Target>,
    /// The self-test window: it never took the focus, so losing it hides nothing.
    probe: bool,
    /// Result rows laid out in a window of the right height (`counts`).
    drawn: usize,
    /// Frames laid out, and the last viewport width/height seen next to the height asked for.
    renders: usize,
    seen: (f32, f32, f32),
    _subscriptions: Vec<Subscription>,
}

/// Makes the window, hidden, at startup. It is only shown and hidden after that.
pub(super) fn create(
    providers: Vec<Arc<dyn Provider>>,
    cx: &mut App,
) -> Option<gpui::WindowHandle<LauncherView>> {
    let started = Instant::now();
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            point(px(100.), px(100.)),
            size(px(WIDTH), px(COLLAPSED_H)),
        ))),
        titlebar: None,
        focus: false,
        show: false,
        kind: WindowKind::PopUp,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        // The rounded corners show what is behind them.
        window_background: gpui::WindowBackgroundAppearance::Transparent,
        ..Default::default()
    };
    let handle = cx
        .open_window(options, move |window, cx| {
            cx.new(|cx| LauncherView::new(providers, window, cx))
        })
        .inspect_err(|err| log::warn!("launcher: cannot make the window: {err:#}"))
        .ok();
    log::info!("launcher: window made in {:?}", started.elapsed());
    handle
}

impl LauncherView {
    fn new(providers: Vec<Arc<dyn Provider>>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input =
            cx.new(|cx| TextInput::new("Search apps, files, commands, or calculate…", cx));
        let typing = cx.subscribe_in(&input, window, |this, _, event, window, cx| match event {
            InputEvent::Changed => this.refresh(cx),
            InputEvent::Confirm => this.run(window, cx),
            InputEvent::Cancel => this.hide(window, cx),
        });
        // Losing focus hides it, like `p.win.OnBlur(p.hide)`. Not in the first moments: the
        // window may report "inactive" once while the system is still handing it the focus.
        let blur = cx.observe_window_activation(window, |this, window, cx| {
            if this.visible
                && !this.probe
                && !window.is_window_active()
                && this.opened_at.elapsed() > GRACE
            {
                this.hide(window, cx);
            }
        });
        let slots = vec![Vec::new(); providers.len()];
        Self {
            providers,
            input,
            rows: Vec::new(),
            slots,
            fixed: false,
            selected: 0,
            scroll: ScrollHandle::new(),
            generation: 0,
            cancel: Arc::new(AtomicBool::new(false)),
            scrollbar: crate::scrollbar::ScrollbarDrag::default(),
            answer: None,
            visible: false,
            opened_at: Instant::now(),
            applied: COLLAPSED_H,
            target: None,
            probe: false,
            drawn: 0,
            renders: 0,
            seen: (0., 0., 0.),
            _subscriptions: vec![typing, blur],
        }
    }

    pub(super) const fn visible(&self) -> bool {
        self.visible
    }

    /// Shows the window with an empty search box: just the bar (Tinycast's `open`).
    pub(super) fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_as(Mode::Foreground, window, cx);
    }

    /// `open`, or (the self-test) off the screen's edge without taking the focus.
    pub(super) fn open_as(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        // Before the work of opening: Arke with no window runs throttled.
        crate::resident::panel_on_screen(true);
        self.reset(cx);
        self.visible = true;
        self.probe = mode == Mode::Probe;
        self.opened_at = Instant::now();
        self.applied = COLLAPSED_H;
        self.target = super::winpos::target(window);
        // The size first: GPUI's resize and the show below run in this order, later.
        window.resize(size(px(WIDTH), px(COLLAPSED_H)));
        if let Some(target) = self.target {
            target.show(cx, WIDTH, COLLAPSED_H, mode);
        }
        window.focus(&self.input.focus_handle(cx), cx);
        cx.notify();
    }

    /// The self-test types `text` as if at the keyboard.
    pub(super) fn type_query(&mut self, text: &str, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| input.set_text(text.to_owned(), cx));
        self.refresh(cx);
    }

    /// Rows in the list, and how many of them were laid out in a viewport as tall as the
    /// window asks for (0 while the window has not taken its size).
    pub(super) fn diagnostics(&self) -> String {
        format!(
            "renders {}, viewport {}x{} wanted height {}, applied {}",
            self.renders, self.seen.0, self.seen.1, self.seen.2, self.applied
        )
    }

    pub(super) fn counts(&self) -> (usize, usize) {
        (
            self.rows.iter().filter(|r| matches!(r, Row::Item(_))).count(),
            self.drawn,
        )
    }

    /// Hides the window and forgets what it showed (`hide` in `palette.go`).
    pub(super) fn hide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.visible {
            return;
        }
        self.visible = false;
        crate::resident::panel_on_screen(false);
        self.reset(cx);
        // The next opening starts as the bar.
        if let Some(target) = super::winpos::target(window) {
            target.hide(cx);
            window.resize(size(px(WIDTH), px(COLLAPSED_H)));
        }
        self.applied = COLLAPSED_H;
    }

    /// Empty box, no rows, no search running.
    fn reset(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        self.cancel.store(true, Ordering::Relaxed);
        self.answer = None;
        self.fixed = false;
        self.rows.clear();
        self.slots.iter_mut().for_each(Vec::clear);
        self.selected = 0;
        self.input.update(cx, |input, cx| input.set_text("", cx));
    }

    /// The window height for what shows: the bar alone, or the bar, the list and (when a row
    /// is chosen or an answer shows) the footer. The list is a fixed 452 px, it does not grow
    /// and shrink with the rows.
    fn wanted_height(&self) -> f32 {
        if self.answer.is_none() && self.rows.is_empty() {
            return COLLAPSED_H;
        }
        let footer = self.answer.is_some() || self.selected_item().is_some();
        COLLAPSED_H + 1. + RESULTS_H + if footer { FOOTER_H } else { 0. }
    }

    /// Replaces the list with fixed text rows (a command's output, an AI answer): Enter copies
    /// the row. Typing goes back to searching. Tinycast's `showFixed`.
    pub(super) fn show_fixed(&mut self, items: Vec<Item>, cx: &mut Context<Self>) {
        // A search still running would put its answer over these rows.
        self.generation += 1;
        self.cancel.store(true, Ordering::Relaxed);
        self.fixed = true;
        self.rows = items
            .into_iter()
            .map(|mut item| {
                item.provider = FIXED;
                Row::Item(item)
            })
            .collect();
        self.selected = self.first_item().unwrap_or(0);
        self.scroll.set_offset(point(px(0.), px(0.)));
        cx.notify();
    }

    /// Asks every provider on its own background task: each answer is shown the moment it
    /// arrives, so the quick sources (apps, calculator) never wait for the slow ones (files,
    /// content). The searches of the previous key press are told to stop.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        // Typing on leaves the answer (and stops its request).
        self.answer = None;
        self.fixed = false;
        self.generation += 1;
        let generation = self.generation;
        self.cancel.store(true, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = Arc::clone(&cancel);
        let query = self.input.read(cx).text().to_owned();
        if query.trim().is_empty() {
            // Tinycast shows only the bar until something is typed.
            self.slots.iter_mut().for_each(Vec::clear);
            self.rebuild(cx);
            return;
        }
        let typed_at = Instant::now();
        let wanted = super::searchable(&self.providers, &query);
        for (index, provider) in self.providers.iter().cloned().enumerate() {
            if !wanted.contains(&index) {
                self.slots[index].clear();
                continue;
            }
            let (query, cancel) = (query.clone(), Arc::clone(&cancel));
            let executor = cx.background_executor().clone();
            let task = cx.background_executor().spawn(async move {
                if provider.slow() {
                    executor.timer(SLOW_WAIT).await;
                    if cancel.load(Ordering::Relaxed) {
                        return None;
                    }
                }
                let started = Instant::now();
                let mut items = provider.search_cancel(&query, &cancel);
                let took = started.elapsed();
                if took > Duration::from_millis(30) {
                    log::info!("launcher: {} searched in {took:?}", provider.name());
                }
                if cancel.load(Ordering::Relaxed) {
                    return None;
                }
                for item in &mut items {
                    item.provider = index;
                }
                items.sort_by_key(|item| std::cmp::Reverse(item.score));
                Some(items)
            });
            cx.spawn(async move |this, cx| {
                let Some(items) = task.await else {
                    return;
                };
                let _ = this.update(cx, |this, cx| {
                    if this.generation == generation {
                        this.slots[index] = items;
                        this.rebuild(cx);
                        log::debug!(
                            "launcher: {} shown {:?} after the key",
                            this.providers[index].name(),
                            typed_at.elapsed()
                        );
                    }
                });
            })
            .detach();
        }
    }

    /// Lays the providers' answers out as headers and rows, in the providers' order, keeping
    /// the chosen row when it is still there.
    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let chosen = self
            .selected_item()
            .map(|item| (item.provider, item.id.clone(), item.title.clone()));
        let mut rows = Vec::new();
        for (index, items) in self.slots.iter().enumerate() {
            let mut last: Option<String> = None;
            for item in items {
                let group = if item.group.is_empty() {
                    self.providers[index].name().to_owned()
                } else {
                    item.group.clone()
                };
                if last.as_ref() != Some(&group) {
                    rows.push(Row::Header(group.clone()));
                    last = Some(group);
                }
                rows.push(Row::Item(item.clone()));
            }
        }
        self.rows = rows;
        let kept = chosen.and_then(|(provider, id, title)| {
            self.rows.iter().position(|row| {
                matches!(row, Row::Item(i) if i.provider == provider && i.id == id && i.title == title)
            })
        });
        match kept {
            Some(at) => self.selected = at,
            None => {
                self.selected = self.first_item().unwrap_or(0);
                self.scroll.set_offset(point(px(0.), px(0.)));
            }
        }
        cx.notify();
    }

    fn first_item(&self) -> Option<usize> {
        self.rows.iter().position(|row| matches!(row, Row::Item(_)))
    }

    fn selected_item(&self) -> Option<&Item> {
        match self.rows.get(self.selected)? {
            Row::Item(item) => Some(item),
            Row::Header(_) => None,
        }
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let n = self.rows.len();
        if !self.rows.iter().any(|row| matches!(row, Row::Item(_))) {
            return;
        }
        let mut i = self.selected;
        loop {
            i = (i as isize + by).rem_euclid(n as isize) as usize;
            if matches!(self.rows[i], Row::Item(_)) {
                break;
            }
        }
        self.selected = i;
        // Reaching a group's first row brings its header into view too.
        let shown = if i > 0 && matches!(self.rows[i - 1], Row::Header(_)) {
            i - 1
        } else {
            i
        };
        self.scroll.scroll_to_item(shown);
        cx.notify();
    }

    /// Enter: runs the selected row through its provider.
    fn run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.run_with(false, window, cx);
    }

    /// Ctrl+Enter: the row's second action, when it has one.
    fn run_alt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.run_with(true, window, cx);
    }

    /// Shows `answer` (a quick action's result) in place of the list.
    pub(super) fn show_answer(&mut self, mut answer: super::ask::Answer, cx: &mut Context<Self>) {
        match answer.events.take() {
            Some(events) => self.listen(answer, events, cx),
            None => {
                self.answer = Some(answer);
                cx.notify();
            }
        }
    }

    /// Shows `answer` and feeds it the events of its request as they arrive.
    fn listen(
        &mut self,
        answer: super::ask::Answer,
        events: flume::Receiver<crate::launcher::ai::AiEvent>,
        cx: &mut Context<Self>,
    ) {
        let id = answer.id;
        self.answer = Some(answer);
        cx.spawn(async move |this, cx| {
            while let Ok(event) = events.recv_async().await {
                let alive = this.update(cx, |this, cx| {
                    if let Some(answer) = this.answer.as_mut().filter(|a| a.id == id) {
                        if answer.apply(event) {
                            cx.notify();
                        }
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    fn run_with(&mut self, alt: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(answer) = &self.answer {
            // Enter in the answer copies it (or pastes it over the selection) and closes.
            if answer.enter(alt, cx) {
                self.hide(window, cx);
            }
            return;
        }
        let Some(item) = self.selected_item().cloned() else {
            return;
        };
        if item.provider == FIXED {
            if !alt {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(item.id));
                self.hide(window, cx);
            }
            return;
        }
        let Some(provider) = self.providers.get(item.provider).cloned() else {
            return;
        };
        if alt && item.alt_action.is_empty() {
            return;
        }
        let outcome = if alt {
            provider.run_alt(&item, cx)
        } else {
            provider.run(&item, cx)
        };
        match outcome {
            Outcome::Close => self.hide(window, cx),
            Outcome::KeepOpen => {}
            Outcome::Quick(index) => {
                let target = super::previous_window(cx);
                if super::native::is_terminal(target) {
                    self.answer = Some(super::ask::Answer::notice(
                        "Quick action".to_owned(),
                        super::quick::TERMINAL_NOTE.to_owned(),
                    ));
                    cx.notify();
                } else {
                    self.hide(window, cx);
                    super::quick::run(index, target, cx);
                }
            }
            Outcome::Ask(question) => {
                let (answer, events) = super::ask::Answer::start(&question);
                self.listen(answer, events, cx);
            }
            Outcome::Notice(title, text) => {
                self.answer = Some(super::ask::Answer::notice(title, text));
                cx.notify();
            }
            Outcome::Fill(text) => {
                self.input.update(cx, |input, cx| input.set_text(text, cx));
                self.refresh(cx);
            }
        }
    }

    fn render_row(&self, ix: usize, row: &Row, cx: &mut Context<Self>) -> gpui::AnyElement {
        match row {
            Row::Header(title) => div()
                .id(("launcher-row", ix))
                .mt(px(10.))
                .mb(px(3.))
                .ml(px(2.))
                .text_size(px(12.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(argb(0x8CFFFFFF))
                .child(title.clone())
                .into_any_element(),
            Row::Item(item) => {
                let on = ix == self.selected;
                div()
                    .id(("launcher-row", ix))
                    .h(px(ROW_H))
                    .px(px(10.))
                    .my(px(1.))
                    .rounded(px(8.))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .when(on, |d| d.bg(argb(0x2EFFFFFF)))
                    .when(!on, |d| d.hover(|s| s.bg(argb(0x14FFFFFF))))
                    .child(
                        div()
                            .w(px(40.))
                            .h(px(ROW_H))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon_view(&item.icon)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .mx(px(6.))
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(
                                div()
                                    .flex_shrink(1.)
                                    .min_w_0()
                                    .max_w(px(440.))
                                    .truncate()
                                    .text_size(px(14.5))
                                    .child(item.title.clone()),
                            )
                            .when(!item.keys.is_empty(), |d| {
                                d.child(
                                    div()
                                        .flex()
                                        .gap(px(3.))
                                        .children(item.keys.iter().map(|k| Keycap::new(k.clone()))),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex_none()
                            .max_w(px(260.))
                            .truncate()
                            .text_size(px(12.))
                            .text_color(argb(0x80FFFFFF))
                            .child(item.subtitle.clone()),
                    )
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.selected = ix;
                        this.run(window, cx);
                    }))
                    .into_any_element()
            }
        }
    }

    fn render_footer(&self, item: Option<&Item>) -> impl IntoElement {
        let action = match item {
            Some(item) if !item.action.is_empty() => item.action.clone(),
            _ => "Run".to_owned(),
        };
        let alt = item.map(|item| item.alt_action.clone()).unwrap_or_default();
        div()
            .h(px(FOOTER_H))
            .flex_none()
            .px(px(18.))
            .flex()
            .items_center()
            .gap(px(6.))
            .bg(argb(0x0AFFFFFF))
            .border_t_1()
            .border_color(argb(0x1AFFFFFF))
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(argb(0x66FFFFFF))
                    .child("Arke"),
            )
            .child(div().flex_1())
            .when(item.is_some(), |d| {
                d.child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(action),
                )
                .child(Keycap::new("Enter"))
                .when(!alt.is_empty(), |d| {
                    d.child(div().w(px(1.)).h(px(16.)).mx(px(8.)).bg(argb(0x26FFFFFF)))
                        .child(
                            div()
                                .text_size(px(12.5))
                                .text_color(argb(0xB3FFFFFF))
                                .child(alt),
                        )
                        .child(Keycap::new("Ctrl"))
                        .child(Keycap::new("Enter"))
                })
            })
    }
}

fn icon_view(icon: &Icon) -> gpui::AnyElement {
    match icon {
        Icon::None => div().into_any_element(),
        Icon::Glyph(text) => div()
            .font_family(ICON_FONT)
            .text_size(px(18.))
            .text_color(argb(0xD0FFFFFF))
            .child(text.clone())
            .into_any_element(),
        Icon::Emoji(text) => div()
            .font_family("Segoe UI Emoji")
            .text_size(px(18.))
            .child(text.clone())
            .into_any_element(),
        Icon::File(path) => img(crate::path_image::source(path.clone(), px(32.)))
            .size(px(32.))
            .into_any_element(),
    }
}

impl Focusable for LauncherView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.focus_handle(cx)
    }
}

impl Render for LauncherView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let height = self.wanted_height();
        if self.visible && (height - self.applied).abs() > f32::EPSILON {
            self.applied = height;
            window.resize(size(px(WIDTH), px(height)));
        }
        // Drawn means the window really has the height asked for: when the system's resize was
        // dropped the list lies outside the viewport and nothing of it shows.
        self.renders += 1;
        self.seen = (
            f32::from(window.viewport_size().width),
            f32::from(window.viewport_size().height),
            height,
        );
        self.drawn = if height > COLLAPSED_H && window.viewport_size().height >= px(height - 1.) {
            self.rows.iter().filter(|r| matches!(r, Row::Item(_))).count()
        } else {
            0
        };
        let expanded = height > COLLAPSED_H;
        let has_footer = expanded && (self.answer.is_some() || self.selected_item().is_some());
        let rows: Vec<_> = self
            .rows
            .iter()
            .enumerate()
            .map(|(ix, row)| self.render_row(ix, row, cx))
            .collect();
        let footer = self.render_footer(self.selected_item());
        let results = match &self.answer {
            Some(answer) => div().size_full().child(answer.render()).into_any_element(),
            None => div()
                .id("launcher-results")
                .size_full()
                .px(px(8.))
                .pt(px(4.))
                .pb(px(8.))
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .children(rows)
                .into_any_element(),
        };
        let in_answer = self.answer.is_some();
        let answer_hint = self.answer.as_ref().map(|a| a.hint());
        div()
            .id("launcher")
            .key_context(CONTEXT)
            .on_action(cx.listener(|this, _: &Up, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(|this, _: &Down, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &RunAlt, window, cx| this.run_alt(window, cx)))
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(px(8.))
            .bg(argb(0xF01B1B1F))
            .border_1()
            .border_color(argb(0x2EFFFFFF))
            .ui_font()
            .text_color(gpui::white())
            .child(
                div()
                    .h(px(QUERY_H))
                    .flex_none()
                    .pl(px(22.))
                    .pr(px(20.))
                    .gap(px(12.))
                    .flex()
                    .items_center()
                    .text_size(px(20.))
                    // The magnifier of Tinycast's bar (Segoe Fluent Icons "Search").
                    .child(
                        div()
                            .flex_none()
                            .font_family(ICON_FONT)
                            .text_size(px(18.))
                            .text_color(argb(0x99FFFFFF))
                            .child("\u{E721}"),
                    )
                    .child(div().flex_1().min_w_0().child(self.input.clone())),
            )
            .when(expanded, |d| {
                d.child(div().h(px(1.)).flex_none().bg(argb(0x1FFFFFFF)))
                    .child(
                        div()
                            .relative()
                            .h(px(RESULTS_H))
                            .flex_none()
                            .child(results)
                            .when(!in_answer, |d| {
                                d.child(crate::scrollbar::scrollbar(
                                    self.scroll.clone(),
                                    std::rc::Rc::clone(&self.scrollbar),
                                ))
                            }),
                    )
            })
            .when(has_footer, |d| d.child(match answer_hint {
                Some(hint) => div()
                    .h(px(FOOTER_H))
                    .flex_none()
                    .px(px(18.))
                    .flex()
                    .items_center()
                    .bg(argb(0x0AFFFFFF))
                    .border_t_1()
                    .border_color(argb(0x1AFFFFFF))
                    .text_size(px(12.5))
                    .text_color(argb(0xB3FFFFFF))
                    .child(hint)
                    .into_any_element(),
                None => footer.into_any_element(),
            }))
    }
}

