//! `arke.exe --shot-selftest-dpi [report]`: the coordinates, with a real mouse on a real screen.
//!
//! 1. Print: a window made here (a plain popup of a known colour, at a known place) is brought to
//!    the front; `foreground_target` must pick it and the capture must be exactly its frame, in
//!    its colour.
//! 2. Ctrl+Print: the overlay covers the monitor on a made-up screenshot whose every pixel can be
//!    told from its neighbours. A drag is injected with `SendInput` at *physical* screen
//!    coordinates (what a user's mouse is), and then the screen itself is read back: the selection
//!    must be where the mouse went, the frame and the toolbar buttons must be drawn there (pixels),
//!    the picture inside the frame must be the screenshot's pixels at the same place, and the
//!    saved crop must be those pixels. On a screen at 100 % this proves little; on 125/150 % it is
//!    the test of the scale handling.
//!
//! Moves the real mouse for a few seconds: run it when nobody is using the machine. Uses its own
//! settings file; the clipboard is not touched.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui::App;
use gpui_platform::application;

use super::annot::tool::Tool;
use super::overlay::{self, Mode, Shot, Variant};
use super::{MonitorInfo, Region, Source, config};
use crate::assets::Assets;

pub(crate) const ARG: &str = "--shot-selftest-dpi";

static PASSED: AtomicBool = AtomicBool::new(false);

