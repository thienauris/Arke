//! `arke.exe --shot-selftest-scroll [report-file]`: the scrolling capture on a real screen.
//!
//! A window in a second process (another program's, as for a user) shows a long page under a
//! sticky header: numbered lines, each carrying its number as a row of black and grey blocks that
//! can be read back from pixels, and a blue band at the very end. It opens scrolled down, and
//! scrolls with the wheel, the scroll messages and the keys.
//!
//! The test goes the user's way: the overlay opens on the real screen with the window selected,
//! the real mouse clicks "Chụp cuộn" on the bar, and the picture is read from the editor that
//! opens. It must be the page: the exact height, every line once and in place (no repeat, no
//! gap), the header only at the top, and no pixel of a colour the page does not have (the overlay,
//! its frame, its buttons, the indicator or a dimmed screen would be one).
//!
//! The page is made here pixel by pixel (no fonts), so the window, the expected picture and the
//! unit tests all use the same one. With a report file, the stitched picture is saved beside it as
//! `<report>.png`.
//!
//! Moves the real mouse and takes the focus: run it when nobody is using the machine. Uses its
//! own settings file; the clipboard is not touched.

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::process::{Child, Command, ExitCode, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui::{App, AsyncApp};
use gpui_platform::application;
use image::{Rgba, RgbaImage};

use super::annot::tool::Tool;
use super::annot::view::AnnotView;
use super::scroll_ui::indicator::Indicator;
use super::st_dpi::win as mouse;
use super::{MonitorInfo, Region, overlay};
use crate::assets::Assets;

pub(crate) const WIDTH: u32 = 700;
pub(crate) const VIEW_H: u32 = 600;
/// Where the window is scrolled when it opens: the capture must go to the top by itself.
const OPENS_AT: u32 = 700;
const HEADER_H: u32 = 60;
const LINE_H: u32 = 40;
const LINES: u32 = 150;
const END_H: u32 = 80;
/// The whole page, and so the height of a perfect capture.
pub(crate) const PAGE_H: u32 = HEADER_H + LINES * LINE_H + END_H;

// The code strip of a line: a green block, 16 bits (most significant first), a red block.
const CELL: u32 = 16;
const CODE_X: u32 = 16;
const BITS: u32 = 16;
const BAND_Y: u32 = 8;
const BAND_H: u32 = 20;

const WHITE: [u8; 3] = [255, 255, 255];
const BLACK: [u8; 3] = [0, 0, 0];
const ZERO: [u8; 3] = [200, 200, 200];
const BAR: [u8; 3] = [128, 128, 128];
const GREEN: [u8; 3] = [0, 170, 0];
const RED: [u8; 3] = [210, 0, 0];
const HEADER: [u8; 3] = [150, 0, 150];
const END: [u8; 3] = [0, 60, 200];
const PALETTE: [[u8; 3]; 8] = [WHITE, BLACK, ZERO, BAR, GREEN, RED, HEADER, END];
const TOLERANCE: i32 = 6;

fn fill(img: &mut RgbaImage, x: u32, y: u32, w: u32, h: u32, c: [u8; 3]) {
    for py in y..(y + h).min(img.height()) {
        for px in x..(x + w).min(img.width()) {
            img.put_pixel(px, py, Rgba([c[0], c[1], c[2], 255]));
        }
    }
}

/// A number in 3x5 digits, for a person looking at the picture.
fn digits(img: &mut RgbaImage, x: u32, y: u32, number: u32, c: [u8; 3]) {
    // Each digit: five rows of three bits.
    const FONT: [u16; 10] = [
        0b111_101_101_101_111,
        0b010_110_010_010_111,
        0b111_001_111_100_111,
        0b111_001_111_001_111,
        0b101_101_111_001_001,
        0b111_100_111_001_111,
        0b111_100_111_101_111,
        0b111_001_001_001_001,
        0b111_101_111_101_111,
        0b111_101_111_001_111,
    ];
    const DOT: u32 = 4;
    for (i, ch) in format!("{number:04}").bytes().enumerate() {
        let glyph = FONT[usize::from(ch - b'0')];
        for row in 0..5u32 {
            for col in 0..3u32 {
                if glyph >> (14 - (row * 3 + col)) & 1 == 1 {
                    fill(img, x + i as u32 * 4 * DOT + col * DOT, y + row * DOT, DOT, DOT, c);
                }
            }
        }
    }
}

/// The whole page as one picture: what a perfect scrolling capture returns.
pub(crate) fn page() -> RgbaImage {
    let mut img = RgbaImage::from_pixel(WIDTH, PAGE_H, Rgba([255, 255, 255, 255]));
    // The header: its colour, with white blocks so that it has some shape.
    fill(&mut img, 0, 0, WIDTH, HEADER_H, HEADER);
    for i in 0..9 {
        fill(&mut img, 40 + i * 70, 18, 20 + (i * 13) % 31, 24, WHITE);
    }
    for n in 0..LINES {
        let top = HEADER_H + n * LINE_H;
        let y = top + BAND_Y;
        fill(&mut img, CODE_X, y, CELL, BAND_H, GREEN);
        for b in 0..BITS {
            let one = n >> (BITS - 1 - b) & 1 == 1;
            fill(&mut img, CODE_X + CELL * (1 + b), y, CELL, BAND_H, if one { BLACK } else { ZERO });
        }
        fill(&mut img, CODE_X + CELL * (1 + BITS), y, CELL, BAND_H, RED);
        digits(&mut img, 320, y, n, BLACK);
        // A bar whose length differs from line to line.
        let len = 40 + (n.wrapping_mul(2_654_435_761) >> 8) % 220;
        fill(&mut img, 400, y + 4, len, 12, BAR);
        fill(&mut img, 0, top + LINE_H - 1, WIDTH, 1, ZERO);
    }
    fill(&mut img, 0, PAGE_H - END_H, WIDTH, END_H, END);
    img
}

/// What the window shows when scrolled down by `scroll` pixels: the header stays at the top and
/// covers the page under it.
pub(crate) fn view_at(page: &RgbaImage, scroll: u32) -> RgbaImage {
    let scroll = scroll.min(PAGE_H - VIEW_H);
    RgbaImage::from_fn(WIDTH, VIEW_H, |x, y| *page.get_pixel(x, if y < HEADER_H { y } else { scroll + y }))
}

fn is(p: &Rgba<u8>, c: [u8; 3]) -> bool {
    (0..3).all(|i| (i32::from(p.0[i]) - i32::from(c[i])).abs() <= TOLERANCE)
}

/// A line found in a picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Found {
    pub(crate) number: u32,
    /// First row of its code strip, and how many rows of it there are.
    pub(crate) y: u32,
    pub(crate) h: u32,
}

