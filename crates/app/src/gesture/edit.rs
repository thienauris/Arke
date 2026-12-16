//! ported from GestureSign Go (owner's own project)
//!
//! The action dialog (GestureSign's "Action setting"): name, the app it applies to, the gesture
//! (an existing one, or a new one drawn on the pad with the left button or with the gesture
//! button), and the commands. It edits a copy of the config and hands the whole updated config
//! back with [`EditEvent::Saved`]; the page replaces its own and saves it.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    App, Bounds, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable, Hsla,
    KeyBinding, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PathBuilder, Pixels,
    Subscription, Window, actions, anchored, canvas, deferred, div, point, prelude::*, px,
};

use super::model::{Action, AppRule, Command, Config, Gesture};
use super::page::CommandEditor;
use super::recognize::{MAX_DISTANCE, normalize, shape_distance};
use crate::assets::Icon;
use crate::components::{
    Button, ButtonVariant, Dialog, DialogButtons, DialogWidth, Dropdown, DropdownOption, IconButton,
    error_line,
};
use crate::net_dialog::{field, label};
use crate::text_input::{InputEvent, TextInput};
use crate::theme;

actions!(gesture_edit, [EditCancel]);

const CONTEXT: &str = "GestureEdit";

/// Escape closes the dialog (call once at start-up, with the other key bindings).
pub(crate) fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("escape", EditCancel, Some(CONTEXT))]);
}

/// What the page opens the dialog with.
pub(crate) struct EditInit {
    /// A copy of the config: the dialog edits it and returns it in [`EditEvent::Saved`].
    pub config: Config,
    /// The rule (index in `config.apps`; 0 is the global one) of the action edited, or the one
    /// preselected for a new action.
    pub rule: usize,
    /// The action edited (index in that rule's actions); `None` for a new one.
    pub index: Option<usize>,
    /// A normalized stroke to start from (the "unknown stroke" suggestion).
    pub stroke: Option<Vec<[f32; 2]>>,
    /// The program that stroke was drawn over ("" when unknown); it is offered as an app.
    pub stroke_exe: String,
}

/// What the dialog tells the page.
#[derive(Clone, Debug)]
pub(crate) enum EditEvent {
    /// Saved (or deleted): the whole updated config.
    Saved(Config),
    /// Cancelled.
    Closed,
}

impl EventEmitter<EditEvent> for ActionEditor {}

/// The label of the global rule.
pub(crate) const GLOBAL_LABEL: &str = "Global (all apps)";

/// How a rule is named in lists: its name, else its program.
pub(crate) fn rule_label(r: &AppRule) -> String {
    r.label().to_owned()
}

// ---------------------------------------------------------------- logic (no UI)