pub(crate) fn run(report: Option<String>) -> ExitCode {
    let started = Instant::now();
    let dir = std::env::temp_dir().join(format!("shot-selftest-dpi-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    // SAFETY: set before any other thread exists, as the bar self-test does.
    unsafe { std::env::set_var("ARKE_SHOT_INI", dir.join("flameshot.ini")) };
    config::with(|c| {
        c.set("savePath", &dir.to_string_lossy());
        c.set_flag("savePathFixed", true);
        c.set("filenamePattern", "dpitest");
        c.set("saveAsFileExtension", "png");
    });
    let Some(monitor) = super::monitors().into_iter().next() else {
        return finish(report, vec!["FAIL: no monitor".into()], false, started);
    };
    let mut lines = vec![format!(
        "monitor {}x{} at ({},{}), dpi {} = {:.0} %",
        monitor.bounds.w,
        monitor.bounds.h,
        monitor.bounds.x,
        monitor.bounds.y,
        monitor.dpi,
        monitor.scale() * 100.0
    )];
    let mut ok = true;

    // ---- Print: the window in front
    ok &= print_part(&monitor, &mut lines);

    // ---- Ctrl+Print: the overlay
    crate::crashlog::init();
    let out = dir.clone();
    application().with_assets(Assets).with_quit_mode(gpui::QuitMode::Explicit).run(move |cx: &mut App| {
        cx.spawn(async move |cx| {
            let mut lines = lines;
            let mut ok = ok;
            let (w, h) = (monitor.bounds.w.max(1) as u32, monitor.bounds.h.max(1) as u32);
            let mon = monitor.clone();
            let picture = cx.background_executor().spawn(async move { fake_shot(w, h, mon) }).await;
            let fake = std::sync::Arc::clone(&picture.image);
            let handle = cx.update(|cx| overlay::open(picture, Mode::Foreground, cx));
            let Some(handle) = handle else {
                lines.push("FAIL: the overlay could not be made".into());
                cx.update(|cx| end(cx, report, lines, false, started));
                return;
            };
            // Wait for the window to be at its place and drawn.
            let t = Instant::now();
            loop {
                cx.background_executor().timer(Duration::from_millis(100)).await;
                let placed = handle.update(cx, |v, _, _| v.native_rect()).ok().flatten() == Some(monitor.bounds)
                    && handle.update(cx, |v, _, _| v.diagnostics().5).unwrap_or(0) > 2;
                if placed || t.elapsed() > Duration::from_secs(8) {
                    break;
                }
            }
            cx.background_executor().timer(Duration::from_millis(400)).await;
            let (vw, vh, k, mw, mh, _) = handle.update(cx, |v, _, _| v.diagnostics()).unwrap_or_default();
            let native = handle.update(cx, |v, _, _| v.native_rect()).ok().flatten();
            let covers = native == Some(monitor.bounds);
            lines.push(format!(
                "overlay: window {native:?} for monitor {:?}: {}",
                monitor.bounds,
                if covers { "ok" } else { "FAIL" }
            ));
            ok &= covers;
            let scale_ok = (vw * k - mw as f32).abs() < 1.5 && (vh * k - mh as f32).abs() < 1.5 && (k - monitor.scale()).abs() < 0.02;
            lines.push(format!(
                "overlay: viewport {vw}x{vh} logical x scale {k:.3} = {:.0}x{:.0} physical (monitor {mw}x{mh}, scale {:.3}): {}",
                vw * k,
                vh * k,
                monitor.scale(),
                if scale_ok { "ok" } else { "FAIL" }
            ));
            ok &= scale_ok;

            // The drag, at physical coordinates, as a mouse makes it.
            let (ox, oy) = (monitor.bounds.x, monitor.bounds.y);
            let s = (ox + mw * 35 / 100, oy + mh * 30 / 100);
            let e = (ox + mw * 70 / 100, oy + mh * 65 / 100);
            let want = Region::new(s.0 - ox, s.1 - oy, e.0 - s.0, e.1 - s.1);
            let mut got_cursor = Vec::new();
            got_cursor.push(win::move_to(s.0, s.1));
            cx.background_executor().timer(Duration::from_millis(200)).await;
            win::button(true);
            for i in 1..=8 {
                cx.background_executor().timer(Duration::from_millis(60)).await;
                got_cursor.push(win::move_to(s.0 + (e.0 - s.0) * i / 8, s.1 + (e.1 - s.1) * i / 8));
            }
            cx.background_executor().timer(Duration::from_millis(150)).await;
            win::button(false);
            cx.background_executor().timer(Duration::from_millis(500)).await;
            let at_target = got_cursor.first() == Some(&s) && got_cursor.last() == Some(&e);
            lines.push(format!(
                "mouse: injected ({},{}) -> ({},{}); the cursor was at {:?} .. {:?}: {}",
                s.0, s.1, e.0, e.1, got_cursor.first(), got_cursor.last(),
                if at_target { "ok" } else { "FAIL (SendInput did not land where asked)" }
            ));
            ok &= at_target;

            let sel = handle.update(cx, |v, _, _| v.selection()).unwrap_or_default();
            let has = handle.update(cx, |v, _, _| v.has_selection()).unwrap_or(false);
            let near = |a: i32, b: i32| (a - b).abs() <= 2;
            let sel_ok = has && near(sel.x, want.x) && near(sel.y, want.y) && near(sel.w, want.w) && near(sel.h, want.h);
            lines.push(format!(
                "selection: {}x{}+{}+{} physical, the mouse went {}x{}+{}+{}: {}",
                sel.w, sel.h, sel.x, sel.y, want.w, want.h, want.x, want.y,
                if sel_ok { "ok" } else { "FAIL" }
            ));
            ok &= sel_ok;

            // The bar shows after the next frame.
            let t = Instant::now();
            let mut bar = Vec::new();
            while t.elapsed() < Duration::from_secs(5) && bar.is_empty() {
                cx.background_executor().timer(Duration::from_millis(100)).await;
                bar = handle.update(cx, |v, _, _| v.bar_layout()).unwrap_or_default();
            }
            cx.background_executor().timer(Duration::from_millis(500)).await;
            let look = handle.update(cx, |v, _, _| v.look()).unwrap_or_else(|_| overlay::Look::from_config());

            // The screen itself.
            let b = monitor.bounds;
            let screen = cx.background_executor().spawn(async move { super::grab_region(b) }).await;
            match screen {
                None => {
                    lines.push("FAIL: the screen could not be read back".into());
                    ok = false;
                }
                Some(screen) => {
                    let (c, i) = checks(&screen, &fake, sel, &bar, k, look, monitor.bounds);
                    ok &= c;
                    lines.extend(i);
                }
            }

            // Save: the crop must be the screenshot's pixels of the selection.
            let t = Instant::now();
            let _ = handle.update(cx, |view, window, cx| view.press_button(Tool::Save, Variant::Plain, window, cx));
            let mut file = None;
            while t.elapsed() < Duration::from_secs(10) {
                cx.background_executor().timer(Duration::from_millis(100)).await;
                file = written(&out);
                if file.is_some() {
                    break;
                }
            }
            match file.and_then(|f| image::open(&f).ok()) {
                Some(img) => {
                    let img = img.to_rgba8();
                    let size_ok = i64::from(img.width()) == i64::from(sel.w) && i64::from(img.height()) == i64::from(sel.h);
                    let mut bad = 0;
                    let mut n = 0;
                    for fy in [0.0, 0.2, 0.5, 0.8, 0.999] {
                        for fx in [0.0, 0.3, 0.5, 0.7, 0.999] {
                            let (x, y) = ((fx * f64::from(img.width())) as u32, (fy * f64::from(img.height())) as u32);
                            let want = fake.get_pixel((sel.x as u32 + x).min(fake.width() - 1), (sel.y as u32 + y).min(fake.height() - 1));
                            n += 1;
                            if !close(img.get_pixel(x, y).0, want.0, 2) {
                                bad += 1;
                            }
                        }
                    }
                    let good = size_ok && bad == 0;
                    lines.push(format!(
                        "crop: saved {}x{} (selection {}x{}), {bad} of {n} sampled pixels differ from the screenshot's at +{}+{}: {}",
                        img.width(), img.height(), sel.w, sel.h, sel.x, sel.y,
                        if good { "ok" } else { "FAIL" }
                    ));
                    ok &= good;
                }
                None => {
                    lines.push("FAIL: crop: no picture was written".into());
                    ok = false;
                }
            }
            let closed = handle.update(cx, |view, _, _| view.is_done()).unwrap_or(true);
            ok &= closed;
            // The window key: the overlay opens with the window already selected, and the bar up.
            cx.background_executor().timer(Duration::from_millis(300)).await;
            let (w, h) = (monitor.bounds.w.max(1) as u32, monitor.bounds.h.max(1) as u32);
            let mon = monitor.clone();
            let picture = cx.background_executor().spawn(async move { fake_shot(w, h, mon) }).await;
            let window = Region::new(monitor.bounds.x + 309, monitor.bounds.y + 200, 901, 601);
            let local = window.translate(-monitor.bounds.x, -monitor.bounds.y);
            match cx.update(|cx| overlay::open(picture, Mode::Foreground, cx)) {
                Some(second) => {
                    let _ = second.update(cx, |v, _, cx| v.preselect(window, cx));
                    let t = Instant::now();
                    let mut shown = false;
                    while t.elapsed() < Duration::from_secs(8) && !shown {
                        cx.background_executor().timer(Duration::from_millis(100)).await;
                        shown = second.update(cx, |v, _, _| v.has_selection() && !v.bar_layout().is_empty()).unwrap_or(false);
                    }
                    let got = second.update(cx, |v, _, _| v.selection()).unwrap_or_default();
                    let good = shown && got == local;
                    lines.push(format!(
                        "window key: overlay opened with {}x{}+{}+{} selected (window {}x{}+{}+{}), bar up {shown}: {}",
                        got.w, got.h, got.x, got.y, local.w, local.h, local.x, local.y,
                        if good { "ok" } else { "FAIL" }
                    ));
                    ok &= good;
                    let _ = second.update(cx, |v, window, cx| v.close(window, cx));
                }
                None => {
                    lines.push("FAIL: window key: the overlay could not be made".into());
                    ok = false;
                }
            }
            cx.background_executor().timer(Duration::from_millis(800)).await;
            crate::crashlog::flush(Duration::from_millis(500));
            let log = crate::paths::log_file().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
            let count = |needle: &str| log.lines().filter(|l| l.contains(needle)).count();
            let (nf, bw) = (count("window not found"), count("already borrowed"));
            lines.push(format!("log: {nf} lines with \"window not found\", {bw} with \"already borrowed\": {}", if nf + bw == 0 { "ok" } else { "FAIL" }));
            ok &= nf + bw == 0;
            cx.update(|cx| end(cx, report, lines, ok, started));
        })
        .detach();
    });
    let _ = std::fs::remove_dir_all(&dir);
    if PASSED.load(Ordering::Relaxed) { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

/// A picture the size of the monitor in which no pixel looks like its neighbour, so a picture
/// shifted or scaled by one pixel is told at once.
fn fake_shot(w: u32, h: u32, monitor: MonitorInfo) -> Shot {
    let image = image::RgbaImage::from_fn(w, h, |x, y| {
        image::Rgba([(x.wrapping_mul(37) % 256) as u8, (y.wrapping_mul(53) % 256) as u8, ((x ^ y).wrapping_mul(29) % 256) as u8, 255])
    });
    let mut bgra = image.as_raw().clone();
    for p in bgra.as_chunks_mut::<4>().0 {
        p.swap(0, 2);
    }
    let buffer = image::RgbaImage::from_raw(w, h, bgra).unwrap_or_else(|| image::RgbaImage::new(1, 1));
    let texture = std::sync::Arc::new(gpui::RenderImage::new(vec![image::Frame::new(buffer)]));
    Shot { image: std::sync::Arc::new(image), texture, monitors: vec![monitor.clone()], monitor, source: Source::Region }
}

fn close(a: [u8; 4], b: [u8; 4], tol: i32) -> bool {
    (0..3).all(|i| (i32::from(a[i]) - i32::from(b[i])).abs() <= tol)
}

/// What the screen must show: the screenshot inside the frame, dimmed outside, the accent frame
/// on the selection's edge, a button of the bar where the bar says.
fn checks(
    screen: &image::RgbaImage,
    fake: &image::RgbaImage,
    sel: Region,
    bar: &[super::buttons::Placed],
    k: f32,
    look: overlay::Look,
    monitor: Region,
) -> (bool, Vec<String>) {
    let mut ok = true;
    let mut lines = Vec::new();
    let at = |x: i32, y: i32| screen.get_pixel(x.clamp(0, screen.width() as i32 - 1) as u32, y.clamp(0, screen.height() as i32 - 1) as u32).0;
    let src = |x: i32, y: i32| fake.get_pixel(x.clamp(0, fake.width() as i32 - 1) as u32, y.clamp(0, fake.height() as i32 - 1) as u32).0;

    // Inside the frame: the screenshot's own pixels (a few from the edge, away from the badge).
    let mut bad = 0;
    let mut n = 0;
    for fy in [0.25, 0.5, 0.75] {
        for fx in [0.25, 0.5, 0.75] {
            let (x, y) = (sel.x + (fx * sel.w as f32) as i32, sel.y + (fy * sel.h as f32) as i32);
            n += 1;
            if !close(at(x, y), src(x, y), 6) {
                bad += 1;
            }
        }
    }
    let inside = bad == 0;
    lines.push(format!("screen: {bad} of {n} pixels inside the frame differ from the screenshot's: {}", if inside { "ok" } else { "FAIL" }));
    ok &= inside;

    // Outside: dimmed, so darker than the screenshot by the dim's alpha.
    let keep = (255 - i32::from(look.dim)) as f32 / 255.0;
    let mut bad = 0;
    let mut n = 0;
    for (x, y) in [(sel.x / 2, sel.y + sel.h / 2), (sel.x + sel.w / 2, sel.y / 2), (sel.x + sel.w + (monitor.w - sel.x - sel.w) / 2, sel.y + sel.h / 2)] {
        if bar.iter().any(|p| {
            let (bx, by) = ((p.rect.x * k) as i32, (p.rect.y * k) as i32);
            x >= bx - 4 && x <= bx + (p.rect.w * k) as i32 + 4 && y >= by - 4 && y <= by + (p.rect.h * k) as i32 + 4
        }) {
            continue;
        }
        n += 1;
        let (s, f) = (at(x, y), src(x, y));
        if !(0..3).all(|i| (f32::from(s[i]) - f32::from(f[i]) * keep).abs() <= 10.0) {
            bad += 1;
        }
    }
    let outside = bad == 0 && n > 0;
    lines.push(format!("screen: {bad} of {n} pixels outside the frame are not the dimmed screenshot: {}", if outside { "ok" } else { "FAIL" }));
    ok &= outside;

    // The frame: the accent colour within a pixel or two of each edge's middle.
    let accent = [look.accent[0], look.accent[1], look.accent[2], 255];
    let is_accent = |x: i32, y: i32| close(at(x, y), accent, 14);
    let (mx, my) = (sel.x + sel.w / 2, sel.y + sel.h / 2);
    let edges = [
        (sel.x - 3..=sel.x + 3).any(|x| is_accent(x, my)),
        (sel.x + sel.w - 3..=sel.x + sel.w + 3).any(|x| is_accent(x, my)),
        (sel.y - 3..=sel.y + 3).any(|y| is_accent(mx, y)),
        (sel.y + sel.h - 3..=sel.y + sel.h + 3).any(|y| is_accent(mx, y)),
    ];
    let frame = edges.iter().all(|e| *e);
    lines.push(format!("screen: accent frame on the left/right/top/bottom edge: {edges:?}: {}", if frame { "ok" } else { "FAIL" }));
    ok &= frame;

    // The bar: every button on the monitor, a button's colour drawn where the bar says, and the
    // bar next to the selection.
    let mut off = 0;
    let mut missing = 0;
    for p in bar {
        let (x0, y0) = ((p.rect.x * k).round() as i32, (p.rect.y * k).round() as i32);
        let (x1, y1) = (((p.rect.x + p.rect.w) * k).round() as i32, ((p.rect.y + p.rect.h) * k).round() as i32);
        if x0 < 0 || y0 < 0 || x1 > monitor.w || y1 > monitor.h {
            off += 1;
            continue;
        }
        // Top middle, 3 logical pixels in: the button's own colour, clear of its icon.
        let (px, py) = ((x0 + x1) / 2, y0 + (3.0 * k).round() as i32);
        if !close(at(px, py), accent, 14) {
            missing += 1;
        }
    }
    let placed = !bar.is_empty() && off == 0 && missing == 0;
    lines.push(format!(
        "screen: {} bar buttons, {off} off the monitor, {missing} not drawn where the bar says: {}",
        bar.len(),
        if placed { "ok" } else { "FAIL" }
    ));
    ok &= placed;
    if !bar.is_empty() {
        let (l, t) = bar.iter().fold((f32::MAX, f32::MAX), |a, p| (a.0.min(p.rect.x * k), a.1.min(p.rect.y * k)));
        let (r, b) = bar.iter().fold((0.0f32, 0.0f32), |a, p| (a.0.max((p.rect.x + p.rect.w) * k), a.1.max((p.rect.y + p.rect.h) * k)));
        let gap_x = (sel.x as f32 - r).max(l - (sel.x + sel.w) as f32).max(0.0);
        let gap_y = (sel.y as f32 - b).max(t - (sel.y + sel.h) as f32).max(0.0);
        let limit = 40.0 * k;
        let near = gap_x <= limit && gap_y <= limit;
        lines.push(format!("screen: the bar is {gap_x:.0} px (x) and {gap_y:.0} px (y) from the selection (at most {limit:.0}): {}", if near { "ok" } else { "FAIL" }));
        ok &= near;
    }
    (ok, lines)
}

/// The picture the save wrote, if it is there.
fn written(dir: &Path) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|e| e == "png") && p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("dpitest")))
        .filter(|p| std::fs::metadata(p).is_ok_and(|m| m.len() > 0))
}

