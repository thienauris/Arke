//! Measurement switches for `.github/workflows/perf-probe.yml` (branch hd/perf-probe, not for
//! main). With none of these variables set Arke behaves exactly as without this file.
//!
//! - `ARKE_PERF_FEATURES`: comma list of the features to start (launcher, shot, clip, gesture,
//!   ime, phone); unset starts what Arke always starts.
//! - `ARKE_PERF_HOOK_PRIO=1`: the mouse/keyboard hook threads run time-critical, not normal.
//! - `ARKE_PERF_INJECTED=1`: Gestures treats injected mouse events like a real mouse's.

use std::sync::OnceLock;

fn features() -> Option<&'static str> {
    static LIST: OnceLock<Option<String>> = OnceLock::new();
    LIST.get_or_init(|| std::env::var("ARKE_PERF_FEATURES").ok())
        .as_deref()
}

/// Whether to start `feature`: listed, or no list at all.
pub(crate) fn on(feature: &str) -> bool {
    features().is_none_or(|l| l.split(',').any(|f| f == feature))
}

/// Whether `feature` is asked for by name (what Arke never starts by itself).
pub(crate) fn listed(feature: &str) -> bool {
    features().is_some_and(|l| l.split(',').any(|f| f == feature))
}

pub(crate) fn take_injected() -> bool {
    static TAKE: OnceLock<bool> = OnceLock::new();
    *TAKE.get_or_init(|| std::env::var_os("ARKE_PERF_INJECTED").is_some())
}

/// Called first on each low-level hook thread.
pub(crate) fn hook_thread() {
    #[cfg(windows)]
    if std::env::var_os("ARKE_PERF_HOOK_PRIO").is_some() {
        use windows::Win32::System::Threading::{
            GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL,
        };
        // SAFETY: this thread's pseudo handle; only this thread changes.
        let set = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL) };
        log::info!("perf probe: hook thread time critical: {}", set.is_ok());
    }
}

/// The Phone page's server, as opening the page starts it.
pub(crate) fn start_phone() {
    std::thread::spawn(|| {
        let opts = crate::phone::PhoneOpts::load();
        let started = crate::phone::PhoneService::global().start(&opts);
        log::info!("perf probe: phone server started: {}", started.is_ok());
    });
}
