//! ported from GestureSign Go (owner's own project): `view.go`.
//! Settings › Gestures: one stateful view with three tabs, Actions / Gestures / Options.
//!

use std::cell::Cell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, ClickEvent, Context, Entity, FocusHandle, Focusable as _, Hsla, KeyBinding,
    PathBuilder, Pixels, Render, SharedString, Subscription, Window, actions, canvas, deferred,
    div, point, prelude::*, px, svg,
};

use super::app;
use super::apps;
use super::edit::{ActionEditor, EditEvent, EditInit};
use super::import;
use crate::launcher::apps::AppChoice;
use super::commands::{COMMAND_KINDS, kind_of};
use super::model::{Action, AppRule, Command, Config, Gesture};
use crate::assets::Icon;
use crate::components::{
    Button, ButtonVariant, Dropdown, DropdownOption, IconButton, IconButtonSize, Segmented,
    Switch, field, segment,
};
use crate::text_input::{InputEvent, TextInput};
use crate::theme;

// ---------------------------------------------------------------------------------------------
// Small pieces shared by the page and the command editor.
// ---------------------------------------------------------------------------------------------

type Pick = Rc<dyn Fn(usize, &mut Window, &mut App)>;
type Toggle = Rc<dyn Fn(&mut Window, &mut App)>;

/// A drop-down: a button showing the chosen option, and under it, while `open`, the list.
fn select(
    id: &str,
    labels: &[String],
    selected: usize,
    open: bool,
    toggle: Toggle,
    close: Toggle,
    pick: Pick,
) -> AnyElement {
    let label = labels.get(selected).cloned().unwrap_or_default();
    let button = div()
        .id(SharedString::from(format!("{id}-button")))
        .h(theme::h_ctl())
        .min_w(theme::scaled_px(150.))
        .pl(theme::s_12())
        .pr(theme::s_8())
        .flex()
        .items_center()
        .justify_between()
        .gap(theme::s_12())
        .rounded(theme::r_8())
        .border_1()
        .border_color(theme::line_strong())
        .cursor_pointer()
        .when(open, |d| d.bg(theme::wash_strong()))
        .when(!open, |d| {
            d.bg(theme::wash()).hover(|s| s.bg(theme::wash_strong()))
        })
        .on_click(move |_, window, cx| toggle(window, cx))
        .child(div().min_w_0().truncate().child(label))
        .child(
            svg()
                .path(Icon::ChevronRight.path())
                .flex_none()
                .size(theme::icon_sm())
                .text_color(theme::text_subtle())
                .with_transformation(gpui::Transformation::rotate(gpui::radians(
                    std::f32::consts::FRAC_PI_2,
                ))),
        );
    let list = open.then(|| {
        let count = labels.len();
        let options = labels.iter().enumerate().map(|(ix, label)| {
            let pick = Rc::clone(&pick);
            DropdownOption::new(SharedString::from(format!("{id}-{ix}")), label.clone())
                .selected(ix == selected)
                .position(ix, count)
                .on_click(move |_, window, cx| pick(ix, window, cx))
        });
        deferred(
            div().absolute().top(theme::h_ctl() + theme::s_4()).left_0().child(
                Dropdown::new(SharedString::from(format!("{id}-list")), count)
                    .scrolls(true)
                    .max_h(theme::scaled_px(320.))
                    .min_w(theme::scaled_px(220.))
                    .children(options)
                    .into_div()
                    .on_mouse_down_out(move |_, window, cx| close(window, cx)),
            ),
        )
        .with_priority(10)
    });
    div().relative().child(button).children(list).into_any_element()
}

/// The strokes of a normalized gesture, drawn in a square tile; a dot marks where it starts and
/// an arrowhead where it ends.
pub(crate) fn shape_tile(points: &[[f32; 2]], size: f32, active: bool) -> AnyElement {
    let pts = points.to_vec();
    let width = (size / 22.).max(1.6);
    div()
        .size(theme::scaled_px(size))
        .flex_none()
        .rounded(theme::scaled_px((size / 4.).min(8.)))
        .border_1()
        .border_color(if active {
            theme::signal()
        } else {
            theme::line()
        })
        .bg(theme::surface())
        .child(
            canvas(
                |_, _, _| (),
                move |bounds: Bounds<Pixels>, (), window, _| {
                    paint_shape(window, bounds, &pts, width);
                },
            )
            .size_full(),
        )
        .into_any_element()
}

/// A stroke that goes out and comes straight back (Up then down) would draw over itself and
/// look like a plain Up. The way back is moved sideways by `gap` (of the tile) so it reads as a
/// hairpin.
fn hairpin(pts: &[[f32; 2]], gap: f32) -> Vec<[f32; 2]> {
    let (first, last) = (pts[0], pts[pts.len() - 1]);
    let dist = |p: [f32; 2]| (p[0] - first[0]).hypot(p[1] - first[1]);
    let Some((k, far)) = pts
        .iter()
        .map(|p| dist(*p))
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(&b.1))
    else {
        return pts.to_vec();
    };
    let length: f32 = pts
        .windows(2)
        .map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]))
        .sum();
    let back = (last[0] - first[0]).hypot(last[1] - first[1]);
    if far <= 0. || k == 0 || k + 1 >= pts.len() || back > far * 0.5 || length < far * 1.7 || length > far * 2.4 {
        return pts.to_vec();
    }
    let (dx, dy) = ((pts[k][0] - first[0]) / far, (pts[k][1] - first[1]) / far);
    let side = [-dy * gap, dx * gap];
    let mut out = pts[..=k].to_vec();
    out.push([pts[k][0] + side[0], pts[k][1] + side[1]]);
    out.extend(pts[k + 1..].iter().map(|p| [p[0] + side[0], p[1] + side[1]]));
    out
}

fn paint_shape(window: &mut Window, bounds: Bounds<Pixels>, pts: &[[f32; 2]], w: f32) {
    if pts.len() < 2 {
        return;
    }
    let (ox, oy) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
    let (bw, bh) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    let scale = bw * 0.62;
    let pts = &hairpin(pts, 0.14);
    let line: Vec<[f32; 2]> = pts
        .iter()
        .map(|q| [ox + bw / 2. + q[0] * scale, oy + bh / 2. + q[1] * scale])
        .collect();
    let at = |p: [f32; 2]| point(px(p[0]), px(p[1]));
    let ink: Hsla = theme::signal().into();
    let mut stroke = PathBuilder::stroke(px(w));
    let polyline: Vec<_> = line.iter().map(|p| at(*p)).collect();
    stroke.add_polygon(&polyline, false);
    if let Ok(path) = stroke.build() {
        window.paint_path(path, ink);
    }
    // The start: a filled dot.
    let dot: Hsla = theme::text().into();
    let r = w * 1.3;
    let ring: Vec<_> = (0..12)
        .map(|i| {
            let a = i as f32 / 12. * std::f32::consts::TAU;
            at([line[0][0] + r * a.cos(), line[0][1] + r * a.sin()])
        })
        .collect();
    let mut fill = PathBuilder::fill();
    fill.add_polygon(&ring, true);
    if let Ok(path) = fill.build() {
        window.paint_path(path, dot);
    }
    // The end: an arrowhead along the last few points.
    let end = line[line.len() - 1];
    let from = line[line.len().saturating_sub(4)];
    let (dx, dy) = (end[0] - from[0], end[1] - from[1]);
    let len = dx.hypot(dy);
    if len > 0. {
        let (dx, dy) = (dx / len * w * 3., dy / len * w * 3.);
        let head = [
            at([end[0] - dx - dy, end[1] - dy + dx]),
            at(end),
            at([end[0] - dx + dy, end[1] - dy - dx]),
        ];
        let mut arrow = PathBuilder::stroke(px(w));
        arrow.add_polygon(&head, false);
        if let Ok(path) = arrow.build() {
            window.paint_path(path, ink);
        }
    }
}

/// One line saying what the commands do: "Keyboard shortcut ctrl+w  →  Run / open notepad".
fn summary(cmds: &[Command]) -> String {
    let parts: Vec<String> = cmds
        .iter()
        .map(|c| {
            if let Some(app) = apps::app_of(c) {
                return format!("Open {}", app.title);
            }
            let kind = kind_of(&c.kind);
            let arg = kind
                .options
                .iter()
                .find(|o| o.id == c.arg)
                .map_or(c.arg.as_str(), |o| o.label);
            format!("{} {}", kind.label, arg).trim().to_owned()
        })
        .collect();
    if parts.is_empty() {
        "No commands yet".to_owned()
    } else {
        parts.join("  →  ")
    }
}

/// The app the first "open app" command of an action opens, for its icon in the list.
fn summary_app(cmds: &[Command]) -> Option<AppChoice> {
    cmds.iter().find_map(apps::app_of)
}

// ---------------------------------------------------------------------------------------------
// The command editor: one command, a kind and what it needs.
// ---------------------------------------------------------------------------------------------

