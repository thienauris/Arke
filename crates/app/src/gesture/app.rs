//! Gestures wired up in the resident Arke: config, hook, stroke handling, tray line.
//! ported from GestureSign Go (owner's own project): `main.go`.
//!
//! The state is process-wide (the hook thread, the stroke thread and the Settings page all use
//! it), kept behind one mutex. Strokes arrive on the hook's stroke thread, never on the UI thread;
//! actions run on a thread of their own.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use gpui::App;
use parking_lot::Mutex;

use super::commands::{Host, run_commands};
use super::config;
use super::hook::{self, HookOpts};
use super::model::{Command, Config, Target};
use super::recognize::{normalize, recognize};

/// `set_recording` with this id sends the next stroke to the edit box's drawing pad.
pub const EDIT_REC: &str = "__edit__";

/// A stroke no gesture matched, kept for the page ("make an action from it").
#[derive(Clone, Debug)]
pub struct UnknownStroke {
    pub points: Vec<[f32; 2]>,
    pub exe: String,
}

type EditSink = std::sync::Arc<dyn Fn(Vec<[f32; 2]>) + Send + Sync>;

struct State {
    cfg: Config,
    /// Gesture id being drawn, `EDIT_REC`, or none.
    recording: Option<String>,
    paused_until: Option<Instant>,
    unknown: Option<UnknownStroke>,
    /// What happened last, for the page's status line.
    last: String,
    err: String,
    edit_sink: Option<EditSink>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
/// Bumped by each pause, so only the last one's timer re-checks.
static PAUSE_GEN: AtomicU64 = AtomicU64::new(0);

fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.lock().as_mut().map(f)
}

/// The hook catches the button while gestures are on, and while a gesture is being drawn.
fn sync(st: &State) {
    let paused = st.paused_until.is_some_and(|t| Instant::now() < t);
    hook::set_opts(HookOpts::from(&st.cfg));
    hook::set_enabled((st.cfg.enabled && !paused) || st.recording.is_some());
}

/// Starts Gestures in the resident Arke. Once per process, UI thread.
pub(crate) fn init(_cx: &mut App) {
    let (cfg, note) = config::load();
    if let Some(n) = &note {
        log::warn!("gestures: {n}");
    }
    let st = State {
        cfg,
        recording: None,
        paused_until: None,
        unknown: None,
        last: String::new(),
        err: note.unwrap_or_default(),
        edit_sink: None,
    };
    sync(&st);
    *STATE.lock() = Some(st);
    hook::start(on_stroke);
    log::info!("gestures: started");
}

/// A copy of the config in use; the default one before `init`.
pub fn config() -> Config {
    with(|s| s.cfg.clone()).unwrap_or_else(Config::default_config)
}

/// Replaces the config (the page, an import), tells the hook and saves it.
pub fn apply(c: &Config) {
    let saved = config::save(c);
    with(|s| {
        s.cfg = c.clone();
        if let Err(e) = &saved {
            s.err = e.clone();
        }
        sync(s);
    });
}

/// As [`apply`], for callers holding the app.
pub fn apply_config(c: &Config, _cx: &mut App) {
    apply(c);
}

/// Gesture id to record the next stroke into, `EDIT_REC`, or `None`.
pub fn set_recording(id: Option<String>) {
    with(|s| {
        s.recording = id;
        sync(s);
    });
}

pub fn recording() -> Option<String> {
    with(|s| s.recording.clone()).flatten()
}

/// Where strokes go while `EDIT_REC` is the recording (points normalized).
pub fn set_edit_sink(sink: Option<EditSink>) {
    with(|s| s.edit_sink = sink);
}

/// The last stroke nothing matched.
pub fn unknown_stroke() -> Option<UnknownStroke> {
    with(|s| s.unknown.clone()).flatten()
}

pub fn clear_unknown() {
    with(|s| s.unknown = None);
}

/// The status line (what the last stroke did) and the last error.
pub fn status() -> (String, String) {
    with(|s| (s.last.clone(), s.err.clone())).unwrap_or_default()
}

pub fn clear_error() {
    with(|s| s.err.clear());
}

pub fn is_on() -> bool {
    with(|s| s.cfg.enabled).unwrap_or(false)
}

