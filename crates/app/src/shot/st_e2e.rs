//! `arke.exe --shot-selftest-e2e [report]`: the whole path in one process. A request goes through
//! the same wiring the keys use (`wire.rs`): the monitor is captured, written as a PNG into a
//! temporary folder, and the file is checked (size). The region path is driven by the overlay's
//! sliver (no focus taken) and a simulated drag. A few objects are drawn on a capture with the
//! annotation renderer and exported. The log must have no "already borrowed".
//!
//! Nothing is pinned and nothing takes the focus; run with its own `LOCALAPPDATA`/`APPDATA`.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui::App;
use gpui_platform::application;

use super::annot::geom::{Rc, pt};
use super::annot::object::Object;
use super::annot::raster::{self, Options};
use super::annot::tool::{Rgb, Tool};
use super::overlay::{self, Mode};
use super::{Mode as ReqMode, Request};
use crate::assets::Assets;

pub(crate) const ARG: &str = "--shot-selftest-e2e";

static PASSED: AtomicBool = AtomicBool::new(false);

fn pngs(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| rd.filter_map(Result::ok).map(|e| e.path()).collect())
        .unwrap_or_default();
    v.retain(|p| p.extension().is_some_and(|e| e == "png"));
    v.sort();
    v
}

async fn wait_new(cx: &gpui::AsyncApp, dir: &Path, have: usize) -> Option<PathBuf> {
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(10) {
        cx.background_executor().timer(Duration::from_millis(100)).await;
        let now = pngs(dir);
        if now.len() > have {
            // give the writer a moment to finish
            cx.background_executor().timer(Duration::from_millis(200)).await;
            return pngs(dir).pop();
        }
    }
    None
}