/// One command of an action: a kind drop-down and, by the kind, a text box, a drop-down of
/// options or, for "Open app", the app picked from the installed ones. The action editor holds
/// one per command.
pub(crate) struct CommandEditor {
    cmd: Command,
    /// "Open app": the command is a `run` (shortcut or program path) or `storeapp` (AppID) that
    /// the app picker made.
    open_app: bool,
    kind_open: bool,
    option_open: bool,
    chooser_open: bool,
    /// When a press outside shut a list: the press on its own button comes right after and must
    /// not open it again.
    kind_shut: Option<std::time::Instant>,
    option_shut: Option<std::time::Instant>,
    chooser_shut: Option<std::time::Instant>,
    focus: FocusHandle,
    arg: Entity<TextInput>,
    search: Entity<TextInput>,
    results: Vec<AppChoice>,
    /// Where the app button was drawn last, to see how much room the list has.
    button_bounds: Rc<Cell<Bounds<Pixels>>>,
    _subs: [Subscription; 2],
}

actions!(gesture_command, [CloseLists]);

/// The key context while a list is open, so Esc closes it before the dialog around it.
const OPEN_CONTEXT: &str = "GestureCommandOpen";

fn just_shut(at: Option<std::time::Instant>) -> bool {
    at.is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(300))
}

/// Whether a command is one the app picker makes (so the editor starts in "Open app").
fn is_app_command(cmd: &Command) -> bool {
    cmd.kind == "storeapp"
        || (cmd.kind == "run" && {
            let arg = cmd.arg.trim().trim_matches('"').to_ascii_lowercase();
            arg.ends_with(".lnk") || (arg.ends_with(".exe") && (arg.contains('\\') || arg.contains('/')))
        })
}

/// An app's icon (a placeholder until the Launcher's scan has made it) and name, in a row.
fn app_face(app: Option<&AppChoice>, size: f32) -> AnyElement {
    let icon = match app.and_then(|a| a.icon.clone()) {
        Some(path) => gpui::img(crate::path_image::source(path, theme::scaled_px(size)))
            .size(theme::scaled_px(size)).flex_none().into_any_element(),
        None => svg()
            .path(Icon::Window.path())
            .flex_none()
            .size(theme::scaled_px(size))
            .text_color(theme::text_subtle())
            .into_any_element(),
    };
    icon
}

impl CommandEditor {
    /// A new command: "Open app", with nothing chosen yet.
    pub(crate) fn blank(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut editor = Self::new(Command::new("run", ""), window, cx);
        editor.open_app = true;
        editor
    }

    /// What keeps this command from ever working, said for the dialog's hint.
    pub(crate) fn problem(&self) -> Option<String> {
        if self.open_app {
            return self
                .cmd
                .arg
                .trim()
                .is_empty()
                .then(|| "Open app: choose the app to open".to_owned());
        }
        super::commands::command_problem(&self.cmd)
    }

    pub(crate) fn new(cmd: Command, window: &mut Window, cx: &mut Context<Self>) -> Self {
        static BOUND: std::sync::Once = std::sync::Once::new();
        BOUND.call_once(|| {
            cx.bind_keys([KeyBinding::new("escape", CloseLists, Some(OPEN_CONTEXT))]);
        });
        let kind = kind_of(&cmd.kind);
        let arg = cx.new(|cx| {
            let mut input = TextInput::new(kind.hint, cx).key_stop();
            input.set_text(cmd.arg.clone(), cx);
            input
        });
        let search = cx.new(|cx| TextInput::new("Search apps", cx).key_stop());
        let subs = [
            cx.subscribe_in(&arg, window, |this, input, event, _, cx| {
                if matches!(event, InputEvent::Changed) {
                    this.cmd.arg = input.read(cx).text().to_owned();
                    cx.notify();
                }
            }),
            cx.subscribe_in(&search, window, |this, _, event, _, cx| match event {
                InputEvent::Changed => this.refresh_results(cx),
                InputEvent::Confirm => {
                    if !this.results.is_empty() {
                        this.choose_app(0, cx);
                    }
                }
                InputEvent::Cancel => {
                    this.chooser_open = false;
                    cx.notify();
                }
            }),
        ];
        Self {
            open_app: is_app_command(&cmd),
            cmd,
            kind_open: false,
            option_open: false,
            chooser_open: false,
            kind_shut: None,
            option_shut: None,
            chooser_shut: None,
            focus: cx.focus_handle(),
            arg,
            search,
            results: Vec::new(),
            button_bounds: Rc::default(),
            _subs: subs,
        }
    }

    /// The command as edited.
    pub(crate) fn command(&self, _cx: &App) -> Command {
        self.cmd.clone()
    }

    fn set_kind(&mut self, id: &str, cx: &mut Context<Self>) {
        let kind = kind_of(id);
        self.cmd.kind = kind.id.to_owned();
        self.cmd.arg = kind.options.first().map(|o| o.id.to_owned()).unwrap_or_default();
        let text = self.cmd.arg.clone();
        self.arg.update(cx, |input, cx| {
            input.set_text(text, cx);
            input.set_placeholder(kind.hint, cx);
        });
    }

    /// "Open app" was picked in the kind list: the command stays empty until an app is chosen.
    fn enter_open_app(&mut self, cx: &mut Context<Self>) {
        if self.open_app {
            return;
        }
        self.open_app = true;
        self.cmd = Command::new("run", "");
        self.arg.update(cx, |input, cx| input.set_text("", cx));
    }

