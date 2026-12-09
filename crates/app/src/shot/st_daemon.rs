//! `arke.exe --shot-selftest [report-file]`: checks Shot's part without a screen, a focus
//! grab or the user's keys. It reads `flameshot.ini` samples, the command line, the API
//! round trip, the Print Screen registry value (read only), and runs the real daemon on a
//! temporary ini whose keys are Ctrl+Alt+Shift+F23/F22: the keys are registered with the
//! system, pressed with injected key events and must reach the capture handler, as a region
//! and a window request. Prints the result, writes it to the report file when one is named,
//! exits 0 (pass) or 1 (fail).
//!
//! Run it with its own `LOCALAPPDATA` and `APPDATA` so it touches none of the running Arke's
//! data.

use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use gpui::App;
use gpui_platform::application;

use super::{Handlers, Mode, Request, cli, ini as keys};
use crate::platform::hotkey::Chord;
use arke_platform::hotkey::virtual_key;

pub(crate) const ARG: &str = "--shot-selftest-daemon";

static PASSED: AtomicBool = AtomicBool::new(false);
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

/// Checks that need no event loop; each line is `ok` or `FAIL`.
fn static_checks(lines: &mut Vec<String>) -> bool {
    let mut ok = true;
    let mut check = |name: &str, pass: bool| {
        lines.push(format!("{name}: {}", if pass { "ok" } else { "FAIL" }));
        ok &= pass;
    };
    let ini = keys::Ini::parse("[Shortcuts]\r\nTAKE_REGION_SCREENSHOT=Ctrl+Alt+S\r\n");
    check("ini: default window key is Print", ini.shortcut(keys::KEY_WINDOW) == "Print");
    check("ini: region key read", ini.shortcut(keys::KEY_REGION) == "Ctrl+Alt+S");
    check("chord Print", keys::chord_of("Print").as_deref() == Some("print"));
    check("chord Ctrl+Print", keys::chord_of("Ctrl+Print").as_deref() == Some("ctrl-print"));
    check("Print is VK_SNAPSHOT", virtual_key("print") == Some(0x2C));
    check("Print alone parses without a modifier", Chord::parse("print").is_some_and(|c| !c.has_command_modifier()));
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
        "info: Windows keeps Print for the Snipping Tool: {}",
        super::daemon::windows_keeps_print()
    ));
    ok
}

pub(crate) fn run(report: Option<String>) -> ExitCode {
    let report = report.map(std::path::PathBuf::from);
    let mut lines = Vec::new();
    let static_ok = static_checks(&mut lines);
    // The daemon runs on its own ini, in the temp folder.
    let ini = std::env::temp_dir().join(format!("arke-shot-selftest-{}.ini", std::process::id()));
    let _ = std::fs::write(
        &ini,
        "[Shortcuts]\r\nTAKE_SCREENSHOT=Ctrl+Alt+Shift+F22\r\nTAKE_REGION_SCREENSHOT=Ctrl+Alt+Shift+F23\r\n",
    );
    // SAFETY: single-threaded at this point (no GPUI app yet), nothing else reads the environment.
    unsafe { std::env::set_var("ARKE_SHOT_INI", &ini) };
    super::set_handlers(Handlers {
        capture: on_capture,
        open_settings: on_settings,
    });
    let lines = std::sync::Arc::new(parking_lot::Mutex::new(lines));
    let for_app = std::sync::Arc::clone(&lines);
    application().run(move |cx: &mut App| {
        super::init(cx);
        let lines = for_app;
        cx.spawn(async move |cx| {
            cx.background_executor().timer(Duration::from_millis(800)).await;
            let status = cx.update(|cx| super::status(cx));
            let mut ok = static_ok;
            let mut out = lines.lock().clone();
            out.push(format!(
                "daemon: keys registered: {}",
                if status.is_none() { "ok" } else { "FAIL" }
            ));
            ok &= status.is_none();
            if let Some(s) = status {
                out.push(format!("  status: {s}"));
            }
            press(0x7E); // F23: region
            press(0x7D); // F22: window
            run_args(&cx);
            cx.background_executor().timer(Duration::from_millis(1200)).await;
            let (r, w, o, s) = (
                REGIONS.load(Ordering::SeqCst),
                WINDOWS.load(Ordering::SeqCst),
                OTHER.load(Ordering::SeqCst),
                SETTINGS.load(Ordering::SeqCst),
            );
            out.push(format!("handler: region {r}, window {w}, other {o}, settings {s}"));
            ok &= r == 1 && w == 1 && o == 1 && s == 1;
            let text = format!(
                "shot selftest: {}\n{}\n",
                if ok { "PASS" } else { "FAIL" },
                out.join("\n")
            );
            crate::bench_index::console::stdout(&text);
            if let Some(path) = &report {
                let _ = std::fs::write(path, &text);
            }
            PASSED.store(ok, Ordering::SeqCst);
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
    let _ = std::fs::remove_file(&ini);
    if PASSED.load(Ordering::SeqCst) {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// `screen` (an "other" request) and `config` (settings), through the same entry the API uses.
fn run_args(cx: &gpui::AsyncApp) {
    cx.update(|cx| {
        super::run_args(cx, &["screen".to_owned(), "-c".to_owned()]);
        super::run_args(cx, &["config".to_owned()]);
    });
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
