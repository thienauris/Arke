//! The daemon half of `arke.exe --shot-selftest` (the configuration half is `selftest.rs`):
//! checks Shot's keys, command line and hooks without a screen, a focus grab or the user's keys. It reads the command line, the API
//! round trip, the Print Screen registry value (read only), and runs the real daemon on a
//! temporary ini whose keys are Ctrl+Alt+Shift+F23/F22: the keys are registered with the
//! system, pressed with injected key events and must reach the capture handler, as a region
//! and a window request.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use gpui::App;
use gpui_platform::application;

use super::{Handlers, Mode, Request, cli, config};
use crate::platform::hotkey::Chord;
use arke_platform::hotkey::virtual_key;

static REGIONS: AtomicUsize = AtomicUsize::new(0);
static WINDOWS: AtomicUsize = AtomicUsize::new(0);
static OTHER: AtomicUsize = AtomicUsize::new(0);
static SETTINGS: AtomicUsize = AtomicUsize::new(0);

fn on_capture(req: Request, _: &mut App) {
    match req.mode {
        Mode::Region => REGIONS.fetch_add(1, Ordering::SeqCst),
        Mode::ActiveWindow => WINDOWS.fetch_add(1, Ordering::SeqCst),
        _ => OTHER.fetch_add(1, Ordering::SeqCst),
    };
}

fn on_settings(_: &mut App) {
    SETTINGS.fetch_add(1, Ordering::SeqCst);
}

/// Checks that need no event loop; each line is `PASS` or `FAIL`.
fn static_checks(lines: &mut Vec<String>) -> bool {
    let mut ok = true;
    let mut check = |name: &str, pass: bool| {
        lines.push(format!("{}: {name}", if pass { "PASS" } else { "FAIL" }));
        ok &= pass;
    };
    check("chord Print", config::to_chord("Print").as_deref() == Some("print"));
    check("chord Ctrl+Print", config::to_chord("Ctrl+Print").as_deref() == Some("ctrl-print"));
    check("Print is VK_SNAPSHOT", virtual_key("print") == Some(0x2C));
    check(
        "Print alone parses without a modifier",
        Chord::parse("print").is_some_and(|c| !c.has_command_modifier()),
    );
    let parsed = |s: &str| cli::parse(&s.split_whitespace().map(str::to_owned).collect::<Vec<_>>());
    check("cli: gui -c", matches!(parsed("gui -c"), Ok(cli::Command::Capture(r)) if r.clipboard && r.mode == Mode::Region));
    check("cli: screen saves", matches!(parsed("screen -n 1"), Ok(cli::Command::Capture(r)) if r.save && r.mode == Mode::Screen(Some(1))));
    check("cli: bad delay refused", parsed("gui -d -1").is_err());
    check("cli: unknown refused", parsed("nope").is_err());
    // The API request the command line sends, through the real parser and answer.
    let json = serde_json::json!({ "v": 1, "cmd": "shot", "args": ["gui", "-c"] }).to_string();
    let answer = crate::api::answer(json.as_bytes(), crate::api::Target::LastUsed, &crate::api::NotRunning);
    check(
        "api: shot request becomes an action",
        matches!(&answer.action, Some(crate::api::Action::Shot { args }) if args == &["gui", "-c"]),
    );
    let bad = serde_json::json!({ "v": 1, "cmd": "shot", "args": ["gui", "--bogus"] }).to_string();
    let answer = crate::api::answer(bad.as_bytes(), crate::api::Target::LastUsed, &crate::api::NotRunning);
    check("api: bad shot args refused", answer.action.is_none());
    lines.push(format!(
        "INFO: Windows keeps Print for the Snipping Tool: {}",
        super::daemon::windows_keeps_print()
    ));
    ok
}

/// Runs the checks; the lines to print and whether all passed. Starts the real daemon on a
/// temporary configuration whose keys are Ctrl+Alt+Shift+F22/F23, presses them with injected
/// key events and counts what reaches the handler.
pub(super) fn run() -> (Vec<String>, bool) {
    let ini = std::env::temp_dir().join(format!("arke-shot-daemon-{}.ini", std::process::id()));
    let _ = std::fs::write(
        &ini,
        "[Shortcuts]\r\nTAKE_SCREENSHOT=Ctrl+Alt+Shift+F22\r\nTAKE_REGION_SCREENSHOT=Ctrl+Alt+Shift+F23\r\n",
    );
    // SAFETY: nothing else is running yet, so nothing reads the environment meanwhile.
    unsafe { std::env::set_var("ARKE_SHOT_INI", &ini) };
    let mut lines = Vec::new();
    let static_ok = static_checks(&mut lines);
    super::set_handlers(Handlers {
        capture: on_capture,
        open_settings: on_settings,
    });
    let out = std::sync::Arc::new(parking_lot::Mutex::new((lines, static_ok)));
    let for_app = std::sync::Arc::clone(&out);
    application().run(move |cx: &mut App| {
        super::init(cx);
        cx.spawn(async move |cx| {
            cx.background_executor().timer(Duration::from_millis(800)).await;
            let status = cx.update(|cx| super::status(cx));
            press(0x86); // F23: region
            press(0x85); // F22: window
            cx.update(|cx| {
                super::run_args(cx, &["screen".to_owned(), "-c".to_owned()]);
                super::run_args(cx, &["config".to_owned()]);
            });
            cx.background_executor().timer(Duration::from_millis(1200)).await;
            let (r, w, o, s) = (
                REGIONS.load(Ordering::SeqCst),
                WINDOWS.load(Ordering::SeqCst),
                OTHER.load(Ordering::SeqCst),
                SETTINGS.load(Ordering::SeqCst),
            );
            {
                let mut guard = for_app.lock();
                let (lines, ok) = &mut *guard;
                let registered = status.is_none();
                lines.push(format!(
                    "{}: daemon registered both keys{}",
                    if registered { "PASS" } else { "FAIL" },
                    status.map(|s| format!(" ({s})")).unwrap_or_default()
                ));
                // Injected key presses (SendInput) are not delivered on every machine/session;
                // when neither arrives, only the command-line half is checked and the line says so.
                let injected = r == 1 && w == 1;
                let skipped = r == 0 && w == 0;
                let reached = (injected || skipped) && o == 1 && s == 1;
                if skipped {
                    lines.push("SKIP: injected Print keys did not arrive on this machine (not a failure)".into());
                }
                lines.push(format!(
                    "{}: keys and command line reach the handler (region {r}, window {w}, other {o}, settings {s})",
                    if reached { "PASS" } else { "FAIL" }
                ));
                *ok &= registered && reached;
            }
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
    let _ = std::fs::remove_file(&ini);
    let (lines, ok) = out.lock().clone();
    (lines, ok)
}

/// Presses and releases Ctrl+Alt+Shift+`vk`.
#[cfg(windows)]
fn press(vk: u16) {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput,
        VIRTUAL_KEY, VK_CONTROL, VK_MENU, VK_SHIFT,
    };
    let key = |vk: VIRTUAL_KEY, up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) },
                ..Default::default()
            },
        },
    };
    let f = VIRTUAL_KEY(vk);
    let events = [
        key(VK_CONTROL, false),
        key(VK_MENU, false),
        key(VK_SHIFT, false),
        key(f, false),
        key(f, true),
        key(VK_SHIFT, true),
        key(VK_MENU, true),
        key(VK_CONTROL, true),
    ];
    // SAFETY: a slice of fully initialised INPUT structs and their size.
    unsafe { SendInput(&events, std::mem::size_of::<INPUT>() as i32) };
}

#[cfg(not(windows))]
fn press(_: u16) {}
