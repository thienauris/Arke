//! ported from GestureSign Go (owner's own project)
//!
//! The system-wide mouse hook: a drag of the drawing button becomes a stroke handed to a callback
//! (on another thread); a plain click is given back so menus still work.
//!
//! The hook runs on its own thread with a message loop. Its state is touched only there; the
//! settings are swapped whole behind a lock held only to clone an `Arc`. The hook procedure never blocks: replaying
//! a click and delivering a stroke happen on other threads.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use parking_lot::RwLock;

use super::model::{AppRule, Config, Target};
#[cfg(windows)]
use super::trail::{Trail, TrailStyle};

/// Settings the hook thread reads, swapped whole on every save.
#[derive(Debug, Clone)]
pub struct HookOpts {
    /// WM_ messages of the drawing button.
    pub down: u32,
    pub up: u32,
    /// 1 / 2 for X1 / X2, matched against the high word of mouseData; 0 for the others.
    pub xbtn: u32,
    /// Which button the replayed click is.
    pub button: Button,
    pub timeout: u32,
    pub ignore_full: bool,
    pub ignored: Vec<AppRule>,
    pub trail: bool,
    /// COLORREF (0x00bbggrr).
    pub color: u32,
    pub width: u32,
    pub alpha: u32,
    /// The same look for the trail window (0xRRGGBB, built once here, not in the hook procedure).
    #[cfg(windows)]
    pub style: TrailStyle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Right,
    Middle,
    X1,
    X2,
}

const WM_RBUTTONDOWN: u32 = 0x204;
const WM_RBUTTONUP: u32 = 0x205;
const WM_MBUTTONDOWN: u32 = 0x207;
const WM_MBUTTONUP: u32 = 0x208;
const WM_XBUTTONDOWN: u32 = 0x20B;
const WM_XBUTTONUP: u32 = 0x20C;
const WM_MOUSEMOVE: u32 = 0x200;

/// "#rrggbb" to COLORREF; None when it isn't that.
fn parse_color(s: &str) -> Option<u32> {
    let h = s.strip_prefix('#')?;
    if h.len() != 6 || !h.is_ascii() {
        return None;
    }
    let v = u32::from_str_radix(h, 16).ok()?;
    let (r, g, b) = ((v >> 16) & 0xff, (v >> 8) & 0xff, v & 0xff);
    Some(r | g << 8 | b << 16)
}

impl From<&Config> for HookOpts {
    fn from(c: &Config) -> Self {
        let (down, up, xbtn, button) = match c.button.as_str() {
            "middle" => (WM_MBUTTONDOWN, WM_MBUTTONUP, 0, Button::Middle),
            "x1" => (WM_XBUTTONDOWN, WM_XBUTTONUP, 1, Button::X1),
            "x2" => (WM_XBUTTONDOWN, WM_XBUTTONUP, 2, Button::X2),
            _ => (WM_RBUTTONDOWN, WM_RBUTTONUP, 0, Button::Right),
        };
        let mut color = parse_color(&c.trail_color).unwrap_or(0xFF_BF_00); // #00bfff
        if color == 0 {
            color = 0x010101; // pure black is the overlay's transparent key
        }
        HookOpts {
            down,
            up,
            xbtn,
            button,
            timeout: c.initial_timeout.max(0) as u32,
            ignore_full: c.ignore_full_screen,
            ignored: c.ignored_rules(),
            trail: c.show_trail,
            color,
            width: c.trail_width.max(1) as u32,
            alpha: (c.trail_opacity.clamp(10, 100) * 255 / 100) as u32,
            #[cfg(windows)]
            style: TrailStyle {
                // COLORREF is 0x00bbggrr, the trail wants 0xRRGGBB.
                rgb: ((color & 0xFF) << 16) | (color & 0xFF00) | ((color >> 16) & 0xFF),
                width: c.trail_width.max(1) as u32,
                alpha: (c.trail_opacity.clamp(10, 100) * 255 / 100) as u8,
            },
        }
    }
}

impl HookOpts {
    /// Is this message the given edge of the drawing button? `mouse_data` is the hook struct's mouseData.
    pub fn is_button(&self, mouse_data: u32, w: u32, msg: u32) -> bool {
        w == msg && (self.xbtn == 0 || mouse_data >> 16 == self.xbtn)
    }
}

pub fn is_ignored(rules: &[AppRule], t: &Target) -> bool {
    rules.iter().any(|r| r.matches(t))
}