    fn refresh_results(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).text().to_owned();
        let mut found = apps::choices(&query);
        found.truncate(150);
        self.results = found;
        cx.notify();
    }

    fn open_chooser(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        apps::warm();
        self.chooser_open = true;
        self.kind_open = false;
        self.option_open = false;
        self.search.update(cx, |input, cx| input.set_text("", cx));
        self.refresh_results(cx);
        window.focus(&self.search.focus_handle(cx), cx);
        // The Launcher's scan may still be running: look again while the list is open.
        cx.spawn(async move |this, cx| {
            for _ in 0..60 {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(500))
                    .await;
                let open = this
                    .update(cx, |this, cx| {
                        if this.chooser_open {
                            this.refresh_results(cx);
                        }
                        this.chooser_open
                    })
                    .unwrap_or(false);
                if !open {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    fn choose_app(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(app) = self.results.get(ix).cloned() else {
            return;
        };
        self.cmd = apps::command_for(&app);
        let text = self.cmd.arg.clone();
        self.arg.update(cx, |input, cx| input.set_text(text, cx));
        self.chooser_open = false;
        cx.notify();
    }

    /// For the pictures of `--gesture-shots`: "Open app" with its picker open.
    pub(crate) fn preview_chooser(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.enter_open_app(cx);
        self.open_chooser(window, cx);
    }

    /// "Browse…": the system's file picker, for a program or shortcut to run.
    fn browse(&mut self, window: &Window, cx: &mut Context<Self>) {
        let owner = crate::shell::window_ref(window);
        let task = cx.background_executor().spawn(async move { browse_job(owner) });
        // The icon of a program is made in the background: look again a few times.
        cx.spawn(async move |this, cx| {
            for _ in 0..8 {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(700))
                    .await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            if let Ok(Some(path)) = task.await {
                let _ = this.update(cx, |this, cx| {
                    let text = format!("\"{}\"", path.display());
                    this.cmd.arg.clone_from(&text);
                    this.arg.update(cx, |input, cx| input.set_text(text, cx));
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// The button that shows the chosen app (icon and name), or asks for one, and the list it opens.
    fn app_picker(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let app = apps::app_of(&self.cmd);
        let open = self.chooser_open;
        let face = app_face(app.as_ref(), 18.);
        let label = app.as_ref().map_or("Choose app…".to_owned(), |a| a.title.clone());
        let chosen = app.is_some();
        let seen = Rc::clone(&self.button_bounds);
        let button = div()
            .id("cmd-app-button")
            .relative()
            .h(theme::h_ctl())
            .px(theme::s_12())
            .flex()
            .items_center()
            .gap(theme::s_8())
            .rounded(theme::r_8())
            .border_1()
            .border_color(theme::line_strong())
            .cursor_pointer()
            .when(open, |d| d.bg(theme::wash_strong()))
            .when(!open, |d| d.bg(theme::wash()).hover(|s| s.bg(theme::wash_strong())))
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                if just_shut(this.chooser_shut) {
                    return;
                }
                if this.chooser_open {
                    this.chooser_open = false;
                    cx.notify();
                } else {
                    this.open_chooser(window, cx);
                }
            }))
            .child(
                canvas(|_, _, _| (), move |bounds: Bounds<Pixels>, (), _, _| seen.set(bounds))
                    .absolute()
                    .size_full(),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(theme::fs_12())
                    .text_color(theme::text_subtle())
                    .child("App to open"),
            )
            .when(chosen, |d| d.child(face))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .when(!chosen, |d| d.text_color(theme::text_muted()))
                    .child(SharedString::from(label)),
            );
        let list = open.then(|| {
            let rows: Vec<AnyElement> = self
                .results
                .iter()
                .enumerate()
                .map(|(ix, a)| {
                    div()
                        .id(("cmd-app", ix))
                        .flex_none()
                        .h(theme::h_ctl_md())
                        .mx(theme::menu_inset())
                        .px(theme::s_8())
                        .flex()
                        .items_center()
                        .gap(theme::s_8())
                        .rounded(theme::r_8())
                        .cursor_pointer()
                        .hover(|s| s.bg(theme::wash()))
                        .active(|s| s.bg(theme::wash_strong()))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.choose_app(ix, cx);
                        }))
                        .child(app_face(Some(a), 20.))
                        .child(div().min_w_0().truncate().child(SharedString::from(a.title.clone())))
                        .into_any_element()
                })
                .collect();
            let empty = rows.is_empty();
            let view = cx.entity();
            // Room above and below the button, in the window: the list opens where there is
            // more when the lower side can't hold six rows, and is only as tall as that room
            // (but never under six rows, then it scrolls).
            let at = self.button_bounds.get();
            let (top, bottom) = (f32::from(at.origin.y), f32::from(at.origin.y + at.size.height));
            let margin = f32::from(theme::s_12());
            let gap = f32::from(theme::s_4());
            let row = f32::from(theme::h_ctl_md());
            let chrome = f32::from(theme::h_ctl()) + f32::from(theme::s_8()) + 2. * f32::from(theme::menu_inset());
            let window_h = f32::from(window.viewport_size().height);
            let below = window_h - bottom - gap - margin;
            let above = top - gap - margin;
            let need = chrome + 6. * row;
            let known = at.size.height > px(0.);
            let flip = known && below < need && above > below;
            let room = if !known { f32::MAX } else if flip { above } else { below };
            let list_max = (room - chrome).max(6. * row).min(f32::from(theme::scaled_px(280.)));
            deferred(
                div()
                    .absolute()
                    .left_0()
                    .when(flip, |d| d.bottom(theme::h_ctl() + theme::s_4()))
                    .when(!flip, |d| d.top(theme::h_ctl() + theme::s_4()))
                    .child(
                    Dropdown::new("cmd-app-list", self.results.len())
                        .w(theme::scaled_px(380.))
                        .into_div()
                        .on_mouse_down_out(move |_, _, cx| {
                            view.update(cx, |this, cx| {
                                if this.chooser_open {
                                    this.chooser_open = false;
                                    this.chooser_shut = Some(std::time::Instant::now());
                                    cx.notify();
                                }
                            });
                        })
                        .child(
                            div()
                                .px(theme::s_8())
                                .pb(theme::s_8())
                                .child(field(&self.search, window, cx)),
                        )
                        .child(
                            div()
                                .id("cmd-app-scroll")
                                .max_h(px(list_max))
                                .overflow_y_scroll()
                                .flex()
                                .flex_col()
                                .children(rows)
                                .when(empty, |d| {
                                    d.child(
                                        div()
                                            .px(theme::s_16())
                                            .py(theme::s_8())
                                            .text_size(theme::fs_12())
                                            .text_color(theme::text_subtle())
                                            .child("No app found"),
                                    )
                                }),
                        ),
                ),
            )
            .with_priority(10)
        });
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(theme::s_8())
            .child(div().relative().flex_1().min_w_0().child(button).children(list))
            .child(Button::new("cmd-app-browse", "Browse…").on_click(cx.listener(
                |this, _: &ClickEvent, window, cx| this.browse_app(window, cx),
            )))
            .into_any_element()
    }

    /// "Browse…" next to "Choose app…": a program or shortcut from the system's box, kept as
    /// its full path.
    fn browse_app(&mut self, window: &Window, cx: &mut Context<Self>) {
        let owner = crate::shell::window_ref(window);
        let task = cx.background_executor().spawn(async move {
            apps::pick_file(owner, "Choose an app", "Programs and shortcuts", "*.exe;*.lnk")
        });
        cx.spawn(async move |this, cx| {
            let Ok(Some(path)) = task.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                let text = format!("\"{}\"", path.display());
                this.cmd = Command::new("run", &text);
                this.arg.update(cx, |input, cx| input.set_text(text, cx));
                this.chooser_open = false;
                cx.notify();
            });
            // Its icon is made in the background: look again a few times.
            for _ in 0..8 {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(700))
                    .await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// For the pictures of `--gesture-shots`: "Open app" set to this program.
    pub(crate) fn preview_app(&mut self, path: &str, cx: &mut Context<Self>) {
        self.enter_open_app(cx);
        self.cmd = Command::new("run", &format!("\"{path}\""));
        cx.notify();
    }
}

fn browse_job(owner: Option<arke_platform::types::WindowRef>) -> Result<Option<PathBuf>, String> {
    apps::pick_file(owner, "Choose a program or file", "Programs and shortcuts", "*.exe;*.lnk;*.bat;*.cmd")
}

impl Render for CommandEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let kind = kind_of(&self.cmd.kind);
        let view = cx.entity();
        // "Open app" first, then the kinds the commands have.
        let mut kinds: Vec<String> = vec!["Open app".to_owned()];
        kinds.extend(COMMAND_KINDS.iter().map(|k| k.label.to_owned()));
        let at = if self.open_app {
            0
        } else {
            1 + COMMAND_KINDS.iter().position(|k| k.id == kind.id).unwrap_or(0)
        };
        let kind_select = {
            let (v1, v2, v3) = (view.clone(), view.clone(), view.clone());
            select(
                "cmd-kind",
                &kinds,
                at,
                self.kind_open,
                Rc::new(move |window: &mut Window, cx: &mut App| {
                    let focus = v1.update(cx, |this, cx| {
                        if !just_shut(this.kind_shut) {
                            this.kind_open = !this.kind_open;
                            this.option_open = false;
                            this.chooser_open = false;
                        }
                        cx.notify();
                        this.focus.clone()
                    });
                    window.focus(&focus, cx);
                }),
                Rc::new(move |_: &mut Window, cx: &mut App| {
                    v3.update(cx, |this, cx| {
                        if this.kind_open {
                            this.kind_open = false;
                            this.kind_shut = Some(std::time::Instant::now());
                            cx.notify();
                        }
                    });
                }),
                Rc::new(move |ix: usize, _: &mut Window, cx: &mut App| {
                    v2.update(cx, |this, cx| {
                        this.kind_open = false;
                        if ix == 0 {
                            this.enter_open_app(cx);
                        } else {
                            this.open_app = false;
                            this.set_kind(COMMAND_KINDS[ix - 1].id, cx);
                        }
                        cx.notify();
                    });
                }),
            )
        };
        let argument: Option<AnyElement> = if self.open_app {
            Some(self.app_picker(window, cx))
        } else if !kind.options.is_empty() {
            let labels: Vec<String> = kind.options.iter().map(|o| o.label.to_owned()).collect();
            let chosen = kind
                .options
                .iter()
                .position(|o| o.id == self.cmd.arg)
                .unwrap_or(0);
            let (v1, v2, v3) = (view.clone(), view.clone(), view);
            Some(select(
                "cmd-option",
                &labels,
                chosen,
                self.option_open,
                Rc::new(move |window: &mut Window, cx: &mut App| {
                    let focus = v1.update(cx, |this, cx| {
                        if !just_shut(this.option_shut) {
                            this.option_open = !this.option_open;
                            this.kind_open = false;
                        }
                        cx.notify();
                        this.focus.clone()
                    });
                    window.focus(&focus, cx);
                }),
                Rc::new(move |_: &mut Window, cx: &mut App| {
                    v3.update(cx, |this, cx| {
                        if this.option_open {
                            this.option_open = false;
                            this.option_shut = Some(std::time::Instant::now());
                            cx.notify();
                        }
                    });
                }),
                Rc::new(move |ix: usize, _: &mut Window, cx: &mut App| {
                    v2.update(cx, |this, cx| {
                        this.option_open = false;
                        this.cmd.arg = kind_of(&this.cmd.kind).options[ix].id.to_owned();
                        cx.notify();
                    });
                }),
            ))
        } else if kind.id == "touchkb" {
            None
        } else {
            let browse = (kind.id == "run").then(|| {
                Button::new("cmd-browse", "Browse…").on_click(cx.listener(
                    |this, _: &ClickEvent, window, cx| this.browse(window, cx),
                ))
            });
            Some(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(theme::s_8())
                    .child(div().flex_1().min_w_0().child(field(&self.arg, window, cx)))
                    .children(browse)
                    .into_any_element(),
            )
        };
        let open = self.kind_open || self.option_open || self.chooser_open;
        div()
            .track_focus(&self.focus)
            .when(open, |d| d.key_context(OPEN_CONTEXT))
            .on_action(cx.listener(|this, _: &CloseLists, _, cx| {
                this.kind_open = false;
                this.option_open = false;
                this.chooser_open = false;
                cx.notify();
            }))
            .flex()
            .items_center()
            .gap(theme::s_8())
            .child(kind_select)
            .children(argument)
    }
}

// ---------------------------------------------------------------------------------------------
// The page.
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Actions,
    Gestures,
    Options,
}

