//! The palette window: search box, list, footer. Sizes and colours are Tinycast's
//! (`palette.go`): 720 wide, 60 for the box, 452 for the list, 42 for the footer.
//! Ported from Tinycast (owner's own project).

use std::sync::Arc;

use gpui::{
    App, Bounds, ClickEvent, Context, Entity, FocusHandle, Focusable, KeyBinding, Render, Rgba, ScrollHandle, Subscription, Window, WindowBounds, WindowKind, WindowOptions,
    actions, div, img, point, prelude::*, px, rgba, size,
};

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
    selected: usize,
    scroll: ScrollHandle,
    /// Bumped per search; an answer from an older one is dropped.
    generation: u64,
    scrollbar: crate::scrollbar::ScrollbarDrag,
    /// The AI answer shown in place of the list (`ask.rs`).
    answer: Option<super::ask::Answer>,
    _subscriptions: Vec<Subscription>,
}

/// Opens the window in the top fifth of the screen, centred, on top of everything.
pub(super) fn open(
    providers: Vec<Arc<dyn Provider>>,
    cx: &mut App,
) -> Option<gpui::WindowHandle<LauncherView>> {
    let area = cx.primary_display()?.bounds();
    let width = px(WIDTH);
    // Fixed, like Tinycast's: the window does not grow and shrink with the rows (Raycast).
    let height = px(QUERY_H + 2. + 1. + RESULTS_H + FOOTER_H);
    let origin = point(
        area.origin.x + (area.size.width - width) / 2.,
        area.origin.y + area.size.height / 5.,
    );
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            origin,
            size(width, height),
        ))),
        titlebar: None,
        focus: true,
        show: true,
        kind: WindowKind::PopUp,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        window_background: gpui::WindowBackgroundAppearance::Opaque,
        ..Default::default()
    };
    cx.open_window(options, move |window, cx| {
        cx.new(|cx| LauncherView::new(providers, window, cx))
    })
    .inspect_err(|err| log::warn!("launcher: cannot open the window: {err:#}"))
    .ok()
}

impl LauncherView {
    fn new(providers: Vec<Arc<dyn Provider>>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input =
            cx.new(|cx| TextInput::new("Tìm ứng dụng, file, lệnh, phép tính…", cx));
        let typing = cx.subscribe_in(&input, window, |this, _, event, window, cx| match event {
            InputEvent::Changed => this.refresh(cx),
            InputEvent::Confirm => this.run(window, cx),
            InputEvent::Cancel => {
                super::close(cx);
            }
        });
        // Losing focus hides it, like `p.win.OnBlur(p.hide)`.
        let blur = cx.observe_window_activation(window, |_, window, cx| {
            if !window.is_window_active() {
                super::forget(cx);
                window.remove_window();
            }
        });
        window.focus(&input.focus_handle(cx), cx);
        let mut this = Self {
            providers,
            input,
            rows: Vec::new(),
            selected: 0,
            scroll: ScrollHandle::new(),
            generation: 0,
            scrollbar: crate::scrollbar::ScrollbarDrag::default(),
            answer: None,
            _subscriptions: vec![typing, blur],
        };
        this.refresh(cx);
        this
    }

    /// Replaces the list with fixed text rows (a command's output, an AI answer): Enter copies
    /// the row. Typing goes back to searching. Tinycast's `showFixed`.
    pub(super) fn show_fixed(&mut self, items: Vec<Item>, cx: &mut Context<Self>) {
        // A search still running would put its answer over these rows.
        self.generation += 1;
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

    /// Asks every provider on a background thread; the newest answer wins.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        // Typing on leaves the answer (and stops its request).
        self.answer = None;
        self.generation += 1;
        let generation = self.generation;
        let query = self.input.read(cx).text().to_owned();
        let providers = self.providers.clone();
        let wanted = super::searchable(&providers, &query);
        let task = cx.background_executor().spawn(async move {
            providers
                .iter()
                .enumerate()
                .filter(|(index, _)| wanted.contains(index))
                .map(|(index, provider)| {
                    let mut items = provider.search(&query);
                    for item in &mut items {
                        item.provider = index;
                    }
                    items.sort_by_key(|item| std::cmp::Reverse(item.score));
                    (provider.name(), items)
                })
                .collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let groups = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.generation == generation {
                    this.show(groups, cx);
                }
            });
        })
        .detach();
    }

    /// Lays the answers out as headers and rows, in the providers' order.
    fn show(&mut self, groups: Vec<(&'static str, Vec<Item>)>, cx: &mut Context<Self>) {
        let mut rows = Vec::new();
        for (name, items) in groups {
            let mut last: Option<String> = None;
            for item in items {
                let group = if item.group.is_empty() {
                    name.to_owned()
                } else {
                    item.group.clone()
                };
                if last.as_ref() != Some(&group) {
                    rows.push(Row::Header(group.clone()));
                    last = Some(group);
                }
                rows.push(Row::Item(item));
            }
        }
        self.rows = rows;
        self.selected = self.first_item().unwrap_or(0);
        self.scroll.set_offset(point(px(0.), px(0.)));
        cx.notify();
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

    fn run_with(&mut self, alt: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(answer) = &self.answer {
            // Enter in the answer copies it (or pastes it over the selection) and closes.
            if answer.enter(alt, cx) {
                super::forget(cx);
                window.remove_window();
            }
            return;
        }
        let Some(item) = self.selected_item().cloned() else {
            return;
        };
        if item.provider == FIXED {
            if !alt {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(item.id));
                super::forget(cx);
                window.remove_window();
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
            Outcome::Close => {
                super::forget(cx);
                window.remove_window();
            }
            Outcome::KeepOpen => {}
            Outcome::Quick(index) => {
                let target = super::previous_window(cx);
                if super::native::is_terminal(target) {
                    self.answer = Some(super::ask::Answer::notice(
                        "Thao tác nhanh".to_owned(),
                        super::quick::TERMINAL_NOTE.to_owned(),
                    ));
                    cx.notify();
                } else {
                    super::forget(cx);
                    window.remove_window();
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
            _ => "Chạy".to_owned(),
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
        Icon::File(path) => img(path.clone()).size(px(32.)).into_any_element(),
    }
}

impl Focusable for LauncherView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.focus_handle(cx)
    }
}

impl Render for LauncherView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
                    .px(px(22.))
                    .flex()
                    .items_center()
                    .text_size(px(20.))
                    .child(div().flex_1().min_w_0().child(self.input.clone())),
            )
            .child(div().h(px(1.)).flex_none().bg(argb(0x1FFFFFFF)))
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
            .child(match answer_hint {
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
            })
    }
}

