// Ported from Atlas File Manager (https://github.com/neondeex/atlas-filemanager),
// crates/atlas-ui/src/ui/converter/mod.rs at af38de5. AGPL-3.0; copyright the Atlas authors.
// Changed for Arke: a GPUI entity of its own, `arke_convert::Job` for background runs, the
// format wheel from `arke_ui::convert_wheel`, Arke's own engine folder and downloads, and Arke's
// settings for the Actions side.

//! "Convert files": the format wheel with its Convert / Actions panel beside it.
//! `view.rs` draws it; the workspace opens it (`workspace/converter_overlay.rs`).

mod view;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use arke_convert::actions::{self, Action, ActionSettings};
use arke_convert::engines::{self, Progress};
use arke_convert::extensions::{self, ExtensionCommand, Prompt};
use arke_convert::{ConversionOption, Event, Job, Plan, Report, Settings, Tool, Tools};
use arke_ui::convert_wheel::{ConvertWheel, WheelEvent};
use gpui::{
    Context, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent, PathPromptOptions, Pixels,
    Point, Subscription, Task, Window, prelude::*,
};
use rust_i18n::t;

use crate::settings::SettingsStore;
use crate::text_input::{InputEvent, TextInput};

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

/// One sector of the Actions side: a built-in action, or a command an extension added.
#[derive(Clone, Debug)]
enum RingAction {
    Native(Action),
    Extension(ExtensionCommand),
}

impl RingAction {
    /// Tells the same action apart after a rescan.
    fn key(&self) -> String {
        match self {
            Self::Native(action) => action.id().to_owned(),
            Self::Extension(command) => command.id.clone(),
        }
    }
}

