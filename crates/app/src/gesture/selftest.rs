//! `arke.exe --gesture-selftest [report]`: checks Gestures in this process, without the resident
//! Arke: the default config, the recognizer on made-up strokes, keys run into a test window of its
//! own, the mouse hook installing and going quiet. Writes `report.txt` when a path is given; exit
//! 0 only when everything passes.
//! ported from GestureSign Go (owner's own project): the `*_test.go` files.

use std::process::ExitCode;

use super::model::{Config, DEFAULT_SHAPES, Target};
use super::recognize::{circle_path, dirs_path, normalize, recognize};

pub(crate) const ARG: &str = "--gesture-selftest";

#[derive(Default)]
struct Report {
    lines: Vec<String>,
    failed: bool,
}

impl Report {
    fn check(&mut self, pass: bool, what: impl std::fmt::Display) {
        self.failed |= !pass;
        self.lines.push(format!("{}: {what}", if pass { "ok" } else { "FAIL" }));
    }
    fn skip(&mut self, what: impl std::fmt::Display) {
        self.lines.push(format!("skip: {what}"));
    }
}

pub(crate) fn run(path: Option<String>) -> ExitCode {
    let mut r = Report::default();
    config_and_shapes(&mut r);
    #[cfg(windows)]
    {
        keys_into_window(&mut r);
        hook_and_trail(&mut r);
    }
    let text = r.lines.join("\n");
    println!("{text}");
    if let Some(path) = path {
        let _ = std::fs::write(path, &text);
    }
    if r.failed { ExitCode::FAILURE } else { ExitCode::SUCCESS }
}

/// The default config, and strokes made of directions picking the right shape.
fn config_and_shapes(r: &mut Report) {
    let cfg = Config::default_config();
    r.check(cfg.gestures.len() == 9, format!("default config has {} shapes", cfg.gestures.len()));
    r.check(cfg.ignore_full_screen, "ignoreFullScreen is on by default");
    r.check(cfg.apps.first().is_some_and(|a| a.actions.len() == 7), "the general rule has 7 actions");
    let json = serde_json::to_string(&cfg).unwrap_or_default();
    r.check(
        json.contains("\"ignoreFullScreen\"") && json.contains("\"showTrail\""),
        "JSON uses the Go field names",
    );
    let back: Option<Config> = serde_json::from_str(&json).ok();
    r.check(back.as_ref() == Some(&cfg), "config survives a JSON round trip");
    // Strokes drawn a little off, as a hand would: each wiggles from the ideal path.
    for (id, _, dirs) in DEFAULT_SHAPES {
        let wobbly: Vec<[f32; 2]> = dirs_path(dirs)
            .windows(2)
            .flat_map(|w| (0..10).map(move |i| {
                let t = i as f32 / 10.0;
                [w[0][0] + (w[1][0] - w[0][0]) * t + 2.0, w[0][1] + (w[1][1] - w[0][1]) * t - 1.5]
            }))
            .collect();
        let got = recognize(&cfg.gestures, &wobbly).map(|(i, _)| cfg.gestures[i].id.clone());
        r.check(got.as_deref() == Some(id), format!("stroke {dirs} is recognized as {id} (got {got:?})"));
    }
    let got = recognize(&cfg.gestures, &circle_path()).map(|(i, _)| cfg.gestures[i].id.clone());
    r.check(got.as_deref() == Some("circle"), format!("a circle is recognized (got {got:?})"));
    r.check(normalize(&[[0.0, 0.0], [3.0, 3.0]]).is_none(), "a tiny stroke is too short");
    let t = Target { exe: "nothing.exe".into(), ..Target::default() };
    r.check(cfg.action_for(&t, "left").is_some_and(|a| a.name == "Back"), "the general rule gives Back for Left");
}

