//! ported from GestureSign Go (owner's own project): `view.go`.
//! Settings › Gestures: one stateful view with three tabs, Actions / Gestures / Options.
//!
//! The model, config, commands and action editor come from the other `gesture` files. Until
//! those land, [`stand_in`] has the few items this page uses; switching to the real ones is the
//! one `use self::stand_in as gest;` line below.

use std::cell::Cell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, ClickEvent, Context, Entity, Hsla, PathBuilder,
    PathPromptOptions, Pixels, Render, SharedString, Subscription, Window, canvas, deferred, div,
    point, prelude::*, px, svg,
};

use self::stand_in as gest;
use self::gest::{
    Action, ActionEditor, AppRule, COMMAND_KINDS, Command, Config, EditEvent, EditInit, Gesture,
};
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
                    .children(options),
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

fn paint_shape(window: &mut Window, bounds: Bounds<Pixels>, pts: &[[f32; 2]], w: f32) {
    if pts.len() < 2 {
        return;
    }
    let (ox, oy) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
    let (bw, bh) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    let scale = bw * 0.62;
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
            let kind = kind_of(&c.kind);
            let arg = kind
                .options
                .iter()
                .find(|(id, _)| *id == c.arg)
                .map_or(c.arg.as_str(), |(_, label)| *label);
            format!("{} {}", kind.label, arg).trim().to_owned()
        })
        .collect();
    if parts.is_empty() {
        "No commands yet".to_owned()
    } else {
        parts.join("  →  ")
    }
}

fn kind_of(id: &str) -> &'static gest::CommandKind {
    COMMAND_KINDS
        .iter()
        .find(|k| k.id == id)
        .unwrap_or(&COMMAND_KINDS[0])
}

// ---------------------------------------------------------------------------------------------
// The command editor: one command, a kind and what it needs.
// ---------------------------------------------------------------------------------------------

/// One command of an action: a kind drop-down and, by the kind, a text box or a drop-down of
/// options. The action editor holds one per command.
pub(crate) struct CommandEditor {
    cmd: Command,
    kind_open: bool,
    option_open: bool,
    arg: Entity<TextInput>,
    _sub: Subscription,
}

impl CommandEditor {
    pub(crate) fn new(cmd: Command, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let kind = kind_of(&cmd.kind);
        let arg = cx.new(|cx| {
            let mut input = TextInput::new(kind.hint, cx).key_stop();
            input.set_text(cmd.arg.clone(), cx);
            input
        });
        let sub = cx.subscribe_in(&arg, window, |this, input, event, _, cx| {
            if matches!(event, InputEvent::Changed) {
                this.cmd.arg = input.read(cx).text().to_owned();
                cx.notify();
            }
        });
        Self {
            cmd,
            kind_open: false,
            option_open: false,
            arg,
            _sub: sub,
        }
    }

    /// The command as edited.
    pub(crate) fn command(&self, _cx: &App) -> Command {
        self.cmd.clone()
    }

    fn set_kind(&mut self, id: &str, cx: &mut Context<Self>) {
        let kind = kind_of(id);
        self.cmd.kind = kind.id.to_owned();
        self.cmd.arg = kind.options.first().map(|(id, _)| (*id).to_owned()).unwrap_or_default();
        let text = self.cmd.arg.clone();
        self.arg.update(cx, |input, cx| {
            input.set_text(text, cx);
            input.set_placeholder(kind.hint, cx);
        });
    }
}

