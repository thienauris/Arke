//! `arke.exe --shot-selftest-scroll-driver [report]`: the scrolling driver on a real screen.
//!
//! A window made here shows a long page whose every row tells its own number, and scrolls on the
//! wheel, Home, Page Up/Down and `WM_VSCROLL`. The driver captures it with each method, from the
//! middle of the page, and the stitched rows must be the whole page. Then the height limit, Esc
//! and `Handle::cancel`.
//!
//! Moves the real mouse and presses keys for some seconds: run it when nobody is using the
//! machine.

use std::process::ExitCode;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use image::RgbaImage;

use super::driver::{self, Handle, Method, Options, Pushed, Stitcher, Stop};
use crate::shot::Region;

const WIDTH: i32 = 480;
const VIEW: i32 = 560;
const PAGE: i32 = 2400;

/// Joins frames on an exact overlap: enough for a page with no two rows alike.
#[derive(Default)]
struct Exact {
    width: u32,
    rows: Vec<u8>,
}

impl Stitcher for Exact {
    fn push(&mut self, frame: &RgbaImage) -> Pushed {
        let stride = frame.width() as usize * 4;
        let raw = frame.as_raw();
        let h = frame.height() as usize;
        if self.rows.is_empty() {
            self.width = frame.width();
            self.rows.extend_from_slice(raw);
            return Pushed::Added(frame.height());
        }
        let have = self.rows.len() / stride;
        let overlap = (8..=h.min(have)).rev().find(|&k| self.rows[(have - k) * stride..] == raw[..k * stride]);
        match overlap {
            Some(k) if k == h => Pushed::Nothing,
            Some(k) => {
                self.rows.extend_from_slice(&raw[k * stride..]);
                Pushed::Added((h - k) as u32)
            }
            None => Pushed::NoOverlap,
        }
    }

    fn height(&self) -> u32 {
        if self.width == 0 { 0 } else { (self.rows.len() / (self.width as usize * 4)) as u32 }
    }
}

/// Rows of the stitched picture that are not the page's row of the same number.
fn wrong_rows(s: &Exact) -> usize {
    s.rows
        .chunks_exact(s.width.max(1) as usize * 4)
        .enumerate()
        .filter(|(n, row)| {
            let want = [(n % 256) as u8, (n / 256 * 20) as u8, 128];
            let at = 10 * 4;
            !(0..3).all(|i| row[at + i].abs_diff(want[i]) <= 2)
        })
        .count()
}