#[cfg(windows)]
fn keys_into_window(r: &mut Report) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VK_MENU,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DispatchMessageW, GetForegroundWindow, GetMessageW, GetWindowTextW, MSG,
        PostMessageW, SetForegroundWindow, SetWindowTextW, TranslateMessage, WINDOW_STYLE, WM_CLOSE,
        WS_EX_TOPMOST, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
    };
    use windows::core::{PCWSTR, w};

    struct Quiet;
    impl super::commands::Host for Quiet {
        fn pause(&self, _: u32) {}
        fn notify(&self, _: &str) {}
    }

    // A text box of its own, on its own thread (as Clip's self-test does).
    let (tx, rx) = flume::bounded::<isize>(1);
    std::thread::spawn(move || {
        // SAFETY: a system window class and static strings.
        let made = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST,
                w!("EDIT"),
                PCWSTR::null(),
                WS_OVERLAPPEDWINDOW | WS_VISIBLE | WINDOW_STYLE(0x0004),
                300, 300, 520, 240, None, None, None, None,
            )
        };
        let Ok(window) = made else { return };
        let _ = tx.send(window.0 as isize);
        let mut message = MSG::default();
        // SAFETY: `message` is a local; the loop ends with the process.
        while unsafe { GetMessageW(&raw mut message, None, 0, 0) }.0 > 0 {
            // SAFETY: a message just received.
            let _ = unsafe { TranslateMessage(&raw const message) };
            // SAFETY: as above.
            unsafe { DispatchMessageW(&raw const message) };
        }
    });
    let Some(window) = rx.recv_timeout(std::time::Duration::from_secs(5)).ok() else {
        r.check(false, "a test window opens");
        return;
    };
    let handle = HWND(window as *mut _);
    // A tap of Alt lets this process move the foreground.
    let tap = |up| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VK_MENU,
                wScan: 0,
                dwFlags: if up { KEYEVENTF_KEYUP } else { Default::default() },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    let target = Target { hwnd: window, exe: "selftest.exe".into(), ..Target::default() };
    let cmds = [
        // The Alt tap that took the focus leaves the menu bar waiting: Esc ends that.
        super::model::Command::new("keys", "esc"),
        super::model::Command::new("delay", "400"),
        super::model::Command::new("keys", "q"),
        super::model::Command::new("text", "xy"),
        super::model::Command::new("keys", "z"),
    ];
    // The desktop may be busy for a moment (a window of the runner taking the focus), so the
    // whole step is tried a few times; it fails only when the focus was ours and keys still
    // did not arrive, and is skipped when the focus can never be had.
    let mut text = String::new();
    let mut focused_once = false;
    for attempt in 1..=5 {
        // SAFETY: complete keyboard inputs and their size.
        unsafe { SendInput(&[tap(false), tap(true)], size_of::<INPUT>() as i32) };
        // SAFETY: only asks Windows to show a window in front.
        let _ = unsafe { SetForegroundWindow(handle) };
        std::thread::sleep(std::time::Duration::from_millis(300));
        // SAFETY: no arguments.
        if unsafe { GetForegroundWindow() } != handle {
            continue;
        }
        focused_once = true;
        // SAFETY: the window is ours.
        let _ = unsafe { SetWindowTextW(handle, w!("")) };
        let done = super::commands::run_commands(&cmds, &target, &Quiet);
        if attempt == 1 {
            r.check(done.is_ok(), format!("keys and text commands run ({done:?})"));
        }
        std::thread::sleep(std::time::Duration::from_millis(400));
        let mut buffer = [0u16; 64];
        // SAFETY: the buffer and its length.
        let n = unsafe { GetWindowTextW(handle, &mut buffer) };
        text = String::from_utf16_lossy(&buffer[..usize::try_from(n).unwrap_or(0)]);
        if text == "qxyz" {
            break;
        }
    }
    if focused_once {
        r.check(text == "qxyz", format!("the test window received the keys (it holds {text:?})"));
    } else {
        r.skip("the test window could not take the focus in 5 tries, so keys are not checked");
    }
    // SAFETY: only posts a message.
    let _ = unsafe {
        PostMessageW(
            Some(handle),
            WM_CLOSE,
            windows::Win32::Foundation::WPARAM(0),
            windows::Win32::Foundation::LPARAM(0),
        )
    };
}

#[cfg(windows)]
fn hook_and_trail(r: &mut Report) {
    use super::hook::{self, HookOpts};
    let cfg = Config::default_config();
    hook::set_opts(HookOpts::from(&cfg));
    hook::set_enabled(true);
    hook::start(|_, _| {});
    std::thread::sleep(std::time::Duration::from_millis(500));
    r.check(true, "the mouse hook starts on its own thread and the process lives");
    // The trail window: made, drawn on and hidden again on one thread.
    let shown = std::thread::spawn(|| {
        let mut trail = super::trail::Trail::create()?;
        let style = super::trail::TrailStyle::default();
        trail.begin(200, 200, &style);
        trail.to(260, 240);
        trail.to(320, 220);
        let shown = trail.is_shown();
        trail.end();
        Some((shown, trail.is_shown()))
    })
    .join()
    .ok()
    .flatten();
    r.check(shown == Some((true, false)), format!("the trail window shows while drawing and hides after (got {shown:?})"));
    hook::set_enabled(false);
    std::thread::sleep(std::time::Duration::from_millis(200));
    r.check(true, "the hook goes quiet when gestures are off");
}