pub(crate) fn run(report: Option<String>) -> ExitCode {
    let started = Instant::now();
    let out = std::env::temp_dir().join(format!("shot-e2e-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&out);
    crate::crashlog::init();
    crate::platform::sys::refresh_ui_settings();
    application().with_assets(Assets).with_quit_mode(gpui::QuitMode::Explicit).run({
        let out = out.clone();
        move |cx: &mut App| {
            super::wire::install_headless(cx);
            cx.spawn(async move |cx| {
                let mut lines: Vec<String> = Vec::new();
                let mut ok = true;
                let monitors = super::monitors();
                let Some(primary) = monitors.iter().find(|m| m.primary).or(monitors.first()).cloned() else {
                    lines.push("FAIL: no monitor".into());
                    cx.update(|cx| end(cx, report, lines, false, started, &out));
                    return;
                };
                lines.push(format!("monitor {}x{}", primary.bounds.w, primary.bounds.h));

                // 1. a request for the monitor under the cursor, saved to the temp folder.
                let req = Request {
                    mode: ReqMode::Screen(None),
                    save: true,
                    path: Some(out.clone()),
                    ..Request::default()
                };
                let before = pngs(&out).len();
                cx.update(|cx| super::start(req, cx));
                match wait_new(&cx, &out, before).await {
                    Some(p) => match image::image_dimensions(&p) {
                        Ok((w, h)) => {
                            let m = monitors
                                .iter()
                                .find(|m| m.bounds.w as u32 == w && m.bounds.h as u32 == h);
                            lines.push(format!("screen request: {} {w}x{h}: {}", p.display(), if m.is_some() { "ok" } else { "FAIL (size is no monitor's)" }));
                            ok &= m.is_some();
                        }
                        Err(e) => {
                            ok = false;
                            lines.push(format!("FAIL: screen request: the PNG does not read: {e}"));
                        }
                    },
                    None => {
                        ok = false;
                        lines.push("FAIL: screen request: no PNG was written".into());
                    }
                }

                // 2. the region path: overlay sliver, a drag, accept, written by the wiring.
                super::wire::set_pending(&Request {
                    save: true,
                    path: Some(out.clone()),
                    ..Request::default()
                });
                let shot = cx.background_executor().spawn(async { overlay::grab_monitor() }).await;
                if let Some(shot) = shot {
                    let mon = shot.monitor.bounds;
                    let handle = cx.update(|cx| overlay::open(shot, Mode::Probe, cx));
                    if let Some(handle) = handle {
                        cx.background_executor().timer(Duration::from_millis(600)).await;
                        let _ = handle.update(cx, |v, _, cx| v.sim_drag((0.1, 0.1), (0.5, 0.4), cx));
                        let want_w = (mon.w as f32 * 0.4) as i64;
                        let want_h = (mon.h as f32 * 0.3) as i64;
                        let before = pngs(&out).len();
                        let _ = handle.update(cx, |v, w, cx| v.accept(w, cx));
                        match wait_new(&cx, &out, before).await {
                            Some(p) => match image::image_dimensions(&p) {
                                Ok((w, h)) => {
                                    let good = (i64::from(w) - want_w).abs() <= 4 && (i64::from(h) - want_h).abs() <= 4;
                                    lines.push(format!("region request: {w}x{h} (wanted about {want_w}x{want_h}): {}", if good { "ok" } else { "FAIL" }));
                                    ok &= good;
                                }
                                Err(e) => {
                                    ok = false;
                                    lines.push(format!("FAIL: region: unreadable PNG: {e}"));
                                }
                            },
                            None => {
                                ok = false;
                                lines.push("FAIL: region request: no PNG was written".into());
                            }
                        }
                    } else {
                        ok = false;
                        lines.push("FAIL: region: overlay window not made".into());
                    }
                } else {
                    ok = false;
                    lines.push("FAIL: region: grab failed".into());
                }

                // 3. objects drawn on a capture, exported.
                let region = super::Region::new(primary.bounds.x, primary.bounds.y, primary.bounds.w.min(400), primary.bounds.h.min(300));
                match super::grab_region(region) {
                    Some(img) => {
                        let (w, h) = (img.width() as f32, img.height() as f32);
                        let mk = |tool, a: (f32, f32), b: (f32, f32), c: Rgb, size| {
                            let mut o = Object::new(tool, pt(a.0, a.1), c, size);
                            if o.pts.len() == 2 {
                                o.pts[1] = pt(b.0, b.1);
                            } else {
                                o.pts.push(pt(b.0, b.1));
                            }
                            o
                        };
                        let objs = vec![
                            mk(Tool::Rectangle, (10.0, 10.0), (w * 0.5, h * 0.5), Rgb(255, 0, 0), 3),
                            mk(Tool::Arrow, (w * 0.2, h * 0.9), (w * 0.8, h * 0.2), Rgb(0, 128, 0), 4),
                            mk(Tool::Line, (0.0, h * 0.5), (w, h * 0.5), Rgb(0, 0, 255), 2),
                            mk(Tool::Circle, (w * 0.5, h * 0.5), (w * 0.9, h * 0.9), Rgb(255, 255, 0), 3),
                            mk(Tool::Marker, (20.0, h * 0.7), (w * 0.6, h * 0.7), Rgb(255, 165, 0), 14),
                            mk(Tool::Pencil, (5.0, 5.0), (w * 0.3, h * 0.3), Rgb(255, 0, 255), 3),
                        ];
                        let crop = Rc { x: 0.0, y: 0.0, w, h };
                        let drawn = raster::render_crop(&img, crop, 1.0, &objs, Options::default());
                        let changed = drawn.pixels().zip(img.pixels()).filter(|(a, b)| a != b).count();
                        let size_ok = drawn.width() == img.width() && drawn.height() == img.height();
                        lines.push(format!("annotated {}x{}: {changed} pixels drawn: {}", drawn.width(), drawn.height(), if size_ok && changed > 100 { "ok" } else { "FAIL" }));
                        ok &= size_ok && changed > 100;
                        let settings = super::export::ExportSettings::default();
                        match super::export::save_to(&drawn, &out.join("annotated.png"), &settings) {
                            Ok(p) => match image::image_dimensions(&p) {
                                Ok((pw, ph)) if pw == drawn.width() && ph == drawn.height() => lines.push(format!("export: {} {pw}x{ph}: ok", p.display())),
                                other => {
                                    ok = false;
                                    lines.push(format!("FAIL: export: wrong file {other:?}"));
                                }
                            },
                            Err(e) => {
                                ok = false;
                                lines.push(format!("FAIL: export: {e}"));
                            }
                        }
                    }
                    None => {
                        ok = false;
                        lines.push("FAIL: annotate: grab failed".into());
                    }
                }

                cx.background_executor().timer(Duration::from_millis(300)).await;
                crate::crashlog::flush(Duration::from_millis(500));
                let log = crate::paths::log_file().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
                let borrowed = log.lines().filter(|l| l.contains("already borrowed")).count();
                lines.push(format!("log: {borrowed} lines with \"already borrowed\""));
                ok &= borrowed == 0;
                cx.update(|cx| end(cx, report, lines, ok, started, &out));
            })
            .detach();
        }
    });
    if PASSED.load(Ordering::Relaxed) { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

fn end(cx: &mut App, report: Option<String>, mut lines: Vec<String>, ok: bool, started: Instant, out: &Path) {
    lines.push(format!("total {:?}", started.elapsed()));
    let text = format!("shot e2e selftest: {}\n{}\n", if ok { "PASS" } else { "FAIL" }, lines.join("\n"));
    println!("{text}");
    if let Some(path) = report {
        let _ = std::fs::write(path, &text);
    }
    let _ = std::fs::remove_dir_all(out);
    PASSED.store(ok, Ordering::Relaxed);
    cx.quit();
}
