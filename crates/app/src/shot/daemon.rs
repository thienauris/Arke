//! Shot's global keys: Print (the window in front), Ctrl+Print (a region) and, if one is set,
//! the scrolling capture's, or what `flameshot.ini` says. Ported from `main.go` (`updateHotkeys`, `checkPrintScreen`).
//!
//! Nothing here opens a dialog: a key that cannot be registered, or Windows keeping the Print
//! key for the Snipping Tool, is a warning line in Settings > Shot (`status`), because a pop-up
//! would take the focus from a game. The keys are re-read every 30 seconds (and on
//! [`reload_keys`]), which also retries a key another program held.

use std::any::Any;
use std::time::{Duration, SystemTime};

use gpui::{App, Global, Subscription};

use super::{config, keys};
use crate::global_hotkey::{Backend, SystemBackend};
use crate::platform::hotkey::{Chord, HotkeyError};

/// One of the keys.
struct Slot {
    /// The stored spelling asked for now (`ctrl-print`).
    chord: Option<String>,
    key: Option<Box<dyn Any>>,
    /// Why it is not registered.
    problem: Option<String>,
    /// The key and reason last written to the log, so the 30-second retries do not repeat it.
    warned: Option<(String, String)>,
}

impl Slot {
    const fn new() -> Self {
        Self {
            chord: None,
            key: None,
            problem: None,
            warned: None,
        }
    }
}

struct State {
    window: Slot,
    region: Slot,
    scroll: Slot,
    /// Modified time of the ini last read.
    stamp: Option<SystemTime>,
    /// The window key is plain Print and Windows still sends it to the Snipping Tool.
    snipping: bool,
    /// Where each key's presses go (window key, region key, scrolling key).
    tx: [flume::Sender<()>; 3],
}

impl Global for State {}

/// How often the configuration is looked at (a Configuration save takes effect within this).
const POLL: Duration = Duration::from_secs(3);
/// Every this many polls a key that failed is tried again.
const RETRY_EVERY: u32 = 10;

/// Pause (`true`) and resume (`false`) from `keys::pause`, which has no `App` to hand.
static PAUSES: std::sync::OnceLock<flume::Sender<bool>> = std::sync::OnceLock::new();

fn on_pause(paused: bool) {
    if let Some(tx) = PAUSES.get() {
        let _ = tx.try_send(paused);
    }
}

/// Registers the keys and keeps them in step with the configuration. Once per process, UI thread.
pub(crate) fn init(cx: &mut App) {
    let (win_tx, win_rx) = flume::bounded::<()>(4);
    let (reg_tx, reg_rx) = flume::bounded::<()>(4);
    let (scroll_tx, scroll_rx) = flume::bounded::<()>(4);
    let (pause_tx, pause_rx) = flume::bounded::<bool>(8);
    let _ = PAUSES.set(pause_tx);
    keys::set_pause_hook(on_pause);
    cx.set_global(State {
        window: Slot::new(),
        region: Slot::new(),
        scroll: Slot::new(),
        stamp: None,
        snipping: false,
        tx: [win_tx, reg_tx, scroll_tx],
    });
    cx.spawn(async move |cx| {
        while win_rx.recv_async().await.is_ok() {
            log::info!("shot: window key pressed");
            cx.update(super::capture_window);
        }
    })
    .detach();
    cx.spawn(async move |cx| {
        while reg_rx.recv_async().await.is_ok() {
            log::info!("shot: region key pressed");
            cx.update(super::capture_region);
        }
    })
    .detach();
    cx.spawn(async move |cx| {
        while scroll_rx.recv_async().await.is_ok() {
            log::info!("shot: scrolling capture key pressed");
            cx.update(super::capture_scroll);
        }
    })
    .detach();
    // Recording a shortcut in Settings gives the keys back at once (the key being pressed
    // would fire a capture), and takes them again afterwards.
    cx.spawn(async move |cx| {
        while pause_rx.recv_async().await.is_ok() {
            cx.update(|cx| sync(cx));
        }
    })
    .detach();
    sync(cx);
    cx.spawn(async move |cx| {
        let mut turn = 0u32;
        loop {
            cx.background_executor().timer(POLL).await;
            turn += 1;
            cx.update(|cx| {
                let stamp = modified();
                let state = cx.global::<State>();
                if state.stamp != stamp {
                    // Another program (or the command line) wrote the file.
                    config::reload();
                }
                let [window, region, scroll] = wanted();
                let retry = turn % RETRY_EVERY == 0
                    && (state.window.problem.is_some()
                        || state.region.problem.is_some()
                        || state.scroll.problem.is_some());
                if retry
                    || state.stamp != stamp
                    || state.window.chord != window
                    || state.region.chord != region
                    || state.scroll.chord != scroll
                {
                    sync(cx);
                }
            });
        }
    })
    .detach();
}

fn modified() -> Option<SystemTime> {
    std::fs::metadata(config::config_path())
        .and_then(|m| m.modified())
        .ok()
}

/// The keys the configuration asks for now, as stored spellings; none while paused.
fn wanted() -> [Option<String>; 3] {
    if keys::paused() {
        return [None, None, None];
    }
    config::with(|c| {
        config::GLOBAL_KEYS.map(|name| {
            config::to_chord(&c.shortcut(name)).filter(|chord| Chord::parse(chord).is_some())
        })
    })
}