/// Reads back every code strip, top to bottom.
pub(crate) fn read_lines(img: &RgbaImage) -> Vec<Found> {
    let mut out: Vec<Found> = Vec::new();
    if img.width() < CODE_X + CELL * (BITS + 2) {
        return out;
    }
    let centre = |cell: u32| CODE_X + CELL * cell + CELL / 2;
    for y in 0..img.height() {
        if !is(img.get_pixel(centre(0), y), GREEN) || !is(img.get_pixel(centre(BITS + 1), y), RED) {
            continue;
        }
        let number = (0..BITS).fold(0u32, |n, b| n << 1 | u32::from(is(img.get_pixel(centre(1 + b), y), BLACK)));
        match out.last_mut() {
            Some(last) if last.y + last.h == y && last.number == number => last.h += 1,
            _ => out.push(Found { number, y, h: 1 }),
        }
    }
    out
}

/// Runs of rows that are the header's colour at the left edge: (first row, rows).
fn header_runs(img: &RgbaImage) -> Vec<(u32, u32)> {
    let mut out: Vec<(u32, u32)> = Vec::new();
    for y in 0..img.height() {
        if !is(img.get_pixel(2.min(img.width() - 1), y), HEADER) {
            continue;
        }
        match out.last_mut() {
            Some(last) if last.0 + last.1 == y => last.1 += 1,
            _ => out.push((y, 1)),
        }
    }
    out
}

