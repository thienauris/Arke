//! Connects the parts: the capture requests (keys, command line, palette) start a capture, and a
//! finished capture is exported (clipboard, file) or pinned as the request asked.
//!
//! The capture and the encoding run on background threads; the pin window is made on the UI
//! thread, which a channel hands the finished capture to.

use std::sync::{Arc, Mutex, OnceLock};

use gpui::App;

use super::annot::tool::Tool;
use super::{Capture, Handlers, Mode, Request, config, export, pin};

static PENDING: Mutex<Option<Request>> = Mutex::new(None);
static JOBS: OnceLock<flume::Sender<Job>> = OnceLock::new();

/// A finished picture and what to do with it.
struct Job {
    /// The button pressed in the editor (`None`: no editor, the request says what to do).
    kind: Option<Tool>,
    image: Arc<image::RgbaImage>,
    at: (i32, i32),
    request: Request,
}

fn pending() -> Request {
    PENDING.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone().unwrap_or_default()
}

fn send(job: Job) {
    if let Some(jobs) = JOBS.get() {
        let _ = jobs.send(job);
    }
}

fn start_jobs(cx: &mut App) -> bool {
    let (tx, rx) = flume::unbounded::<Job>();
    if JOBS.set(tx).is_err() {
        return false;
    }
    cx.spawn(async move |cx| {
        while let Ok(job) = rx.recv_async().await {
            let _ = cx.update(|cx| finish(job, cx));
        }
    })
    .detach();
    super::set_handlers(Handlers { capture: on_request, open_settings });
    true
}

/// Registers the handlers and what happens to an accepted picture (once, at start, UI thread).
/// The drawing is done in the overlay itself, so Enter there finishes: copy, or what the request
/// asked. (A second, bare editor window over the same spot looked like nothing had happened.)
pub(crate) fn install(cx: &mut App) {
    if !start_jobs(cx) {
        return;
    }
    super::set_editor(|capture| {
        send(Job {
            kind: Some(Tool::Accept),
            image: Arc::clone(&capture.image),
            at: (capture.region.x, capture.region.y),
            request: pending(),
        });
    });
}

/// For the self-test: no editor window; a capture goes straight to what the request says.
pub(crate) fn install_headless(cx: &mut App) {
    if !start_jobs(cx) {
        return;
    }
    super::set_editor(|capture| {
        send(Job {
            kind: None,
            image: Arc::clone(&capture.image),
            at: (capture.region.x, capture.region.y),
            request: pending(),
        });
    });
}

fn open_settings(cx: &mut App) {
    match super::services() {
        Some(services) => crate::api_host::open_shot_settings(cx, services),
        None => log::warn!("shot: Arke's services are not up yet, the Shot settings cannot open"),
    }
}

pub(super) fn set_pending(request: &Request) {
    *PENDING.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(request.clone());
}

/// Starts what `request` asks. UI thread; the grabbing is done in the background.
fn on_request(request: Request, cx: &mut App) {
    set_pending(&request);
    // The window key: the window in front is the one it was pressed over, whatever the delay.
    let target = matches!(request.mode, Mode::ActiveWindow).then(pick_window).flatten();
    // Asked to do something with the picture at once (command line): no overlay.
    let direct = request.clipboard || request.save || request.pin || request.raw;
    let delay = std::time::Duration::from_millis(request.delay_ms);
    cx.spawn(async move |cx| {
        if !delay.is_zero() {
            cx.background_executor().timer(delay).await;
        }
        let mode = request.mode;
        match mode {
            Mode::Region => {
                let _ = cx.update(super::start_region);
            }
            Mode::Scroll => {
                let _ = cx.update(super::overlay::start_scroll);
            }
            Mode::ScrollWindow => {
                let _ = cx.update(super::overlay::start_pick);
            }
            // The overlay, with the window selected (none to pick: nothing selected, so the key
            // still does something visible).
            Mode::ActiveWindow if !direct => {
                let region = target.and_then(super::window_region);
                let _ = cx.update(|cx| super::overlay::start(region, cx));
            }
            Mode::ActiveWindow | Mode::Screen(_) | Mode::Full => {
                let capture = cx
                    .background_executor()
                    .spawn(async move { capture_for(mode, target) })
                    .await;
                match capture {
                    Some(capture) => send(Job {
                        kind: None,
                        image: Arc::clone(&capture.image),
                        at: (capture.region.x, capture.region.y),
                        request: pending(),
                    }),
                    None => log::info!("shot: nothing to capture for {mode:?} (no usable window, or it closed)"),
                }
            }
        }
    })
    .detach();
}

