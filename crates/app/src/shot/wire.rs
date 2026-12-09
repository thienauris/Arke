//! Connects the parts: the capture requests (keys, command line, palette) start a capture, and a
//! finished capture is exported (clipboard, file) or pinned as the request asked.
//!
//! The capture and the encoding run on background threads; the pin window is made on the UI
//! thread, which a channel hands the finished capture to.

use std::sync::{Arc, Mutex, OnceLock};

use gpui::App;

use super::{Capture, Handlers, Mode, Request, config, export, pin};

static PENDING: Mutex<Option<Request>> = Mutex::new(None);
static JOBS: OnceLock<flume::Sender<(Capture, Request)>> = OnceLock::new();

/// Registers the handlers and the editor (once, at start, UI thread).
pub(crate) fn install(cx: &mut App) {
    let (tx, rx) = flume::unbounded::<(Capture, Request)>();
    if JOBS.set(tx).is_err() {
        return;
    }
    cx.spawn(async move |cx| {
        while let Ok((capture, request)) = rx.recv_async().await {
            let _ = cx.update(|cx| finish(capture, &request, cx));
        }
    })
    .detach();
    super::set_handlers(Handlers { capture: on_request, open_settings });
    super::set_editor(|capture| {
        let request = PENDING
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
            .unwrap_or_default();
        if let Some(jobs) = JOBS.get() {
            let _ = jobs.send((capture, request));
        }
    });
}

fn open_settings(_cx: &mut App) {
    log::info!("shot: open the Shot page in Arke's settings (use Settings > Shot)");
}

pub(super) fn set_pending(request: &Request) {
    *PENDING.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(request.clone());
}

/// Starts what `request` asks. UI thread; the grabbing is done in the background.
fn on_request(request: Request, cx: &mut App) {
    set_pending(&request);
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
            Mode::ActiveWindow | Mode::Screen(_) | Mode::Full => {
                let capture = cx
                    .background_executor()
                    .spawn(async move { capture_for(mode) })
                    .await;
                match capture {
                    Some(capture) => {
                        if let Some(path) = super::open_editor(capture) {
                            log::info!("shot: saved to {}", path.display());
                        }
                    }
                    None => log::info!("shot: nothing to capture for {mode:?}"),
                }
            }
        }
    })
    .detach();
}

fn capture_for(mode: Mode) -> Option<Capture> {
    match mode {
        Mode::ActiveWindow => super::capture_active_window(),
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
        Mode::Region => None,
    }
}

/// A capture is ready: copy / save / pin as asked (Enter in Flameshot copies, so that is the
/// default when nothing is asked).
fn finish(capture: Capture, request: &Request, cx: &mut App) {
    let settings = export_settings();
    let nothing_asked = !request.save && !request.clipboard && !request.pin;
    if request.pin {
        let img = (*capture.image).clone();
        let place = pin::Place::Over { x: capture.region.x, y: capture.region.y };
        if pin::open(img, place, cx).is_none() {
            log::warn!("shot: the pin window could not be made");
        }
    }
    let save = if request.save {
        match &request.path {
            Some(p) => export::SaveTo::Path(p.clone()),
            None => export::SaveTo::Folder,
        }
    } else {
        export::SaveTo::Nothing
    };
    let req = export::Request { copy: request.clipboard || nothing_asked, save };
    if !req.copy && req.save == export::SaveTo::Nothing {
        return;
    }
    export::spawn(Arc::clone(&capture.image), req, settings, |outcomes| {
        for o in outcomes {
            log::info!("shot: {}", o.message());
        }
    });
}

pub(super) fn export_settings() -> export::ExportSettings {
    let cfg = config::Config::load(&config::config_path());
    export::ExportSettings::from_ini(|k| cfg.get(k).map(str::to_owned))
}