pub fn set_enabled(on: bool) {
    let mut c = config();
    c.enabled = on;
    apply(&c);
}

/// The tray's "Gestures" line and whether it is on; `None` while Gestures is not running.
pub(crate) fn tray_line() -> Option<(String, bool)> {
    with(|s| ("Gestures".to_owned(), s.cfg.enabled))
}

/// The tray's "Gestures" line was chosen: switch them on or off.
pub(crate) fn toggle(_cx: &mut App) {
    set_enabled(!is_on());
}

struct AppHost;

impl Host for AppHost {
    fn pause(&self, secs: u32) {
        let gen_ = PAUSE_GEN.fetch_add(1, Ordering::SeqCst) + 1;
        let d = Duration::from_secs(u64::from(secs));
        with(|s| {
            s.paused_until = Some(Instant::now() + d);
            s.last = format!("Gestures paused for {secs} s");
            sync(s);
        });
        std::thread::spawn(move || {
            std::thread::sleep(d + Duration::from_millis(50));
            if PAUSE_GEN.load(Ordering::SeqCst) == gen_ {
                with(|s| sync(s));
            }
        });
    }

    fn notify(&self, text: &str) {
        log::info!("gestures: {text}");
        with(|s| s.last = text.to_owned());
    }
}

/// Why a gesture that matched has no action here: its action lives in another app's scope
/// (or gestures are off in this app), or it has none at all.
pub(crate) fn no_action_message(cfg: &Config, t: &Target, gesture: &str, name: &str, score: f32, where_: &str) -> String {
    let elsewhere: Vec<String> = cfg
        .apps
        .iter()
        .skip(1)
        .filter(|r| !r.matches(t) && r.actions.iter().any(|a| a.gesture == gesture))
        .map(|r| r.label().to_owned())
        .collect();
    if !elsewhere.is_empty() {
        return format!("{name} matched, but its action only works in {}", elsewhere.join(", "));
    }
    if cfg.apps.iter().skip(1).any(|r| r.ignore && r.matches(t)) {
        return format!("{name} matched, but gestures are off in {}", t.exe);
    }
    format!("{name} ({:.0}% match){where_}: no action assigned", score * 100.0)
}

/// An action whose command could never work: "Gesture 10: Shortcut keys is empty".
pub(crate) fn run_problem(name: &str, cmds: &[super::model::Command]) -> Option<String> {
    super::commands::first_problem(cmds).map(|p| format!("{name}: {p}"))
}