fn sync(cx: &mut App) {
    let [window, region, scroll] = wanted();
    let shown = config::with(|c| config::GLOBAL_KEYS.map(|name| c.shortcut(name)));
    let snipping = window.as_deref() == Some("print")
        && !config::with(|c| c.flag("ignorePrntScrForcesSnipping", false))
        && windows_keeps_print();
    let stamp = modified();
    let state = cx.global_mut::<State>();
    state.stamp = stamp;
    state.snipping = snipping;
    let [win_tx, reg_tx, scroll_tx] = state.tx.clone();
    update(&mut state.window, window, &win_tx);
    update(&mut state.region, region, &reg_tx);
    update(&mut state.scroll, scroll, &scroll_tx);
    // Tells the Settings page whether this process holds Print itself, so it does not probe.
    keys::set_own_print(state.window.key.is_some() && state.window.chord.as_deref() == Some("print"));
    super::provider::publish(snipping, shown);
}

/// Brings one slot to `wanted`. A key that works is left alone; one that failed is tried again.
fn update(slot: &mut Slot, wanted: Option<String>, tx: &flume::Sender<()>) {
    if slot.chord == wanted && (slot.key.is_some() || wanted.is_none()) {
        return;
    }
    slot.key = None; // gives the old key back first: the new one may differ in modifiers only
    slot.problem = None;
    slot.chord.clone_from(&wanted);
    let Some(chord) = wanted else {
        return;
    };
    match Chord::parse(&chord)
        .ok_or(HotkeyError::Unsupported)
        .and_then(|c| SystemBackend.register(&c, tx.clone()))
    {
        Ok(key) => {
            slot.key = Some(key);
            slot.warned = None;
            log::info!("shot: {chord} registered");
        }
        Err(err) => {
            let again = (chord.clone(), err.to_string());
            if slot.warned.as_ref() != Some(&again) {
                log::warn!("shot: {chord} not registered: {err}");
                slot.warned = Some(again);
            }
            slot.problem = Some(explain(&chord, &err));
        }
    }
}

fn explain(chord: &str, err: &HotkeyError) -> String {
    let shown = crate::launcher::chips(&chord.replace('-', "+")).join("+");
    if matches!(err, HotkeyError::Taken) {
        format!(
            "{shown} is in use by another app (possibly FlameSharp or the old Tinycast). Close that app or choose another shortcut. Arke retries every 30 seconds."
        )
    } else {
        format!("Couldn't register {shown} for Shot. Choose another shortcut.")
    }
}

/// The warning for Settings > Shot beside the keys: `Some` while a key is not registered.
/// Never a pop-up; the page redraws on [`observe_status`].
pub(crate) fn status(cx: &App) -> Option<String> {
    let state = cx.try_global::<State>()?;
    let lines: Vec<&str> = [&state.window, &state.region, &state.scroll]
        .into_iter()
        .filter_map(|s| s.problem.as_deref())
        .collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

/// Calls `f` when [`status`] or [`snipping_warning`] may have changed.
pub(crate) fn observe_status(cx: &mut App, f: impl FnMut(&mut App) + 'static) -> Subscription {
    let mut f = f;
    cx.observe_global::<State>(move |cx| f(cx))
}

/// `Some` while Windows keeps Print Screen for the Snipping Tool; [`turn_off_snipping`] fixes it.
pub(crate) fn snipping_warning(cx: &App) -> Option<String> {
    cx.try_global::<State>()?.snipping.then(|| {
        "Print Screen opens Snipping Tool. Turn that off so it captures with Shot (you may need to sign out and back in)."
            .to_owned()
    })
}

/// Stops Windows opening the Snipping Tool on Print Screen (HKCU, no admin).
pub(crate) fn turn_off_snipping(cx: &mut App) {
    if set_print_for_snipping(false) && cx.has_global::<State>() {
        cx.global_mut::<State>().snipping = false;
    }
}

const KEYBOARD: &str = r"Control Panel\Keyboard";
const VALUE: &str = "PrintScreenKeyForSnippingEnabled";

/// True unless the value says 0 (absent counts as on, as in FlameSharp).
pub(super) fn windows_keeps_print() -> bool {
    read_dword(KEYBOARD, VALUE) != Some(0)
}

#[cfg(windows)]
pub(super) fn read_dword(path: &str, name: &str) -> Option<u32> {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    use windows::core::HSTRING;
    let mut data = 0u32;
    let mut size = 4u32;
    // SAFETY: data is 4 writable bytes and size says so; the strings outlive the call.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(path),
            &HSTRING::from(name),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut data).cast()),
            Some(&raw mut size),
        )
    };
    status.is_ok().then_some(data)
}

#[cfg(windows)]
fn set_print_for_snipping(on: bool) -> bool {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_DWORD, RegSetKeyValueW};
    use windows::core::HSTRING;
    let value = u32::from(on);
    // SAFETY: the slice is the four bytes of the value; the strings outlive the call.
    let status = unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(KEYBOARD),
            &HSTRING::from(VALUE),
            REG_DWORD.0,
            Some(value.to_le_bytes().as_ptr().cast()),
            4,
        )
    };
    if status.is_err() {
        log::warn!("shot: could not write {VALUE}: {status:?}");
    }
    status.is_ok()
}

#[cfg(not(windows))]
pub(super) fn read_dword(_: &str, _: &str) -> Option<u32> {
    Some(0)
}

#[cfg(not(windows))]
fn set_print_for_snipping(_: bool) -> bool {
    false
}