pub(crate) fn run(report: Option<String>) -> ExitCode {
    let started = Instant::now();
    let mut lines = Vec::new();
    let ok = checks(&mut lines);
    lines.push(format!("total {:?}", started.elapsed()));
    let text = format!("shot selftest (scroll-driver): {}\n{}\n", if ok { "PASS" } else { "FAIL" }, lines.join("\n"));
    println!("{text}");
    if let Some(path) = report {
        let _ = std::fs::write(path, &text);
    }
    if ok { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

fn checks(lines: &mut Vec<String>) -> bool {
    let Some(monitor) = crate::shot::monitors().into_iter().next() else {
        lines.push("FAIL: no monitor".into());
        return false;
    };
    let frame = Region::new(monitor.bounds.x + 200, monitor.bounds.y + 120, WIDTH, VIEW);
    let Some(page) = win::Page::create(frame) else {
        lines.push("FAIL: the test window could not be made".into());
        return false;
    };
    crate::shot::grab::ALLOW_OWN.store(true, Ordering::Relaxed);
    std::thread::sleep(Duration::from_millis(500));
    let mut ok = true;

    // The whole page, from the middle of it, by every method.
    for method in [Method::Wheel, Method::WheelMessage, Method::PageDown, Method::ArrowDown] {
        page.scroll_to(900);
        let t = Instant::now();
        // A page key moves more than half the view, an arrow step less: both overlap.
        let opts = Options { method, ..Options::default() };
        match driver::run_on_screen(frame, Some(page.hwnd), &opts, Exact::default(), &Handle::default()) {
            Ok(out) => {
                let (height, wrong) = (out.stitcher.height(), wrong_rows(&out.stitcher));
                let good = out.stop == Stop::EndOfPage && height == PAGE as u32 && wrong == 0;
                lines.push(format!(
                    "{method:?}: {:?}, {} frames, {height} px (page {PAGE}), {wrong} wrong rows, {:?}: {}",
                    out.stop,
                    out.frames,
                    t.elapsed(),
                    if good { "ok" } else { "FAIL" }
                ));
                ok &= good;
            }
            Err(err) => {
                lines.push(format!("FAIL: {method:?}: {err:?}"));
                ok = false;
            }
        }
    }

    // The height limit, with the window found from the region.
    page.scroll_to(0);
    let opts = Options { max_height: 1000, ..Options::default() };
    match driver::run_on_screen(frame, None, &opts, Exact::default(), &Handle::default()) {
        Ok(out) => {
            let height = out.stitcher.height();
            let good = out.stop == Stop::MaxHeight && (1000..1000 + VIEW as u32).contains(&height);
            lines.push(format!("max height 1000: {:?}, {height} px: {}", out.stop, if good { "ok" } else { "FAIL" }));
            ok &= good;
        }
        Err(err) => {
            lines.push(format!("FAIL: max height: {err:?}"));
            ok = false;
        }
    }

    // Esc, pressed while it runs.
    page.scroll_to(0);
    let presser = std::thread::spawn(|| {
        std::thread::sleep(Duration::from_millis(900));
        win::press_escape();
    });
    let t = Instant::now();
    let opts = Options { start_at_top: false, ..Options::default() };
    let out = driver::run_on_screen(frame, Some(page.hwnd), &opts, Exact::default(), &Handle::default());
    let _ = presser.join();
    match out {
        Ok(out) => {
            let good = out.stop == Stop::Cancelled && out.stitcher.height() >= VIEW as u32;
            lines.push(format!(
                "Esc after 900 ms: {:?} after {:?}, {} px kept: {}",
                out.stop,
                t.elapsed(),
                out.stitcher.height(),
                if good { "ok" } else { "FAIL" }
            ));
            ok &= good;
        }
        Err(err) => {
            lines.push(format!("FAIL: Esc: {err:?}"));
            ok = false;
        }
    }

    // In the background, cancelled through the handle.
    page.scroll_to(0);
    let (tx, rx) = std::sync::mpsc::channel();
    let handle = driver::start(frame, Some(page.hwnd), Options::default(), Exact::default(), move |r| {
        let _ = tx.send(r.map(|o| o.stop));
    });
    std::thread::sleep(Duration::from_millis(600));
    handle.cancel();
    let got = rx.recv_timeout(Duration::from_secs(5));
    let good = matches!(got, Ok(Ok(Stop::Cancelled)));
    lines.push(format!("cancel from another thread: {got:?}: {}", if good { "ok" } else { "FAIL" }));
    ok &= good;

    ok
}

#[cfg(windows)]
mod win {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
    use std::time::Duration;

    use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, FillRect, HGDIOBJ, InvalidateRect, PAINTSTRUCT,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VK_DOWN, VK_ESCAPE, VK_HOME,
        VK_NEXT, VK_PRIOR,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, PostMessageW,
        RegisterClassW, TranslateMessage, WM_APP, WM_ERASEBKGND, WM_KEYDOWN, WM_MOUSEWHEEL, WM_PAINT, WM_VSCROLL, WNDCLASSW,
        WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
    };
    use windows::core::w;

    use super::{PAGE, Region, VIEW, WIDTH};

    /// How far the page is scrolled. One test window at a time.
    static OFFSET: AtomicI32 = AtomicI32::new(0);

    fn move_to(hwnd: HWND, offset: i32) {
        OFFSET.store(offset.clamp(0, PAGE - VIEW), Ordering::Relaxed);
        // SAFETY: this thread's own window.
        let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
    }

    fn fill(dc: windows::Win32::Graphics::Gdi::HDC, rect: RECT, (r, g, b): (u8, u8, u8)) {
        // SAFETY: a brush made and deleted here, on a DC being painted.
        unsafe {
            let brush = CreateSolidBrush(COLORREF(u32::from(r) | (u32::from(g) << 8) | (u32::from(b) << 16)));
            FillRect(dc, &rect, brush);
            let _ = DeleteObject(HGDIOBJ(brush.0));
        }
    }

    unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        let offset = OFFSET.load(Ordering::Relaxed);
        match msg {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                // SAFETY: paired Begin/EndPaint on the window being painted.
                let dc = unsafe { BeginPaint(hwnd, &mut ps) };
                for y in 0..VIEW {
                    let n = offset + y;
                    // The left stripe tells the row's number; the rest only makes rows differ more.
                    let number = ((n % 256) as u8, (n / 256 * 20) as u8, 128);
                    fill(dc, RECT { left: 0, top: y, right: 40, bottom: y + 1 }, number);
                    let h = (n as u32).wrapping_mul(2_654_435_761);
                    let other = ((h >> 24) as u8, (h >> 16) as u8, (h >> 8) as u8);
                    fill(dc, RECT { left: 40, top: y, right: WIDTH, bottom: y + 1 }, other);
                }
                // SAFETY: as above.
                let _ = unsafe { EndPaint(hwnd, &ps) };
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_MOUSEWHEEL => {
                let delta = i32::from((w.0 >> 16) as u16 as i16);
                move_to(hwnd, offset - delta * 100 / 120);
                LRESULT(0)
            }
            WM_KEYDOWN => {
                let key = w.0 as u16;
                if key == VK_HOME.0 {
                    move_to(hwnd, 0);
                } else if key == VK_NEXT.0 {
                    move_to(hwnd, offset + VIEW * 3 / 4);
                } else if key == VK_PRIOR.0 {
                    move_to(hwnd, offset - VIEW * 3 / 4);
                } else if key == VK_DOWN.0 {
                    move_to(hwnd, offset + 40);
                }
                LRESULT(0)
            }
            // SB_TOP
            WM_VSCROLL if w.0 & 0xffff == 6 => {
                move_to(hwnd, 0);
                LRESULT(0)
            }
            WM_APP => {
                move_to(hwnd, w.0 as i32);
                LRESULT(0)
            }
            // SAFETY: the arguments are the ones Windows gave this window procedure.
            _ => unsafe { DefWindowProcW(hwnd, msg, w, l) },
        }
    }

    pub(super) fn press_escape() {
        let input = |up: bool| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT { wVk: VK_ESCAPE, dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) }, ..Default::default() },
            },
        };
        // SAFETY: fully initialised INPUT structs and their size.
        unsafe { SendInput(&[input(false), input(true)], std::mem::size_of::<INPUT>() as i32) };
    }

    /// The scrolling window, with its own thread and message loop.
    pub(super) struct Page {
        pub(super) hwnd: isize,
        stop: Arc<AtomicBool>,
        thread: Option<std::thread::JoinHandle<()>>,
    }

    impl Page {
        pub(super) fn create(frame: Region) -> Option<Self> {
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

        pub(super) fn scroll_to(&self, offset: i32) {
            // SAFETY: a posted message with no pointers in it.
            let _ = unsafe { PostMessageW(Some(HWND(self.hwnd as *mut _)), WM_APP, WPARAM(offset as usize), LPARAM(0)) };
            std::thread::sleep(Duration::from_millis(300));
        }
    }

    impl Drop for Page {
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
    use super::Region;

    pub(super) fn press_escape() {}

    pub(super) struct Page {
        pub(super) hwnd: isize,
    }

    impl Page {
        pub(super) fn create(_: Region) -> Option<Self> {
            None
        }

        pub(super) fn scroll_to(&self, _: i32) {}
    }
}
