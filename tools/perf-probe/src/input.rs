//! Synthetic mouse and keyboard, and how long each event takes to get past the system's hooks.

use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub fn sleep(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// A high resolution periodic wait, so nothing spins.
struct Pace {
    timer: HANDLE,
    next: Instant,
    every: Duration,
}

impl Pace {
    fn new(every: Duration) -> Self {
        // SAFETY: plain call; 2 is CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, then all access.
        let timer =
            unsafe { CreateWaitableTimerExW(std::ptr::null(), std::ptr::null(), 2, 0x1F_0003) };
        assert!(!timer.is_null(), "no high resolution timer");
        Self { timer, next: Instant::now() + every, every }
    }

    fn wait(&mut self) {
        let now = Instant::now();
        if self.next > now {
            let due: i64 = -(((self.next - now).as_nanos() / 100) as i64).max(1);
            // SAFETY: our timer and a valid due time.
            unsafe {
                SetWaitableTimer(self.timer, &due, 0, None, std::ptr::null(), 0);
                WaitForSingleObject(self.timer, 1000);
            }
            self.next += self.every;
        } else {
            // Late: go on from here, as a mouse does not send what it missed in one go.
            self.next = now + self.every;
        }
    }
}

impl Drop for Pace {
    fn drop(&mut self) {
        // SAFETY: our timer, closed once.
        unsafe { CloseHandle(self.timer) };
    }
}

pub fn mouse(dx: i32, dy: i32, flags: u32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT { dx, dy, mouseData: 0, dwFlags: flags, time: 0, dwExtraInfo: 0 },
        },
    }
}

pub fn key(vk: u16, up: bool) -> INPUT {
    // SAFETY: plain query.
    let scan = unsafe { MapVirtualKeyW(vk.into(), MAPVK_VK_TO_VSC) } as u16;
    let flags = if up { KEYEVENTF_KEYUP } else { 0 };
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT { wVk: vk, wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: 0 },
        },
    }
}

/// Sends one event; how long Windows and the hooks took, in microseconds.
pub fn send(input: &INPUT) -> f64 {
    let t = Instant::now();
    // SAFETY: one whole INPUT and its size.
    unsafe { SendInput(1, input, size_of::<INPUT>() as i32) };
    t.elapsed().as_secs_f64() * 1e6
}

pub fn mouse_latency(seconds: u64) -> Vec<f64> {
    let mut v = Vec::new();
    let mut pace = Pace::new(Duration::from_millis(1));
    let end = Instant::now() + Duration::from_secs(seconds);
    let mut i = 0u32;
    while Instant::now() < end {
        pace.wait();
        // A square of 40 pixels, so the pointer really moves.
        let (dx, dy) = match i / 20 % 4 {
            0 => (2, 0),
            1 => (0, 2),
            2 => (-2, 0),
            _ => (0, -2),
        };
        i += 1;
        v.push(send(&mouse(dx, dy, MOUSEEVENTF_MOVE)));
    }
    v
}

/// Telex: words that need marks, so the engine and its replacements work.
const TEXT: &str = "tieesng vieejt laf ngoon nguwx cuar nguwowfi vieejt nam ddaay laf mootj caau \
                    kieerm tra toocs ddooj gox phims ";

/// Types at 15 ms a key; the latencies of the key presses, and what the box holds after.
pub fn key_latency(seconds: u64) -> (Vec<f64>, String) {
    let edit = EDIT.load(Ordering::SeqCst) as HWND;
    let mut v = Vec::new();
    let mut pace = Pace::new(Duration::from_micros(7500));
    let end = Instant::now() + Duration::from_secs(seconds);
    // SAFETY: our own edit box and a NUL-terminated string.
    unsafe { SendMessageW(edit, WM_SETTEXT, 0, wide("").as_ptr() as isize) };
    for c in TEXT.bytes().cycle() {
        if Instant::now() >= end {
            break;
        }
        let vk = if c == b' ' { VK_SPACE } else { u16::from(c.to_ascii_uppercase()) };
        pace.wait();
        v.push(send(&key(vk, false)));
        pace.wait();
        send(&key(vk, true));
    }
    sleep(300);
    let mut buf = vec![0u16; 200];
    // SAFETY: the buffer is as long as said.
    let n = unsafe { SendMessageW(edit, WM_GETTEXT, buf.len(), buf.as_mut_ptr() as isize) };
    let text = String::from_utf16_lossy(&buf[..(n.max(0) as usize).min(buf.len())]);
    (v, text)
}