fn first_few<T: std::fmt::Debug>(v: &[T]) -> String {
    let more = if v.len() > 6 { format!(" and {} more", v.len() - 6) } else { String::new() };
    format!("{:?}{more}", &v[..v.len().min(6)])
}

/// Checks a stitched picture of the page: (all good, one line per check).
pub(crate) fn check(img: &RgbaImage) -> (bool, Vec<String>) {
    let mut ok = true;
    let mut lines = Vec::new();
    let mut say = |good: bool, text: String| {
        ok &= good;
        lines.push(format!("{text}: {}", if good { "ok" } else { "FAIL" }));
    };

    say(
        img.width() == WIDTH && img.height() == PAGE_H,
        format!("size: {}x{}, the page is {WIDTH}x{PAGE_H}", img.width(), img.height()),
    );

    let found = read_lines(img);
    let mut seen = vec![0u32; LINES as usize];
    let mut strange = Vec::new();
    for f in &found {
        match seen.get_mut(f.number as usize) {
            Some(n) => *n += 1,
            None => strange.push(f.number),
        }
    }
    let missing: Vec<u32> = (0..LINES).filter(|n| seen[*n as usize] == 0).collect();
    let repeated: Vec<u32> = (0..LINES).filter(|n| seen[*n as usize] > 1).collect();
    say(missing.is_empty(), format!("lines: {} of {LINES} missing {}", missing.len(), first_few(&missing)));
    say(
        repeated.is_empty() && strange.is_empty(),
        format!("lines: {} repeated {}, {} unreadable {}", repeated.len(), first_few(&repeated), strange.len(), first_few(&strange)),
    );
    let order: Vec<(u32, u32)> =
        found.windows(2).filter(|w| w[1].number != w[0].number + 1).map(|w| (w[0].number, w[1].number)).collect();
    say(order.is_empty(), format!("lines: {} places out of order {}", order.len(), first_few(&order)));
    // Each line exactly where the page has it: a seam one pixel off shows here.
    let moved: Vec<(u32, i64, u32)> = found
        .iter()
        .filter_map(|f| {
            let want = i64::from(HEADER_H + BAND_Y) + i64::from(f.number) * i64::from(LINE_H);
            let off = i64::from(f.y) - want;
            (off != 0 || f.h != BAND_H).then_some((f.number, off, f.h))
        })
        .collect();
    say(
        !found.is_empty() && moved.is_empty(),
        format!("seams: {} lines not at their place or cut (line, rows off, height) {}", moved.len(), first_few(&moved)),
    );

    let runs = header_runs(img);
    say(runs == [(0, HEADER_H)], format!("sticky header: found at (row, height) {}, must be only (0, {HEADER_H})", first_few(&runs)));

    let end_rows = (0..img.height()).filter(|y| is(img.get_pixel(2.min(img.width() - 1), *y), END)).count();
    say(end_rows == END_H as usize, format!("end of the page: {end_rows} rows of the last band, the page has {END_H}"));

    let mut foreign = 0u64;
    let mut at = None;
    for (x, y, p) in img.enumerate_pixels() {
        if !PALETTE.iter().any(|c| is(p, *c)) {
            foreign += 1;
            at.get_or_insert((x, y, p.0));
        }
    }
    say(foreign == 0, format!("overlay: {foreign} pixels of a colour the page does not have (first {at:?})"));

    (ok, lines)
}

const PAGE_ARG: &str = "--shot-selftest-scroll-page";

static PASSED: AtomicBool = AtomicBool::new(false);

