// Ported from Atlas File Manager (https://github.com/neondeex/atlas-filemanager),
// crates/atlas-ui/src/ui/converter/mod.rs at af38de5. AGPL-3.0; copyright the Atlas authors.
// Changed for Arke: a GPUI entity of its own, `arke_convert::Job` for background runs, the
// format wheel from `arke_ui::convert_wheel`, and no extension or engine installers.

//! "Convert files": the format wheel with its Convert / Actions panel beside it.
//! `view.rs` draws it; the workspace opens it (`workspace/converter_overlay.rs`).

mod view;

use std::path::PathBuf;

use arke_convert::actions::{self, Action, ActionSettings};
use arke_convert::{ConversionOption, Event, Job, Plan, Report, Settings, Tools};
use arke_ui::convert_wheel::{ConvertWheel, WheelEvent};
use gpui::{
    Context, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent, PathPromptOptions, Pixels,
    Point, Subscription, Task, Window, prelude::*,
};
use rust_i18n::t;

/// What the panel asks of the window that shows it.
pub(crate) enum ConvertEvent {
    /// Gone: dismissed, or cancelled.
    Closed,
    /// Went to the corner while it works; the keyboard goes back to the folder.
    Backgrounded,
    /// Everything was written: the panel is done.
    Done {
        outputs: Vec<PathBuf>,
        notice: String,
        /// The folder the user picked, when not beside the originals.
        custom_dir: bool,
    },
    /// "Show results" after a run with failures.
    Show(Vec<PathBuf>),
    /// Nothing to convert to: pack the selection into a ZIP instead, each with "is a folder".
    Compress(Vec<(PathBuf, bool)>),
}

/// Which side of the wheel is showing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Convert,
    Actions,
}

enum Phase {
    Discovering,
    Choosing,
    Running {
        /// `None` while the plan is still being built.
        job: Option<Job>,
        done: usize,
        total: usize,
        current: PathBuf,
        cancelling: bool,
    },
    Finished(Report),
}

pub(crate) struct ConvertPanel {
    sources: Vec<PathBuf>,
    /// Which of `sources` are folders; filled in by the scan.
    folders: Vec<bool>,
    /// Where to open beside, in window coordinates.
    at: Point<Pixels>,
    focus: FocusHandle,
    phase: Phase,
    mode: Mode,
    tools: Tools,
    catalog: Vec<ConversionOption>,
    actions: Vec<Action>,
    settings: Settings,
    action_settings: ActionSettings,
    selected: usize,
    /// Sector under the pointer: previews in the panel, never commits.
    hovered: Option<usize>,
    /// Rebuilt when the side changes, so its opening animation runs again.
    wheel: Option<(Entity<ConvertWheel>, Subscription)>,
    wheel_scale: f32,
    minimized: bool,
    /// The scan, then the running job's events.
    task: Option<Task<()>>,
}

impl EventEmitter<ConvertEvent> for ConvertPanel {}

impl Focusable for ConvertPanel {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Drop for ConvertPanel {
    fn drop(&mut self) {
        if let Phase::Running { job: Some(job), .. } = &self.phase {
            job.cancel();
        }
    }
}

impl ConvertPanel {
    pub(crate) fn new(
        sources: Vec<PathBuf>,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let mut this = Self {
            sources,
            folders: Vec::new(),
            at,
            focus,
            phase: Phase::Discovering,
            mode: Mode::Convert,
            tools: Tools::default(),
            catalog: Vec::new(),
            actions: Vec::new(),
            settings: Settings::default(),
            action_settings: ActionSettings {
                edge: 1920,
                quality: 80,
                output_dir: None,
            },
            selected: 0,
            hovered: None,
            wheel: None,
            wheel_scale: 0.,
            minimized: false,
            task: None,
        };
        this.discover(cx);
        this
    }

    /// A job is under way: opening the converter again brings this one back.
    pub(crate) fn running(&self) -> bool {
        matches!(self.phase, Phase::Running { .. })
    }