/// Right button drags of a zigzag, 1000 moves a second: what drawing a gesture costs per move.
pub fn drag_latency(strokes: u32) -> Vec<f64> {
    let mut v = Vec::new();
    for _ in 0..strokes {
        send(&mouse(0, 0, MOUSEEVENTF_RIGHTDOWN));
        let mut pace = Pace::new(Duration::from_millis(1));
        for i in 0..600 {
            pace.wait();
            let dy = if i / 60 % 2 == 0 { 3 } else { -3 };
            let dx = if i / 200 % 2 == 0 { 1 } else { -1 };
            v.push(send(&mouse(dx, dy, MOUSEEVENTF_MOVE)));
        }
        send(&mouse(0, 0, MOUSEEVENTF_RIGHTUP));
        sleep(150);
        // The edit box's own menu, where nothing took the click.
        send(&key(VK_ESCAPE, false));
        send(&key(VK_ESCAPE, true));
    }
    v
}

// ---- the window that is typed into ----

static WINDOW: AtomicIsize = AtomicIsize::new(0);
static EDIT: AtomicIsize = AtomicIsize::new(0);

pub fn open_window() {
    std::thread::spawn(|| {
        let none = std::ptr::null_mut();
        // SAFETY: plain windows of system classes, used and pumped on this thread.
        unsafe {
            let top = CreateWindowExW(
                WS_EX_TOPMOST,
                wide("STATIC").as_ptr(),
                wide("perf-probe").as_ptr(),
                WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                200,
                150,
                560,
                460,
                none,
                none,
                none,
                std::ptr::null(),
            );
            let edit = CreateWindowExW(
                0,
                wide("EDIT").as_ptr(),
                std::ptr::null(),
                WS_CHILD | WS_VISIBLE | (ES_MULTILINE | ES_AUTOVSCROLL) as u32,
                0,
                0,
                540,
                420,
                top,
                none,
                none,
                std::ptr::null(),
            );
            EDIT.store(edit as isize, Ordering::SeqCst);
            WINDOW.store(top as isize, Ordering::SeqCst);
            let mut msg = std::mem::zeroed::<MSG>();
            while GetMessageW(&mut msg, none, 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    });
    while WINDOW.load(Ordering::SeqCst) == 0 {
        sleep(20);
    }
}

/// Clicks into our edit box; whether our window is in front then.
pub fn take_focus() -> bool {
    let top = WINDOW.load(Ordering::SeqCst) as HWND;
    for _ in 0..5 {
        // SAFETY: our own window; the pointer goes to its middle.
        unsafe {
            SetForegroundWindow(top);
            SetCursorPos(400, 350);
        }
        send(&mouse(0, 0, MOUSEEVENTF_LEFTDOWN));
        send(&mouse(0, 0, MOUSEEVENTF_LEFTUP));
        sleep(700); // past the hooks' 500 ms look at the window in front
        // SAFETY: no arguments.
        if unsafe { GetForegroundWindow() } == top {
            return true;
        }
    }
    false
}

// ---- calibration ----

static HOOK_SLEEP: AtomicU32 = AtomicU32::new(0);

unsafe extern "system" fn slow_hook(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    let ms = HOOK_SLEEP.load(Ordering::Relaxed);
    if ms > 0 {
        sleep(ms.into());
    }
    // SAFETY: passes the event on.
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, w, l) }
}

/// Mouse moves past a hook of our own that does nothing, then one that sleeps 5 ms.
pub fn calibrate() -> (Vec<f64>, Vec<f64>) {
    let stop = Arc::new(AtomicBool::new(false));
    let ready = Arc::new(AtomicBool::new(false));
    let (flag, up) = (stop.clone(), ready.clone());
    let hook_thread = std::thread::spawn(move || {
        let none = std::ptr::null_mut();
        // SAFETY: a hook of this thread, removed on it; the timer keeps the loop turning.
        unsafe {
            let hook = SetWindowsHookExW(WH_MOUSE_LL, Some(slow_hook), none, 0);
            SetTimer(none, 0, 50, None);
            up.store(true, Ordering::SeqCst);
            let mut msg = std::mem::zeroed::<MSG>();
            while !flag.load(Ordering::SeqCst) && GetMessageW(&mut msg, none, 0, 0) > 0 {}
            UnhookWindowsHookEx(hook);
        }
    });
    while !ready.load(Ordering::SeqCst) {
        sleep(5);
    }
    HOOK_SLEEP.store(0, Ordering::SeqCst);
    let empty = mouse_latency(3);
    HOOK_SLEEP.store(5, Ordering::SeqCst);
    let slow = mouse_latency(3);
    stop.store(true, Ordering::SeqCst);
    let _ = hook_thread.join();
    (empty, slow)
}