enum Phase {
    Discovering,
    Choosing,
    /// An extension command that asks for values first.
    Prompting {
        command: ExtensionCommand,
        inputs: Vec<(Prompt, Entity<TextInput>, Subscription)>,
        /// The first field takes the keyboard when it is drawn.
        focus_first: bool,
    },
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

/// An engine being installed.
struct PackageJob {
    tool: Tool,
    cancel: Arc<AtomicBool>,
    progress: Progress,
}

enum InstallEvent {
    Progress(Progress),
    Finished(Result<(), String>),
}

pub(crate) struct ConvertPanel {
    sources: Vec<PathBuf>,
    /// Which of `sources` are folders; filled in by the scan.
    folders: Vec<bool>,
    /// Where to open beside, in window coordinates.
    at: Point<Pixels>,
    /// When it opened: the wheel and the panel come in over the first half second.
    opened: Instant,
    focus: FocusHandle,
    phase: Phase,
    mode: Mode,
    /// The user switched sides; a rescan keeps their choice.
    mode_chosen: bool,
    tools: Tools,
    catalog: Vec<ConversionOption>,
    actions: Vec<RingAction>,
    /// The built-in actions Settings leaves on.
    enabled: Vec<Action>,
    settings: Settings,
    action_settings: ActionSettings,
    /// Where engines are installed, and what could be installed for this selection.
    engines_dir: Option<PathBuf>,
    locked: Vec<Tool>,
    package: Option<PackageJob>,
    package_error: Option<String>,
    install_task: Option<Task<()>>,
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
        if let Some(package) = &self.package {
            package.cancel.store(true, Ordering::Relaxed);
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
        let prefs = SettingsStore::global(cx).read(cx).settings.clone();
        let enabled = Action::ALL
            .into_iter()
            .filter(|action| prefs.convert_action_shown(action.id()))
            .collect();
        let mut this = Self {
            sources,
            folders: Vec::new(),
            at,
            opened: Instant::now(),
            focus,
            phase: Phase::Discovering,
            mode: if prefs.convert_open_actions {
                Mode::Actions
            } else {
                Mode::Convert
            },
            mode_chosen: false,
            tools: Tools::default(),
            catalog: Vec::new(),
            actions: Vec::new(),
            enabled,
            settings: Settings::default(),
            action_settings: ActionSettings {
                edge: prefs.convert_resize_edge.clamp(16, 16384),
                quality: prefs.convert_jpeg_quality.clamp(10, 100),
                output_dir: None,
            },
            engines_dir: engines::directory(),
            locked: Vec::new(),
            package: None,
            package_error: None,
            install_task: None,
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

    /// Which sector is picked, in a way that outlives a rescan.
    fn selection_key(&self) -> Option<String> {
        match self.mode {
            Mode::Convert => self
                .catalog
                .get(self.selected)
                .map(|option| option.target.extension.to_owned()),
            Mode::Actions => self.actions.get(self.selected).map(RingAction::key),
        }
    }

    /// Looks for engines and routes off the UI thread.
    fn discover(&mut self, cx: &mut Context<Self>) {
        let keep = self.selection_key();
        self.phase = Phase::Discovering;
        self.wheel = None;
        let sources = self.sources.clone();
        let enabled = self.enabled.clone();
        let root = self.engines_dir.clone();
        let extensions_dir = crate::paths::local_dir().map(|dir| dir.join("extensions"));
        let scan = cx.background_spawn(async move {
            let managed = root.as_deref().map(engines::installed).unwrap_or_default();
            let tools = Tools::discover_with(managed.clone());
            let folders: Vec<bool> = sources.iter().map(|path| path.is_dir()).collect();
            // A folder has nothing to convert to, whatever its name ends in.
            let (catalog, native, locked) = if folders.contains(&true) {
                (Vec::new(), Vec::new(), Vec::new())
            } else {
                let installable: Vec<Tool> = engines::PACKAGES
                    .iter()
                    .map(|package| package.tool)
                    .filter(|tool| engines::package(*tool).is_some() && !tools.has(*tool))
                    .collect();
                (
                    arke_convert::targets(&sources, &tools),
                    actions::available(&sources, &tools, &enabled),
                    arke_convert::locked_engines(
                        &sources,
                        &tools,
                        &tools.installed(),
                        &installable,
                    ),
                )
            };
            let selection: Vec<(PathBuf, bool)> = sources.iter().cloned().zip(folders.clone()).collect();
            let commands = extensions_dir
                .map(|dir| extensions::ring_commands(&dir, &selection, &managed))
                .unwrap_or_default();
            (tools, folders, catalog, native, commands, locked)
        });
        self.task = Some(cx.spawn(async move |this, cx| {
            let (tools, folders, catalog, native, commands, locked) = scan.await;
            // The panel may be closed by now: nothing to fill in then.
            let _ = this.update(cx, |this, cx| {
                this.tools = tools;
                this.folders = folders;
                this.catalog = catalog;
                this.locked = locked;
                this.actions = native
                    .into_iter()
                    .map(RingAction::Native)
                    .chain(commands.into_iter().map(RingAction::Extension))
                    .collect();
                if !this.mode_chosen {
                    // The preferred side, unless it has nothing to offer.
                    this.mode = match this.mode {
                        Mode::Actions if this.actions.is_empty() => Mode::Convert,
                        Mode::Convert if this.catalog.is_empty() && !this.actions.is_empty() => {
                            Mode::Actions
                        }
                        mode => mode,
                    };
                }
                this.selected = keep
                    .and_then(|key| match this.mode {
                        Mode::Convert => this
                            .catalog
                            .iter()
                            .position(|option| option.target.extension == key),
                        Mode::Actions => this.actions.iter().position(|a| a.key() == key),
                    })
                    .unwrap_or(0);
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
            self.mode_chosen = true;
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
        // The fields of a command's questions take their own keys.
        if matches!(self.phase, Phase::Prompting { .. }) {
            return;
        }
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
            "i" if modifiers.alt && choosing => self.activate_engine(cx),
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

    /// One step back: results or questions → formats → closed.
    fn back(&mut self, cx: &mut Context<Self>) {
        match self.phase {
            Phase::Finished(_) | Phase::Prompting { .. } => {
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

    /// Alt+I: installs the engine the picked format is missing.
    fn activate_engine(&mut self, cx: &mut Context<Self>) {
        if self.mode != Mode::Convert {
            return;
        }
        let missing = self
            .catalog
            .get(self.selected)
            .and_then(|option| option.missing.first())
            .copied();
        if let Some(tool) = missing {
            self.install_engine(tool, cx);
        }
    }

    /// Downloads and installs `tool`'s package on a worker, shown in the panel as it goes.
    fn install_engine(&mut self, tool: Tool, cx: &mut Context<Self>) {
        if self.package.is_some() || !matches!(self.phase, Phase::Choosing) {
            return;
        }
        let (Some(package), Some(root)) = (engines::package(tool), self.engines_dir.clone()) else {
            return;
        };
        let cancel = Arc::new(AtomicBool::new(false));
        self.package = Some(PackageJob {
            tool,
            cancel: Arc::clone(&cancel),
            progress: Progress::Download {
                bytes: 0,
                total: package.download_bytes,
            },
        });
        self.package_error = None;
        let (sender, events) = flume::unbounded();
        crate::platform::spawn_thread("arke-convert-engine", move || {
            let progress = sender.clone();
            let result = engines::install(
                package,
                &root,
                &cancel,
                |url, file, report| {
                    crate::platform::http::get_resumed_via(
                        url,
                        file,
                        &mut |done, _| report(done),
                        None,
                    )
                    .map_err(|error| error.to_string())
                },
                |step| {
                    // Nobody listening any more is fine.
                    let _ = progress.send(InstallEvent::Progress(step));
                },
            );
            let _ = sender.send(InstallEvent::Finished(result.map(|_| ())));
        });
        self.install_task = Some(cx.spawn(async move |this, cx| {
            while let Ok(event) = events.recv_async().await {
                let last = matches!(event, InstallEvent::Finished(_));
                // The panel may be closed by now: the worker is told to stop on drop.
                if this
                    .update(cx, |this, cx| this.on_install(event, cx))
                    .is_err()
                    || last
                {
                    return;
                }
            }
        }));
        cx.notify();
    }

    fn on_install(&mut self, event: InstallEvent, cx: &mut Context<Self>) {
        match event {
            InstallEvent::Progress(step) => {
                if let Some(package) = &mut self.package {
                    package.progress = step;
                }
            }
            InstallEvent::Finished(result) => {
                let cancelled = self
                    .package
                    .take()
                    .is_some_and(|package| package.cancel.load(Ordering::Relaxed));
                match result {
                    Ok(()) => {
                        self.package_error = None;
                        // The engine is there now: its formats join the wheel.
                        self.discover(cx);
                    }
                    Err(error) if !cancelled => self.package_error = Some(error),
                    Err(_) => {}
                }
            }
        }
        cx.notify();
    }

    fn cancel_install(&mut self, cx: &mut Context<Self>) {
        if let Some(package) = &self.package {
            package.cancel.store(true, Ordering::Relaxed);
            cx.notify();
        }
    }

    /// Runs what the wheel has selected.
    fn start(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.phase, Phase::Choosing) {
            return;
        }
        let sources = self.sources.clone();
        let tools = self.tools.clone();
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
            Mode::Actions => match self.actions.get(self.selected).cloned() {
                Some(RingAction::Native(action)) => {
                    let mut settings = self.action_settings.clone();
                    settings.output_dir.clone_from(&self.settings.output_dir);
                    cx.background_spawn(async move {
                        arke_convert::spawn_action(action, sources, settings, tools)
                            .map_err(|error| error.to_string())
                    })
                }
                Some(RingAction::Extension(command)) if !command.prompts.is_empty() => {
                    self.ask(command, cx);
                    return;
                }
                Some(RingAction::Extension(command)) => {
                    self.run_command(command, HashMap::new(), cx);
                    return;
                }
                None => return,
            },
        };
        self.begin(job, cx);
    }

    /// Asks for the values a command wants before it runs.
    fn ask(&mut self, command: ExtensionCommand, cx: &mut Context<Self>) {
        let inputs = command
            .prompts
            .iter()
            .map(|prompt| {
                let input = cx.new(|cx| {
                    let mut input = TextInput::new(prompt.label.clone(), cx);
                    input.set_text(prompt.default.clone(), cx);
                    input
                });
                let events = cx.subscribe(&input, Self::on_prompt_input);
                (prompt.clone(), input, events)
            })
            .collect();
        self.phase = Phase::Prompting {
            command,
            inputs,
            focus_first: true,
        };
        cx.notify();
    }

    /// Enter in a field runs the command; Esc goes back.
    fn on_prompt_input(
        &mut self,
        _: Entity<TextInput>,
        event: &InputEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Confirm => self.run_prompted(cx),
            InputEvent::Cancel => self.back(cx),
            InputEvent::Changed => {}
        }
    }

    fn run_prompted(&mut self, cx: &mut Context<Self>) {
        let Phase::Prompting {
            command, inputs, ..
        } = &self.phase
        else {
            return;
        };
        let answers: HashMap<String, String> = inputs
            .iter()
            .map(|(prompt, input, _)| (prompt.name.clone(), input.read(cx).text().to_owned()))
            .collect();
        let command = command.clone();
        self.run_command(command, answers, cx);
    }

    fn run_command(
        &mut self,
        command: ExtensionCommand,
        answers: HashMap<String, String>,
        cx: &mut Context<Self>,
    ) {
        let sources = self.sources.clone();
        let job = cx.background_spawn(async move {
            arke_convert::spawn_command(command, sources, answers)
                .map_err(|error| error.to_string())
        });
        self.begin(job, cx);
    }

    /// Follows a job that is being started: progress, then its report.
    fn begin(&mut self, job: Task<Result<Job, String>>, cx: &mut Context<Self>) {
        let Some(first) = self.sources.first().cloned() else {
            return;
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
            let acting = self.mode == Mode::Actions;
            let notice = match outputs.as_slice() {
                [one] => {
                    let name = one.file_name().unwrap_or_default().to_string_lossy();
                    if acting {
                        t!("convert.action_done_single", name = name).into_owned()
                    } else {
                        t!("convert.done_single", name = name).into_owned()
                    }
                }
                // A command that writes nothing we can name: it ran.
                [] => t!("convert.action_done").into_owned(),
                _ if acting => t!("convert.action_done_multi", count = outputs.len()).into_owned(),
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