pub(crate) fn run(report: Option<String>) -> ExitCode {
    let started = Instant::now();
    let dir = std::env::temp_dir().join(format!("shot-selftest-scroll-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    // SAFETY: set before any other thread exists, as the bar self-test does.
    unsafe { std::env::set_var("ARKE_SHOT_INI", dir.join("flameshot.ini")) };
    let Some(monitor) = super::monitors().into_iter().next() else {
        write(report, vec!["FAIL: no monitor".into()], false, started);
        return ExitCode::FAILURE;
    };
    crate::crashlog::init();
    application().with_assets(Assets).with_quit_mode(gpui::QuitMode::Explicit).run(move |cx: &mut App| {
        cx.spawn(async move |cx| {
            let mut lines = vec![format!("monitor {:?}, dpi {}", monitor.bounds, monitor.dpi)];
            let mut ok = through_the_button(&monitor, report.as_deref(), &mut lines, cx).await;
            cx.background_executor().timer(Duration::from_millis(500)).await;
            crate::crashlog::flush(Duration::from_millis(500));
            let log = crate::paths::log_file().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
            let borrowed = log.lines().filter(|l| l.contains("already borrowed")).count();
            lines.push(format!("log: {borrowed} lines with \"already borrowed\": {}", verdict(borrowed == 0)));
            ok &= borrowed == 0;
            cx.update(|cx| {
                write(report, lines, ok, started);
                PASSED.store(ok, Ordering::Relaxed);
                cx.quit();
            });
        })
        .detach();
    });
    let _ = std::fs::remove_dir_all(&dir);
    if PASSED.load(Ordering::Relaxed) { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

fn write(report: Option<String>, mut lines: Vec<String>, ok: bool, started: Instant) {
    lines.push(format!("total {:?}", started.elapsed()));
    let text = format!("shot selftest (scroll): {}\n{}\n", if ok { "PASS" } else { "FAIL" }, lines.join("\n"));
    println!("{text}");
    if let Some(path) = report {
        let _ = std::fs::write(path, &text);
    }
}

fn verdict(good: bool) -> &'static str {
    if good { "ok" } else { "FAIL" }
}

/// The whole path: window, overlay, the button, the editor, the picture.
async fn through_the_button(monitor: &MonitorInfo, report: Option<&str>, lines: &mut Vec<String>, cx: &mut AsyncApp) -> bool {
    let frame = Region::new(monitor.work.x + 200, monitor.work.y + 80, WIDTH as i32, VIEW_H as i32);
    if frame.intersect(&monitor.work) != frame {
        lines.push(format!("FAIL: the test window {frame:?} does not fit in {:?}", monitor.work));
        return false;
    }
    let started = cx
        .background_executor()
        .spawn(async move {
            let window = PageProcess::start(frame)?;
            if !raise(window.hwnd) {
                return Err("Windows would not give it the focus".to_owned());
            }
            std::thread::sleep(Duration::from_millis(400));
            Ok((window, super::grab_region(frame)))
        })
        .await;
    // `_window` keeps the test window's process alive until the end.
    let (_window, shown) = match started {
        Ok(s) => s,
        Err(err) => {
            lines.push(format!("FAIL: the test window: {err}"));
            return false;
        }
    };
    // Before blaming the capture: the screen must show the window as made.
    let first = view_at(&page(), OPENS_AT);
    let differ = shown.as_ref().map(|s| s.pixels().zip(first.pixels()).filter(|(a, b)| a != b).count());
    let mut ok = differ == Some(0);
    lines.push(format!("window: {differ:?} pixels on screen differ from the page's view at {OPENS_AT}: {}", verdict(ok)));

    // The overlay on the real screen, with the window selected (the window key does the same).
    let bounds = monitor.bounds;
    let shot = cx
        .background_executor()
        .spawn(async move { overlay::grab_all().into_iter().find(|s| s.monitor.bounds == bounds) })
        .await;
    let Some(shot) = shot else {
        lines.push("FAIL: the screen could not be grabbed".into());
        return false;
    };
    let Some(over) = cx.update(|cx| overlay::open(shot, overlay::Mode::Foreground, cx)) else {
        lines.push("FAIL: the overlay could not be made".into());
        return false;
    };
    let _ = over.update(cx, |v, _, cx| v.preselect(frame, cx));
    let t = Instant::now();
    let mut button = None;
    while t.elapsed() < Duration::from_secs(8) && button.is_none() {
        cx.background_executor().timer(Duration::from_millis(100)).await;
        button = over
            .update(cx, |v, _, _| {
                if v.native_rect() != Some(bounds) || !v.has_selection() {
                    return None;
                }
                let k = v.diagnostics().2;
                v.bar_layout().iter().find(|p| p.tool == Tool::Scroll).map(|p| {
                    let (x, y) = ((p.rect.x + p.rect.w / 2.0) * k, (p.rect.y + p.rect.h / 2.0) * k);
                    (bounds.x + x.round() as i32, bounds.y + y.round() as i32)
                })
            })
            .ok()
            .flatten();
    }
    cx.background_executor().timer(Duration::from_millis(400)).await;
    let selected = over.update(cx, |v, _, _| v.selection()).unwrap_or_default();
    let local = frame.translate(-bounds.x, -bounds.y);
    lines.push(format!("overlay: selected {selected:?}, the window is {local:?}: {}", verdict(selected == local)));
    ok &= selected == local;
    let Some((x, y)) = button else {
        lines.push("FAIL: the bar never showed the Chụp cuộn button".into());
        let _ = over.update(cx, |v, window, cx| v.close(window, cx));
        return false;
    };

    // The click.
    let at = mouse::move_to(x, y);
    cx.background_executor().timer(Duration::from_millis(200)).await;
    mouse::button(true);
    cx.background_executor().timer(Duration::from_millis(80)).await;
    mouse::button(false);
    cx.background_executor().timer(Duration::from_millis(400)).await;
    let closed = over.update(cx, |v, _, _| v.is_done()).unwrap_or(true);
    lines.push(format!("button: clicked at {at:?}, the overlay closed {closed}: {}", verdict(closed)));
    if !closed {
        let _ = over.update(cx, |v, window, cx| v.close(window, cx));
        return false;
    }

    // The editor opens with the long picture; the indicator is up meanwhile.
    let t = Instant::now();
    let mut said = String::new();
    let mut editor = None;
    while t.elapsed() < Duration::from_secs(90) && editor.is_none() {
        cx.background_executor().timer(Duration::from_millis(250)).await;
        cx.update(|cx| {
            for w in cx.windows() {
                if let Some(w) = w.downcast::<AnnotView>() {
                    editor = Some(w);
                } else if let Some(w) = w.downcast::<Indicator>()
                    && let Ok(text) = w.update(cx, |v, _, _| v.text())
                {
                    said = text;
                }
            }
        });
    }
    lines.push(format!("indicator: last said {said:?}: {}", verdict(!said.is_empty())));
    ok &= !said.is_empty();
    let Some(editor) = editor else {
        lines.push("FAIL: no editor opened within 90 s".into());
        return false;
    };
    cx.background_executor().timer(Duration::from_millis(500)).await;
    let picture = editor.update(cx, |v, _, _| v.screenshot()).ok();
    let _ = editor.update(cx, |_, window, _| window.remove_window());
    let Some(img) = picture else {
        lines.push("FAIL: the editor closed before its picture could be read".into());
        return false;
    };
    lines.push(format!("editor: opened after {:?} with {}x{}", t.elapsed(), img.width(), img.height()));
    if let Some(report) = report {
        let png = format!("{report}.png");
        match img.save(&png) {
            Ok(()) => lines.push(format!("picture: {png}")),
            Err(err) => lines.push(format!("picture not saved: {err}")),
        }
    }
    let (good, more) = check(&img);
    lines.extend(more);
    ok && good
}

/// Brings another process's window to the front.
fn raise(hwnd: isize) -> bool {
    #[cfg(windows)]
    return crate::platform::windows::raise_window(hwnd);
    #[cfg(not(windows))]
    {
        let _ = hwnd;
        false
    }
}

/// The test window's process; it ends when this is dropped (its input closes).
struct PageProcess {
    child: Child,
    hwnd: isize,
}

impl PageProcess {
    fn start(frame: Region) -> Result<Self, String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let child = Command::new(exe)
            .arg(PAGE_ARG)
            .arg(format!("{},{}", frame.x, frame.y))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|e| e.to_string())?;
        let mut this = Self { child, hwnd: 0 };
        let out = this.child.stdout.take().ok_or("no output")?;
        let mut line = String::new();
        // The window's handle, or nothing when the process ends without one.
        BufReader::new(out).read_line(&mut line).map_err(|e| e.to_string())?;
        this.hwnd = line.trim().parse().map_err(|_| format!("it said {line:?}"))?;
        Ok(this)
    }
}

impl Drop for PageProcess {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(3) {
            if !matches!(self.child.try_wait(), Ok(None)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// `--shot-selftest-scroll-page x,y`: the test window alone, until the input closes (or two
/// minutes, should the test hang).
pub(crate) fn page_process(at: Option<String>) -> ExitCode {
    let Some((x, y)) = at.as_deref().and_then(|a| a.split_once(',')).and_then(|(x, y)| Some((x.parse().ok()?, y.parse().ok()?)))
    else {
        return ExitCode::FAILURE;
    };
    let Some(window) = win::PageWindow::create(Region::new(x, y, WIDTH as i32, VIEW_H as i32), page()) else {
        return ExitCode::FAILURE;
    };
    println!("{}", window.hwnd);
    let _ = std::io::stdout().flush();
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    std::thread::spawn(move || {
        let _ = std::io::stdin().read_to_end(&mut Vec::new());
        let _ = tx.send(());
    });
    let _ = rx.recv_timeout(Duration::from_secs(120));
    drop(window);
    ExitCode::SUCCESS
}

#[cfg(windows)]
mod win {
    use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use image::RgbaImage;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BeginPaint, DIB_RGB_COLORS, EndPaint, InvalidateRect, PAINTSTRUCT,
        SetDIBitsToDevice, UpdateWindow,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::{VK_DOWN, VK_END, VK_HOME, VK_NEXT, VK_PRIOR, VK_UP};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, RegisterClassW,
        TranslateMessage, WM_ERASEBKGND, WM_KEYDOWN, WM_MOUSEWHEEL, WM_PAINT, WM_VSCROLL, WNDCLASSW, WS_EX_TOPMOST,
        WS_POPUP, WS_VISIBLE,
    };
    use windows::core::w;

    use super::{PAGE_H, Region, VIEW_H, WIDTH};

    /// Pixels one notch of the wheel moves the page.
    const NOTCH: i32 = 100;
    const MAX: i32 = (PAGE_H - VIEW_H) as i32;

    // One test window per process, so its state can be global.
    static SCROLL: AtomicI32 = AtomicI32::new(0);
    static PAGE: Mutex<Option<RgbaImage>> = Mutex::new(None);
    /// Wheel movement not yet a whole pixel (touchpad-sized steps).
    static WHEEL_REST: AtomicI32 = AtomicI32::new(0);

    fn scroll_to(hwnd: HWND, to: i32) {
        let to = to.clamp(0, MAX);
        if SCROLL.swap(to, Ordering::Relaxed) != to {
            // SAFETY: repaints this thread's own window.
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
                let _ = UpdateWindow(hwnd);
            }
        }
    }

    fn paint(hwnd: HWND) {
        let view = {
            let page = PAGE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            page.as_ref().map(|p| super::view_at(p, SCROLL.load(Ordering::Relaxed) as u32))
        };
        let mut ps = PAINTSTRUCT::default();
        // SAFETY: BeginPaint/EndPaint around the drawing; `bgra` outlives the call and matches
        // the size the header gives.
        unsafe {
            let dc = BeginPaint(hwnd, &mut ps);
            if let Some(view) = view {
                let mut bgra = view.into_raw();
                for p in bgra.chunks_exact_mut(4) {
                    p.swap(0, 2);
                }
                let info = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: WIDTH as i32,
                        biHeight: -(VIEW_H as i32),
                        biPlanes: 1,
                        biBitCount: 32,
                        biCompression: BI_RGB.0,
                        ..Default::default()
                    },
                    ..Default::default()
                };
                SetDIBitsToDevice(dc, 0, 0, WIDTH, VIEW_H, 0, 0, 0, VIEW_H, bgra.as_ptr().cast(), &info, DIB_RGB_COLORS);
            }
            let _ = EndPaint(hwnd, &ps);
        }
    }

    unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        let now = SCROLL.load(Ordering::Relaxed);
        let page = VIEW_H as i32 - super::HEADER_H as i32;
        match msg {
            WM_PAINT => paint(hwnd),
            WM_ERASEBKGND => return LRESULT(1),
            WM_MOUSEWHEEL => {
                let delta = i32::from((wp.0 >> 16) as u16 as i16);
                let total = WHEEL_REST.load(Ordering::Relaxed) - delta * NOTCH;
                WHEEL_REST.store(total % 120, Ordering::Relaxed);
                scroll_to(hwnd, now + total / 120);
            }
            // SB_LINEUP 0, SB_LINEDOWN 1, SB_PAGEUP 2, SB_PAGEDOWN 3, SB_TOP 6, SB_BOTTOM 7.
            WM_VSCROLL => match wp.0 & 0xffff {
                0 => scroll_to(hwnd, now - super::LINE_H as i32),
                1 => scroll_to(hwnd, now + super::LINE_H as i32),
                2 => scroll_to(hwnd, now - page),
                3 => scroll_to(hwnd, now + page),
                6 => scroll_to(hwnd, 0),
                7 => scroll_to(hwnd, MAX),
                _ => {}
            },
            WM_KEYDOWN => {
                let key = wp.0 as u16;
                if key == VK_UP.0 {
                    scroll_to(hwnd, now - super::LINE_H as i32);
                } else if key == VK_DOWN.0 {
                    scroll_to(hwnd, now + super::LINE_H as i32);
                } else if key == VK_PRIOR.0 {
                    scroll_to(hwnd, now - page);
                } else if key == VK_NEXT.0 {
                    scroll_to(hwnd, now + page);
                } else if key == VK_HOME.0 {
                    scroll_to(hwnd, 0);
                } else if key == VK_END.0 {
                    scroll_to(hwnd, MAX);
                }
            }
            // SAFETY: the arguments are the ones Windows gave this window procedure.
            _ => return unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
        }
        LRESULT(0)
    }

    /// The long page in a popup at a known place, with its own thread and message loop.
    pub(super) struct PageWindow {
        pub(super) hwnd: isize,
        stop: Arc<AtomicBool>,
        thread: Option<std::thread::JoinHandle<()>>,
    }

    impl PageWindow {
        pub(super) fn create(frame: Region, page: RgbaImage) -> Option<Self> {
            *PAGE.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(page);
            SCROLL.store(super::OPENS_AT as i32, Ordering::Relaxed);
            let (tx, rx) = std::sync::mpsc::channel::<isize>();
            let stop = Arc::new(AtomicBool::new(false));
            let flag = Arc::clone(&stop);
            let thread = std::thread::spawn(move || {
                // SAFETY: plain Win32 calls on a window this thread owns and pumps.
                unsafe {
                    let class = WNDCLASSW {
                        lpfnWndProc: Some(proc),
                        lpszClassName: w!("ArkeShotScrollTestWindow"),
                        ..Default::default()
                    };
                    RegisterClassW(&class);
                    let hwnd = CreateWindowExW(
                        WS_EX_TOPMOST,
                        w!("ArkeShotScrollTestWindow"),
                        w!("Shot scroll test"),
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
                    let _ = UpdateWindow(hwnd);
                    let _ = tx.send(hwnd.0 as isize);
                    let mut msg = MSG::default();
                    while !flag.load(Ordering::Relaxed) {
                        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                            let _ = TranslateMessage(&msg);
                            DispatchMessageW(&msg);
                        }
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    let _ = DestroyWindow(hwnd);
                }
            });
            let hwnd = rx.recv_timeout(Duration::from_secs(5)).ok().filter(|h| *h != 0)?;
            Some(Self { hwnd, stop, thread: Some(thread) })
        }
    }

    impl Drop for PageWindow {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(t) = self.thread.take() {
                let _ = t.join();
            }
        }
    }
}

