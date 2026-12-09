//! `arke.exe --shot-selftest [report-file]`: checks Shot's parts in this process, with no
//! resident Arke, tray or hotkey, and without taking the focus (windows sit in a sliver at the
//! primary display's bottom-right corner). The pin part opens two pins from a generated image,
//! zooms, rotates, sets the opacity, opens the menu, moves a window, encodes and saves the image
//! to a temporary folder (the clipboard is left alone), closes one pin, and checks the log has no
//! "already borrowed" (what a Win32 call made while GPUI holds the app produces). Prints the
//! result, writes it to the report file when one is named, and exits 0 (pass) or 1 (fail).
//!
//! Run it with its own `LOCALAPPDATA` and `APPDATA` so it touches none of the running Arke's data.

use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui::{App, AsyncApp};
use gpui_platform::application;
use image::RgbaImage;

use super::pin::{self, Place, Snapshot};
use crate::assets::Assets;

pub(crate) const ARG: &str = "--shot-selftest-pin";

static PASSED: AtomicBool = AtomicBool::new(false);

pub(crate) fn run(report: Option<String>) -> ExitCode {
    crate::crashlog::init();
    crate::platform::sys::refresh_ui_settings();
    rust_i18n::set_locale(&crate::platform::sys::ui_locale());
    let report = report.map(std::path::PathBuf::from);
    application().with_assets(Assets).with_quit_mode(gpui::QuitMode::Explicit).run(move |cx: &mut App| {
        log::info!("shot selftest: running");
        // The windows are made here, before the first await: an app with no window at all
        // would quit before the checks start.
        let started = Instant::now();
        let opened = (
            pin::open(picture(320, 200), Place::Probe, cx),
            pin::open(picture(60, 40), Place::Probe, cx),
        );
        let opening = started.elapsed();
        log::info!("shot selftest: windows made in {opening:?}: {}", if opened.0.is_ok() && opened.1.is_ok() { "ok" } else { "FAILED" });
        if let (Err(a), _) | (_, Err(a)) = &opened {
            finish(cx, report.as_deref(), vec![format!("FAIL: a pin window could not be made: {a}")], false);
            return;
        }
        cx.spawn(async move |cx| {
            log::info!("shot selftest: checks start");
            let mut lines = Vec::new();
            let mut ok = pin_part(cx, &mut lines, opened, opening).await;
            crate::crashlog::flush(Duration::from_millis(500));
            let log = crate::paths::log_file()
                .and_then(|p| std::fs::read_to_string(p).ok())
                .unwrap_or_default();
            let borrowed = log.lines().filter(|l| l.contains("already borrowed")).count();
            lines.push(format!("log: {borrowed} lines with \"already borrowed\""));
            ok &= borrowed == 0;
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
    let text = format!("shot selftest: {}\n{}\n", if ok { "PASS" } else { "FAIL" }, lines.join("\n"));
    println!("{text}");
    if let Some(path) = report {
        let _ = std::fs::write(path, &text);
    }
    PASSED.store(ok, Ordering::Relaxed);
    cx.quit();
}

/// A recognisable test picture: a horizontal ramp (so a rotation changes pixels), opaque.
fn picture(w: u32, h: u32) -> RgbaImage {
    RgbaImage::from_fn(w, h, |x, y| image::Rgba([(x * 255 / w.max(1)) as u8, (y * 255 / h.max(1)) as u8, 128, 255]))
}

fn close(a: (f32, f32), b: (f32, f32)) -> bool {
    (a.0 - b.0).abs() <= 1.5 && (a.1 - b.1).abs() <= 1.5
}

async fn settle(cx: &AsyncApp) {
    cx.background_executor().timer(Duration::from_millis(350)).await;
}

/// Checks `cond`, logging a line either way.
fn check(lines: &mut Vec<String>, ok: &mut bool, what: &str, cond: bool, detail: impl FnOnce() -> String) {
    if cond {
        lines.push(format!("ok: {what}"));
    } else {
        *ok = false;
        lines.push(format!("FAIL: {what}: {}", detail()));
    }
}

type Opened = (Result<gpui::WindowHandle<pin::PinView>, String>, Result<gpui::WindowHandle<pin::PinView>, String>);

async fn pin_part(cx: &mut AsyncApp, lines: &mut Vec<String>, opened: Opened, opening: Duration) -> bool {
    let mut ok = true;
    let (big, small) = match opened {
        (Ok(big), Ok(small)) => (big, small),
        (a, b) => {
            lines.push(format!("FAIL: pin windows could not be made: {:?} / {:?}", a.err(), b.err()));
            return false;
        }
    };
    lines.push(format!("two pins opened in {opening:?}"));
    settle(cx).await;
    let snap = |h: &gpui::WindowHandle<pin::PinView>, cx: &mut AsyncApp| -> Option<Snapshot> {
        h.update(cx, |view, window, _| view.snapshot(window)).ok()
    };

    let s = snap(&big, cx).unwrap_or_else(|| panic_snapshot());
    check(lines, &mut ok, "pin opens at the image size", close(s.viewport, s.wanted), || format!("{s:?}"));
    let s2 = snap(&small, cx).unwrap_or_else(|| panic_snapshot());
    check(
        lines,
        &mut ok,
        "a small image gets the 100 px minimum",
        s2.wanted.0 >= 100. && close(s2.viewport, s2.wanted),
        || format!("{s2:?}"),
    );

    // Scroll to zoom (ten steps up).
    for _ in 0..10 {
        let _ = big.update(cx, |view, window, cx| view.zoom(true, window, cx));
    }
    settle(cx).await;
    let z = snap(&big, cx).unwrap_or_else(|| panic_snapshot());
    check(
        lines,
        &mut ok,
        "zoom grows the window",
        z.scale > 1.3 && z.wanted.0 > s.wanted.0 && close(z.viewport, z.wanted),
        || format!("{z:?}"),
    );

    // Opacity.
    let _ = big.update(cx, |view, _, cx| view.set_opacity(0.4, cx));
    let o = snap(&big, cx).unwrap_or_else(|| panic_snapshot());
    check(lines, &mut ok, "opacity is set", (o.opacity - 0.4).abs() < 1e-6, || format!("{o:?}"));

    // Rotate right: width and height swap, the window follows.
    let _ = big.update(cx, |view, window, cx| view.rotate(true, window, cx));
    settle(cx).await;
    let r = snap(&big, cx).unwrap_or_else(|| panic_snapshot());
    check(
        lines,
        &mut ok,
        "rotate right swaps the image sides and resizes the window",
        r.image == (200, 320) && close(r.viewport, r.wanted),
        || format!("{r:?}"),
    );
    let rotated = big.update(cx, |view, _, _| view.image()).ok();
    let corner_ok = rotated.is_some_and(|img| {
        // The top-left of the original (ramp start, dark red) goes to the top-right.
        let (w, _) = img.dimensions();
        img.get_pixel(w - 1, 0)[0] < 10 && img.get_pixel(0, 0)[0] < 10
    });
    check(lines, &mut ok, "rotation turned the pixels", corner_ok, || "pixels not rotated".into());

    // The menu grows a small pin, closing it shrinks it back.
    let _ = small.update(cx, |view, window, cx| view.set_menu(Some(gpui::point(gpui::px(10.), gpui::px(10.))), window, cx));
    settle(cx).await;
    let m = snap(&small, cx).unwrap_or_else(|| panic_snapshot());
    check(
        lines,
        &mut ok,
        "the menu opens inside the window and the window grows to hold it",
        m.menu_open && m.viewport.1 > s2.viewport.1 && close(m.viewport, m.wanted),
        || format!("{m:?}"),
    );
    let _ = small.update(cx, |view, window, cx| view.set_menu(None, window, cx));
    settle(cx).await;
    let m2 = snap(&small, cx).unwrap_or_else(|| panic_snapshot());
    check(lines, &mut ok, "closing the menu shrinks it back", !m2.menu_open && close(m2.viewport, s2.viewport), || format!("{m2:?}"));

    // Moving (what dragging does), deferred Win32.
    let before = snap(&big, cx).and_then(|s| s.origin);
    if let Some((x, y)) = before {
        let _ = big.update(cx, |view, _, cx| view.move_to(x - 40, y - 30, cx));
        settle(cx).await;
        let after = snap(&big, cx).and_then(|s| s.origin);
        check(lines, &mut ok, "the window moves", after == Some((x - 40, y - 30)), || format!("{before:?} -> {after:?}"));
    } else {
        check(lines, &mut ok, "the window position can be read", false, || "no position".into());
    }

    // Copy and save: the encoding and the file, not the clipboard or a dialog.
    let img = big.update(cx, |view, _, _| view.image()).ok();
    if let Some(img) = img {
        let png = cx.background_executor().spawn({
            let img = img.clone();
            async move { pin::encode_png(&img) }
        });
        let png = png.await;
        let decoded = png.as_ref().ok().and_then(|b| image::load_from_memory(b).ok());
        check(
            lines,
            &mut ok,
            "the PNG for the clipboard decodes back to the same size",
            decoded.is_some_and(|d| (d.width(), d.height()) == img.dimensions()),
            || format!("{:?}", png.map(|b| b.len())),
        );
        let dir = std::env::temp_dir().join(format!("shot-selftest-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        for name in ["pin.png", "pin.jpg", "pin.bmp"] {
            let path = dir.join(name);
            let saved = pin::save_image(&img, &path);
            let readable = image::open(&path).map(|d| (d.width(), d.height())).ok();
            check(
                lines,
                &mut ok,
                &format!("save as {name}"),
                saved.is_ok() && readable == Some(img.dimensions()),
                || format!("{saved:?} {readable:?}"),
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    // Closing one pin leaves the other.
    let _ = big.update(cx, |_, window, _| window.remove_window());
    settle(cx).await;
    check(lines, &mut ok, "closing a pin leaves the others", big.update(cx, |_, _, _| ()).is_err() && snap(&small, cx).is_some(), || "window state wrong".into());
    let _ = small.update(cx, |_, window, _| window.remove_window());
    settle(cx).await;
    ok
}

fn panic_snapshot() -> Snapshot {
    Snapshot { image: (0, 0), scale: 0., opacity: 0., menu_open: false, viewport: (0., 0.), wanted: (1., 1.), origin: None }
}