/// A backup read from a file, waiting for "Merge" or "Replace".
struct PendingImport {
    name: String,
    config: Config,
    notes: Vec<String>,
}

const BUTTONS: [(&str, &str); 4] = [
    ("right", "Right"),
    ("middle", "Middle"),
    ("x1", "X1"),
    ("x2", "X2"),
];

const TRAIL_COLORS: [&str; 9] = [
    "#c2410c", "#828fff", "#ef4444", "#f59e0b", "#eab308", "#22c55e", "#14b8a6", "#3b82f6", "#ec4899",
];

pub(crate) struct GesturesPage {
    tab: Tab,
    cfg: Config,
    /// The app (rule) the Actions tab shows; 0 is "All apps".
    app_sel: usize,
    /// The gesture waiting for the next stroke, set by "New gesture" and "Re-record".
    recording: Option<String>,
    /// What the last stroke did, or why something failed.
    last: Option<String>,
    err: Option<String>,
    /// The last stroke nothing matched: its points and the program it was drawn on.
    unknown: Option<(Vec<[f32; 2]>, String)>,
    add_app_open: bool,
    running: Vec<String>,
    exe_input: Entity<TextInput>,
    names: HashMap<String, Entity<TextInput>>,
    timeout: Entity<TextInput>,
    color: Entity<TextInput>,
    width_drag: Rc<Cell<bool>>,
    opacity_drag: Rc<Cell<bool>>,
    pending: Option<PendingImport>,
    editor: Option<Entity<ActionEditor>>,
    subs: Vec<Subscription>,
    editor_sub: Option<Subscription>,
    /// Strokes drawn with the gesture button while the editor is open (the stroke thread fills
    /// it, `poll` hands them to the editor).
    edit_strokes: std::sync::Arc<parking_lot::Mutex<Vec<Vec<[f32; 2]>>>>,
    seen_last: String,
    seen_err: String,
    seen_apps: usize,
}