/// Print, on a window of ours.
fn print_part(monitor: &MonitorInfo, lines: &mut Vec<String>) -> bool {
    let frame = Region::new(monitor.bounds.x + 200, monitor.bounds.y + 150, 480, 320);
    let color = (12u8, 200u8, 34u8);
    let Some(window) = win::TestWindow::create(frame, color) else {
        lines.push("FAIL: print: the test window could not be made".into());
        return false;
    };
    super::grab::ALLOW_OWN.store(true, Ordering::Relaxed);
    let front = window.bring_to_front();
    let target = super::foreground_target();
    let picked = target.is_some_and(|t| t.0 == window.hwnd);
    let capture = target.and_then(super::capture_window_of);
    let mut ok = front && picked;
    let detail = match &capture {
        Some(c) => {
            let region_ok = c.region == frame && c.image.width() == frame.w as u32 && c.image.height() == frame.h as u32;
            let mut bad = 0;
            for (fx, fy) in [(0.05, 0.05), (0.5, 0.5), (0.95, 0.95), (0.05, 0.95), (0.95, 0.05)] {
                let (x, y) = ((fx * f64::from(c.image.width())) as u32, (fy * f64::from(c.image.height())) as u32);
                if !close(c.image.get_pixel(x, y).0, [color.0, color.1, color.2, 255], 3) {
                    bad += 1;
                }
            }
            ok &= region_ok && bad == 0;
            format!(
                "captured {}x{} at ({},{}), the window is {}x{} at ({},{}), {bad} of 5 sampled pixels are not its colour: {}",
                c.image.width(), c.image.height(), c.region.x, c.region.y, frame.w, frame.h, frame.x, frame.y,
                if region_ok && bad == 0 { "ok" } else { "FAIL" }
            )
        }
        None => {
            ok = false;
            "nothing captured: FAIL".to_owned()
        }
    };
    lines.push(format!(
        "print: test window in front {}, foreground_target {} ({target:?}); {detail}",
        if front { "ok" } else { "FAIL (Windows would not give it the focus)" },
        if picked { "picked it" } else { "FAIL picked another window" },
    ));
    drop(window);
    ok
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
    let text = format!("shot selftest (dpi): {}\n{}\n", if ok { "PASS" } else { "FAIL" }, lines.join("\n"));
    println!("{text}");
    if let Some(path) = report {
        let _ = std::fs::write(path, &text);
    }
}

