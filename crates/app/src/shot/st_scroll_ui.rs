//! `arke.exe --shot-selftest-scroll-ui [report]`: the screens of the scrolling capture, without
//! scrolling anything. A made-up picture 20000 pixels tall opens in the long editor (a sliver in
//! the screen's corner, no focus taken): it is cut into textures, painted, scrolled to its end,
//! zoomed, drawn on near the bottom and rendered. Then the indicator is put up and read. The log
//! must have no "already borrowed". Uses its own settings file; the clipboard is not touched.

use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui::App;
use gpui_platform::application;
use image::RgbaImage;

use super::annot::geom::pt;
use super::annot::tool::Tool;
use super::annot::view::tiles;
use super::config;
use super::scroll_ui::{editor, indicator};
use crate::assets::Assets;

pub(crate) const ARG: &str = "--shot-selftest-scroll-ui";

const W: u32 = 900;
const H: u32 = 20_000;

static PASSED: AtomicBool = AtomicBool::new(false);

struct Report {
    lines: Vec<String>,
    ok: bool,
}

impl Report {
    fn check(&mut self, what: &str, passed: bool, detail: impl std::fmt::Display) {
        self.ok &= passed;
        self.lines.push(format!("{} {what}: {detail}", if passed { "ok  " } else { "FAIL" }));
    }
}