impl GesturesPage {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        apps::warm();
        let cfg = app::config();
        let problem = Some(app::status().1).filter(|e| !e.is_empty());
        let exe_input = cx.new(|cx| TextInput::new("chrome.exe", cx).key_stop());
        let timeout = cx.new(|cx| {
            let mut input = TextInput::new("0", cx).key_stop();
            input.set_text(cfg.initial_timeout.to_string(), cx);
            input
        });
        let color = cx.new(|cx| {
            let mut input = TextInput::new("#c2410c", cx).key_stop();
            input.set_text(cfg.trail_color.clone(), cx);
            input
        });
        let mut page = Self {
            tab: Tab::Actions,
            cfg,
            app_sel: 0,
            recording: None,
            last: None,
            err: problem,
            unknown: None,
            add_app_open: false,
            running: Vec::new(),
            exe_input,
            names: HashMap::new(),
            timeout,
            color,
            width_drag: Rc::new(Cell::new(false)),
            opacity_drag: Rc::new(Cell::new(false)),
            pending: None,
            editor: None,
            subs: Vec::new(),
            editor_sub: None,
            edit_strokes: std::sync::Arc::default(),
            seen_last: String::new(),
            seen_err: String::new(),
            seen_apps: 0,
        };
        page.subs.push(cx.subscribe_in(
            &page.exe_input.clone(),
            window,
            |this, _, event, _, cx| {
                if matches!(event, InputEvent::Confirm) {
                    this.add_typed_app(cx);
                }
            },
        ));
        page.subs.push(cx.subscribe_in(
            &page.timeout.clone(),
            window,
            |this, input, event, _, cx| {
                if matches!(event, InputEvent::Changed) {
                    let n: i32 = input.read(cx).text().trim().parse().unwrap_or(0);
                    this.cfg.initial_timeout = n.clamp(0, 3000);
                    this.commit(cx);
                }
            },
        ));
        page.subs.push(cx.subscribe_in(
            &page.color.clone(),
            window,
            |this, input, event, _, cx| {
                if matches!(event, InputEvent::Changed) {
                    let text = input.read(cx).text().trim().to_owned();
                    if parse_hex(&text).is_some() {
                        this.cfg.trail_color = text;
                        this.commit(cx);
                    }
                }
            },
        ));
        page.sync_names(window, cx);
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(250))
                    .await;
                let alive = this.update_in(cx, |this, window, cx| this.poll(window, cx));
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
        page
    }

    // ---- state the rest of the gesture code talks to ----

    /// Whether the next stroke is for this page (a gesture being recorded, or the action editor).
    pub(crate) fn wants_stroke(&self) -> bool {
        self.recording.is_some() || self.editor.is_some()
    }

    /// Replaces the config after something else changed it (the hook's owner, an import).
    pub(crate) fn set_config(&mut self, cfg: Config, window: &mut Window, cx: &mut Context<Self>) {
        self.cfg = cfg;
        self.app_sel = self.app_sel.min(self.cfg.apps.len().saturating_sub(1));
        self.sync_names(window, cx);
        cx.notify();
    }

    /// For the pictures of `--gesture-shots`: shows a tab (0 Actions, 1 Gestures, 2 Options), the
    /// app picked in the list, and made-up running programs when the "add" panel is open.
    pub(crate) fn preview(&mut self, tab: u8, app: usize, add_app: bool, cx: &mut Context<Self>) {
        self.tab = match tab {
            0 => Tab::Actions,
            1 => Tab::Gestures,
            _ => Tab::Options,
        };
        self.app_sel = app.min(self.cfg.apps.len().saturating_sub(1));
        self.add_app_open = add_app;
        self.running = ["chrome.exe", "Code.exe", "explorer.exe", "Notepad.exe", "Spotify.exe"]
            .map(str::to_owned)
            .to_vec();
        self.last = Some("Right (97% match) in chrome.exe → Next tab".to_owned());
        cx.notify();
    }

    /// For the pictures of `--gesture-shots`: the "New action" dialog with a V drawn and the
    /// app picker of its first command open.
    pub(crate) fn preview_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let stroke = super::recognize::normalize(&[[0., 0.], [40., 100.], [80., 0.]]).unwrap_or_default();
        self.open_editor(0, None, Some((stroke, String::new())), window, cx);
        if let Some(editor) = self.editor.clone() {
            editor.update(cx, |editor, cx| editor.preview_app_chooser(window, cx));
        }
    }

    /// As [`Self::preview_dialog`], with "Open app" set to a program (no picker open).
    pub(crate) fn preview_dialog_app(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        let stroke = super::recognize::normalize(&[[0., 0.], [40., 100.], [80., 0.]]).unwrap_or_default();
        self.open_editor(0, None, Some((stroke, String::new())), window, cx);
        if let Some(editor) = self.editor.clone() {
            editor.update(cx, |editor, cx| editor.preview_app(path, cx));
        }
    }

    /// The dialog of a new action as it opens: nothing drawn chosen, "Open app" with no app.
    pub(crate) fn preview_dialog_plain(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let stroke = super::recognize::normalize(&[[0., 0.], [40., 100.], [80., 0.]]).unwrap_or_default();
        self.open_editor(0, None, Some((stroke, String::new())), window, cx);
    }

    /// Closes the dialog `preview_dialog` opened.
    pub(crate) fn close_preview(&mut self, cx: &mut Context<Self>) {
        self.editor = None;
        self.editor_sub = None;
        cx.notify();
    }

    /// Looks at what the stroke thread left behind (a recorded shape, the status line, a stroke
    /// nothing matched). Called by a timer on the UI thread.
    fn poll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut changed = false;
        if self.recording.is_some() && app::recording().is_none() {
            // The shape was recorded (or too short): take the config the stroke thread changed.
            self.recording = None;
            self.cfg = app::config();
            self.sync_names(window, cx);
            changed = true;
        }
        if let Some(editor) = self.editor.clone() {
            let drawn: Vec<_> = self.edit_strokes.lock().drain(..).collect();
            for p in drawn {
                editor.update(cx, |e, cx| e.set_drawn_normalized(p, cx));
            }
            // A stroke ends the recording; the editor keeps listening for the next one.
            if app::recording().is_none() {
                app::set_recording(Some(app::EDIT_REC.to_owned()));
            }
        }
        let (last, err) = app::status();
        if last != self.seen_last {
            self.seen_last.clone_from(&last);
            self.last = Some(last).filter(|l| !l.is_empty());
            changed = true;
        }
        if err != self.seen_err {
            self.seen_err.clone_from(&err);
            self.err = Some(err).filter(|e| !e.is_empty());
            changed = true;
        }
        let known = apps::count();
        if known != self.seen_apps {
            self.seen_apps = known;
            changed = true;
        }
        let unknown = app::unknown_stroke().map(|u| (u.points, u.exe));
        if unknown.is_some() != self.unknown.is_some() {
            changed = true;
        }
        self.unknown = unknown;
        if changed {
            cx.notify();
        }
    }

    /// A line of the page's own (an export done, an import read).
    fn set_last(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        self.last = Some(text.into());
        self.err = None;
        self.unknown = None;
        cx.notify();
    }

    fn set_error(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        self.err = Some(text.into());
        cx.notify();
    }

    fn dismiss_status(&mut self, cx: &mut Context<Self>) {
        app::clear_error();
        app::clear_unknown();
        self.err = None;
        self.last = None;
        self.unknown = None;
        self.seen_err.clear();
        cx.notify();
    }

    /// The editor closed: the gesture button stops drawing into it.
    fn stop_edit_recording(&mut self) {
        app::set_edit_sink(None);
        self.edit_strokes.lock().clear();
        if app::recording().as_deref() == Some(app::EDIT_REC) {
            app::set_recording(None);
        }
    }

    fn set_recording(&mut self, id: Option<String>) {
        app::set_recording(id.clone());
        self.recording = id;
    }

    // ---- changes ----

    /// Hands the config on (hook options, the file) and redraws.
    fn commit(&mut self, cx: &mut Context<Self>) {
        app::apply_config(&self.cfg, cx);
        cx.notify();
    }

    /// One name box per gesture, made again when gestures come or go.
    fn sync_names(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.names.clear();
        self.subs.truncate(3);
        for g in &self.cfg.gestures {
            let name = g.name.clone();
            let input = cx.new(|cx| {
                let mut input = TextInput::new("Gesture name", cx).key_stop();
                input.set_text(name, cx);
                input
            });
            let id = g.id.clone();
            self.subs
                .push(cx.subscribe_in(&input, window, move |this, input, event, _, cx| {
                    if matches!(event, InputEvent::Changed) {
                        let text = input.read(cx).text().to_owned();
                        if let Some(g) = this.cfg.gestures.iter_mut().find(|g| g.id == id) {
                            g.name = text;
                            this.commit(cx);
                        }
                    }
                }));
            self.names.insert(g.id.clone(), input);
        }
    }

    fn new_gesture_id(&self) -> String {
        (1..)
            .map(|n| format!("g{n}"))
            .find(|id| !self.cfg.gestures.iter().any(|g| &g.id == id))
            .unwrap_or_default()
    }

    fn add_gesture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.new_gesture_id();
        let name = format!("Gesture {}", self.cfg.gestures.len() + 1);
        self.cfg.gestures.push(Gesture {
            id: id.clone(),
            name,
            points: Vec::new(),
        });
        self.set_recording(Some(id));
        self.sync_names(window, cx);
        self.commit(cx);
    }

    fn delete_gesture(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.cfg.gestures.retain(|g| g.id != id);
        if self.recording.as_deref() == Some(id) {
            self.set_recording(None);
        }
        self.sync_names(window, cx);
        self.commit(cx);
    }

    fn add_app(&mut self, exe: &str, cx: &mut Context<Self>) {
        let exe = exe.trim();
        if exe.is_empty() {
            return;
        }
        let found = self
            .cfg
            .apps
            .iter()
            .enumerate()
            .skip(1)
            .find(|(_, r)| r.exe.eq_ignore_ascii_case(exe) || r.label().eq_ignore_ascii_case(exe));
        if let Some((ix, _)) = found {
            self.app_sel = ix;
        } else {
            self.cfg.apps.push(AppRule {
                exe: exe.to_owned(),
                ..AppRule::default()
            });
            self.app_sel = self.cfg.apps.len() - 1;
            self.commit(cx);
        }
        self.add_app_open = false;
        self.tab = Tab::Actions;
        cx.notify();
    }

    fn add_typed_app(&mut self, cx: &mut Context<Self>) {
        let exe = self.exe_input.read(cx).text().to_owned();
        self.exe_input.update(cx, |input, cx| input.set_text("", cx));
        self.add_app(&exe, cx);
    }

    /// Lists the programs that have a window (in the background: it asks `tasklist`).
    fn load_running(&mut self, cx: &mut Context<Self>) {
        let task = cx.background_executor().spawn(async move { super::commands::running_apps() });
        cx.spawn(async move |this, cx| {
            let apps = task.await;
            let _ = this.update(cx, |this, cx| {
                this.running = apps;
                cx.notify();
            });
        })
        .detach();
    }

    fn open_editor(
        &mut self,
        rule: usize,
        index: Option<usize>,
        stroke: Option<(Vec<[f32; 2]>, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (stroke, stroke_exe) = match stroke {
            Some((points, exe)) => (Some(points), exe),
            None => (None, String::new()),
        };
        let init = EditInit {
            config: self.cfg.clone(),
            rule,
            index,
            stroke,
            stroke_exe,
        };
        let editor = cx.new(|cx| ActionEditor::new(init, window, cx));
        self.editor_sub = Some(cx.subscribe_in(
            &editor,
            window,
            |this, _, event: &EditEvent, window, cx| {
                if let EditEvent::Saved(config) = event {
                    this.cfg = config.clone();
                    this.app_sel = this.app_sel.min(this.cfg.apps.len().saturating_sub(1));
                    this.sync_names(window, cx);
                    this.commit(cx);
                    this.set_last("Saved", cx);
                }
                app::set_edit_sink(None);
                app::set_recording(None);
                this.editor = None;
                this.editor_sub = None;
                this.stop_edit_recording();
                cx.notify();
            },
        ));
        // Strokes drawn while the dialog is open go to its drawing pad. The hook calls the sink
        // on its own thread, so they cross to this one through a channel.
        let (tx, rx) = flume::unbounded::<Vec<[f32; 2]>>();
        app::set_edit_sink(Some(std::sync::Arc::new(move |points| {
            let _ = tx.send(points);
        })));
        app::set_recording(Some(app::EDIT_REC.into()));
        self.editor = Some(editor);
        // The gesture button draws into the editor while it is open.
        let strokes = self.edit_strokes.clone();
        strokes.lock().clear();
        app::set_edit_sink(Some(std::sync::Arc::new(move |p| strokes.lock().push(p))));
        app::set_recording(Some(app::EDIT_REC.to_owned()));
        self.unknown = None;
        cx.spawn(async move |this, cx| {
            while let Ok(points) = rx.recv_async().await {
                let open = this
                    .update(cx, |this, cx| {
                        let Some(editor) = this.editor.clone() else {
                            return false;
                        };
                        editor.update(cx, |editor, cx| editor.set_drawn(points, cx));
                        // Ready for the next one.
                        app::set_recording(Some(app::EDIT_REC.into()));
                        true
                    })
                    .unwrap_or(false);
                if !open {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    fn export(&mut self, window: &Window, cx: &mut Context<Self>) {
        let owner = crate::shell::window_ref(window);
        let cfg = self.cfg.clone();
        let task = cx
            .background_executor()
            .spawn(async move { export_job(owner, &cfg) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(Some(path)) => this.set_last(format!("Exported to {}", path.display()), cx),
                Ok(None) => {}
                Err(e) => this.set_error(format!("Could not export: {e}"), cx),
            });
        })
        .detach();
    }

    fn import(&mut self, window: &Window, cx: &mut Context<Self>) {
        let owner = crate::shell::window_ref(window);
        let current = self.cfg.clone();
        let task = cx
            .background_executor()
            .spawn(async move { import_job(owner, &current) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(Some((name, config, notes))) => {
                    this.pending = Some(PendingImport { name, config, notes });
                    cx.notify();
                }
                Ok(None) => {}
                Err(e) => this.set_error(format!("Not a usable file: {e}"), cx),
            });
        })
        .detach();
    }

    fn apply_import(&mut self, merge: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pending) = self.pending.take() else {
            return;
        };
        let mut config = pending.config;
        if merge {
            config = import::merge_config(&self.cfg, &config);
        }
        let mut text = format!("Imported {}", pending.name);
        if !pending.notes.is_empty() {
            text.push_str(&format!(
                " ({} skipped: {})",
                pending.notes.len(),
                pending.notes.join("; ")
            ));
        }
        self.cfg = config;
        self.app_sel = 0;
        self.sync_names(window, cx);
        self.commit(cx);
        self.set_last(text, cx);
    }
}

/// Asks where to save, then saves. Runs off the UI thread (the dialog blocks).
fn export_job(
    owner: Option<arke_platform::types::WindowRef>,
    cfg: &Config,
) -> Result<Option<PathBuf>, String> {
    match import::pick_export_path(owner)? {
        Some(path) => import::write_export(&path, cfg).map(|()| Some(path)),
        None => Ok(None),
    }
}

