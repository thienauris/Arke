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
pub mod page;
pub(crate) mod selftest;
pub mod send;
pub mod settings;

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

    /// The settings in use.
    pub fn opts(&self) -> ImeOpts {
        self.state.lock().opts.clone()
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
        // A dropped receiver is forgotten at the next change.
        let before = service.subs.lock().len();
        drop(rx);
        service.set_vietnamese(true);
        service.set_vietnamese(false);
        assert_eq!(service.subs.lock().len(), before - 1);
    }
}