impl Render for CommandEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let kind = kind_of(&self.cmd.kind);
        let view = cx.entity();
        let kinds: Vec<String> = COMMAND_KINDS.iter().map(|k| k.label.to_owned()).collect();
        let at = COMMAND_KINDS.iter().position(|k| k.id == kind.id).unwrap_or(0);
        let kind_select = {
            let (v1, v2) = (view.clone(), view.clone());
            select(
                "cmd-kind",
                &kinds,
                at,
                self.kind_open,
                Rc::new(move |_: &mut Window, cx: &mut App| {
                    v1.update(cx, |this, cx| {
                        this.kind_open = !this.kind_open;
                        cx.notify();
                    });
                }),
                Rc::new(move |ix: usize, _: &mut Window, cx: &mut App| {
                    v2.update(cx, |this, cx| {
                        this.kind_open = false;
                        this.set_kind(COMMAND_KINDS[ix].id, cx);
                        cx.notify();
                    });
                }),
            )
        };
        let argument: Option<AnyElement> = if !kind.options.is_empty() {
            let labels: Vec<String> = kind.options.iter().map(|(_, l)| (*l).to_owned()).collect();
            let chosen = kind
                .options
                .iter()
                .position(|(id, _)| *id == self.cmd.arg)
                .unwrap_or(0);
            let (v1, v2) = (view.clone(), view);
            Some(select(
                "cmd-option",
                &labels,
                chosen,
                self.option_open,
                Rc::new(move |_: &mut Window, cx: &mut App| {
                    v1.update(cx, |this, cx| {
                        this.option_open = !this.option_open;
                        cx.notify();
                    });
                }),
                Rc::new(move |ix: usize, _: &mut Window, cx: &mut App| {
                    v2.update(cx, |this, cx| {
                        this.option_open = false;
                        this.cmd.arg = kind_of(&this.cmd.kind).options[ix].0.to_owned();
                        cx.notify();
                    });
                }),
            ))
        } else if kind.id == "touchkb" {
            None
        } else {
            Some(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(field(&self.arg, window, cx))
                    .into_any_element(),
            )
        };
        div()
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

const TRAIL_COLORS: [&str; 8] = [
    "#828fff", "#ef4444", "#f59e0b", "#eab308", "#22c55e", "#14b8a6", "#3b82f6", "#ec4899",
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
}

impl GesturesPage {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (cfg, problem) = gest::load();
        let exe_input = cx.new(|cx| TextInput::new("chrome.exe", cx).key_stop());
        let timeout = cx.new(|cx| {
            let mut input = TextInput::new("0", cx).key_stop();
            input.set_text(cfg.initial_timeout.to_string(), cx);
            input
        });
        let color = cx.new(|cx| {
            let mut input = TextInput::new("#828fff", cx).key_stop();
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

    /// A line for the status bar: what the last stroke did.
    pub(crate) fn set_last(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        self.last = Some(text.into());
        self.err = None;
        self.unknown = None;
        cx.notify();
    }

    pub(crate) fn set_error(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        self.err = Some(text.into());
        cx.notify();
    }

    /// A finished stroke, already normalized, drawn on `exe` while [`Self::wants_stroke`].
    pub(crate) fn take_stroke(&mut self, points: Vec<[f32; 2]>, cx: &mut Context<Self>) {
        if let Some(editor) = &self.editor {
            editor.update(cx, |editor, cx| editor.set_drawn(points, cx));
            return;
        }
        if let Some(id) = self.recording.take() {
            if let Some(g) = self.cfg.gestures.iter_mut().find(|g| g.id == id) {
                g.points = points;
                self.last = Some(format!("Recorded “{}”", g.name));
            }
            self.commit(cx);
        }
    }

    /// The last stroke that matched nothing, so the status line can offer an action for it.
    pub(crate) fn set_unknown(&mut self, points: Vec<[f32; 2]>, exe: String, cx: &mut Context<Self>) {
        self.unknown = Some((points, exe));
        self.last = None;
        cx.notify();
    }

    // ---- changes ----

    /// Hands the config on (hook options, the file) and redraws.
    fn commit(&mut self, cx: &mut Context<Self>) {
        if let Err(e) = gest::apply_config(&self.cfg, cx) {
            self.err = Some(format!("Could not save: {e}"));
        }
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
        self.recording = Some(id);
        self.sync_names(window, cx);
        self.commit(cx);
    }

    fn delete_gesture(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.cfg.gestures.retain(|g| g.id != id);
        if self.recording.as_deref() == Some(id) {
            self.recording = None;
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
        let task = cx.background_executor().spawn(async move { running_apps() });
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
                match event {
                    EditEvent::Saved(cfg) => {
                        this.cfg = cfg.clone();
                        this.sync_names(window, cx);
                        this.commit(cx);
                    }
                    EditEvent::Closed => {}
                }
                this.editor = None;
                this.editor_sub = None;
                cx.notify();
            },
        ));
        self.editor = Some(editor);
        self.unknown = None;
        cx.notify();
    }