/// Asks for a file and reads it: its name, the config in it and what was skipped.
fn import_job(
    owner: Option<arke_platform::types::WindowRef>,
    current: &Config,
) -> Result<Option<(String, Config, Vec<String>)>, String> {
    let Some(path) = import::pick_import(owner)? else {
        return Ok(None);
    };
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let (config, notes) = import::read_import(&path, current)?;
    Ok(Some((name, config, notes)))
}

fn parse_hex(text: &str) -> Option<u32> {
    let digits = text.strip_prefix('#')?;
    (digits.len() == 6)
        .then(|| u32::from_str_radix(digits, 16).ok())
        .flatten()
}

// ---------------------------------------------------------------------------------------------
// Drawing.
// ---------------------------------------------------------------------------------------------

/// A box with hairlines between its rows, as the other Settings pages draw a group.
fn boxed(rows: Vec<AnyElement>) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .rounded(theme::r_8())
        .bg(theme::card())
        .border_1()
        .border_color(theme::line())
        .overflow_hidden()
        .children(rows.into_iter().enumerate().map(|(ix, row)| {
            div()
                .when(ix > 0, |d| d.border_t_1().border_color(theme::line()))
                .child(row)
        }))
        .into_any_element()
}

fn heading(text: &'static str) -> AnyElement {
    div()
        .pt(theme::s_16())
        .pb(theme::s_8())
        .px(theme::s_4())
        .text_size(theme::fs_13())
        .font_weight(theme::FW_STRONG)
        .text_color(theme::text_muted())
        .child(text)
        .into_any_element()
}

/// An options row: icon, title over a second line, the control on the right.
fn option_row(icon: Icon, title: &'static str, desc: Option<String>, control: AnyElement) -> AnyElement {
    div()
        .min_h(theme::scaled_px(64.))
        .px(theme::s_16())
        .py(theme::s_12())
        .flex()
        .items_center()
        .gap(theme::s_16())
        .child(
            div().w(theme::scaled_px(20.)).flex_none().flex().justify_center().child(
                svg()
                    .path(icon.path())
                    .flex_none()
                    .size(theme::icon())
                    .text_color(theme::text_muted()),
            ),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(theme::s_2())
                .child(title)
                .children(desc.map(|d| {
                    div()
                        .text_size(theme::fs_12())
                        .text_color(theme::text_subtle())
                        .child(SharedString::from(d))
                })),
        )
        .child(div().flex_none().child(control))
        .into_any_element()
}

fn page_title(title: String, desc: Option<String>) -> AnyElement {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(theme::s_2())
        .child(
            div()
                .text_size(theme::fs_15())
                .font_weight(theme::FW_STRONG)
                .child(SharedString::from(title)),
        )
        .children(desc.map(|d| {
            div()
                .text_size(theme::fs_12())
                .text_color(theme::text_subtle())
                .child(SharedString::from(d))
        }))
        .into_any_element()
}

fn empty_state(title: &'static str, desc: &'static str) -> AnyElement {
    div()
        .py(theme::s_24())
        .flex()
        .flex_col()
        .items_center()
        .gap(theme::s_4())
        .child(
            div()
                .text_size(theme::fs_14())
                .font_weight(theme::FW_STRONG)
                .child(title),
        )
        .child(
            div()
                .text_size(theme::fs_12())
                .text_color(theme::text_subtle())
                .child(desc),
        )
        .into_any_element()
}

