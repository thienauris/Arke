//! Typing: Vietnamese Telex/VNI in every Windows app. A low-level keyboard hook (`hook.rs`)
//! feeds keys to the Rustkey engine (`engine.rs`) and replaces the word being typed in the
//! focused app (`send.rs`), gated by the app in front (`apps.rs`).
//! ported from Rustkey (GPL-3.0, bigin-guild): the engine (`crates/rustkey-engine`) and how its
//! shell drives it. vnkey and OpenKey (GPL-3.0) were read for the Windows side.
//!
//! Off until the user turns it on in Settings > Typing; once on it starts with Arke.

// Parts are filled in by later work (hook, send, page).
#![allow(dead_code)]

pub mod apps;
pub mod engine;
pub mod hook;
pub mod indicator;
pub mod page;
pub mod send;
pub mod settings;
pub mod shots;

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use parking_lot::Mutex;

pub use settings::ImeOpts;

/// Name shown to the user.
pub(crate) const NAME: &str = "Typing";

/// The mode, read by the hook on every key.
static VIETNAMESE: AtomicBool = AtomicBool::new(false);

/// Vietnamese mode is on. An atomic read: the hook calls it on every key.
pub fn is_vietnamese() -> bool {
    VIETNAMESE.load(Ordering::Relaxed)
}

/// The app-wide service. It needs no GPUI `App` and never touches the settings file: callers
/// load and save [`ImeOpts`] themselves.
pub struct ImeService {
    state: Mutex<State>,
    subs: Mutex<Vec<flume::Sender<()>>>,
}

struct State {
    running: bool,
    opts: ImeOpts,
}

impl ImeService {
    /// The one service of this process.
    pub fn global() -> &'static ImeService {
        static SERVICE: OnceLock<ImeService> = OnceLock::new();
        SERVICE.get_or_init(|| ImeService {
            state: Mutex::new(State { running: false, opts: ImeOpts::default() }),
            subs: Mutex::new(Vec::new()),
        })
    }

    /// Installs the keyboard hook and types with `opts`, in the mode `opts.vietnamese`. When
    /// already running it only applies `opts` (the mode stays).
    pub fn start(&self, opts: &ImeOpts) -> std::io::Result<()> {
        let was_running = {
            let mut st = self.state.lock();
            st.opts = opts.clone();
            st.running
        };
        if !was_running {
            VIETNAMESE.store(opts.vietnamese, Ordering::Relaxed);
        }
        hook::start(opts)?;
        self.state.lock().running = true;
        self.notify();
        Ok(())
    }

    /// Removes the hook. Keys reach apps untouched from here on.
    pub fn stop(&self) {
        let was_running = std::mem::replace(&mut self.state.lock().running, false);
        if was_running {
            hook::stop();
        }
        VIETNAMESE.store(false, Ordering::Relaxed);
        self.notify();
    }

    /// The hook is installed.
    pub fn is_running(&self) -> bool {
        self.state.lock().running
    }

    /// New settings: applied to a running hook at once, kept for the next start otherwise.
    pub fn set_opts(&self, opts: &ImeOpts) {
        let running = {
            let mut st = self.state.lock();
            st.opts = opts.clone();
            st.running
        };
        if running {
            hook::set_opts(opts);
        }
        self.notify();
    }

    /// The settings in use; while running, `vietnamese` is the mode now.
    pub fn opts(&self) -> ImeOpts {
        let st = self.state.lock();
        let mut opts = st.opts.clone();
        if st.running {
            opts.vietnamese = is_vietnamese();
        }
        opts
    }

    /// The hook learned an app's language (the user switched while it was in front): kept in
    /// the settings in use, shown in Settings > Typing and saved shortly after. The hook keeps
    /// its own copy and is not told again. Callable from the hook thread.
    pub fn remember_app(&self, exe: &str, vietnamese: bool) {
        let exe = exe.to_ascii_lowercase();
        if exe.is_empty() {
            return;
        }
        let changed = self.state.lock().opts.app_modes.insert(exe, vietnamese) != Some(vietnamese);
        if changed {
            self.notify();
        }
    }

    /// Switches Vietnamese (true) or English. Callable from any thread, the hook's included:
    /// it never blocks on the UI.
    pub fn set_vietnamese(&self, on: bool) {
        if VIETNAMESE.swap(on, Ordering::Relaxed) != on {
            hook::mode_changed();
            self.notify();
        }
    }

    /// Vietnamese mode is on (false while stopped).
    pub fn is_vietnamese(&self) -> bool {
        is_vietnamese()
    }

    /// Switches to the other mode and returns it.
    pub fn toggle(&self) -> bool {
        let on = !is_vietnamese();
        self.set_vietnamese(on);
        on
    }

    /// Wakes on every change (start, stop, mode, settings). A receiver that falls behind sees
    /// one wake for several changes.
    pub fn subscribe(&self) -> flume::Receiver<()> {
        let (tx, rx) = flume::bounded(1);
        self.subs.lock().push(tx);
        rx
    }

    fn notify(&self) {
        self.subs
            .lock()
            .retain(|tx| !matches!(tx.try_send(()), Err(flume::TrySendError::Disconnected(()))));
    }
}