    fn export(&mut self, cx: &mut Context<Self>) {
        let dir = home_dir();
        let chosen = cx.prompt_for_new_path(&dir, Some("Arke-gestures.json"));
        let json = serde_json::to_string_pretty(&self.cfg);
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = chosen.await else {
                return;
            };
            let result = json
                .map_err(|e| e.to_string())
                .and_then(|json| std::fs::write(&path, json).map_err(|e| e.to_string()));
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(()) => this.set_last(format!("Exported to {}", path.display()), cx),
                    Err(e) => this.set_error(format!("Could not export: {e}"), cx),
                }
            });
        })
        .detach();
    }

    fn import(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |this, cx| this.read_import(&path, cx));
        })
        .detach();
    }

    /// Reads a GestureSign `.ges` or a JSON backup, and asks what to do with it.
    fn read_import(&mut self, path: &std::path::Path, cx: &mut Context<Self>) {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let is_ges = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("ges"));
        let read: Result<(Config, Vec<String>), String> = if is_ges {
            gest::read_ges(path).map(|(gestures, mut apps, notes)| {
                if apps.first().is_none_or(|r| !r.exe.is_empty()) {
                    apps.insert(0, AppRule::default());
                }
                let mut config = self.cfg.clone();
                config.gestures = gestures;
                config.apps = apps;
                (config, notes)
            })
        } else {
            std::fs::read_to_string(path)
                .map_err(|e| e.to_string())
                .and_then(|text| serde_json::from_str::<Config>(&text).map_err(|e| e.to_string()))
                .map(|config| (config, Vec::new()))
        };
        match read {
            Ok((config, notes)) => {
                self.pending = Some(PendingImport {
                    name,
                    config,
                    notes,
                });
            }
            Err(e) => self.err = Some(format!("Not a usable file: {e}")),
        }
        cx.notify();
    }

    fn apply_import(&mut self, merge: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pending) = self.pending.take() else {
            return;
        };
        let mut config = pending.config;
        if merge {
            config = gest::merge_config(&self.cfg, &config);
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

fn home_dir() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn parse_hex(text: &str) -> Option<u32> {
    let digits = text.strip_prefix('#')?;
    (digits.len() == 6)
        .then(|| u32::from_str_radix(digits, 16).ok())
        .flatten()
}

/// The programs that have a window, by exe name, sorted.
fn running_apps() -> Vec<String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        let Ok(out) = std::process::Command::new("tasklist")
            .args(["/v", "/fo", "csv", "/nh"])
            .creation_flags(0x0800_0000)
            .output()
        else {
            return Vec::new();
        };
        let text = String::from_utf8_lossy(&out.stdout);
        let mut exes: Vec<String> = text
            .lines()
            .filter_map(|line| {
                let fields: Vec<&str> = line.trim().trim_matches('"').split("\",\"").collect();
                let exe = fields.first()?;
                let title = fields.last()?;
                (!title.is_empty()
                    && *title != "N/A"
                    && exe.to_ascii_lowercase().ends_with(".exe")
                    && !exe.eq_ignore_ascii_case("arke.exe"))
                .then(|| (*exe).to_owned())
            })
            .collect();
        exes.sort_by_key(|e| e.to_ascii_lowercase());
        exes.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
        exes
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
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
                                this.open_editor(0, None, stroke, window, cx);
                            })),
                    )
                })
                .child(
                    IconButton::new("gest-status-hide", Icon::Close, "Hide message")
                        .size(IconButtonSize::Small)
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.err = None;
                            this.last = None;
                            this.unknown = None;
                            cx.notify();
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
                        IconButton::new("gest-add-app", Icon::Plus, "Add a program")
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
                            .truncate()
                            .text_size(theme::fs_12())
                            .text_color(theme::signal())
                            .child(SharedString::from(summary(&action.commands))),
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
                    this.recording = None;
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
                        this.recording = Some(rec_id.clone());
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
                    |this, _: &ClickEvent, _, cx| this.export(cx),
                )))
                .child(Button::new("gest-import", "Import…").on_click(cx.listener(
                    |this, _: &ClickEvent, _, cx| this.import(cx),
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

// ---------------------------------------------------------------------------------------------
// What this page needs from the other gesture files, as they are written to the shared API.
// Replace this module (the `use self::stand_in as gest;` line above) with the real paths once
// they are on main.
// ---------------------------------------------------------------------------------------------

mod stand_in {
    use std::path::{Path, PathBuf};

    use gpui::{App, Context, EventEmitter, IntoElement, Render, Window, div};
    use serde::{Deserialize, Serialize};

    #[derive(Clone, Debug, Default, Serialize, Deserialize)]
    pub struct Gesture {
        pub id: String,
        pub name: String,
        pub points: Vec<[f32; 2]>,
    }

    #[derive(Clone, Debug, Default, Serialize, Deserialize)]
    pub struct Command {
        pub kind: String,
        pub arg: String,
    }

    #[derive(Clone, Debug, Default, Serialize, Deserialize)]
    pub struct Action {
        pub name: String,
        pub gesture: String,
        pub commands: Vec<Command>,
    }

    #[derive(Clone, Debug, Default, Serialize, Deserialize)]
    pub struct AppRule {
        #[serde(default)]
        pub name: String,
        #[serde(default)]
        pub exe: String,
        #[serde(default, rename = "matchBy")]
        pub match_by: String,
        #[serde(default)]
        pub regex: bool,
        #[serde(default)]
        pub ignore: bool,
        #[serde(default)]
        pub actions: Vec<Action>,
    }

    impl AppRule {
        pub fn label(&self) -> &str {
            if self.name.is_empty() { &self.exe } else { &self.name }
        }
    }

    #[derive(Clone, Debug, Serialize, Deserialize)]
    pub struct Config {
        pub enabled: bool,
        pub button: String,
        #[serde(rename = "showTrail")]
        pub show_trail: bool,
        #[serde(rename = "trailColor")]
        pub trail_color: String,
        #[serde(rename = "trailWidth")]
        pub trail_width: i32,
        #[serde(rename = "trailOpacity")]
        pub trail_opacity: i32,
        #[serde(rename = "initialTimeout")]
        pub initial_timeout: i32,
        #[serde(rename = "ignoreFullScreen")]
        pub ignore_full_screen: bool,
        pub gestures: Vec<Gesture>,
        pub apps: Vec<AppRule>,
    }

    impl Default for Config {
        fn default() -> Self {
            Self {
                enabled: true,
                button: "right".into(),
                show_trail: true,
                trail_color: "#828fff".into(),
                trail_width: 9,
                trail_opacity: 80,
                initial_timeout: 0,
                ignore_full_screen: true,
                gestures: Vec::new(),
                apps: vec![AppRule::default()],
            }
        }
    }

    pub struct CommandKind {
        pub id: &'static str,
        pub label: &'static str,
        pub hint: &'static str,
        pub options: &'static [(&'static str, &'static str)],
    }

    pub static COMMAND_KINDS: &[CommandKind] = &[
        CommandKind { id: "keys", label: "Keyboard shortcut", hint: "ctrl+w", options: &[] },
        CommandKind { id: "run", label: "Run / open", hint: "notepad", options: &[] },
    ];

    fn path() -> PathBuf {
        std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_default()
            .join("Arke")
            .join("gesture")
            .join("gestures.json")
    }

    pub fn load() -> (Config, Option<String>) {
        match std::fs::read_to_string(path()) {
            Ok(text) => match serde_json::from_str(&text) {
                Ok(config) => (config, None),
                Err(e) => (Config::default(), Some(format!("Could not read the config: {e}"))),
            },
            Err(_) => (Config::default(), None),
        }
    }

    pub fn apply_config(config: &Config, _cx: &mut App) -> Result<(), String> {
        let path = path();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let json = serde_json::to_string_pretty(config).map_err(|e| e.to_string())?;
        std::fs::write(path, json).map_err(|e| e.to_string())
    }

    pub fn read_ges(_: &Path) -> Result<(Vec<Gesture>, Vec<AppRule>, Vec<String>), String> {
        Err("GestureSign files are not supported yet".into())
    }

    pub fn merge_config(dst: &Config, src: &Config) -> Config {
        let mut out = dst.clone();
        out.gestures.extend(src.gestures.iter().cloned());
        out.apps.extend(src.apps.iter().skip(1).cloned());
        out
    }

    pub struct EditInit {
        pub config: Config,
        pub rule: usize,
        pub index: Option<usize>,
        pub stroke: Option<Vec<[f32; 2]>>,
        pub stroke_exe: String,
    }

    pub enum EditEvent {
        Saved(Config),
        Closed,
    }

    pub struct ActionEditor;

    impl ActionEditor {
        pub fn new(_: EditInit, _: &mut Window, _: &mut Context<Self>) -> Self {
            Self
        }

        pub fn set_drawn(&mut self, _: Vec<[f32; 2]>, _: &mut Context<Self>) {}
    }

    impl EventEmitter<EditEvent> for ActionEditor {}

    impl Render for ActionEditor {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }
}