impl GesturesPage {
    fn tab_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let tabs = [
            (Tab::Actions, "Actions", "tab-actions"),
            (Tab::Gestures, "Gestures", "tab-gestures"),
            (Tab::Options, "Options", "tab-options"),
        ];
        let mut bar = Segmented::new();
        for (tab, label, id) in tabs {
            let el = div()
                .id(id)
                .h(theme::h_ctl_sm())
                .px(theme::s_16())
                .flex()
                .items_center()
                .cursor_pointer()
                .text_size(theme::fs_13())
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.tab = tab;
                    cx.notify();
                }))
                .child(label);
            bar = bar.child(segment(el, self.tab == tab, theme::text_muted()).into_any_element());
        }
        div().flex().child(bar.into_div()).into_any_element()
    }

    /// What the last stroke did, an error, or the offer to make an action of a stroke nothing
    /// matched.
    fn status_line(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.err.is_none() && self.last.is_none() && self.unknown.is_none() {
            return None;
        }
        let (dot, text) = if let Some(err) = &self.err {
            (theme::danger(), err.clone())
        } else if self.unknown.is_some() {
            (theme::signal(), "Didn't recognise the last gesture".to_owned())
        } else {
            (theme::signal(), self.last.clone().unwrap_or_default())
        };
        let offer = self.unknown.is_some() && self.err.is_none();
        Some(
            div()
                .flex()
                .items_center()
                .gap(theme::s_12())
                .py(theme::s_8())
                .pl(theme::s_12())
                .pr(theme::s_8())
                .rounded(theme::r_8())
                .bg(theme::card())
                .border_1()
                .border_color(theme::line())
                .child(div().size(theme::scaled_px(7.)).flex_none().rounded_full().bg(dot))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(theme::fs_13())
                        .text_color(theme::text_muted())
                        .child(SharedString::from(text)),
                )
                .when(offer, |d| {
                    d.child(
                        Button::new("gest-from-stroke", "Create action from this stroke")
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                let stroke = this.unknown.take();
                                app::clear_unknown();
                                this.open_editor(0, None, stroke, window, cx);
                            })),
                    )
                })
                .child(
                    IconButton::new("gest-status-hide", Icon::Close, "Hide message")
                        .size(IconButtonSize::Small)
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.dismiss_status(cx);
                        })),
                )
                .into_any_element(),
        )
    }

    // ---- Actions ----

    fn app_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut items: Vec<AnyElement> = Vec::new();
        for (ix, rule) in self.cfg.apps.iter().enumerate() {
            let (icon, label) = if ix == 0 {
                (Icon::Globe, "All apps".to_owned())
            } else {
                (Icon::Window, rule.label().to_owned())
            };
            let on = ix == self.app_sel;
            items.push(
                div()
                    .id(("gest-app", ix))
                    .h(theme::h_ctl())
                    .px(theme::s_8())
                    .flex()
                    .items_center()
                    .gap(theme::s_8())
                    .rounded(theme::r_8())
                    .cursor_pointer()
                    .text_size(theme::fs_13())
                    .when(on, |d| d.bg(theme::wash_strong()))
                    .when(!on, |d| {
                        d.text_color(theme::text_muted()).hover(|s| s.bg(theme::wash()))
                    })
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.app_sel = ix;
                        cx.notify();
                    }))
                    .child(
                        svg()
                            .path(icon.path())
                            .flex_none()
                            .size(theme::icon_sm())
                            .text_color(theme::text_muted()),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(SharedString::from(label)))
                    .children((ix > 0 && rule.ignore).then(|| {
                        div()
                            .text_size(theme::fs_11())
                            .text_color(theme::text_subtle())
                            .child("Ignored")
                    }))
                    .into_any_element(),
            );
        }
        let add_open = self.add_app_open;
        let add_panel = add_open.then(|| {
            let running: Vec<AnyElement> = self
                .running
                .iter()
                .take(40)
                .enumerate()
                .map(|(ix, exe)| {
                    let exe_owned = exe.clone();
                    div()
                        .id(("gest-running", ix))
                        .h(theme::h_ctl_sm())
                        .px(theme::s_8())
                        .flex()
                        .items_center()
                        .rounded(theme::r_4())
                        .cursor_pointer()
                        .text_size(theme::fs_12())
                        .hover(|s| s.bg(theme::wash()))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.add_app(&exe_owned, cx);
                        }))
                        .child(SharedString::from(exe.clone()))
                        .into_any_element()
                })
                .collect();
            div()
                .flex()
                .flex_col()
                .gap(theme::s_8())
                .p(theme::s_8())
                .rounded(theme::r_8())
                .border_1()
                .border_color(theme::line())
                .child(
                    div()
                        .text_size(theme::fs_12())
                        .text_color(theme::text_subtle())
                        .child("Actions just for one program"),
                )
                .child(
                    div()
                        .flex()
                        .gap(theme::s_8())
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(field_for(&self.exe_input)),
                        )
                        .child(
                            Button::new("gest-add-typed", "Add")
                                .variant(ButtonVariant::Primary)
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.add_typed_app(cx);
                                })),
                        ),
                )
                .child(
                    div()
                        .text_size(theme::fs_12())
                        .text_color(theme::text_subtle())
                        .child(if self.running.is_empty() {
                            "Looking for running programs…"
                        } else {
                            "Or pick a running program"
                        }),
                )
                .child(
                    div()
                        .id("gest-running-list")
                        .max_h(theme::scaled_px(220.))
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .children(running),
                )
        });
        div()
            .w(theme::scaled_px(220.))
            .flex_none()
            .flex()
            .flex_col()
            .gap(theme::s_4())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(theme::s_4())
                    .child(
                        div()
                            .text_size(theme::fs_12())
                            .font_weight(theme::FW_STRONG)
                            .text_color(theme::text_subtle())
                            .child("APPS"),
                    )
                    .child(
                        IconButton::new("gest-add-app", Icon::Plus, "Add app where gestures work")
                            .size(IconButtonSize::Compact)
                            .selected(add_open)
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.add_app_open = !this.add_app_open;
                                if this.add_app_open {
                                    this.load_running(cx);
                                }
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .px(theme::s_4())
                    .pb(theme::s_4())
                    .text_size(theme::fs_11())
                    .text_color(theme::text_subtle())
                    .child("Gestures listed under an app only work while that app's window is active. To open an app, use the Open app command."),
            )
            .children(add_panel)
            .children(items)
            .into_any_element()
    }

    fn actions_body(&mut self, cx: &mut Context<Self>) -> AnyElement {
        self.app_sel = self.app_sel.min(self.cfg.apps.len().saturating_sub(1));
        let ri = self.app_sel;
        let rule = self.cfg.apps[ri].clone();
        let (title, desc) = if ri == 0 {
            (
                "All apps".to_owned(),
                "Used in every program that has no action of its own for the same gesture".to_owned(),
            )
        } else {
            (
                rule.label().to_owned(),
                format!("Actions just for windows of {}", rule.label()),
            )
        };
        let mut header = div().flex().items_center().gap(theme::s_8()).child(page_title(title, Some(desc)));
        if ri > 0 {
            header = header
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(theme::s_8())
                        .text_size(theme::fs_13())
                        .text_color(theme::text_muted())
                        .child("Ignore this program")
                        .child({
                            let view = cx.entity();
                            Switch::new("gest-ignore", rule.ignore)
                                .key_stop()
                                .on_toggle(move |on, _, cx| {
                                    view.update(cx, |this, cx| {
                                        if let Some(r) = this.cfg.apps.get_mut(ri) {
                                            r.ignore = on;
                                        }
                                        this.commit(cx);
                                    });
                                })
                        }),
                )
                .child(
                    IconButton::new("gest-del-app", Icon::Trash, "Remove this program")
                        .danger(true)
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            if ri < this.cfg.apps.len() && ri > 0 {
                                this.cfg.apps.remove(ri);
                            }
                            this.app_sel = 0;
                            this.commit(cx);
                        })),
                );
        }
        if !rule.ignore {
            header = header.child(
                Button::new("gest-new-action", "New action")
                    .variant(ButtonVariant::Primary)
                    .icon(Icon::Plus)
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.open_editor(ri, None, None, window, cx);
                    })),
            );
        }
        let body: AnyElement = if rule.ignore {
            empty_state(
                "Gestures are off in this program",
                "The mouse button works as usual in its windows.",
            )
        } else if rule.actions.is_empty() {
            empty_state(
                "No actions yet",
                "Press “New action”, draw a gesture and pick what it does.",
            )
        } else {
            // Grouped by gesture, as GestureSign lists them: the drawing, then its actions.
            let mut order: Vec<&str> = Vec::new();
            for a in &rule.actions {
                if !order.contains(&a.gesture.as_str()) {
                    order.push(a.gesture.as_str());
                }
            }
            let groups: Vec<AnyElement> = order
                .into_iter()
                .map(|gid| self.action_group(ri, &rule, gid, cx))
                .collect();
            div().flex().flex_col().gap(theme::s_8()).children(groups).into_any_element()
        };
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(theme::s_12())
            .child(header)
            .child(body)
            .into_any_element()
    }

    fn action_group(&self, ri: usize, rule: &AppRule, gid: &str, cx: &mut Context<Self>) -> AnyElement {
        let gesture = self.cfg.gestures.iter().find(|g| g.id == gid);
        let (points, name) = gesture.map_or((Vec::new(), "No gesture chosen".to_owned()), |g| {
            (g.points.clone(), g.name.clone())
        });
        let rows: Vec<AnyElement> = rule
            .actions
            .iter()
            .enumerate()
            .filter(|(_, a)| a.gesture == gid)
            .map(|(ai, a)| self.action_row(ri, ai, a, cx))
            .collect();
        div()
            .flex()
            .rounded(theme::r_8())
            .bg(theme::card())
            .border_1()
            .border_color(theme::line())
            .overflow_hidden()
            .child(
                div()
                    .w(theme::scaled_px(120.))
                    .flex_none()
                    .p(theme::s_12())
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(theme::s_8())
                    .border_r_1()
                    .border_color(theme::line())
                    .child(shape_tile(&points, 56., false))
                    .child(
                        div()
                            .max_w_full()
                            .truncate()
                            .text_size(theme::fs_12())
                            .text_color(theme::text_subtle())
                            .child(SharedString::from(name)),
                    ),
            )
            .child(div().flex_1().min_w_0().flex().flex_col().children(
                rows.into_iter().enumerate().map(|(ix, row)| {
                    div()
                        .when(ix > 0, |d| d.border_t_1().border_color(theme::line()))
                        .child(row)
                }),
            ))
            .into_any_element()
    }

    fn action_row(&self, ri: usize, ai: usize, action: &Action, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id(("gest-action", ri * 10_000 + ai))
            .px(theme::s_16())
            .py(theme::s_12())
            .flex()
            .items_center()
            .gap(theme::s_12())
            .cursor_pointer()
            .hover(|s| s.bg(theme::wash()))
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.open_editor(ri, Some(ai), None, window, cx);
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(theme::s_2())
                    .child(
                        div()
                            .truncate()
                            .text_size(theme::fs_14())
                            .font_weight(theme::FW_STRONG)
                            .child(SharedString::from(action.name.clone())),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(theme::s_6())
                            .text_size(theme::fs_12())
                            .text_color(theme::signal())
                            .children(
                                summary_app(&action.commands).map(|a| app_face(Some(&a), 16.)),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .child(SharedString::from(summary(&action.commands))),
                            ),
                    ),
            )
            .child(
                svg()
                    .path(Icon::ChevronRight.path())
                    .flex_none()
                    .size(theme::icon_sm())
                    .text_color(theme::text_subtle()),
            )
            .into_any_element()
    }

    // ---- Gestures ----

    fn gestures_body(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let mut header = div()
            .flex()
            .items_center()
            .gap(theme::s_8())
            .child(page_title(
                "Gestures".to_owned(),
                Some("The single-stroke shapes an action can be set to".to_owned()),
            ));
        if self.recording.is_some() {
            header = header.child(Button::new("gest-cancel-rec", "Cancel recording").on_click(
                cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.set_recording(None);
                    cx.notify();
                }),
            ));
        }
        header = header.child(
            Button::new("gest-new", "New gesture")
                .variant(ButtonVariant::Primary)
                .icon(Icon::Plus)
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.add_gesture(window, cx);
                })),
        );
        let banner = self
            .recording
            .as_ref()
            .and_then(|id| self.cfg.gestures.iter().find(|g| &g.id == id))
            .map(|g| {
                let button = BUTTONS
                    .iter()
                    .find(|(id, _)| *id == self.cfg.button)
                    .map_or("right", |(_, l)| *l)
                    .to_lowercase();
                div()
                    .flex()
                    .items_center()
                    .gap(theme::s_12())
                    .px(theme::s_12())
                    .py(theme::s_8())
                    .rounded(theme::r_8())
                    .border_1()
                    .border_color(theme::signal_line())
                    .bg(theme::signal_wash())
                    .text_size(theme::fs_13())
                    .text_color(theme::text_muted())
                    .child(format!(
                        "Recording “{}”: hold the {button} button anywhere and draw the shape",
                        g.name
                    ))
            });
        let rows: Vec<AnyElement> = if self.cfg.gestures.is_empty() {
            vec![empty_state("No gestures", "Press “New gesture” and draw one.")]
        } else {
            self.cfg
                .gestures
                .iter()
                .enumerate()
                .map(|(ix, g)| self.gesture_row(ix, g, cx))
                .collect()
        };
        div()
            .flex()
            .flex_col()
            .gap(theme::s_12())
            .child(header)
            .children(banner)
            .child(boxed(rows))
            .into_any_element()
    }

    fn gesture_row(&self, ix: usize, g: &Gesture, cx: &mut Context<Self>) -> AnyElement {
        let uses = self
            .cfg
            .apps
            .iter()
            .flat_map(|r| &r.actions)
            .filter(|a| a.gesture == g.id)
            .count();
        let active = self.recording.as_deref() == Some(g.id.as_str());
        let (rec_id, del_id) = (g.id.clone(), g.id.clone());
        div()
            .px(theme::s_16())
            .py(theme::s_8())
            .flex()
            .items_center()
            .gap(theme::s_12())
            .child(shape_tile(&g.points, 44., active))
            .child(div().flex_1().min_w_0().children(
                self.names.get(&g.id).map(|input| {
                    field_for(input)
                }),
            ))
            .child(
                div()
                    .w(theme::scaled_px(96.))
                    .flex_none()
                    .text_size(theme::fs_12())
                    .text_color(theme::text_subtle())
                    .child(if uses == 1 {
                        "1 action".to_owned()
                    } else {
                        format!("{uses} actions")
                    }),
            )
            .child(
                Button::new(("gest-rec", ix), "Record")
                    .icon(Icon::Refresh)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.set_recording(Some(rec_id.clone()));
                        cx.notify();
                    })),
            )
            .child(
                IconButton::new(("gest-del", ix), Icon::Trash, "Delete this gesture")
                    .danger(true)
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.delete_gesture(&del_id, window, cx);
                    })),
            )
            .into_any_element()
    }

    // ---- Options ----

    fn options_body(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let view = cx.entity();
        let cfg = &self.cfg;
        let switch = |id: &'static str, on: bool, put: fn(&mut Config, bool)| {
            let view = view.clone();
            Switch::new(id, on)
                .key_stop()
                .on_toggle(move |on, _, cx| {
                    view.update(cx, |this, cx| {
                        put(&mut this.cfg, on);
                        this.commit(cx);
                    });
                })
                .into_any_element()
        };
        // The drawing button.
        let mut button_bar = Segmented::new();
        for (id, label) in BUTTONS {
            let el = div()
                .id(SharedString::from(format!("gest-btn-{id}")))
                .h(theme::h_ctl_sm())
                .px(theme::s_12())
                .flex()
                .items_center()
                .cursor_pointer()
                .text_size(theme::fs_13())
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.cfg.button = id.to_owned();
                    this.commit(cx);
                }))
                .child(label);
            button_bar =
                button_bar.child(segment(el, cfg.button == id, theme::text_muted()).into_any_element());
        }
        let drawing = vec![
            option_row(
                Icon::Power,
                "Gestures",
                Some("Turn drawing gestures on or off".to_owned()),
                switch("gest-enabled", cfg.enabled, |c, on| c.enabled = on),
            ),
            option_row(
                Icon::Gesture,
                "Drawing button",
                Some("Hold this mouse button and drag to draw a gesture".to_owned()),
                button_bar.into_div().into_any_element(),
            ),
            option_row(
                Icon::Clock,
                "Initial timeout",
                Some("Holding the button still for longer than this (ms) gives it back to the program. 0 = off".to_owned()),
                div()
                    .w(theme::scaled_px(110.))
                    .child(field_for(&self.timeout))
                    .into_any_element(),
            ),
            option_row(
                Icon::Fullscreen,
                "Ignore full-screen programs",
                Some("Games and videos never see the mouse hook".to_owned()),
                switch("gest-fullscreen", cfg.ignore_full_screen, |c, on| {
                    c.ignore_full_screen = on;
                }),
            ),
        ];
        // The trail.
        let swatches = div().flex().items_center().gap(theme::s_6()).children(
            TRAIL_COLORS.iter().enumerate().map(|(ix, hex)| {
                let on = cfg.trail_color.eq_ignore_ascii_case(hex);
                let fill = gpui::rgb(parse_hex(hex).unwrap_or(0));
                let hex = (*hex).to_owned();
                div()
                    .id(("gest-swatch", ix))
                    .size(theme::scaled_px(20.))
                    .flex_none()
                    .rounded_full()
                    .bg(fill)
                    .border_2()
                    .border_color(if on { theme::text() } else { theme::line() })
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.cfg.trail_color = hex.clone();
                        let text = hex.clone();
                        this.color.update(cx, |input, cx| input.set_text(text, cx));
                        this.commit(cx);
                    }))
            }),
        );
        let color_control = div()
            .flex()
            .items_center()
            .gap(theme::s_12())
            .child(swatches)
            .child(div().w(theme::scaled_px(100.)).child(field_for(&self.color)))
            .into_any_element();
        let width_control = {
            let view = view.clone();
            div()
                .w(theme::scaled_px(220.))
                .child(
                    crate::slider::slider(
                        (cfg.trail_width as f32 - 2.) / 28.,
                        Rc::clone(&self.width_drag),
                        Rc::new(move |f: f32, _: &mut Window, cx: &mut App| {
                            view.update(cx, |this, cx| {
                                this.cfg.trail_width = (2. + f * 28.).round() as i32;
                                this.commit(cx);
                            });
                        }),
                    )
                    .w_full(),
                )
                .into_any_element()
        };
        let opacity_control = {
            let view = view.clone();
            div()
                .w(theme::scaled_px(220.))
                .child(
                    crate::slider::slider(
                        (cfg.trail_opacity as f32 - 10.) / 90.,
                        Rc::clone(&self.opacity_drag),
                        Rc::new(move |f: f32, _: &mut Window, cx: &mut App| {
                            view.update(cx, |this, cx| {
                                this.cfg.trail_opacity = (10. + f * 90.).round() as i32;
                                this.commit(cx);
                            });
                        }),
                    )
                    .w_full(),
                )
                .into_any_element()
        };
        let trail = vec![
            option_row(
                Icon::Gesture,
                "Show the trail",
                Some("Draw a line after the pointer while a gesture is being drawn".to_owned()),
                switch("gest-trail", cfg.show_trail, |c, on| c.show_trail = on),
            ),
            option_row(Icon::Accent, "Color", Some(cfg.trail_color.clone()), color_control),
            option_row(
                Icon::Dimensions,
                "Thickness",
                Some(format!("{} px", cfg.trail_width)),
                width_control,
            ),
            option_row(
                Icon::Sun,
                "Opacity",
                Some(format!("{}%", cfg.trail_opacity)),
                opacity_control,
            ),
        ];
        let backup = vec![option_row(
            Icon::Copy,
            "Backup",
            Some("Export every gesture and action, or import a backup or a GestureSign .ges file".to_owned()),
            div()
                .flex()
                .gap(theme::s_8())
                .child(Button::new("gest-export", "Export…").on_click(cx.listener(
                    |this, _: &ClickEvent, window, cx| this.export(window, cx),
                )))
                .child(Button::new("gest-import", "Import…").on_click(cx.listener(
                    |this, _: &ClickEvent, window, cx| this.import(window, cx),
                )))
                .into_any_element(),
        )];
        let confirm = self.pending.as_ref().map(|p| {
            let actions: usize = p.config.apps.iter().map(|r| r.actions.len()).sum();
            div()
                .flex()
                .items_center()
                .gap(theme::s_12())
                .px(theme::s_12())
                .py(theme::s_8())
                .rounded(theme::r_8())
                .border_1()
                .border_color(theme::signal_line())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(theme::fs_13())
                        .text_color(theme::text_muted())
                        .child(format!(
                            "{} has {} gestures, {} actions and {} programs. Add them to what you have, or replace everything?",
                            p.name,
                            p.config.gestures.len(),
                            actions,
                            p.config.apps.len().saturating_sub(1)
                        )),
                )
                .child(Button::new("gest-imp-cancel", "Cancel").on_click(cx.listener(
                    |this, _: &ClickEvent, _, cx| {
                        this.pending = None;
                        cx.notify();
                    },
                )))
                .child(Button::new("gest-imp-merge", "Merge").on_click(cx.listener(
                    |this, _: &ClickEvent, window, cx| this.apply_import(true, window, cx),
                )))
                .child(
                    Button::new("gest-imp-replace", "Replace")
                        .variant(ButtonVariant::Primary)
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                            this.apply_import(false, window, cx);
                        })),
                )
        });
        div()
            .flex()
            .flex_col()
            .child(heading("Drawing"))
            .child(boxed(drawing))
            .child(heading("Trail"))
            .child(boxed(trail))
            .child(heading("Backup"))
            .children(confirm.map(|c| div().pb(theme::s_8()).child(c)))
            .child(boxed(backup))
            .into_any_element()
    }
}

/// A text box in the frame the other fields use. It needs no window state of its own.
fn field_for(input: &Entity<TextInput>) -> AnyElement {
    crate::components::field_frame(false).child(input.clone()).into_any_element()
}

impl Drop for GesturesPage {
    fn drop(&mut self) {
        if self.editor.is_some() {
            self.stop_edit_recording();
        }
    }
}

impl Render for GesturesPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tab_bar = self.tab_bar(cx);
        let status = self.status_line(cx);
        let body = match self.tab {
            Tab::Actions => div()
                .flex()
                .items_start()
                .gap(theme::s_16())
                .child(self.app_list(cx))
                .child(self.actions_body(cx))
                .into_any_element(),
            Tab::Gestures => self.gestures_body(cx),
            Tab::Options => self.options_body(cx),
        };
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(theme::s_12())
            .child(tab_bar)
            .children(status)
            .child(body)
            .children(self.editor.clone())
    }
}