/// The window the window key means, written to the log.
fn pick_window() -> Option<super::Target> {
    let target = super::foreground_target();
    match target.and_then(|t| super::window_region(t).map(|r| (t, r))) {
        Some((t, r)) => log::info!("shot: window in front: {} {}x{}+{}+{}", super::describe_target(t), r.w, r.h, r.x, r.y),
        None => log::warn!("shot: no window to capture in front (desktop, taskbar, Arke only?)"),
    }
    target
}

fn capture_for(mode: Mode, target: Option<super::Target>) -> Option<Capture> {
    match mode {
        Mode::ActiveWindow => super::capture_window_of(target?),
        Mode::Screen(None) => super::capture_monitor(),
        Mode::Screen(Some(n)) => {
            let monitors = super::monitors();
            let m = monitors.get(n)?.clone();
            let image = super::grab_region(m.bounds)?;
            Some(Capture {
                image: Arc::new(image),
                region: m.bounds,
                monitors,
                source: super::Source::Monitor,
            })
        }
        Mode::Full => {
            let monitors = super::monitors();
            let all = monitors
                .iter()
                .map(|m| m.bounds)
                .reduce(|a, b| {
                    let x = a.x.min(b.x);
                    let y = a.y.min(b.y);
                    super::Region::new(x, y, a.right().max(b.right()) - x, a.bottom().max(b.bottom()) - y)
                })?;
            let image = super::grab_region(all)?;
            Some(Capture { image: Arc::new(image), region: all, monitors, source: super::Source::Monitor })
        }
        Mode::Region | Mode::Scroll | Mode::ScrollWindow => None,
    }
}

/// A picture is ready: copy / save / pin as the button or the request asked (Enter in
/// Flameshot copies, so that is the default when nothing is asked).
fn finish(job: Job, cx: &mut App) {
    let Job { kind, image, at, request } = job;
    let settings = export_settings();
    let nothing_asked = !request.save && !request.clipboard && !request.pin;
    let (mut copy, mut save, mut pin_it) = (request.clipboard, request.save, request.pin);
    match kind {
        Some(Tool::Copy) => copy = true,
        Some(Tool::Save) => save = true,
        Some(Tool::Pin) => pin_it = true,
        Some(Tool::Accept) | None => copy |= nothing_asked,
        Some(_) => return,
    }
    if pin_it {
        let place = pin::Place::Over { x: at.0, y: at.1 };
        if pin::open((*image).clone(), place, cx).is_err() {
            log::warn!("shot: the pin window could not be made");
        }
    }
    let save = if save {
        match &request.path {
            Some(p) => export::SaveTo::Path(p.clone()),
            None => export::SaveTo::Folder,
        }
    } else {
        export::SaveTo::Nothing
    };
    let req = export::Request { copy, save };
    if !req.copy && req.save == export::SaveTo::Nothing {
        return;
    }
    export::spawn(image, req, settings, |outcomes| {
        for o in outcomes {
            log::info!("shot: {}", o.message());
        }
    });
}

pub(super) fn export_settings() -> export::ExportSettings {
    let cfg = config::Config::load(&config::config_path());
    export::ExportSettings::from_ini(|k| cfg.get(k).map(str::to_owned))
}