fn dist(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// The id of the gesture a normalized drawing is clearly the same as.
pub(crate) fn match_shape(gestures: &[Gesture], pts: &[[f32; 2]]) -> Option<String> {
    let mut best = None;
    let mut best_d = MAX_DISTANCE * 0.6;
    for g in gestures {
        let d = shape_distance(pts, &g.points);
        if d < best_d {
            best = Some(g.id.clone());
            best_d = d;
        }
    }
    best
}

/// How many actions use gesture `id`.
pub(crate) fn uses(cfg: &Config, id: &str) -> usize {
    cfg.apps.iter().flat_map(|r| &r.actions).filter(|a| a.gesture == id).count()
}

fn gesture_name(cfg: &Config, id: &str) -> String {
    cfg.gestures.iter().find(|g| g.id == id).map(|g| g.name.clone()).unwrap_or_default()
}

fn new_id() -> String {
    let mut n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let mut s = Vec::new();
    while n > 0 {
        s.push(char::from_digit((n % 36) as u32, 36).unwrap_or('0'));
        n /= 36;
    }
    s.push('g');
    s.iter().rev().collect()
}

/// The program names the dialog offers besides the config's rules: the one under the stroke.
fn app_options(cfg: &Config, extra: &[&str]) -> Vec<String> {
    let mut opts = vec![GLOBAL_LABEL.to_owned()];
    opts.extend(cfg.apps.iter().skip(1).map(rule_label));
    for e in extra {
        if !e.is_empty() && !opts.iter().any(|o| o == e) {
            opts.push((*e).to_owned());
        }
    }
    opts
}

/// What the dialog saves.
pub(crate) struct Save {
    /// The rule edited (when `index` is set).
    pub rule: usize,
    /// The action edited; `None` for a new one.
    pub index: Option<usize>,
    /// The action's gesture when the dialog opened.
    pub orig: String,
    pub points: Vec<[f32; 2]>,
    /// The existing gesture the points are, if any.
    pub matched: Option<String>,
    pub gesture_name: String,
    pub name: String,
    /// For a new action: the app label chosen ([`GLOBAL_LABEL`] or a rule's label or a new exe).
    pub app: String,
    pub cmds: Vec<Command>,
}

/// Writes the dialog back. A new shape becomes a new gesture, or replaces the action's own
/// gesture when no other action uses it, as a redraw in GestureSign does. Returns the rule to
/// show and the saved action's name.
pub(crate) fn apply(cfg: &mut Config, s: Save) -> (usize, String) {
    let gname = s.gesture_name.trim().to_owned();
    let gid = if let Some(id) = s.matched {
        id
    } else {
        let own = s.index.is_some()
            && uses(cfg, &s.orig) == 1
            && cfg.gestures.iter().any(|g| g.id == s.orig);
        if own {
            let g = cfg.gestures.iter_mut().find(|g| g.id == s.orig).expect("checked above");
            g.points = s.points;
            if !gname.is_empty() {
                g.name = gname;
            }
            g.id.clone()
        } else {
            let mut gname = gname;
            if gname.is_empty() {
                gname = s.name.trim().to_owned();
            }
            if gname.is_empty() {
                gname = format!("Gesture {}", cfg.gestures.len() + 1);
            }
            let g = Gesture { id: new_id(), name: gname, points: s.points };
            let id = g.id.clone();
            cfg.gestures.push(g);
            id
        }
    };
    let mut name = s.name.trim().to_owned();
    if name.is_empty() {
        name = gesture_name(cfg, &gid);
    }
    let mut ri = s.rule;
    match s.index {
        Some(i) => {
            if let Some(act) = cfg.apps.get_mut(ri).and_then(|r| r.actions.get_mut(i)) {
                act.name = name.clone();
                act.gesture = gid;
                act.commands = s.cmds;
            }
        }
        None => {
            ri = 0;
            if s.app != GLOBAL_LABEL {
                ri = match cfg.apps.iter().skip(1).position(|r| r.exe == s.app || rule_label(r) == s.app) {
                    Some(p) => p + 1,
                    None => {
                        cfg.apps.push(AppRule { exe: s.app.clone(), ..Default::default() });
                        cfg.apps.len() - 1
                    }
                };
            }
            cfg.apps[ri].actions.push(Action { name: name.clone(), gesture: gid, commands: s.cmds });
        }
    }
    (ri, name)
}

// ---------------------------------------------------------------- the dialog

/// Side of the drawing pad, in px at 100%.
const PAD: f32 = 168.0;

pub(crate) struct ActionEditor {
    cfg: Config,
    rule: usize,
    index: Option<usize>,
    orig: String,
    /// The normalized gesture; `None` until drawn.
    points: Option<Vec<[f32; 2]>>,
    /// The points were drawn in this dialog (not the action's own).
    redrawn: bool,
    /// The existing gesture the points are.
    matched: Option<String>,
    app: String,
    stroke_exe: String,
    error: Option<String>,
    choosing: bool,
    focus: FocusHandle,
    name: Entity<TextInput>,
    gesture_name: Entity<TextInput>,
    cmds: Vec<Entity<CommandEditor>>,
    /// The "Add app" panel under "Applies to": a program typed, or picked from the running ones.
    add_app_open: bool,
    /// The small menu of the "Only in an app…" chip, and when a press outside shut it (the
    /// press on the chip comes right after and must not open it again).
    only_in_menu: bool,
    only_in_shut: Option<std::time::Instant>,
    add_input: Entity<TextInput>,
    running: Vec<String>,
    /// The stroke on the pad, in px from its corner.
    pad: Vec<[f32; 2]>,
    drawing: bool,
    pad_bounds: Rc<Cell<Bounds<Pixels>>>,
    _inputs: [Subscription; 3],
}

impl Focusable for ActionEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl ActionEditor {
    pub(crate) fn new(init: EditInit, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let EditInit { config, rule, index, stroke, stroke_exe } = init;
        let act = index.and_then(|i| config.apps.get(rule)?.actions.get(i)).cloned();
        let orig = act.as_ref().map(|a| a.gesture.clone()).unwrap_or_default();
        let mut points = None;
        let mut matched = None;
        if let Some(g) = config.gestures.iter().find(|g| g.id == orig && !orig.is_empty()) {
            points = Some(g.points.clone());
            matched = Some(g.id.clone());
        }
        let mut redrawn = false;
        if let Some(s) = stroke {
            matched = match_shape(&config.gestures, &s);
            points = Some(s);
            redrawn = true;
        }
        let app = if index.is_none() && rule > 0 {
            config.apps.get(rule).map(rule_label).unwrap_or_else(|| GLOBAL_LABEL.to_owned())
        } else {
            GLOBAL_LABEL.to_owned()
        };
        let name_text = act.as_ref().map(|a| a.name.clone()).unwrap_or_default();
        let name = cx.new(|cx| {
            let mut i = TextInput::new("e.g. Close tab", cx);
            i.set_text(name_text, cx);
            i
        });
        let gesture_name = cx.new(|cx| TextInput::new("New gesture name, e.g. Letter Z", cx));
        let add_input = cx.new(|cx| TextInput::new("chrome.exe", cx));
        let inputs = [
            cx.subscribe_in(&name, window, Self::on_input),
            cx.subscribe_in(&gesture_name, window, Self::on_input),
            cx.subscribe_in(&add_input, window, |t, _, e, _, cx| match e {
                InputEvent::Confirm => t.add_typed_app(cx),
                InputEvent::Cancel => {
                    t.add_app_open = false;
                    cx.notify();
                }
                InputEvent::Changed => {}
            }),
        ];
        // A new action starts with "Open app", the usual thing a gesture is for.
        let cmds = match act.as_ref().map(|a| a.commands.clone()).filter(|c| !c.is_empty()) {
            Some(list) => list.into_iter().map(|c| cx.new(|cx| CommandEditor::new(c, window, cx))).collect(),
            None => vec![cx.new(|cx| CommandEditor::blank(window, cx))],
        };
        window.focus(&name.focus_handle(cx), cx);
        let rule = if index.is_some() { rule } else { 0 };
        Self {
            cfg: config,
            rule,
            index,
            orig,
            points,
            redrawn,
            matched,
            app,
            stroke_exe,
            error: None,
            choosing: false,
            focus: cx.focus_handle(),
            name,
            gesture_name,
            cmds,
            add_app_open: false,
            only_in_menu: false,
            only_in_shut: None,
            add_input,
            running: Vec::new(),
            pad: Vec::new(),
            drawing: false,
            pad_bounds: Rc::default(),
            _inputs: inputs,
        }
    }

    fn on_input(&mut self, _: &Entity<TextInput>, e: &InputEvent, _: &mut Window, cx: &mut Context<Self>) {
        match e {
            InputEvent::Confirm => self.save(cx),
            InputEvent::Cancel => cx.emit(EditEvent::Closed),
            InputEvent::Changed => {}
        }
    }

    /// Uses a normalized drawing as the action's gesture (`None`: it was too short).
    fn take(&mut self, pts: Option<Vec<[f32; 2]>>, cx: &mut Context<Self>) {
        match pts {
            None => self.error = Some("Stroke too short, draw it longer".to_owned()),
            Some(p) => {
                self.matched = match_shape(&self.cfg.gestures, &p);
                self.points = Some(p);
                self.redrawn = true;
                self.error = None;
                self.choosing = false;
            }
        }
        cx.notify();
    }

    /// A stroke drawn with the gesture button anywhere on screen while the dialog is open
    /// (raw points, as the hook sends them).
    pub(crate) fn set_drawn(&mut self, raw: Vec<[f32; 2]>, cx: &mut Context<Self>) {
        self.take(normalize(&raw), cx);
    }

    /// As [`Self::set_drawn`], for points the hook's owner already normalized.
    pub(crate) fn set_drawn_normalized(&mut self, pts: Vec<[f32; 2]>, cx: &mut Context<Self>) {
        self.take(Some(pts), cx);
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(points) = self.points.clone() else {
            self.error = Some("Draw a gesture first".to_owned());
            cx.notify();
            return;
        };
        if let Some(problem) = self.command_problem(cx) {
            self.error = Some(problem);
            cx.notify();
            return;
        }
        let cmds: Vec<Command> = self.cmds.iter().map(|c| c.read(cx).command(cx)).collect();
        let mut cfg = self.cfg.clone();
        let _ = apply(
            &mut cfg,
            Save {
                rule: self.rule,
                index: self.index,
                orig: self.orig.clone(),
                points,
                matched: self.matched.clone(),
                gesture_name: self.gesture_name.read(cx).text().to_owned(),
                name: self.name.read(cx).text().to_owned(),
                app: self.app.clone(),
                cmds,
            },
        );
        cx.emit(EditEvent::Saved(cfg));
    }

    fn delete(&mut self, cx: &mut Context<Self>) {
        let (Some(i), mut cfg) = (self.index, self.cfg.clone()) else { return };
        if let Some(r) = cfg.apps.get_mut(self.rule).filter(|r| i < r.actions.len()) {
            r.actions.remove(i);
        }
        cx.emit(EditEvent::Saved(cfg));
    }

    /// "Add app": the system's Open file box for the program's .exe; its file name becomes the
    /// rule, chosen at once.
    fn browse_app(&mut self, window: &Window, cx: &mut Context<Self>) {
        let owner = crate::shell::window_ref(window);
        let task = cx.background_executor().spawn(async move {
            super::apps::pick_file(owner, "Choose the program", "Programs (*.exe)", "*.exe")
        });
        cx.spawn(async move |this, cx| {
            let Ok(Some(path)) = task.await else {
                return;
            };
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let _ = this.update(cx, |this, cx| this.pick_app(&name, cx));
        })
        .detach();
    }

    /// For the pictures of `--gesture-shots`: the first command opens this program.
    pub(crate) fn preview_app(&mut self, path: &str, cx: &mut Context<Self>) {
        if let Some(c) = self.cmds.first() {
            c.update(cx, |c, cx| c.preview_app(path, cx));
        }
    }

    /// A program for the action to apply to: it becomes a rule of its own when saved.
    fn pick_app(&mut self, exe: &str, cx: &mut Context<Self>) {
        let exe = exe.trim();
        if !exe.is_empty() {
            self.app = exe.to_owned();
        }
        self.add_app_open = false;
        cx.notify();
    }

    fn add_typed_app(&mut self, cx: &mut Context<Self>) {
        let exe = self.add_input.read(cx).text().to_owned();
        self.add_input.update(cx, |i, cx| i.set_text("", cx));
        self.pick_app(&exe, cx);
    }

    /// Looks up the programs that have a window now (off the UI thread).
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

    /// For the pictures of `--gesture-shots`: the first command's app picker open.
    pub(crate) fn preview_app_chooser(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(c) = self.cmds.first() {
            c.update(cx, |c, cx| c.preview_chooser(window, cx));
        }
    }

    /// What keeps the action from being saved: a command that could never work.
    fn command_problem(&self, cx: &App) -> Option<String> {
        self.cmds.iter().find_map(|c| c.read(cx).problem())
    }

    fn add_command(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cmds.push(cx.new(|cx| CommandEditor::blank(window, cx)));
        cx.notify();
    }

    // ---- the pad

    fn pad_pos(&self, p: gpui::Point<Pixels>) -> [f32; 2] {
        let o = self.pad_bounds.get().origin;
        [f32::from(p.x - o.x), f32::from(p.y - o.y)]
    }

    fn pad_down(&mut self, e: &MouseDownEvent, cx: &mut Context<Self>) {
        self.drawing = true;
        self.pad = vec![self.pad_pos(e.position)];
        cx.notify();
    }

    fn pad_move(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        if !self.drawing {
            return;
        }
        if e.pressed_button != Some(MouseButton::Left) {
            self.pad_up(cx);
            return;
        }
        let q = self.pad_pos(e.position);
        if self.pad.last().is_none_or(|l| dist(*l, q) >= 1.5) {
            self.pad.push(q);
            cx.notify();
        }
    }

    fn pad_up(&mut self, cx: &mut Context<Self>) {
        if !self.drawing {
            return;
        }
        self.drawing = false;
        let raw = std::mem::take(&mut self.pad);
        if let Some(p) = normalize(&raw) {
            self.take(Some(p), cx); // a click draws nothing
        } else {
            if raw.len() > 3 {
                self.error = Some("Stroke too short, draw it longer".to_owned());
            }
            cx.notify();
        }
    }

    fn draw_pad(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let size = theme::scaled_px(PAD);
        let live = self.pad.clone();
        let pts = self.points.clone();
        let bounds = self.pad_bounds.clone();
        let line: Hsla = theme::signal().into();
        let dot: Hsla = theme::text().into();
        let border = if self.points.is_none() { theme::signal_line() } else { theme::line() };
        div()
            .id("gesture-pad")
            .debug_selector(|| "gesture-pad".to_owned())
            .size(size)
            .flex_none()
            .rounded(theme::r_8())
            .border_1()
            .border_color(border)
            .bg(theme::surface())
            .cursor_crosshair()
            .on_mouse_down(MouseButton::Left, cx.listener(|t, e: &MouseDownEvent, _, cx| t.pad_down(e, cx)))
            .on_mouse_move(cx.listener(|t, e: &MouseMoveEvent, _, cx| t.pad_move(e, cx)))
            .on_mouse_up(MouseButton::Left, cx.listener(|t, _: &MouseUpEvent, _, cx| t.pad_up(cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|t, _: &MouseUpEvent, _, cx| t.pad_up(cx)))
            .child(
                canvas(
                    move |b, _, _| bounds.set(b),
                    move |b, (), window, _| {
                        let w = f32::from(b.size.width);
                        let at = |x: f32, y: f32| point(b.origin.x + px(x), b.origin.y + px(y));
                        let (path, head): (Vec<_>, bool) = if live.len() > 1 {
                            (live.iter().map(|q| at(q[0], q[1])).collect(), false)
                        } else if let Some(p) = pts.as_ref().filter(|p| p.len() > 1) {
                            let s = w * 0.62;
                            (p.iter().map(|q| at(w / 2. + q[0] * s, w / 2. + q[1] * s)).collect(), true)
                        } else {
                            return;
                        };
                        let stroke = |window: &mut Window, v: &[gpui::Point<Pixels>], color: Hsla| {
                            let mut pb = PathBuilder::stroke(px(3.));
                            pb.add_polygon(v, false);
                            if let Ok(p) = pb.build() {
                                window.paint_path(p, color);
                            }
                        };
                        stroke(window, &path, line);
                        if head && path.len() > 3 {
                            let a = path[0];
                            // start mark
                            stroke(window, &[point(a.x - px(2.), a.y), point(a.x + px(2.), a.y)], dot);
                            // arrowhead along the last points
                            let end = path[path.len() - 1];
                            let from = path[path.len().saturating_sub(4)];
                            let (dx, dy) = (f32::from(end.x - from.x), f32::from(end.y - from.y));
                            let l = dx.hypot(dy);
                            if l > 0. {
                                let (dx, dy) = (dx / l * 9., dy / l * 9.);
                                let arm = |sx: f32, sy: f32| point(end.x - px(dx + sx), end.y - px(dy + sy));
                                stroke(window, &[arm(dy, -dx), end, arm(-dy, dx)], line);
                            }
                        }
                    },
                )
                .size_full(),
            )
    }

    fn chip(&self, id: String, text: String, selected: bool) -> Button {
        Button::new(id, text).variant(if selected { ButtonVariant::Primary } else { ButtonVariant::Standard })
    }
}

impl Render for ActionEditor {
    #[expect(clippy::too_many_lines, reason = "one dialog, laid out top to bottom")]
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title = if self.index.is_some() { "Edit action" } else { "New action" };

        // The gesture column.
        let gesture_col = {
            let col = div().flex().flex_col().gap(theme::s_8()).flex_1().min_w_0();
            let col = match (&self.points, &self.matched) {
                (None, _) => col
                    .child(div().font_weight(theme::FW_STRONG).child("Draw a gesture"))
                    .child(div().text_size(theme::fs_12()).text_color(theme::text_muted()).child(
                        "Draw with the left button in the box, or hold the gesture button and draw anywhere.",
                    )),
                (Some(_), Some(id)) => {
                    let n = gesture_name(&self.cfg, id);
                    let col = if self.redrawn {
                        col.child(div().font_weight(theme::FW_STRONG).child(format!("Reusing gesture \"{n}\"")))
                            .child(
                                div().text_size(theme::fs_12()).text_color(theme::text_muted()).child(
                                    "This shape matches an existing gesture, so it is shared with it.",
                                ),
                            )
                    } else {
                        col.child(div().font_weight(theme::FW_STRONG).child(format!("Gesture \"{n}\"")))
                    };
                    col
                }
                (Some(_), None) => {
                    col.child(div().font_weight(theme::FW_STRONG).child("New gesture")).child(field(&self.gesture_name, window, cx))
                }
            };
            col.child(
                div()
                    .flex()
                    .gap(theme::s_8())
                    .child(Button::new("gesture-redraw", "Redraw").on_click(cx.listener(
                        |t, _: &ClickEvent, _, cx| {
                            t.points = None;
                            t.matched = None;
                            t.redrawn = true;
                            t.choosing = false;
                            cx.notify();
                        },
                    )))
                    .child(Button::new("gesture-choose", "Choose existing").on_click(cx.listener(
                        |t, _: &ClickEvent, _, cx| {
                            t.choosing = !t.choosing;
                            cx.notify();
                        },
                    ))),
            )
            .when(self.choosing, |d| {
                d.child(div().flex().flex_wrap().gap(theme::s_4()).children(
                    self.cfg.gestures.iter().map(|g| {
                        let (id, pts) = (g.id.clone(), g.points.clone());
                        self.chip(format!("gesture-pick-{}", g.id), g.name.clone(), self.matched.as_deref() == Some(g.id.as_str()))
                            .on_click(cx.listener(move |t, _: &ClickEvent, _, cx| {
                                t.points = Some(pts.clone());
                                t.matched = Some(id.clone());
                                t.redrawn = true;
                                t.choosing = false;
                                t.error = None;
                                cx.notify();
                            }))
                    }),
                ))
            })
        };

        // Which app (new actions only).
        let apps = app_options(&self.cfg, &[&self.app, &self.stroke_exe]);
        let add_panel = (self.index.is_none() && self.add_app_open).then(|| {
            let running: Vec<_> = self
                .running
                .iter()
                .take(40)
                .enumerate()
                .map(|(i, exe)| {
                    let v = exe.clone();
                    div()
                        .id(("gesture-running", i))
                        .h(theme::h_ctl_sm())
                        .px(theme::s_8())
                        .flex()
                        .items_center()
                        .rounded(theme::r_4())
                        .cursor_pointer()
                        .text_size(theme::fs_12())
                        .hover(|s| s.bg(theme::wash()))
                        .on_click(cx.listener(move |t, _: &ClickEvent, _, cx| t.pick_app(&v, cx)))
                        .child(exe.clone())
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
                        .flex()
                        .gap(theme::s_8())
                        .child(div().flex_1().min_w_0().child(field(&self.add_input, window, cx)))
                        .child(Button::new("gesture-add-app-ok", "Add").variant(ButtonVariant::Primary).on_click(
                            cx.listener(|t, _: &ClickEvent, _, cx| t.add_typed_app(cx)),
                        )),
                )
                .child(div().text_size(theme::fs_12()).text_color(theme::text_subtle()).child(
                    if self.running.is_empty() { "Looking for running programs…" } else { "Or pick a running program" },
                ))
                .child(
                    div()
                        .id("gesture-running-list")
                        .max_h(theme::scaled_px(160.))
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .children(running),
                )
        });
        // One quiet chip for the rest: a program's .exe, or one that is running now.
        let only_in_chip = {
            let open = self.only_in_menu;
            let menu = open.then(|| {
                let view = cx.entity();
                let browse = cx.listener(|t, _: &ClickEvent, window, cx| {
                    t.only_in_menu = false;
                    t.browse_app(window, cx);
                });
                let running = cx.listener(|t, _: &ClickEvent, _, cx| {
                    t.only_in_menu = false;
                    t.add_app_open = true;
                    t.load_running(cx);
                    cx.notify();
                });
                deferred(
                    div().absolute().top(theme::h_ctl_sm() + theme::s_4()).left_0().child(
                        Dropdown::new("gesture-only-in-menu", 2)
                            .min_w(theme::scaled_px(220.))
                            .child(DropdownOption::new("gesture-only-in-exe", "Browse for .exe…").on_click(browse))
                            .child(DropdownOption::new("gesture-only-in-running", "Pick a running program").on_click(running))
                            .into_div()
                            .on_mouse_down_out(move |_, _, cx| {
                                view.update(cx, |t, cx| {
                                    if t.only_in_menu {
                                        t.only_in_menu = false;
                                        t.only_in_shut = Some(std::time::Instant::now());
                                        cx.notify();
                                    }
                                });
                            }),
                    ),
                )
                .with_priority(10)
            });
            div()
                .relative()
                .child(
                    Button::new("gesture-only-in", "Only in an app…").icon(Icon::Window).on_click(cx.listener(
                        |t, _: &ClickEvent, _, cx| {
                            let shut = t
                                .only_in_shut
                                .is_some_and(|at| at.elapsed() < std::time::Duration::from_millis(300));
                            if !shut {
                                t.only_in_menu = !t.only_in_menu;
                            }
                            cx.notify();
                        },
                    )),
                )
                .children(menu)
        };
        let app_row = self.index.is_none().then(|| {
            div().flex().flex_col().gap(theme::s_4()).child(label("Works in")).child(
                div().text_size(theme::fs_12()).text_color(theme::text_subtle()).child("Where this gesture works"),
            ).child(
                div().flex().flex_wrap().gap(theme::s_4()).children(apps.into_iter().enumerate().map(|(i, a)| {
                    let selected = a == self.app;
                    let v = a.clone();
                    self.chip(format!("gesture-app-{i}"), a, selected).on_click(cx.listener(
                        move |t, _: &ClickEvent, _, cx| {
                            t.app.clone_from(&v);
                            cx.notify();
                        },
                    ))
                }))
                .child(only_in_chip),
            )
            .children(add_panel)
        });

        let cmd_rows: Vec<_> = self
            .cmds
            .iter()
            .enumerate()
            .map(|(j, c)| {
                div()
                    .flex()
                    .items_center()
                    .gap(theme::s_8())
                    .child(div().flex_1().min_w_0().child(c.clone()))
                    .when(self.cmds.len() > 1, |d| {
                        d.child(
                            IconButton::new(format!("gesture-cmd-del-{j}"), Icon::Trash, format!("Remove command {}", j + 1))
                                .on_click(cx.listener(move |t, _: &ClickEvent, _, cx| {
                                    if j < t.cmds.len() {
                                        t.cmds.remove(j);
                                    }
                                    cx.notify();
                                })),
                        )
                    })
            })
            .collect();

        let viewport = window.viewport_size();
        let problem = self.command_problem(cx);
        let dialog = Dialog::new("gesture-edit", title)
            .width(DialogWidth::Form)
            .key_context(CONTEXT)
            .focus_scope(&self.focus)
            .on_action(cx.listener(|_, _: &EditCancel, _, cx| cx.emit(EditEvent::Closed)))
            .max_h(window.viewport_size().height - theme::s_32())
            .child(
                div()
                    .id("gesture-edit-body")
                    .flex()
                    .flex_col()
                    .gap(theme::dialog_gap())
                    .min_h_0()
                    .overflow_y_scroll()
            .child(
                        div()
                            .flex()
                            .gap(theme::s_16())
                            .child(self.draw_pad(cx))
                            .child(gesture_col),
                    )
                    .child(div().flex().flex_col().gap(theme::s_4()).child(label("Action name")).child(field(&self.name, window, cx)))
                    .children(app_row)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(theme::s_8())
                            .child(label("Commands"))
                            .children(cmd_rows)
                            .child(div().flex().child(
                                Button::new("gesture-cmd-add", "Add command").icon(Icon::Plus).on_click(cx.listener(
                                    |t, _: &ClickEvent, w, cx| t.add_command(w, cx),
                                )),
                            )),
                    )
                    .when(self.index.is_some(), |d| {
                        d.child(div().flex().child(
                            Button::new("gesture-delete", "Delete action")
                                .variant(ButtonVariant::DangerOutline)
                                .on_click(cx.listener(|t, _: &ClickEvent, _, cx| t.delete(cx))),
                        ))
                    })
                    .when_some(self.error.clone(), |d, e| d.child(error_line(e)))
            )
            .children(problem.clone().map(error_line))
            .buttons(DialogButtons::new(
                Button::new("gesture-edit-cancel", "Cancel")
                    .on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(EditEvent::Closed))),
                Button::new("gesture-edit-save", "Save")
                    .disabled(self.points.is_none() || problem.is_some())
                    .on_click(cx.listener(|t, _: &ClickEvent, _, cx| t.save(cx))),
            ))
            .viewport(viewport);
        // The veil is the window's size and the dialog is centered in it, not in the page (which
        // may be taller than the window): the footer is always on screen.
        deferred(anchored().position(point(px(0.), px(0.))).child(dialog)).with_priority(2)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dirs(d: &str) -> Vec<[f32; 2]> {
        let mut p = vec![[0.0, 0.0]];
        for c in d.chars() {
            let mut q = *p.last().unwrap();
            match c {
                'U' => q[1] -= 100.,
                'D' => q[1] += 100.,
                'L' => q[0] -= 100.,
                _ => q[0] += 100.,
            }
            p.push(q);
        }
        p
    }

    fn shape(d: &str) -> Vec<[f32; 2]> {
        // dense, like a hand drawing
        let base = dirs(d);
        let mut out = Vec::new();
        for w in base.windows(2) {
            for i in 0..20 {
                let t = i as f32 / 20.;
                out.push([w[0][0] + (w[1][0] - w[0][0]) * t, w[0][1] + (w[1][1] - w[0][1]) * t]);
            }
        }
        out.push(*base.last().unwrap());
        out
    }

    fn base() -> Config {
        let mut c = Config::default_config();
        c.gestures.clear();
        c.apps.clear();
        c.gestures.push(Gesture { id: "down-right".into(), name: "Down then right".into(), points: normalize(&shape("DR")).unwrap() });
        c.gestures.push(Gesture { id: "up".into(), name: "Up".into(), points: normalize(&shape("U")).unwrap() });
        c.apps.push(AppRule::default());
        c.apps[0].actions.push(Action {
            name: "Close tab".into(),
            gesture: "down-right".into(),
            commands: vec![Command { kind: "keys".into(), arg: "ctrl+w".into() }],
        });
        c
    }

    fn save(c: &Config, pts: Vec<[f32; 2]>) -> Save {
        Save {
            rule: 0,
            index: None,
            orig: String::new(),
            matched: match_shape(&c.gestures, &pts),
            points: pts,
            gesture_name: String::new(),
            name: String::new(),
            app: GLOBAL_LABEL.into(),
            cmds: vec![Command { kind: "run".into(), arg: "calc".into() }],
        }
    }

    #[test]
    fn known_shape_is_matched_and_new_one_is_not() {
        let c = base();
        assert_eq!(match_shape(&c.gestures, &normalize(&shape("DR")).unwrap()).as_deref(), Some("down-right"));
        assert_eq!(match_shape(&c.gestures, &normalize(&shape("RDRU")).unwrap()), None);
    }

    #[test]
    fn new_action_with_new_shape_makes_a_gesture() {
        let mut c = base();
        let pts = normalize(&shape("RDRU")).unwrap();
        let mut s = save(&c, pts);
        s.gesture_name = "Letter Z".into();
        s.name = "Calculator".into();
        let (ri, name) = apply(&mut c, s);
        let act = c.apps[ri].actions.last().unwrap();
        assert_eq!((ri, name.as_str(), act.name.as_str()), (0, "Calculator", "Calculator"));
        assert_eq!(gesture_name(&c, &act.gesture), "Letter Z");
        assert_eq!(c.gestures.len(), 3);
    }

    #[test]
    fn empty_names_fall_back() {
        let mut c = base();
        let s = save(&c, normalize(&shape("RDRU")).unwrap());
        let (ri, name) = apply(&mut c, s);
        assert_eq!(name, "Gesture 3");
        assert_eq!(c.apps[ri].actions.last().unwrap().name, "Gesture 3");
    }

    #[test]
    fn known_shape_is_reused() {
        let mut c = base();
        let s = save(&c, normalize(&shape("DR")).unwrap());
        let (ri, _) = apply(&mut c, s);
        assert_eq!(c.apps[ri].actions.last().unwrap().gesture, "down-right");
        assert_eq!(c.gestures.len(), 2);
    }

    #[test]
    fn redraw_replaces_a_gesture_only_this_action_uses() {
        let mut c = base();
        let pts = normalize(&shape("DRU")).unwrap();
        let s = Save {
            rule: 0,
            index: Some(0),
            orig: "down-right".into(),
            points: pts.clone(),
            matched: None,
            gesture_name: String::new(),
            name: "Close tab".into(),
            app: GLOBAL_LABEL.into(),
            cmds: vec![Command { kind: "keys".into(), arg: "ctrl+w+shift".into() }],
        };
        apply(&mut c, s);
        assert_eq!(c.gestures.len(), 2);
        assert_eq!(c.gestures[0].points, pts);
        assert_eq!(c.apps[0].actions[0].commands[0].arg, "ctrl+w+shift");
    }

    #[test]
    fn redraw_makes_a_new_gesture_when_others_share_it() {
        let mut c = base();
        c.apps[0].actions.push(Action { name: "Other".into(), gesture: "down-right".into(), commands: vec![] });
        let s = Save {
            rule: 0,
            index: Some(0),
            orig: "down-right".into(),
            points: normalize(&shape("DRU")).unwrap(),
            matched: None,
            gesture_name: String::new(),
            name: "Close tab".into(),
            app: GLOBAL_LABEL.into(),
            cmds: vec![],
        };
        apply(&mut c, s);
        assert_eq!(c.gestures.len(), 3);
        assert_eq!(c.apps[0].actions[1].gesture, "down-right");
        assert_ne!(c.apps[0].actions[0].gesture, "down-right");
    }

    #[test]
    fn new_action_for_an_app_gets_its_own_rule_once() {
        let mut c = base();
        let mut s = save(&c, normalize(&shape("RDRU")).unwrap());
        s.app = "chrome.exe".into();
        let (ri, _) = apply(&mut c, s);
        assert_eq!((ri, c.apps[1].exe.as_str(), c.apps[1].actions.len()), (1, "chrome.exe", 1));
        let mut s = save(&c, normalize(&shape("U")).unwrap());
        s.app = "chrome.exe".into();
        let (ri, _) = apply(&mut c, s);
        assert_eq!((ri, c.apps.len(), c.apps[1].actions.len()), (1, 2, 2));
    }

    #[test]
    fn app_options_list_global_rules_and_the_stroke_program() {
        let mut c = base();
        c.apps.push(AppRule { exe: "chrome.exe".into(), ..Default::default() });
        assert_eq!(app_options(&c, &["chrome.exe", "code.exe", ""]), [GLOBAL_LABEL, "chrome.exe", "code.exe"]);
    }

    #[test]
    fn ids_are_distinct_enough() {
        assert!(new_id().starts_with('g') && new_id().len() > 4);
    }
}