fn dist(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

static OPTS: RwLock<Option<Arc<HookOpts>>> = RwLock::new(None);
static ENABLED: AtomicBool = AtomicBool::new(false);

pub fn set_opts(o: HookOpts) {
    *OPTS.write() = Some(Arc::new(o));
}

pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

/// What the drag does so far; the hook thread only.
#[derive(Default)]
struct State {
    drawing: bool,
    moved: bool,
    stroke: Vec<[f32; 2]>,
    down_time: u32,
    down_at: Target,
    opts: Option<Arc<HookOpts>>,
}

#[cfg(windows)]
pub use win::start;

#[cfg(windows)]
mod win {
    use super::*;
    use std::mem::size_of;
    use std::path::Path;
    use std::sync::mpsc;

    use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
    };
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_MOUSE, MOUSE_EVENT_FLAGS, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP,
        MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, MOUSEINPUT,
        SendInput,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, DispatchMessageW, GA_ROOT, GetAncestor, GetClassNameW, GetForegroundWindow,
        GetMessageW, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, HHOOK, MSG, SetTimer,
        SetWindowsHookExW, UnhookWindowsHookEx, WH_MOUSE_LL, WindowFromPoint,
    };
    use windows::core::PWSTR;

    const LLMHF_INJECTED: u32 = 0x1;
    const LLMHF_LOWER_IL_INJECTED: u32 = 0x2;
    const WM_TIMER: u32 = 0x113;

    #[repr(C)]
    struct MsLlHook {
        x: i32,
        y: i32,
        mouse_data: u32,
        flags: u32,
        time: u32,
        extra: usize,
    }

    thread_local! {
        static STATE: RefCell<State> = RefCell::new(State::default());
        static ON_STROKE: RefCell<Option<mpsc::Sender<(Vec<[f32; 2]>, Target)>>> = const { RefCell::new(None) };
        static TRAIL: RefCell<Option<Trail>> = const { RefCell::new(None) };
    }

    /// Starts watching the drawing button. `on_stroke` gets each finished drag with the window it began on,
    /// on a thread of its own (never inside the hook procedure).
    pub fn start(on_stroke: impl Fn(Vec<[f32; 2]>, Target) + Send + 'static) {
        static STARTED: OnceLock<()> = OnceLock::new();
        if STARTED.set(()).is_err() {
            return;
        }
        let (tx, rx) = mpsc::channel::<(Vec<[f32; 2]>, Target)>();
        std::thread::Builder::new()
            .name("gesture-strokes".into())
            .spawn(move || {
                crate::platform::sys::refuse_thread_throttling();
                while let Ok((s, t)) = rx.recv() {
                    on_stroke(s, t);
                }
            })
            .ok();
        std::thread::Builder::new()
            .name("gesture-hook".into())
            .spawn(move || hook_thread(tx))
            .ok();
    }

    fn hook_thread(tx: mpsc::Sender<(Vec<[f32; 2]>, Target)>) {
        // Every mouse event waits for this thread, also while Arke has no window and the rest
        // of it is throttled.
        crate::platform::sys::refuse_thread_throttling();
        crate::perf_probe::hook_thread();
        ON_STROKE.with(|c| *c.borrow_mut() = Some(tx));
        TRAIL.with(|c| *c.borrow_mut() = Trail::create());
        let mut hook: Option<HHOOK> = install();
        if hook.is_none() {
            eprintln!("gesture: could not install the mouse hook");
            return;
        }
        // While a full-screen app is in front the hook is removed outright, so games get the mouse
        // without passing through this process at all. Polled at 500 ms.
        unsafe { SetTimer(None, 0, 500, None) };
        let mut msg = MSG::default();
        loop {
            let r = unsafe { GetMessageW(&mut msg, None, 0, 0) };
            if r.0 <= 0 {
                break;
            }
            if msg.hwnd.0.is_null() && msg.message == WM_TIMER {
                let fg = unsafe { GetForegroundWindow() };
                let o = OPTS.read().clone();
                let drawing = STATE.with(|s| s.borrow().drawing);
                let off = o.as_ref().is_some_and(|o| o.ignore_full) && !drawing && full_screen(fg);
                if off {
                    if let Some(h) = hook.take() {
                        unsafe {
                            let _ = UnhookWindowsHookEx(h);
                        }
                    }
                } else if hook.is_none() {
                    hook = install();
                }
                continue;
            }
            unsafe { DispatchMessageW(&msg) }; // paints the trail window
        }
    }

    fn install() -> Option<HHOOK> {
        unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(proc_), None, 0).ok() }
    }

    unsafe extern "system" fn proc_(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
        let pass = || unsafe { CallNextHookEx(None, code, w, l) };
        if code < 0 || l.0 == 0 {
            return pass();
        }
        let m = unsafe { &*(l.0 as *const MsLlHook) };
        if m.flags & (LLMHF_INJECTED | LLMHF_LOWER_IL_INJECTED) != 0 && !crate::perf_probe::take_injected() {
            return pass();
        }
        let w = w.0 as u32;
        let eaten = STATE.with(|s| {
            // Never panic across the FFI edge; a re-entrant borrow just passes the event on.
            let Ok(mut st) = s.try_borrow_mut() else { return false };
            handle(&mut st, m, w)
        });
        if eaten { LRESULT(1) } else { pass() }
    }

    /// The Go hook's switch. true = swallow the event.
    fn handle(st: &mut State, m: &MsLlHook, w: u32) -> bool {
        let o = OPTS.read().clone();
        if !st.drawing {
            let Some(o) = o else { return false };
            if !ENABLED.load(Ordering::Relaxed) || !o.is_button(m.mouse_data, w, o.down) {
                return false;
            }
            if o.ignore_full && full_screen(root_at(m.x, m.y)) {
                return false; // before target_at's process lookup
            }
            let t = target_at(m.x, m.y);
            if is_ignored(&o.ignored, &t) {
                return false;
            }
            st.drawing = true;
            st.moved = false;
            st.down_time = m.time;
            st.down_at = t;
            st.stroke.clear();
            st.stroke.push([m.x as f32, m.y as f32]);
            TRAIL.with(|t| {
                if let Some(t) = t.borrow_mut().as_mut() {
                    if o.trail {
                        t.begin(m.x, m.y, &o.style);
                    }
                }
            });
            st.opts = Some(o);
            return true;
        }
        let Some(o) = st.opts.clone() else {
            st.drawing = false;
            return false;
        };
        if w == WM_MOUSEMOVE {
            let p = [m.x as f32, m.y as f32];
            if !st.moved {
                if dist(p, st.stroke[0]) >= 12.0 {
                    st.moved = true;
                } else if o.timeout > 0 && m.time.wrapping_sub(st.down_time) > o.timeout {
                    // held still too long: not a gesture, give the press back (e.g. for a right-drag)
                    st.drawing = false;
                    TRAIL.with(|t| {
                        if let Some(t) = t.borrow_mut().as_mut() {
                            t.end();
                        }
                    });
                    let o2 = o.clone();
                    std::thread::spawn(move || {
                        crate::platform::sys::refuse_thread_throttling();
                        replay(&o2, true, false);
                    });
                    return false;
                }
            }
            if st.stroke.len() < 8192 && dist(p, *st.stroke.last().unwrap()) >= 2.0 {
                st.stroke.push(p);
            }
            if st.moved && o.trail {
                TRAIL.with(|t| {
                    if let Some(t) = t.borrow_mut().as_mut() {
                        t.to(m.x, m.y);
                    }
                });
            }
            return false;
        }
        if o.is_button(m.mouse_data, w, o.up) {
            st.drawing = false;
            TRAIL.with(|t| {
                if let Some(t) = t.borrow_mut().as_mut() {
                    t.end();
                }
            });
            if !st.moved {
                let o2 = o.clone();
                std::thread::spawn(move || {
                    crate::platform::sys::refuse_thread_throttling();
                    replay(&o2, true, true);
                });
            } else {
                let s = std::mem::take(&mut st.stroke);
                let t = std::mem::take(&mut st.down_at);
                ON_STROKE.with(|c| {
                    if let Some(tx) = c.borrow().as_ref() {
                        let _ = tx.send((s, t));
                    }
                });
            }
            return true;
        }
        false
    }

    /// Gives the button back to the app (a press, and/or its release), on a thread that isn't the hook's.
    fn replay(o: &HookOpts, down: bool, up: bool) {
        let (d, u, data) = match o.button {
            Button::Right => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, 0),
            Button::Middle => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, 0),
            Button::X1 => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, 1),
            Button::X2 => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, 2),
        };
        let mk = |f: MOUSE_EVENT_FLAGS| INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT { dx: 0, dy: 0, mouseData: data, dwFlags: f, time: 0, dwExtraInfo: 0 },
            },
        };
        let mut v = Vec::new();
        if down {
            v.push(mk(d));
        }
        if up {
            v.push(mk(u));
        }
        if !v.is_empty() {
            unsafe { SendInput(&v, size_of::<INPUT>() as i32) };
        }
    }

    // ---- windows and processes ----

    pub fn root_at(x: i32, y: i32) -> HWND {
        let h = unsafe { WindowFromPoint(POINT { x, y }) };
        if h.0.is_null() {
            return h;
        }
        let root = unsafe { GetAncestor(h, GA_ROOT) };
        if root.0.is_null() { h } else { root }
    }

    pub fn target_at(x: i32, y: i32) -> Target {
        let h = root_at(x, y);
        Target { hwnd: h.0 as isize, exe: exe_of(h), title: window_title(h), class: class_name(h) }
    }

    /// "chrome.exe" for a window of Chrome, "" when the process can't be opened.
    pub fn exe_of(hwnd: HWND) -> String {
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        if pid == 0 {
            return String::new();
        }
        let Ok(p) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }) else {
            return String::new();
        };
        let mut buf = vec![0u16; 1024];
        let mut n = buf.len() as u32;
        let ok = unsafe { QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut n) };
        unsafe {
            let _ = CloseHandle(p);
        }
        if ok.is_err() {
            return String::new();
        }
        let full = String::from_utf16_lossy(&buf[..n as usize]);
        Path::new(&full).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default()
    }

    pub fn class_name(hwnd: HWND) -> String {
        let mut buf = [0u16; 256];
        let n = unsafe { GetClassNameW(hwnd, &mut buf) };
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
    }

    pub fn window_title(hwnd: HWND) -> String {
        let mut buf = [0u16; 512];
        let n = unsafe { GetWindowTextW(hwnd, &mut buf) };
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
    }

    pub fn is_desktop(hwnd: HWND) -> bool {
        let c = class_name(hwnd);
        c == "Progman" || c == "WorkerW"
    }

    /// The window covers its whole monitor (a game, a video), and is not the desktop.
    pub fn full_screen(hwnd: HWND) -> bool {
        if hwnd.0.is_null() || is_desktop(hwnd) {
            return false;
        }
        let mut r = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut r) }.is_err() {
            return false;
        }
        let mon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
        let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !unsafe { GetMonitorInfoW(mon, &mut mi) }.as_bool() {
            return false;
        }
        let m = mi.rcMonitor;
        r.left <= m.left && r.top <= m.top && r.right >= m.right && r.bottom >= m.bottom
    }
}

