//! `arke.exe --launcher-selftest [report-file]`: opens the palette off the edge of the screen
//! without taking the focus, types a few searches into it and checks that rows are really laid
//! out in a window of the right height, and that the log has no "RefCell already borrowed"
//! (what a Win32 call made while GPUI holds the app produces). Prints the result, writes it to
//! the report file when one is named, and exits 0 (pass) or 1 (fail).
//!
//! Run it with its own `LOCALAPPDATA` and `APPDATA` so it touches none of the running Arke's
//! data.

use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui::App;
use gpui_platform::application;

use super::winpos::Mode;
use crate::assets::Assets;
use crate::explorer::Services;

pub(crate) const ARG: &str = "--launcher-selftest";

/// What the searches have to show: the query, and whether a row is required for a pass.
const QUERIES: [(&str, bool); 3] = [("lol", false), ("chrome", false), ("12*3", true)];
/// How long a query may take to produce rows (the first app scan is the slow one).
const PATIENCE: Duration = Duration::from_secs(25);

static PASSED: AtomicBool = AtomicBool::new(false);

pub(crate) fn run(report: Option<String>) -> ExitCode {
    crate::crashlog::init();
    crate::platform::sys::refresh_ui_settings();
    rust_i18n::set_locale(&crate::platform::sys::ui_locale());
    let report = report.map(std::path::PathBuf::from);
    application().with_assets(Assets).run(move |cx: &mut App| {
        crate::follow_settings::start_type_names(cx);
        crate::platform::sys::sync_ui_settings(cx);
        let store = crate::settings::SettingsStore::init(None, cx);
        crate::commands::init(&store, cx);
        let remotes = crate::remote_shell::start(&store, cx);
        let services = Services {
            fs: std::sync::Arc::new(arke_remote::RoutingFs::new(
                std::sync::Arc::new(arke_core::RealFs),
                std::sync::Arc::clone(&remotes),
            )),
            shell: std::sync::Arc::new(crate::remote_shell::RemoteShell::new(
                std::sync::Arc::new(crate::platform::SystemShell),
                std::sync::Arc::clone(&remotes),
            )),
            remotes,
        };
        super::tools::sync(&store.read(cx).settings.launcher);
        let providers = super::providers::all(&services);
        let Some(handle) = super::view::create(providers, cx) else {
            finish(cx, report.as_deref(), vec!["FAIL: the window could not be made".into()], false);
            return;
        };
        cx.spawn(async move |cx| {
            let mut lines = Vec::new();
            let mut ok = true;
            let started = Instant::now();
            let _ = handle.update(cx, |view, window, cx| view.open_as(Mode::Probe, window, cx));
            cx.background_executor().timer(Duration::from_millis(500)).await;
            for (query, required) in QUERIES {
                let _ = handle.update(cx, |view, _, cx| view.type_query(query, cx));
                let typed = Instant::now();
                let (mut rows, mut drawn) = (0, 0);
                while typed.elapsed() < PATIENCE {
                    cx.background_executor().timer(Duration::from_millis(100)).await;
                    (rows, drawn) = handle.update(cx, |view, _, _| view.counts()).unwrap_or((0, 0));
                    if drawn > 0 {
                        break;
                    }
                }
                let verdict = if drawn > 0 {
                    "ok"
                } else if rows > 0 {
                    ok = false;
                    "FAIL: rows exist but none was laid out (the window did not take its size)"
                } else if required {
                    ok = false;
                    "FAIL: no rows"
                } else {
                    "no rows (allowed)"
                };
                let why = handle.update(cx, |view, _, _| view.diagnostics()).unwrap_or_default();
                lines.push(why);
                lines.push(format!(
                    "query {query:?}: {rows} rows, {drawn} drawn, after {:?}: {verdict}",
                    typed.elapsed()
                ));
            }
            let _ = handle.update(cx, |view, window, cx| view.hide(window, cx));
            cx.background_executor().timer(Duration::from_millis(300)).await;
            crate::crashlog::flush(Duration::from_millis(500));
            let log = crate::paths::log_file()
                .and_then(|p| std::fs::read_to_string(p).ok())
                .unwrap_or_default();
            let borrowed = log.lines().filter(|l| l.contains("already borrowed")).count();
            lines.push(format!("log: {borrowed} lines with \"already borrowed\""));
            if borrowed > 0 {
                ok = false;
            }
            lines.push(format!("total {:?}", started.elapsed()));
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

fn finish(cx: &mut App, report: Option<&std::path::Path>, lines: Vec<String>, ok: bool) {
    let text = format!(
        "launcher selftest: {}\n{}\n",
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