/// A finished drag, on the hook's stroke thread: records it, or runs the matching action.
fn on_stroke(stroke: Vec<[f32; 2]>, target: Target) {
    enum Next {
        Nothing,
        Edit(Vec<[f32; 2]>),
        Run(String, Vec<super::model::Command>),
    }
    let next = with(|s| {
        match s.recording.take() {
            Some(rec) if rec == EDIT_REC => {
                return match normalize(&stroke) {
                    Some(p) => {
                        sync(s);
                        Next::Edit(p)
                    }
                    None => {
                        // Too short: still waiting for a real one.
                        s.recording = Some(rec);
                        s.last = "Stroke too short, draw a longer one".into();
                        Next::Nothing
                    }
                };
            }
            Some(id) => {
                let Some(p) = normalize(&stroke) else {
                    s.recording = Some(id);
                    s.last = "Stroke too short, draw a longer one".into();
                    return Next::Nothing;
                };
                sync(s);
                if let Some(g) = s.cfg.gestures.iter_mut().find(|g| g.id == id) {
                    g.points = p;
                    s.last = format!("Recorded the shape for \"{}\"", g.name);
                    if let Err(e) = config::save(&s.cfg) {
                        s.err = e;
                    }
                    sync(s);
                }
                return Next::Nothing;
            }
            None => {}
        }
        let Some((ix, score)) = recognize(&s.cfg.gestures, &stroke) else {
            if let Some(p) = normalize(&stroke) {
                s.unknown = Some(UnknownStroke { points: p, exe: target.exe.clone() });
                s.last.clear();
            }
            return Next::Nothing;
        };
        s.unknown = None;
        let g = &s.cfg.gestures[ix];
        let where_ = if target.exe.is_empty() { String::new() } else { format!(" in {}", target.exe) };
        match s.cfg.action_for(&target, &g.id) {
            None => {
                s.last = no_action_message(&s.cfg, &target, &g.id, &g.name, score, &where_);
                Next::Nothing
            }
            Some(a) if run_problem(&g.name, &a.commands).is_some() => {
                s.err = run_problem(&g.name, &a.commands).unwrap_or_default();
                s.last.clear();
                Next::Nothing
            }
            Some(a) => {
                s.last = format!("{} ({:.0}% match){where_} → {}", g.name, score * 100.0, a.name);
                Next::Run(a.name.clone(), a.commands.clone())
            }
        }
    })
    .unwrap_or(Next::Nothing);
    match next {
        Next::Nothing => {}
        Next::Edit(p) => {
            // Cloned out, so the sink may call back into this module.
            let sink = with(|s| s.edit_sink.clone()).flatten();
            if let Some(sink) = sink {
                sink(p);
            }
        }
        Next::Run(name, cmds) => {
            let _ = std::thread::Builder::new().name("gesture-action".into()).spawn(move || {
                if let Err(e) = run_commands(&cmds, &target, &AppHost) {
                    log::warn!("gestures: {name}: {e}");
                    with(|s| s.err = format!("{name}: {e}"));
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(n: usize) -> Vec<[f32; 2]> {
        (0..n).map(|i| [i as f32 * 3.0, 0.0]).collect()
    }

    #[test]
    fn a_gesture_matched_in_another_apps_scope_says_so() {
        let mut cfg = Config::default_config();
        cfg.gestures.push(super::super::model::Gesture { id: "g10".into(), name: "Gesture 10".into(), points: Vec::new() });
        cfg.apps.push(super::super::model::AppRule {
            exe: "RiotClientServices.exe".into(),
            actions: vec![super::super::model::Action {
                name: "Open LOL".into(),
                gesture: "g10".into(),
                commands: vec![Command::new("run", "x")],
            }],
            ..Default::default()
        });
        let in_arke = Target { exe: "arke.exe".into(), ..Target::default() };
        assert_eq!(
            no_action_message(&cfg, &in_arke, "g10", "Gesture 10", 0.82, " in arke.exe"),
            "Gesture 10 matched, but its action only works in RiotClientServices.exe"
        );
        // In the app itself it has an action; with none anywhere, the old line.
        let in_riot = Target { exe: "RiotClientServices.exe".into(), ..Target::default() };
        assert!(cfg.action_for(&in_riot, "g10").is_some());
        assert_eq!(
            no_action_message(&cfg, &in_arke, "nothing", "Spare", 0.9, " in arke.exe"),
            "Spare (90% match) in arke.exe: no action assigned"
        );
    }

    #[test]
    fn an_empty_command_is_named_when_the_gesture_runs() {
        let empty = [Command::new("keys", "")];
        assert_eq!(run_problem("Gesture 10", &empty).as_deref(), Some("Gesture 10: Shortcut keys is empty"));
        assert_eq!(run_problem("Gesture 10", &[Command::new("keys", "ctrl+w")]), None);
    }

    /// One test: the state is process-wide.
    #[test]
    fn edit_recording_gets_the_next_real_stroke() {
        *STATE.lock() = Some(State {
            cfg: Config::default_config(),
            recording: Some(EDIT_REC.to_owned()),
            paused_until: None,
            unknown: None,
            last: String::new(),
            err: String::new(),
            edit_sink: None,
        });
        let got = std::sync::Arc::new(Mutex::new(Vec::new()));
        let sink = got.clone();
        set_edit_sink(Some(std::sync::Arc::new(move |p| sink.lock().push(p))));
        // Too short: nothing delivered, still recording.
        on_stroke(line(3), Target::default());
        assert_eq!(recording().as_deref(), Some(EDIT_REC));
        assert!(got.lock().is_empty());
        // A real one: delivered normalized, and the recording is over.
        on_stroke(line(40), Target::default());
        assert_eq!(recording(), None);
        let got = got.lock();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].len(), 32);
        *STATE.lock() = None;
    }
}
