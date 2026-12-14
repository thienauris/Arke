//! The `window` part of `arke.exe --clip-selftest`: starts Clip's Windows part with a pretend
//! panel and no history, then checks what Windows says about the indicator's window (it never
//! takes the focus, lets clicks through, sits on the edge, hides when idle), opens the style
//! picker, and that the log has no "RefCell already borrowed". No global key is registered and
//! the clipboard is not touched.
//!
//! Run it with its own `LOCALAPPDATA` and `APPDATA` so it touches none of the running Arke's
//! data.

use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gpui::App;
use gpui_platform::application;

use super::edge::{Edge, Host, running, start};
use super::win;
use crate::assets::Assets;
use crate::clip::model::Settings;

static PASSED: AtomicBool = AtomicBool::new(false);
static SETTINGS: parking_lot::Mutex<Option<Settings>> = parking_lot::Mutex::new(None);

fn settings(_: &App) -> Settings {
    // Nothing here may depend on where the pointer is or what runs on this machine.
    SETTINGS
        .lock()
        .get_or_insert_with(|| Settings {
            hover_activation: false,
            suppress_in_fullscreen: false,
            sound_effects: false,
            hotkey: String::new(),
            ..Settings::default()
        })
        .clone()
}

pub(crate) fn run(report: Option<String>) -> ExitCode {
    crate::crashlog::init();
    crate::platform::sys::refresh_ui_settings();
    rust_i18n::set_locale(&crate::platform::sys::ui_locale());
    let report = report.map(std::path::PathBuf::from);
    application()
        .with_assets(Assets)
        .with_quit_mode(gpui::QuitMode::Explicit)
        .run(move |cx: &mut App| {
        crate::platform::sys::sync_ui_settings(cx);
        let front = win::foreground();
        let host = Host {
            open_hover: |_| {},
            open: |_| {},
            toggle: |_| {},
            close: |_| {},
            is_open: |_| false,
            refresh: |_| {},
            settings,
            update_settings: |new, _| *SETTINGS.lock() = Some(new),
            open_settings: |_| {},
            drag_moved: |_, _| {},
            drag_ended: |_, _, _| {},
        };
        start(host, None, cx);
        let Some(edge) = running(cx) else {
            finish(cx, report.as_deref(), vec!["FAIL: did not start".into()], false);
            return;
        };
        cx.spawn(async move |cx| {
            let mut lines = Vec::new();
            let mut ok = true;
            let mut check = |pass: bool, what: String| {
                ok &= pass;
                lines.push(format!("{}: {what}", if pass { "ok" } else { "FAIL" }));
            };
            let wait = Duration::from_millis(700);
            let facts = |edge: &Edge| edge.indicator_facts();
            cx.background_executor().timer(wait).await;
            let screens = win::monitors();
            check(!screens.is_empty(), format!("screens: {screens:?}"));
            let idle = cx.update(|cx| facts(edge.read(cx)));
            check(idle.is_none(), format!("idle: no indicator window {idle:?}"));
            // A window left hidden once kept the UI thread at 90% of a core.
            let before = cpu_seconds();
            cx.background_executor().timer(Duration::from_secs(2)).await;
            let busy = (cpu_seconds() - before) / 2.;
            check(busy < 0.25, format!("idle: {:.0}% of one core", busy * 100.));

            cx.update(|cx| edge.update(cx, |e, cx| e.captured(cx)));
            cx.background_executor().timer(wait).await;
            match cx.update(|cx| facts(edge.read(cx))) {
                Some((f, wanted)) => {
                    check(f.visible, "a capture shows the indicator".into());
                    check(
                        f.no_activate && f.topmost && f.click_through,
                        format!("no-activate, topmost, click-through: {f:?}"),
                    );
                    check(f.client == wanted, format!("client area {:?}, wanted {wanted:?}", f.client));
                }
                None => check(false, "no indicator window".into()),
            }

            cx.background_executor().timer(Duration::from_millis(2000)).await;
            let after = cx.update(|cx| facts(edge.read(cx)));
            check(after.is_none(), "then the window is gone again".into());
            let before = cpu_seconds();
            cx.background_executor().timer(Duration::from_secs(2)).await;
            let busy = (cpu_seconds() - before) / 2.;
            check(busy < 0.25, format!("after it: {:.0}% of one core", busy * 100.));

            cx.update(|cx| edge.update(cx, |e, cx| e.set_style_picker(true, cx)));
            cx.background_executor().timer(wait).await;
            check(cx.update(|cx| edge.read(cx).style_picker_open()), "style picker open".into());
            cx.update(|cx| edge.update(cx, |e, cx| e.set_style_picker(false, cx)));
            cx.background_executor().timer(wait).await;
            check(!cx.update(|cx| edge.read(cx).style_picker_open()), "style picker closed".into());

            cx.update(|cx| {
                let mut s = settings(cx);
                s.stick_position = "right".into();
                *SETTINGS.lock() = Some(s);
                super::settings_changed(cx);
            });
            cx.background_executor().timer(wait).await;
            let moved = cx.update(|cx| facts(edge.read(cx)));
            check(
                moved.is_some_and(|(f, wanted)| f.visible && f.client == wanted),
                format!("moved to the right edge: {moved:?}"),
            );
            let now = win::foreground();
            check(
                now == front || !win::own_window(now),
                format!("focus never taken (front was {front:#x}, is {now:#x})"),
            );

            crate::crashlog::flush(Duration::from_millis(500));
            let log = crate::paths::log_file()
                .and_then(|p| std::fs::read_to_string(p).ok())
                .unwrap_or_default();
            let borrowed = log.lines().filter(|l| l.contains("already borrowed")).count();
            check(borrowed == 0, format!("log: {borrowed} lines with \"already borrowed\""));
            cx.update(|cx| finish(cx, report.as_deref(), lines, ok));
        })
        .detach();
    });
    if PASSED.load(Ordering::Relaxed) {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// CPU time this process has used, user and kernel, in seconds.
#[cfg(windows)]
fn cpu_seconds() -> f64 {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    let (mut created, mut exited, mut kernel, mut user) = Default::default();
    // SAFETY: the pseudo handle of this process and four out-parameters on the stack.
    let ok = unsafe { GetProcessTimes(GetCurrentProcess(), &mut created, &mut exited, &mut kernel, &mut user) };
    let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime)) as f64;
    if ok.is_ok() { (ticks(kernel) + ticks(user)) / 1e7 } else { 0. }
}

#[cfg(not(windows))]
fn cpu_seconds() -> f64 {
    0.
}

fn finish(cx: &mut App, report: Option<&std::path::Path>, lines: Vec<String>, ok: bool) {
    let text = format!(
        "clip native selftest: {}\n{}\n",
        if ok { "PASS" } else { "FAIL" },
        lines.join("\n")
    );
    println!("{text}");
    if let Some(path) = report {
        let _ = std::fs::write(path, &text);
    }
    PASSED.store(ok, Ordering::Relaxed);
    cx.quit();
}