#[cfg(not(windows))]
mod win {
    use super::{Region, RgbaImage};

    pub(super) struct PageWindow {
        pub(super) hwnd: isize,
    }

    impl PageWindow {
        pub(super) fn create(_: Region, _: RgbaImage) -> Option<Self> {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::scroll::stitch::{Progress, Stitcher};
    use super::*;

    /// The page without the rows `from..to`.
    fn cut(img: &RgbaImage, from: u32, to: u32) -> RgbaImage {
        RgbaImage::from_fn(img.width(), img.height() - (to - from), |x, y| {
            *img.get_pixel(x, if y < from { y } else { y + (to - from) })
        })
    }

    /// The page with the rows `from..to` twice.
    fn doubled(img: &RgbaImage, from: u32, to: u32) -> RgbaImage {
        RgbaImage::from_fn(img.width(), img.height() + (to - from), |x, y| {
            *img.get_pixel(x, if y < to { y } else { y - (to - from) })
        })
    }

    fn failed(img: &RgbaImage) -> Vec<String> {
        let (ok, lines) = check(img);
        assert!(!ok, "{lines:?}");
        lines.into_iter().filter(|l| l.ends_with("FAIL")).collect()
    }

    #[test]
    fn the_page_itself_passes() {
        let (ok, lines) = check(&page());
        assert!(ok, "{lines:?}");
        let found = read_lines(&page());
        assert_eq!(found.len(), LINES as usize);
        assert_eq!(found[137].number, 137);
    }

    #[test]
    fn a_gap_is_caught() {
        let bad = failed(&cut(&page(), 1000, 1120));
        assert!(bad.iter().any(|l| l.contains("missing")), "{bad:?}");
    }

    #[test]
    fn a_repeat_is_caught() {
        let bad = failed(&doubled(&page(), 1000, 1120));
        assert!(bad.iter().any(|l| l.contains("repeated")), "{bad:?}");
    }

    #[test]
    fn a_seam_one_pixel_off_is_caught() {
        // A blank row lost between two lines: every line is still there, one pixel too high.
        let row = HEADER_H + 20 * LINE_H + 2;
        let bad = failed(&cut(&page(), row, row + 1));
        assert!(bad.iter().any(|l| l.starts_with("seams")), "{bad:?}");
    }

    #[test]
    fn a_header_stitched_twice_is_caught() {
        let p = page();
        let mut img = p.clone();
        image::imageops::replace(&mut img, &view_at(&p, 0), 0, 2000);
        let bad = failed(&img);
        assert!(bad.iter().any(|l| l.starts_with("sticky header")), "{bad:?}");
    }

    #[test]
    fn the_overlay_in_the_picture_is_caught() {
        let mut img = page();
        fill(&mut img, 500, 900, 3, 3, [116, 0, 150]);
        let bad = failed(&img);
        assert!(bad.iter().any(|l| l.starts_with("overlay")), "{bad:?}");
        // A dimmed screen too.
        let mut dim = page();
        for p in dim.pixels_mut() {
            for c in &mut p.0[..3] {
                *c /= 2;
            }
        }
        failed(&dim);
    }

    /// The real stitcher on this page's views, as the driver would feed it: the same checks as
    /// on the screen, without a screen.
    #[test]
    fn the_stitcher_makes_the_page_from_its_views() {
        let p = page();
        let end = PAGE_H - VIEW_H;
        for step in [100u32, 300, 400] {
            let mut s = Stitcher::new();
            let mut at = 0;
            loop {
                let progress = s.push(view_at(&p, at));
                assert!(matches!(progress, Progress::Added { .. }), "step {step}, at {at}: {progress:?}");
                if at == end {
                    break;
                }
                at = (at + step).min(end);
            }
            assert_eq!(s.push(view_at(&p, end)), Progress::Unchanged);
            let (ok, lines) = check(&s.finish());
            assert!(ok, "step {step}: {lines:?}");
        }
    }

    #[test]
    fn views_scroll_under_the_header() {
        let p = page();
        let v = view_at(&p, 333);
        assert_eq!(v.get_pixel(50, 30), p.get_pixel(50, 30));
        assert_eq!(v.get_pixel(24, 100), p.get_pixel(24, 433));
        // Past the end it stays at the end.
        assert_eq!(view_at(&p, 100_000), view_at(&p, PAGE_H - VIEW_H));
    }
}