#[cfg(windows)]
pub(super) mod win {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows::Win32::Graphics::Gdi::CreateSolidBrush;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, MOUSE_EVENT_FLAGS,
        MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_VIRTUALDESK,
        MOUSEINPUT, SendInput, VK_MENU,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos, GetForegroundWindow, GetSystemMetrics,
        MSG, PM_REMOVE, PeekMessageW, RegisterClassW, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
        SM_YVIRTUALSCREEN, SetForegroundWindow, TranslateMessage, WNDCLASSW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
    };
    use windows::core::w;

    use super::Region;

    unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        // SAFETY: the arguments are the ones Windows gave this window procedure.
        unsafe { DefWindowProcW(hwnd, msg, w, l) }
    }

    fn send(inputs: &[INPUT]) {
        // SAFETY: a slice of fully initialised INPUT structs and their size.
        unsafe { SendInput(inputs, std::mem::size_of::<INPUT>() as i32) };
    }

    fn mouse(dx: i32, dy: i32, flags: MOUSE_EVENT_FLAGS) -> INPUT {
        INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 { mi: MOUSEINPUT { dx, dy, mouseData: 0, dwFlags: flags, time: 0, dwExtraInfo: 0 } },
        }
    }

    fn cursor() -> (i32, i32) {
        let mut p = POINT::default();
        // SAFETY: a stack out-parameter.
        let _ = unsafe { GetCursorPos(&mut p) };
        (p.x, p.y)
    }

    /// Moves the mouse to physical (`x`, `y`) with `SendInput` (absolute, over the virtual
    /// desktop) and returns where the cursor really is: the position asked for is rounded up in
    /// the 0..65535 range so that it maps back to exactly that pixel.
    pub(in crate::shot) fn move_to(x: i32, y: i32) -> (i32, i32) {
        // SAFETY: plain metrics queries.
        let (vx, vy, vw, vh) = unsafe {
            (
                GetSystemMetrics(SM_XVIRTUALSCREEN),
                GetSystemMetrics(SM_YVIRTUALSCREEN),
                GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1),
                GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1),
            )
        };
        let norm = |v: i32, origin: i32, span: i32| (i64::from(v - origin) * 65536 + i64::from(span) - 1) / i64::from(span);
        let (nx, ny) = (norm(x, vx, vw), norm(y, vy, vh));
        let flags = MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK;
        for adjust in [0i64, -1, 1, -2, 2] {
            send(&[mouse((nx + adjust) as i32, (ny + adjust) as i32, flags)]);
            std::thread::sleep(Duration::from_millis(15));
            if cursor() == (x, y) {
                break;
            }
        }
        cursor()
    }

    pub(in crate::shot) fn button(down: bool) {
        send(&[mouse(0, 0, if down { MOUSEEVENTF_LEFTDOWN } else { MOUSEEVENTF_LEFTUP })]);
    }

    /// A popup of one colour at a known place, with its own thread and message loop.
    pub(super) struct TestWindow {
        pub(super) hwnd: isize,
        stop: Arc<AtomicBool>,
        thread: Option<std::thread::JoinHandle<()>>,
    }

    impl TestWindow {
        pub(super) fn create(frame: Region, color: (u8, u8, u8)) -> Option<Self> {
            let (tx, rx) = std::sync::mpsc::channel::<isize>();
            let stop = Arc::new(AtomicBool::new(false));
            let flag = Arc::clone(&stop);
            let thread = std::thread::spawn(move || {
                // SAFETY: plain Win32 calls on a window this thread owns and pumps.
                unsafe {
                    let brush = CreateSolidBrush(COLORREF(u32::from(color.0) | (u32::from(color.1) << 8) | (u32::from(color.2) << 16)));
                    let class = WNDCLASSW {
                        lpfnWndProc: Some(proc),
                        hbrBackground: brush,
                        lpszClassName: w!("ArkeShotDpiTestWindow"),
                        ..Default::default()
                    };
                    RegisterClassW(&class);
                    let hwnd = CreateWindowExW(
                        WS_EX_TOPMOST,
                        w!("ArkeShotDpiTestWindow"),
                        w!("Shot DPI test"),
                        WS_POPUP | WS_VISIBLE,
                        frame.x,
                        frame.y,
                        frame.w,
                        frame.h,
                        None,
                        None,
                        None,
                        None,
                    );
                    let Ok(hwnd) = hwnd else {
                        let _ = tx.send(0);
                        return;
                    };
                    let _ = tx.send(hwnd.0 as isize);
                    let mut msg = MSG::default();
                    while !flag.load(Ordering::Relaxed) {
                        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                            let _ = TranslateMessage(&msg);
                            DispatchMessageW(&msg);
                        }
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    let _ = DestroyWindow(hwnd);
                }
            });
            let hwnd = rx.recv_timeout(Duration::from_secs(5)).ok().filter(|h| *h != 0)?;
            Some(Self { hwnd, stop, thread: Some(thread) })
        }

        /// Makes it the foreground window (a tap on Alt first: Windows gives the focus to a
        /// process that has just had input) and waits until it is.
        pub(super) fn bring_to_front(&self) -> bool {
            let key = |up: bool| INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT { wVk: VK_MENU, dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) }, ..Default::default() },
                },
            };
            send(&[key(false), key(true)]);
            let hwnd = HWND(self.hwnd as *mut _);
            for _ in 0..30 {
                // SAFETY: plain Win32 calls.
                unsafe {
                    let _ = SetForegroundWindow(hwnd);
                    if GetForegroundWindow() == hwnd {
                        std::thread::sleep(Duration::from_millis(400));
                        return GetForegroundWindow() == hwnd;
                    }
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            false
        }
    }

    impl Drop for TestWindow {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(t) = self.thread.take() {
                let _ = t.join();
            }
        }
    }
}

#[cfg(not(windows))]
pub(super) mod win {
    use super::Region;

    pub(in crate::shot) fn move_to(_: i32, _: i32) -> (i32, i32) {
        (0, 0)
    }

    pub(in crate::shot) fn button(_: bool) {}

    pub(super) struct TestWindow {
        pub(super) hwnd: isize,
    }

    impl TestWindow {
        pub(super) fn create(_: Region, _: (u8, u8, u8)) -> Option<Self> {
            None
        }

        pub(super) fn bring_to_front(&self) -> bool {
            false
        }
    }
}