#[cfg(windows)]
pub use win::{class_name, exe_of, full_screen, is_desktop, root_at, target_at, window_title};

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(button: &str) -> Config {
        Config { button: button.into(), initial_timeout: 300, trail_width: 0, trail_opacity: 500, ..Default::default() }
    }

    #[test]
    fn right_button_is_default() {
        let o = HookOpts::from(&cfg("right"));
        assert_eq!((o.down, o.up, o.xbtn), (0x204, 0x205, 0));
        assert!(o.is_button(0, 0x204, o.down));
        assert!(!o.is_button(0, 0x205, o.down));
        assert_eq!(HookOpts::from(&cfg("nonsense")).button, Button::Right);
    }

    #[test]
    fn x_buttons_match_high_word() {
        let o = HookOpts::from(&cfg("x2"));
        assert_eq!((o.down, o.xbtn), (0x20B, 2));
        assert!(o.is_button(2 << 16, 0x20B, o.down));
        assert!(!o.is_button(1 << 16, 0x20B, o.down));
        assert!(HookOpts::from(&cfg("x1")).is_button(1 << 16 | 0x7, 0x20C, 0x20C));
    }

    #[test]
    fn middle_button() {
        let o = HookOpts::from(&cfg("middle"));
        assert_eq!((o.down, o.up, o.button), (0x207, 0x208, Button::Middle));
    }

    #[test]
    fn color_width_alpha() {
        let mut c = cfg("right");
        c.trail_color = "#ff8000".into();
        let o = HookOpts::from(&c);
        assert_eq!(o.color, 0x0080ff); // COLORREF is 0x00bbggrr
        assert_eq!(o.width, 1);
        assert_eq!(o.alpha, 255);
        assert_eq!(o.timeout, 300);
        c.trail_color = "#000000".into();
        assert_eq!(HookOpts::from(&c).color, 0x010101);
        c.trail_color = "red".into();
        assert_eq!(HookOpts::from(&c).color, 0xFFBF00);
        c.trail_opacity = 0;
        assert_eq!(HookOpts::from(&c).alpha, 25);
        c.initial_timeout = -5;
        assert_eq!(HookOpts::from(&c).timeout, 0);
    }

    #[test]
    fn ignored_rules_skip_global() {
        let mut c = cfg("right");
        c.apps = vec![
            AppRule { exe: "".into(), ignore: true, ..Default::default() },
            AppRule { exe: "game.exe".into(), ignore: true, ..Default::default() },
            AppRule { exe: "app.exe".into(), ..Default::default() },
        ];
        let o = HookOpts::from(&c);
        let t = |e: &str| Target { exe: e.into(), ..Default::default() };
        assert!(is_ignored(&o.ignored, &t("Game.EXE")));
        assert!(!is_ignored(&o.ignored, &t("app.exe")));
    }
}