pub(crate) fn run(report: Option<String>) -> ExitCode {
    let started = Instant::now();
    let dir = std::env::temp_dir().join(format!("shot-selftest-scroll-ui-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    // SAFETY: set before any other thread exists, as the daemon self-test does.
    unsafe { std::env::set_var("ARKE_SHOT_INI", dir.join("flameshot.ini")) };
    let _ = config::with(|c| c.buttons());
    let Some(monitor) = super::monitors().into_iter().next() else {
        write(report, vec!["FAIL: no monitor".into()], false, started);
        return ExitCode::FAILURE;
    };
    crate::crashlog::init();
    application().with_assets(Assets).with_quit_mode(gpui::QuitMode::Explicit).run(move |cx: &mut App| {
        cx.spawn(async move |cx| {
            let mut r = Report { lines: Vec::new(), ok: true };
            let scale = monitor.scale();
            let t = Instant::now();
            let (image, strips) = cx
                .background_executor()
                .spawn(async move {
                    let image = Arc::new(page(W, H));
                    let strips = tiles(&image);
                    (image, strips)
                })
                .await;
            let tallest = strips.iter().map(|s| s.h).max().unwrap_or(0);
            let rows: u32 = strips.iter().map(|s| s.h).sum();
            r.check(
                "textures",
                rows == H && tallest <= 4096,
                format!("{} strips, tallest {tallest}, {rows} rows, made in {:?}", strips.len(), t.elapsed()),
            );

            let handle = cx.update(|cx| {
                editor::open_ready(Arc::clone(&image), strips, &monitor, editor::Mode::Probe, cx)
            });
            if let Some(handle) = handle {
                let t = Instant::now();
                let mut painted = 0;
                while t.elapsed() < Duration::from_secs(8) && painted == 0 {
                    cx.background_executor().timer(Duration::from_millis(100)).await;
                    painted = handle.update(cx, |v, _, _| v.diagnostics().4).unwrap_or(0);
                }
                let first = handle.update(cx, |v, _, _| v.long_viewport()).ok().flatten();
                match first {
                    Some(vp) => {
                        r.check(
                            "editor shows the top of the long picture",
                            painted > 0 && vp.view.1 > 0.0 && vp.zoom <= 1.0 && vp.scroll.1 == 0.0 && vp.max_scroll().1 > 0.0,
                            format!("painted {painted}, window {:?}, zoom {}, can scroll {}", vp.view, vp.zoom, vp.max_scroll().1),
                        );
                    }
                    None => r.check("editor shows the top of the long picture", false, "no viewport"),
                }

                let _ = handle.update(cx, |v, _, cx| v.sim_key("end", false, cx));
                cx.background_executor().timer(Duration::from_millis(300)).await;
                if let Some(vp) = handle.update(cx, |v, _, _| v.long_viewport()).ok().flatten() {
                    let bottom = vp.offset().y + vp.content.1 * vp.zoom;
                    r.check(
                        "End scrolls to the last row",
                        (bottom - vp.view.1).abs() < 1.0,
                        format!("bottom of the picture at {bottom}, window {}", vp.view.1),
                    );
                }

                let zoom = |v: &super::annot::view::AnnotView| v.long_viewport().map_or(0.0, |v| v.zoom);
                let before = handle.update(cx, |v, _, _| zoom(v)).unwrap_or(0.0);
                let _ = handle.update(cx, |v, _, cx| v.sim_key("=", true, cx));
                let bigger = handle.update(cx, |v, _, _| zoom(v)).unwrap_or(0.0);
                let _ = handle.update(cx, |v, _, cx| v.sim_key("0", true, cx));
                let fitted = handle.update(cx, |v, _, _| zoom(v)).unwrap_or(0.0);
                r.check(
                    "zoom in, then fit the width",
                    bigger > before && (fitted - before).abs() < 0.001,
                    format!("{before} -> {bigger} -> {fitted}"),
                );

                // A rectangle near the bottom of the picture, in the layers' own units.
                let y = (H - 300) as f32 / scale;
                let _ = handle.update(cx, |v, _, cx| {
                    v.sim_draw(Tool::Rectangle, pt(40.0, y), pt(200.0, y + 80.0 / scale), cx);
                });
                cx.background_executor().timer(Duration::from_millis(300)).await;
                if let Ok(make) = handle.update(cx, |v, _, _| editor::render(v)) {
                    let t = Instant::now();
                    let out = cx.background_executor().spawn(async move { make() }).await;
                    let (x, py) = ((100.0 * scale) as u32, H - 260);
                    let changed = out.dimensions() == image.dimensions() && out.get_pixel(x, py) != image.get_pixel(x, py);
                    r.check(
                        "the drawing is in the finished picture",
                        changed,
                        format!("{:?}, rendered in {:?}", out.dimensions(), t.elapsed()),
                    );
                } else {
                    r.check("the drawing is in the finished picture", false, "the editor is gone");
                }

                let _ = handle.update(cx, |v, _, cx| v.sim_press(Tool::Exit, cx));
                cx.background_executor().timer(Duration::from_millis(300)).await;
                let gone = handle.update(cx, |_, _, _| ()).is_err();
                r.check("Exit closes the editor", gone, gone);
            } else {
                r.check("editor window", false, "could not be made");
            }

            let progress = Arc::new(indicator::Progress::default());
            progress.frames.store(3, Ordering::Relaxed);
            progress.height.store(2400, Ordering::Relaxed);
            let region = super::Region::new(monitor.work.x + 100, monitor.work.y + 100, 600, 400);
            let shown = cx.update(|cx| {
                indicator::open(region, &monitor, progress, Arc::new(|| {}), indicator::Mode::Probe, cx)
            });
            cx.background_executor().timer(Duration::from_millis(400)).await;
            let text = shown.and_then(|h| h.update(cx, |v, _, _| v.text()).ok()).unwrap_or_default();
            r.check("indicator", text == indicator::status_text(3, 2400), &text);
            cx.update(|cx| indicator::close(shown, cx));

            cx.background_executor().timer(Duration::from_millis(300)).await;
            crate::crashlog::flush(Duration::from_millis(500));
            let log = crate::paths::log_file().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
            let borrowed = log.lines().filter(|l| l.contains("already borrowed")).count();
            r.check("log", borrowed == 0, format!("{borrowed} lines with \"already borrowed\""));
            cx.update(|cx| {
                write(report, r.lines, r.ok, started);
                PASSED.store(r.ok, Ordering::Relaxed);
                cx.quit();
            });
        })
        .detach();
    });
    let _ = std::fs::remove_dir_all(&dir);
    if PASSED.load(Ordering::Relaxed) { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

/// A page with something different on every row.
fn page(w: u32, h: u32) -> RgbaImage {
    RgbaImage::from_fn(w, h, |x, y| image::Rgba([((x + y / 7) % 251) as u8, (y % 241) as u8, (y / 241 % 251) as u8, 255]))
}

fn write(report: Option<String>, mut lines: Vec<String>, ok: bool, started: Instant) {
    lines.push(format!("total {:?}", started.elapsed()));
    let text = format!("shot selftest (scroll-ui): {}\n{}\n", if ok { "PASS" } else { "FAIL" }, lines.join("\n"));
    println!("{text}");
    if let Some(path) = report {
        let _ = std::fs::write(path, &text);
    }
}