/// Typing was started in this process by [`init`]: Settings applies changes to the service.
static LIVE: AtomicBool = AtomicBool::new(false);
/// What the settings file holds, so it is only written when something changed.
static SAVED: Mutex<Option<ImeOpts>> = Mutex::new(None);

/// Starts Typing in the resident Arke: reads the settings and, when the user has turned
/// Vietnamese typing on, installs the hook. Once per process, UI thread.
pub(crate) fn init(cx: &mut gpui::App) {
    if LIVE.swap(true, Ordering::Relaxed) {
        return;
    }
    let opts = ImeOpts::load();
    *SAVED.lock() = Some(opts.clone());
    let service = ImeService::global();
    service.set_opts(&opts);
    let changes = service.subscribe();
    std::thread::Builder::new().name("ime-settings".into()).spawn(move || saver(&changes)).ok();
    indicator::start();
    if opts.enabled {
        match service.start(&opts) {
            Ok(()) => log::info!("typing: started ({:?})", opts.method),
            Err(e) => log::warn!("typing: could not start: {e}"),
        }
    }
    // Quitting removes the hook and the icon, so no ghost icon lingers until hovered.
    cx.on_app_quit(|_| async {
        ImeService::global().stop();
        indicator::remove();
    })
    .detach();
}

/// Saves what the hook changed (the mode, an app's language) a moment after the last change.
fn saver(changes: &flume::Receiver<()>) {
    while changes.recv().is_ok() {
        std::thread::sleep(std::time::Duration::from_millis(1500));
        let _ = changes.drain().count();
        let opts = ImeService::global().opts();
        let mut saved = SAVED.lock();
        if saved.as_ref() != Some(&opts) {
            match opts.save() {
                Ok(()) => *saved = Some(opts),
                Err(e) => log::warn!("typing: could not save the settings: {e}"),
            }
        }
    }
}

/// The settings Settings > Typing shows: the service's once [`init`] ran, the file's otherwise.
pub(crate) fn current_opts() -> ImeOpts {
    if LIVE.load(Ordering::Relaxed) { ImeService::global().opts() } else { ImeOpts::load() }
}

/// Saves `opts` and applies them: the hook starts, takes the new settings, or stops. In a
/// process that never ran [`init`] (the pictures) they are only saved.
pub(crate) fn apply(opts: &ImeOpts) -> Result<(), String> {
    let saved = opts.save().map_err(|e| format!("Couldn't save the Typing settings: {e}"));
    if !LIVE.load(Ordering::Relaxed) {
        return saved;
    }
    if saved.is_ok() {
        *SAVED.lock() = Some(opts.clone());
    }
    let service = ImeService::global();
    if opts.enabled {
        service
            .start(opts)
            .map_err(|e| format!("Couldn't start Vietnamese typing: {e}"))?;
        service.set_vietnamese(opts.vietnamese);
    } else {
        service.stop();
        service.set_opts(opts);
    }
    saved
}

#[cfg(test)]
mod tests {
    use super::*;

    // One test: the service and the mode are process-wide. It never starts the hook.
    #[test]
    fn the_mode_toggles_and_subscribers_hear_it() {
        let service = ImeService::global();
        let rx = service.subscribe();
        assert!(!service.is_running());
        service.set_vietnamese(false);
        let _ = rx.try_recv();
        assert!(service.toggle());
        assert!(is_vietnamese() && service.is_vietnamese());
        assert!(rx.try_recv().is_ok());
        // The same mode again is no change.
        service.set_vietnamese(true);
        assert!(rx.try_recv().is_err());
        assert!(!service.toggle());
        assert!(rx.try_recv().is_ok());
        let opts = ImeOpts { quick_telex: true, ..ImeOpts::default() };
        service.set_opts(&opts);
        assert!(service.opts().quick_telex && rx.try_recv().is_ok());
        service.set_opts(&ImeOpts::default());
        // An app's language learned by the hook is kept, under its lower-case name.
        let _ = rx.try_recv();
        service.remember_app("Chrome.EXE", true);
        assert_eq!(service.opts().app_modes.get("chrome.exe"), Some(&true));
        assert!(rx.try_recv().is_ok());
        service.remember_app("chrome.exe", true);
        assert!(rx.try_recv().is_err());
        service.set_opts(&ImeOpts::default());
        // A dropped receiver is forgotten at the next change.
        let before = service.subs.lock().len();
        drop(rx);
        service.set_vietnamese(true);
        service.set_vietnamese(false);
        assert_eq!(service.subs.lock().len(), before - 1);
    }
}