    pub(crate) fn restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.minimized = false;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Looks for engines and routes off the UI thread.
    fn discover(&mut self, cx: &mut Context<Self>) {
        self.phase = Phase::Discovering;
        self.wheel = None;
        let sources = self.sources.clone();
        let scan = cx.background_spawn(async move {
            let tools = Tools::discover();
            let folders: Vec<bool> = sources.iter().map(|path| path.is_dir()).collect();
            // A folder has nothing to convert to, whatever its name ends in.
            let (catalog, actions) = if folders.contains(&true) {
                (Vec::new(), Vec::new())
            } else {
                (
                    arke_convert::targets(&sources, &tools),
                    actions::available(&sources, &tools, &Action::ALL),
                )
            };
            (tools, folders, catalog, actions)
        });
        self.task = Some(cx.spawn(async move |this, cx| {
            let (tools, folders, catalog, actions) = scan.await;
            // The panel may be closed by now: nothing to fill in then.
            let _ = this.update(cx, |this, cx| {
                this.tools = tools;
                this.folders = folders;
                this.catalog = catalog;
                this.actions = actions;
                // The Convert side, unless only Actions has something to offer.
                if this.catalog.is_empty() && !this.actions.is_empty() {
                    this.mode = Mode::Actions;
                }
                this.selected = 0;
                this.phase = Phase::Choosing;
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Sector count of the side that is showing.
    fn len(&self) -> usize {
        match self.mode {
            Mode::Convert => self.catalog.len(),
            Mode::Actions => self.actions.len(),
        }
    }

    /// The sector the panel describes.
    fn shown(&self) -> usize {
        self.hovered
            .unwrap_or(self.selected)
            .min(self.len().saturating_sub(1))
    }

    fn set_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        if self.mode != mode && matches!(self.phase, Phase::Choosing) {
            self.mode = mode;
            self.selected = 0;
            self.hovered = None;
            self.wheel = None;
            cx.notify();
        }
    }

    fn toggle_mode(&mut self, cx: &mut Context<Self>) {
        let next = match self.mode {
            Mode::Convert => Mode::Actions,
            Mode::Actions => Mode::Convert,
        };
        self.set_mode(next, cx);
    }

    fn on_wheel(
        &mut self,
        _: Entity<ConvertWheel>,
        event: &WheelEvent,
        cx: &mut Context<Self>,
    ) {
        match *event {
            WheelEvent::Hovered(index) => self.hovered = index,
            WheelEvent::Selected(index) => self.selected = index,
            WheelEvent::Activated(index) => {
                self.selected = index;
                self.start(cx);
            }
        }
        cx.notify();
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let modifiers = keystroke.modifiers;
        let key = keystroke.key.as_str();
        let choosing = matches!(self.phase, Phase::Choosing);
        let plain = !modifiers.alt && !modifiers.control && !modifiers.platform;
        // The keyboard takes over from a stale pointer preview.
        self.hovered = None;
        match key {
            "escape" => self.dismiss(cx),
            "left" if modifiers.alt => self.back(cx),
            "enter" if choosing => self.start(cx),
            "right" if modifiers.alt && choosing => self.start(cx),
            "m" if choosing && plain => self.toggle_mode(cx),
            _ if choosing && plain => {
                let Some(wheel) = self.wheel.as_ref().map(|(wheel, _)| wheel.clone()) else {
                    return;
                };
                let shift = modifiers.shift;
                if !wheel.update(cx, |wheel, cx| wheel.handle_key(key, shift, cx)) {
                    return;
                }
                self.selected = wheel.read(cx).selected();
            }
            _ => return,
        }
        // A key the panel used must not reach the folder underneath.
        window.prevent_default();
        cx.stop_propagation();
        cx.notify();
    }

    /// One step back: results → formats → closed.
    fn back(&mut self, cx: &mut Context<Self>) {
        match self.phase {
            Phase::Finished(_) => {
                self.phase = Phase::Choosing;
                self.hovered = None;
                cx.notify();
            }
            Phase::Running { .. } => {}
            _ => self.dismiss(cx),
        }
    }

    /// Closes, or while working moves to the corner.
    fn dismiss(&mut self, cx: &mut Context<Self>) {
        if self.running() {
            self.minimize(cx);
        } else {
            cx.emit(ConvertEvent::Closed);
        }
    }

    fn minimize(&mut self, cx: &mut Context<Self>) {
        self.minimized = true;
        cx.emit(ConvertEvent::Backgrounded);
        cx.notify();
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        if let Phase::Running {
            job, cancelling, ..
        } = &mut self.phase
        {
            *cancelling = true;
            if let Some(job) = job {
                job.cancel();
            }
            cx.notify();
        }
    }

    fn compress(&mut self, cx: &mut Context<Self>) {
        let targets = self
            .sources
            .iter()
            .cloned()
            .zip(self.folders.iter().copied())
            .collect();
        cx.emit(ConvertEvent::Compress(targets));
    }

    fn choose_directory(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(folder) = paths.into_iter().next() else {
                return;
            };
            // The panel may be closed by now: nothing to fill in then.
            let _ = this.update(cx, |this, cx| {
                this.settings.output_dir = Some(folder);
                cx.notify();
            });
        })
        .detach();
    }

    /// Runs what the wheel has selected.
    fn start(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.phase, Phase::Choosing) {
            return;
        }
        let sources = self.sources.clone();
        let tools = self.tools.clone();
        let Some(first) = sources.first().cloned() else {
            return;
        };
        // Building a plan touches the files, so it happens off the UI thread too.
        let job = match self.mode {
            Mode::Convert => {
                let Some(option) = self.catalog.get(self.selected).filter(|o| o.available()) else {
                    return;
                };
                let extension = option.target.extension;
                let settings = self.settings.clone();
                cx.background_spawn(async move {
                    let plan = Plan::build(&sources, extension, settings, tools)
                        .map_err(|error| format!("{error:#}"))?;
                    arke_convert::spawn(plan).map_err(|error| error.to_string())
                })
            }
            Mode::Actions => {
                let Some(action) = self.actions.get(self.selected).copied() else {
                    return;
                };
                let mut settings = self.action_settings.clone();
                settings.output_dir.clone_from(&self.settings.output_dir);
                cx.background_spawn(async move {
                    arke_convert::spawn_action(action, sources, settings, tools)
                        .map_err(|error| error.to_string())
                })
            }
        };
        self.phase = Phase::Running {
            job: None,
            done: 0,
            total: self.sources.len(),
            current: first.clone(),
            cancelling: false,
        };
        self.task = Some(cx.spawn(async move |this, cx| {
            let events = match job.await {
                Ok(job) => {
                    let events = job.events().clone();
                    let kept = this.update(cx, |this, _| this.adopt(job));
                    if kept.is_err() {
                        return;
                    }
                    events
                }
                Err(error) => {
                    let report = Report {
                        outcomes: vec![arke_convert::Outcome::Failed {
                            source: first,
                            error,
                        }],
                    };
                    // The panel may be closed by now: nothing to report to then.
                    let _ = this.update(cx, |this, cx| this.finish(report, cx));
                    return;
                }
            };
            while let Ok(event) = events.recv_async().await {
                let updated = this.update(cx, |this, cx| match event {
                    Event::Progress {
                        done: finished,
                        total: count,
                        source,
                    } => {
                        if let Phase::Running {
                            done,
                            total,
                            current,
                            ..
                        } = &mut this.phase
                            && finished >= *done
                        {
                            *done = finished;
                            *total = count;
                            *current = source;
                            cx.notify();
                        }
                    }
                    Event::Finished(report) => this.finish(report, cx),
                });
                if updated.is_err() {
                    return;
                }
            }
        }));
        self.minimize(cx);
    }

    /// Keeps the started job, so it can be cancelled.
    fn adopt(&mut self, started: Job) {
        if let Phase::Running {
            job, cancelling, ..
        } = &mut self.phase
        {
            if *cancelling {
                started.cancel();
            }
            *job = Some(started);
        } else {
            started.cancel();
        }
    }

    fn finish(&mut self, report: Report, cx: &mut Context<Self>) {
        let outputs = report.outputs();
        let errors = report.errors();
        if !errors.is_empty() {
            self.phase = Phase::Finished(report);
            self.minimized = false;
        } else if report.cancelled() > 0 {
            self.phase = Phase::Choosing;
            cx.emit(ConvertEvent::Done {
                outputs,
                notice: t!("convert.cancelled").into_owned(),
                custom_dir: false,
            });
        } else {
            let notice = match outputs.as_slice() {
                [one] => {
                    let name = one.file_name().unwrap_or_default().to_string_lossy();
                    t!("convert.done_single", name = name).into_owned()
                }
                _ => t!("convert.done_multi", count = outputs.len()).into_owned(),
            };
            self.phase = Phase::Choosing;
            cx.emit(ConvertEvent::Done {
                outputs,
                notice,
                custom_dir: self.settings.output_dir.is_some(),
            });
        }
        cx.notify();
    }
}
