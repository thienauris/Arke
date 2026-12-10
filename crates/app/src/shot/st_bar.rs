//! `arke.exe --shot-selftest-bar [report]`: the overlay with its button bar, on a made-up
//! screenshot, opened as a sliver in the screen's corner (no focus taken). Drags a selection,
//! checks the bar's buttons are all there, on the screen and apart, picks a drawing tool by a
//! click on its button, then clicks the Save button the way a mouse would and checks the picture
//! was written, with the size of the selection, in a temporary folder. The log must have no
//! "RefCell already borrowed". Uses its own settings file; the clipboard is not touched.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui::App;
use gpui_platform::application;

use super::annot::tool::{self, Tool};
use super::overlay::{self, Mode, Shot, Variant};
use super::{Source, config};
use crate::assets::Assets;

pub(crate) const ARG: &str = "--shot-selftest-bar";

static PASSED: AtomicBool = AtomicBool::new(false);

pub(crate) fn run(report: Option<String>) -> ExitCode {
    let started = Instant::now();
    let dir = std::env::temp_dir().join(format!("shot-selftest-bar-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    // SAFETY: set before any other thread exists, as the daemon self-test does.
    unsafe { std::env::set_var("ARKE_SHOT_INI", dir.join("flameshot.ini")) };
    config::with(|c| {
        c.set("savePath", &dir.to_string_lossy());
        c.set_flag("savePathFixed", true);
        c.set("filenamePattern", "bartest");
        c.set("saveAsFileExtension", "png");
    });
    let Some(monitor) = super::monitors().into_iter().next() else {
        return finish(report, vec!["FAIL: no monitor".into()], false, started);
    };
    crate::crashlog::init();
    let out = dir.clone();
    application().with_assets(Assets).with_quit_mode(gpui::QuitMode::Explicit).run(move |cx: &mut App| {
        cx.spawn(async move |cx| {
            let mut lines = Vec::new();
            let mut ok = true;
            let (w, h) = (monitor.bounds.w.max(1) as u32, monitor.bounds.h.max(1) as u32);
            let shot = cx
                .background_executor()
                .spawn(async move { fake_shot(w, h, monitor) })
                .await;
            let handle = cx.update(|cx| overlay::open(shot, Mode::Probe, cx));
            let Some(handle) = handle else {
                lines.push("FAIL: the overlay could not be made".into());
                cx.update(|cx| end(cx, report, lines, false, started));
                return;
            };
            cx.background_executor().timer(Duration::from_millis(600)).await;
            let _ = handle.update(cx, |view, _, cx| view.sim_drag((0.2, 0.2), (0.6, 0.5), cx));
            // The bar shows after the next frame.
            let t = Instant::now();
            let mut bar = Vec::new();
            while t.elapsed() < Duration::from_secs(5) && bar.is_empty() {
                cx.background_executor().timer(Duration::from_millis(100)).await;
                bar = handle.update(cx, |view, _, _| view.bar_layout()).unwrap_or_default();
            }
            // flameshot.ini's buttons, and "Scrolling capture".
            let want = config::with(|c| c.buttons()).len() + 1;
            let (vw, vh, ..) = handle.update(cx, |view, _, _| view.diagnostics()).unwrap_or_default();
            let on_screen = bar.iter().all(|p| p.rect.x >= 0.0 && p.rect.y >= 0.0 && p.rect.x + p.rect.w <= vw && p.rect.y + p.rect.h <= vh);
            let apart = bar.iter().enumerate().all(|(i, a)| bar[i + 1..].iter().all(|b| a.rect.intersect(&b.rect).is_empty()));
            let good = bar.len() == want && want > 0 && on_screen && apart;
            lines.push(format!("bar: {} of {want} buttons after {:?}, on screen {on_screen}, apart {apart}: {}", bar.len(), t.elapsed(), if good { "ok" } else { "FAIL" }));
            ok &= good;
            let has_scroll = bar.iter().any(|p| p.tool == Tool::Scroll);
            lines.push(format!("bar: the scrolling capture button: {}", if has_scroll { "ok" } else { "FAIL" }));
            ok &= has_scroll;
            let order: Vec<Tool> = bar.iter().map(|p| p.tool).filter(|t| *t != Tool::Scroll).collect();
            let mut sorted = order.clone();
            sorted.sort_by_key(|t| tool::TOOLS.iter().position(|i| i.tool == *t));
            lines.push(format!("bar: FlameSharp order: {}", if order == sorted { "ok" } else { "FAIL" }));
            ok &= order == sorted;
            // A click on the Rectangle button picks the tool.
            if bar.iter().any(|p| p.tool == Tool::Rectangle) {
                let _ = handle.update(cx, |view, window, cx| view.press_button(Tool::Rectangle, Variant::Plain, window, cx));
                cx.background_executor().timer(Duration::from_millis(200)).await;
                let now = handle.update(cx, |view, _, cx| view.editor_tool(cx)).ok().flatten();
                let picked = now == Some(Tool::Rectangle);
                lines.push(format!("button: Rectangle picked: {}", if picked { "ok".to_string() } else { format!("FAIL ({now:?})") }));
                ok &= picked;
            }
            // Save by a click: the quick-save folder is fixed, so no dialog opens.
            let t = Instant::now();
            let expect = handle.update(cx, |view, _, _| view.selection()).ok();
            let _ = handle.update(cx, |view, window, cx| view.press_button(Tool::Save, Variant::Plain, window, cx));
            let mut file = None;
            while t.elapsed() < Duration::from_secs(10) {
                cx.background_executor().timer(Duration::from_millis(100)).await;
                file = written(&out);
                if file.is_some() {
                    break;
                }
            }
            match (&file, expect) {
                (Some(f), Some(sel)) => {
                    let dims = image::image_dimensions(f).unwrap_or_default();
                    let right = (dims.0 as i32 - sel.w).abs() <= 2 && (dims.1 as i32 - sel.h).abs() <= 2;
                    lines.push(format!("save: {} {}x{} (selection {}x{}) after {:?}: {}", f.file_name().unwrap_or_default().to_string_lossy(), dims.0, dims.1, sel.w, sel.h, t.elapsed(), if right { "ok" } else { "FAIL" }));
                    ok &= right;
                }
                _ => {
                    lines.push("FAIL: save: no picture was written".into());
                    ok = false;
                }
            }
            let closed = handle.update(cx, |view, _, _| view.is_done()).unwrap_or(true);
            lines.push(format!("overlay closed after Save: {}", if closed { "ok" } else { "FAIL" }));
            ok &= closed;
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
    let _ = std::fs::remove_dir_all(&dir);
    if PASSED.load(Ordering::Relaxed) { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

/// A picture the size of the monitor with something in every pixel, textured like a screenshot.
fn fake_shot(w: u32, h: u32, monitor: super::MonitorInfo) -> Shot {
    let image = image::RgbaImage::from_fn(w, h, |x, y| image::Rgba([(x % 251) as u8, (y % 241) as u8, ((x + y) % 239) as u8, 255]));
    let mut bgra = image.as_raw().clone();
    for p in bgra.as_chunks_mut::<4>().0 {
        p.swap(0, 2);
    }
    let buffer = image::RgbaImage::from_raw(w, h, bgra).unwrap_or_else(|| image::RgbaImage::new(1, 1));
    let texture = std::sync::Arc::new(gpui::RenderImage::new(vec![image::Frame::new(buffer)]));
    Shot { image: std::sync::Arc::new(image), texture, monitors: vec![monitor.clone()], monitor, source: Source::Region }
}

/// The picture the save wrote, if it is there.
fn written(dir: &Path) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|e| e == "png") && p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("bartest")))
        .filter(|p| std::fs::metadata(p).is_ok_and(|m| m.len() > 0))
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
    let text = format!("shot selftest (bar): {}\n{}\n", if ok { "PASS" } else { "FAIL" }, lines.join("\n"));
    println!("{text}");
    if let Some(path) = report {
        let _ = std::fs::write(path, &text);
    }
}
