//! `arke.exe --shot-selftest [report-file]`: checks the capture without taking the focus or
//! opening a window on screen: lists the monitors, grabs a small corner of each (and the foreground
//! window when there is one), checks the pixels are not all one colour and the sizes match.
//! Prints the result, writes the report file when named, exits 0 (pass) or 1 (fail). Then opens the selection overlay as a sliver in the
//! screen's corner (no focus taken), drags a region by code, keeps it and checks the capture
//! the editor gets, and that the log has no "RefCell already borrowed". Run it with its own
//! `LOCALAPPDATA` and `APPDATA` so it touches none of the running Arke's data.

use std::process::ExitCode;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui::App;
use gpui_platform::application;

use super::overlay::{self, Mode};
use crate::assets::Assets;

pub(crate) const ARG: &str = "--shot-selftest-capture";

static CAPTURED: Mutex<Option<super::Capture>> = Mutex::new(None);
static PASSED: AtomicBool = AtomicBool::new(false);

pub(crate) fn run(report: Option<String>) -> ExitCode {
    let started = Instant::now();
    let mut lines = Vec::new();
    let mut ok = true;
    let monitors = super::monitors();
    lines.push(format!("monitors: {}", monitors.len()));
    if monitors.is_empty() {
        ok = false;
        lines.push("FAIL: no monitor found".into());
    }
    for (i, m) in monitors.iter().enumerate() {
        lines.push(format!(
            "  #{i}{} {}x{} at ({},{}) dpi {} scale {:.2}",
            if m.primary { " primary" } else { "" },
            m.bounds.w,
            m.bounds.h,
            m.bounds.x,
            m.bounds.y,
            m.dpi,
            m.scale()
        ));
        let t = Instant::now();
        let corner = super::Region::new(m.bounds.x, m.bounds.y, m.bounds.w.min(256), m.bounds.h.min(256));
        match super::grab_region(corner) {
            Some(img) if img.width() as i32 == corner.w && img.height() as i32 == corner.h => {
                let first = img.get_pixel(0, 0);
                let varied = img.pixels().any(|p| p != first);
                let all_black = img.pixels().all(|p| p.0[..3] == [0, 0, 0]);
                lines.push(format!(
                    "    grab {}x{} in {:?}: {}",
                    img.width(),
                    img.height(),
                    t.elapsed(),
                    if all_black { "all black (protected content or a locked screen?)" } else if varied { "ok" } else { "one colour (ok if the corner is empty)" }
                ));
            }
            Some(img) => {
                ok = false;
                lines.push(format!("    FAIL: grabbed {}x{}, asked {}x{}", img.width(), img.height(), corner.w, corner.h));
            }
            None => {
                ok = false;
                lines.push("    FAIL: grab failed".into());
            }
        }
    }
    match super::foreground_target().and_then(super::window_region) {
        Some(r) => {
            let t = Instant::now();
            let got = super::grab_region(r);
            lines.push(format!(
                "foreground window {}x{} at ({},{}): grab {} in {:?}",
                r.w,
                r.h,
                r.x,
                r.y,
                if got.is_some() { "ok" } else { "FAILED" },
                t.elapsed()
            ));
            if got.is_none() {
                ok = false;
            }
        }
        None => lines.push("foreground window: none usable (allowed)".into()),
    }
    match super::monitor_at_cursor() {
        Some(m) => lines.push(format!("cursor on a monitor of {}x{}", m.bounds.w, m.bounds.h)),
        None => {
            ok = false;
            lines.push("FAIL: no monitor under the cursor".into());
        }
    }
    if !ok {
        return finish(report, lines, false, started);
    }
    // The overlay: opened as a sliver in the screen's corner (no focus taken), dragged by code.
    super::set_editor(|capture| {
        if let Ok(mut slot) = CAPTURED.lock() {
            *slot = Some(capture);
        }
    });
    // Options from flameshot.ini, set in memory only (nothing is written): the overlay must follow them.
    super::config::with(|c| {
        c.set_int("contrastOpacity", 100);
        c.set_int("showSelectionGeometry", 1);
        c.set_int("showSelectionGeometryHideTime", 0);
        c.set("uiColor", "#ff8000");
    });
    crate::crashlog::init();
    application().with_assets(Assets).with_quit_mode(gpui::QuitMode::Explicit).run(move |cx: &mut App| {
        cx.spawn(async move |cx| {
            let mut lines = lines;
            let mut ok = true;
            let all = cx.background_executor().spawn(async { overlay::grab_all().len() }).await;
            let want = super::monitors().len();
            lines.push(format!("overlay: grab_all {all} of {want} monitors: {}", if all == want { "ok" } else { "FAIL" }));
            ok &= all == want;
            let t = Instant::now();
            let shot = cx.background_executor().spawn(async { overlay::grab_monitor() }).await;
            let Some(shot) = shot else {
                lines.push("FAIL: overlay: grab_monitor failed".into());
                cx.update(|cx| end(cx, report, lines, false, started));
                return;
            };
            lines.push(format!("overlay: grabbed + texture in {:?}", t.elapsed()));
            let monitor = shot.monitor.bounds;
            let handle = cx.update(|cx| overlay::open(shot, Mode::Probe, cx));
            let Some(handle) = handle else {
                lines.push("FAIL: overlay: the window could not be made".into());
                cx.update(|cx| end(cx, report, lines, false, started));
                return;
            };
            cx.background_executor().timer(Duration::from_millis(800)).await;
            let diag = handle.update(cx, |view, _, _| view.diagnostics()).ok();
            if let Some((vw, vh, k, mw, mh, renders)) = diag {
                let (pw, ph) = ((vw * k).round() as i32, (vh * k).round() as i32);
                let sized = (pw - mw).abs() <= 2 && (ph - mh).abs() <= 2 && renders > 0;
                lines.push(format!(
                    "overlay: viewport {vw:.1}x{vh:.1} logical, {renders} renders, monitor {mw}x{mh} physical: {}",
                    if sized { "ok" } else { "FAIL (the window did not take the monitor's size)" }
                ));
                ok &= sized;
            } else {
                ok = false;
                lines.push("FAIL: overlay: window gone".into());
            }
            if let Ok(look) = handle.update(cx, |view, _, _| view.look()) {
                let right = look.dim == 100 && look.geometry == 1 && look.hide_ms == 0 && look.accent == [0xff, 0x80, 0x00];
                lines.push(format!("overlay: look from the ini {look:?}: {}", if right { "ok" } else { "FAIL" }));
                ok &= right;
            }
            // Drag out a region (20%,20% to 60%,50%), then keep it as Enter would.
            let _ = handle.update(cx, |view, _, cx| view.sim_drag((0.2, 0.2), (0.6, 0.5), cx));
            let region = handle.update(cx, |view, _, _| (view.has_selection(), view.selection())).ok();
            let want_w = (monitor.w as f32 * 0.4) as i32;
            let want_h = (monitor.h as f32 * 0.3) as i32;
            match region {
                Some((true, r)) if (r.w - want_w).abs() <= 4 && (r.h - want_h).abs() <= 4 => {
                    lines.push(format!("overlay: dragged region {}x{} at ({},{}): ok", r.w, r.h, r.x, r.y));
                }
                other => {
                    ok = false;
                    lines.push(format!("FAIL: overlay: dragged region wrong: {other:?} (wanted about {want_w}x{want_h})"));
                }
            }
            let badge = handle.update(cx, |view, _, _| view.badge_visible()).unwrap_or(false);
            lines.push(format!("overlay: size badge after the drag: {}", if badge { "ok" } else { "FAIL (not shown)" }));
            ok &= badge;
            let t = Instant::now();
            let _ = handle.update(cx, |view, window, cx| view.accept(window, cx));
            let mut got = None;
            while t.elapsed() < Duration::from_secs(5) {
                cx.background_executor().timer(Duration::from_millis(50)).await;
                if let Some(c) = CAPTURED.lock().ok().and_then(|mut g| g.take()) {
                    got = Some(c);
                    break;
                }
            }
            match got {
                Some(c) => {
                    let inside = monitor.intersect(&c.region) == c.region;
                    let same = c.image.width() as i32 == c.region.w && c.image.height() as i32 == c.region.h;
                    lines.push(format!(
                        "overlay: capture {}x{} region ({},{}) {}x{} after {:?}: {}",
                        c.image.width(), c.image.height(), c.region.x, c.region.y, c.region.w, c.region.h, t.elapsed(),
                        if inside && same { "ok" } else { "FAIL" }
                    ));
                    ok &= inside && same;
                }
                None => {
                    ok = false;
                    lines.push("FAIL: overlay: the editor got no capture".into());
                }
            }
            cx.background_executor().timer(Duration::from_millis(300)).await;
            crate::crashlog::flush(Duration::from_millis(500));
            let log = crate::paths::log_file().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
            let borrowed = log.lines().filter(|l| l.contains("already borrowed")).count();
            lines.push(format!("log: {borrowed} lines with \"already borrowed\""));
            ok &= borrowed == 0;
            cx.update(|cx| end(cx, report, lines, ok, started));
        })
        .detach();
    });
    if PASSED.load(Ordering::Relaxed) { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

fn end(cx: &mut App, report: Option<String>, lines: Vec<String>, ok: bool, started: Instant) {
    write(report, lines, ok, started);
    PASSED.store(ok, Ordering::Relaxed);
    cx.quit();
}

fn finish(report: Option<String>, lines: Vec<String>, ok: bool, started: Instant) -> ExitCode {
    write(report, lines, ok, started);
    if ok { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

fn write(report: Option<String>, mut lines: Vec<String>, ok: bool, started: Instant) {
    lines.push(format!("total {:?}", started.elapsed()));
    let text = format!("shot selftest: {}\n{}\n", if ok { "PASS" } else { "FAIL" }, lines.join("\n"));
    println!("{text}");
    if let Some(path) = report {
        let _ = std::fs::write(path, &text);
    }
}
