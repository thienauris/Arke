//! ported from GestureSign Go (owner's own project): `commands.go` and the executing half of
//! `native.go` (keys, mouse, windows, programs, volume, brightness, messages, touch keyboard).
//!
//! `run_commands` blocks (delays, powershell, focus changes): call it from a worker thread, never
//! from the UI thread or the mouse hook callback.

use super::model::{Command, Target};
use std::path::Path;

/// A fixed choice for a command's argument (shown as a drop-down).
pub struct CommandOption {
    pub id: &'static str,
    pub label: &'static str,
}

/// A kind of command. When `options` is not empty they are the only valid arguments.
pub struct CommandKind {
    pub id: &'static str,
    pub label: &'static str,
    pub hint: &'static str,
    pub options: &'static [CommandOption],
}

const fn opt(id: &'static str, label: &'static str) -> CommandOption {
    CommandOption { id, label }
}

const fn kind(id: &'static str, label: &'static str, hint: &'static str) -> CommandKind {
    CommandKind { id, label, hint, options: &[] }
}

pub const COMMAND_KINDS: &[CommandKind] = &[
    kind("keys", "Shortcut keys", "ctrl+w"),
    kind("text", "Type text", "Hello world"),
    kind("keydown", "Hold key", "shift"),
    kind("keyup", "Release key", "shift"),
    CommandKind {
        id: "mouse",
        label: "Mouse",
        hint: "",
        options: &[
            opt("left", "Left click"),
            opt("right", "Right click"),
            opt("middle", "Middle click"),
            opt("double", "Double click"),
            opt("wheelup", "Scroll up"),
            opt("wheeldown", "Scroll down"),
        ],
    },
    CommandKind {
        id: "window",
        label: "Window",
        hint: "",
        options: &[
            opt("minimize", "Minimize"),
            opt("maximize", "Maximize / restore"),
            opt("close", "Close"),
            opt("topmost", "Toggle always on top"),
            opt("next", "Switch to next app"),
            opt("prev", "Back to previous app"),
        ],
    },
    kind("activate", "Activate window", "window title or chrome.exe"),
    kind("run", "Run / open", "notepad, C:\\file.txt, https://…"),
    kind("browser", "Open default browser", "URL (empty = home page)"),
    kind(
        "storeapp",
        "Open Store app",
        "App ID, e.g. Microsoft.WindowsCalculator_8wekyb3d8bbwe!App",
    ),
    kind("volume", "Volume", "+10, -10, mute"),
    kind("brightness", "Screen brightness", "+10, -10, 50"),
    kind("message", "Send message", "0x0112 0xF060 0  (msg wParam lParam)"),
    kind("delay", "Wait (ms)", "500"),
    kind("touchkb", "Toggle touch keyboard", ""),
    kind("pause", "Pause gestures (seconds)", "30"),
    kind("notify", "Show notification", "Message text"),
];

/// Whether a command of this kind has to have something typed or chosen (a default browser
/// opens at its home page, and the touch keyboard takes nothing).
pub fn needs_arg(kind: &str) -> bool {
    let k = kind_of(kind);
    !matches!(k.id, "browser" | "touchkb") && (!k.options.is_empty() || !k.hint.is_empty())
}

/// What is wrong with a command that could never work, e.g. "Shortcut keys is empty".
pub fn command_problem(c: &Command) -> Option<String> {
    (needs_arg(&c.kind) && c.arg.trim().is_empty())
        .then(|| format!("{} is empty", kind_of(&c.kind).label))
}

/// The first command of a list that could never work.
pub fn first_problem(cmds: &[Command]) -> Option<String> {
    cmds.iter().find_map(command_problem)
}

/// The kind with this id; the first kind when unknown.
pub fn kind_of(id: &str) -> &'static CommandKind {
    COMMAND_KINDS.iter().find(|k| k.id == id).unwrap_or(&COMMAND_KINDS[0])
}

/// What commands need from the app (swapped out in tests).
pub trait Host {
    fn pause(&self, secs: u32);
    fn notify(&self, text: &str);
}

/// Runs an action's commands in order, stopping at the first error. The window under the gesture
/// is brought to the front first, so keys and clicks go to it.
pub fn run_commands(cmds: &[Command], t: &Target, h: &dyn Host) -> Result<(), String> {
    sys::activate(t.hwnd);
    for c in cmds {
        run_command(c, t, h).map_err(|e| format!("{}: {e}", kind_of(&c.kind).label))?;
    }
    Ok(())
}

fn run_command(c: &Command, t: &Target, h: &dyn Host) -> Result<(), String> {
    let arg = c.arg.trim();
    match c.kind.as_str() {
        "keys" | "keydown" | "keyup" => {
            let vks = parse_keys(arg)?;
            sys::press_keys(&vks, c.kind != "keyup", c.kind != "keydown");
        }
        "text" => sys::type_text(&c.arg),
        "mouse" => sys::mouse(arg)?,
        "window" => sys::window_op(t.hwnd, arg)?,
        "activate" => sys::activate_matching(arg)?,
        "run" => sys::start_shell(arg)?,
        "browser" => {
            if arg.is_empty() {
                sys::open_browser()?;
            } else {
                sys::start_shell(arg)?;
            }
        }
        "storeapp" => sys::start_shell(&format!("shell:AppsFolder\\{arg}"))?,
        "volume" => {
            let (vk, n) = volume_steps(arg)?;
            for _ in 0..n {
                sys::press_keys(&[vk], true, true);
            }
        }
        "brightness" => sys::set_brightness(arg)?,
        "message" => {
            let m = parse_message(arg)?;
            sys::post_message(t.hwnd, m);
        }
        "delay" => {
            let ms = arg
                .parse::<u32>()
                .ok()
                .filter(|ms| *ms <= 60_000)
                .ok_or_else(|| format!("need a number of ms from 0 to 60000, not {arg:?}"))?;
            std::thread::sleep(std::time::Duration::from_millis(u64::from(ms)));
        }
        "touchkb" => sys::toggle_touch_keyboard()?,
        "pause" => {
            let s = if arg.is_empty() {
                30
            } else {
                arg.parse::<u32>()
                    .ok()
                    .filter(|s| *s > 0)
                    .ok_or_else(|| format!("need a number of seconds, not {arg:?}"))?
            };
            h.pause(s);
        }
        "notify" => h.notify(&c.arg),
        other => return Err(format!("unknown command {other:?}")),
    }
    Ok(())
}

// ---- parsing (pure, tested) ----

const VK_NAMES: &[(&str, u16)] = &[
    ("ctrl", 0x11), ("control", 0x11), ("shift", 0x10), ("alt", 0x12), ("win", 0x5B),
    ("enter", 0x0D), ("esc", 0x1B), ("escape", 0x1B), ("tab", 0x09), ("space", 0x20),
    ("backspace", 0x08), ("delete", 0x2E), ("del", 0x2E), ("insert", 0x2D), ("home", 0x24),
    ("end", 0x23), ("pageup", 0x21), ("pagedown", 0x22), ("left", 0x25), ("up", 0x26),
    ("right", 0x27), ("down", 0x28), ("printscreen", 0x2C), ("apps", 0x5D),
    ("browserback", 0xA6), ("browserforward", 0xA7), ("browserrefresh", 0xA8),
    ("volumemute", 0xAD), ("volumedown", 0xAE), ("volumeup", 0xAF),
    ("medianext", 0xB0), ("mediaprev", 0xB1), ("mediastop", 0xB2), ("playpause", 0xB3),
    ("-", 0xBD), ("=", 0xBB), (",", 0xBC), (".", 0xBE), ("/", 0xBF), (";", 0xBA),
    ("[", 0xDB), ("]", 0xDD), ("'", 0xDE), ("`", 0xC0), ("\\", 0xDC),
];

/// "ctrl+shift+t" into virtual-key codes, pressed in that order.
pub fn parse_keys(s: &str) -> Result<Vec<u16>, String> {
    let lower = s.replace(' ', "").to_lowercase();
    let mut vks = Vec::new();
    for k in lower.split('+') {
        if let Some((_, vk)) = VK_NAMES.iter().find(|(n, _)| *n == k) {
            vks.push(*vk);
        } else if k.len() == 1 && k.as_bytes()[0].is_ascii_alphanumeric() {
            vks.push(u16::from(k.to_ascii_uppercase().as_bytes()[0]));
        } else if let Some(n) = vk_code(k) {
            vks.push(n);
        } else if let Some(n) = fkey(k) {
            vks.push(0x6F + n);
        } else {
            return Err(format!("unknown key {k:?}"));
        }
    }
    Ok(vks)
}

/// n for "vk<n>", a raw virtual-key code (1 to 254).
fn vk_code(k: &str) -> Option<u16> {
    let n: u16 = k.strip_prefix("vk")?.parse().ok()?;
    (1..=254).contains(&n).then_some(n)
}

/// n for "f1" to "f24".
fn fkey(k: &str) -> Option<u16> {
    let digits = k.strip_prefix('f')?;
    let n: u16 = digits.parse().ok()?;
    (1..=24).contains(&n).then_some(n).filter(|n| n.to_string() == digits)
}

/// "+10" gives volume-up presses (each one is 2%), "mute" one mute press.
pub fn volume_steps(arg: &str) -> Result<(u16, u32), String> {
    if arg.eq_ignore_ascii_case("mute") {
        return Ok((0xAD, 1));
    }
    match arg.parse::<i32>() {
        Ok(v) if v != 0 && (-100..=100).contains(&v) => {
            if v < 0 {
                Ok((0xAE, ((-v + 1) / 2) as u32))
            } else {
                Ok((0xAF, ((v + 1) / 2) as u32))
            }
        }
        _ => Err(format!("need +N, -N (1 to 100) or mute, not {arg:?}")),
    }
}

/// "+10"/"-10" relative to `cur`, "50" absolute; clamped to 0..=100.
pub fn brightness_target(arg: &str, cur: i32) -> Result<i32, String> {
    let mut v: i32 = arg.parse().map_err(|_| format!("need +N, -N or N, not {arg:?}"))?;
    if arg.starts_with('+') || arg.starts_with('-') {
        v += cur;
    }
    Ok(v.clamp(0, 100))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WinMessage {
    pub msg: usize,
    pub wparam: usize,
    pub lparam: usize,
}

/// Like Go's ParseUint(s, 0, 64): 0x hex, 0o and leading-0 octal, 0b binary, else decimal.
fn parse_uint0(s: &str) -> Option<u64> {
    let s = s.replace('_', "");
    let (digits, radix) = if let Some(r) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        (r.to_string(), 16)
    } else if let Some(r) = s.strip_prefix("0b").or_else(|| s.strip_prefix("0B")) {
        (r.to_string(), 2)
    } else if let Some(r) = s.strip_prefix("0o").or_else(|| s.strip_prefix("0O")) {
        (r.to_string(), 8)
    } else if s.len() > 1 && s.starts_with('0') {
        (s[1..].to_string(), 8)
    } else {
        (s.clone(), 10)
    };
    if digits.is_empty() || digits.starts_with('+') || digits.starts_with('-') {
        return None;
    }
    u64::from_str_radix(&digits, radix).ok()
}

/// "msg wParam lParam", e.g. "0x0112 0xF060 0".
pub fn parse_message(arg: &str) -> Result<WinMessage, String> {
    let f: Vec<&str> = arg.split_whitespace().collect();
    let mut v = [0u64; 3];
    for (i, w) in f.iter().take(3).enumerate() {
        v[i] = parse_uint0(w).ok_or_else(|| format!("not a number: {w:?}"))?;
    }
    if f.is_empty() || f.len() > 3 || v[0] == 0 {
        return Err("need \"msg wParam lParam\", e.g. 0x0112 0xF060 0".to_string());
    }
    Ok(WinMessage { msg: v[0] as usize, wparam: v[1] as usize, lparam: v[2] as usize })
}

/// Quotes a bare path with spaces ("D:\Games\Riot Games\x.exe"), which `start` would cut at the
/// first space, and returns the program's folder as the working directory, as a shortcut would.
pub fn shell_line(s: &str) -> (String, Option<std::path::PathBuf>) {
    let mut path = s;
    let mut line = String::new();
    if let Some(rest) = s.strip_prefix('"') {
        if let Some((p, _)) = rest.split_once('"') {
            path = p;
        }
    } else if Path::new(s).is_file() {
        line = format!("\"{s}\"");
    }
    if line.is_empty() {
        line = s.to_string();
    }
    let dir = Path::new(path).is_file().then(|| Path::new(path).parent().map(Path::to_path_buf)).flatten();
    (line, dir)
}

// ---- Win32 ----

/// Exe names of the programs with a visible titled window, sorted; this program left out (the
/// Go version's `runningApps`, for "add a program").
pub fn running_apps() -> Vec<String> {
    sys::running_apps()
}

mod sys {
    use super::{WinMessage, brightness_target, shell_line};
    use std::ffi::c_void;
    use std::os::windows::process::CommandExt;
    use std::process::Command;
    use std::time::Duration;
    use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, WPARAM};
    use windows::Win32::System::Com::{
        CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        CoUninitialize,
    };
    use windows::Win32::System::Registry::{HKEY_CLASSES_ROOT, HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBD_EVENT_FLAGS, KEYBDINPUT,
        KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MOUSE_EVENT_FLAGS,
        MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP,
        MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_WHEEL, MOUSEINPUT, SendInput,
        VIRTUAL_KEY,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GWL_EXSTYLE, GetClassNameW, GetDesktopWindow, GetForegroundWindow,
        GetWindowLongPtrW, GetWindowTextW, GetWindowThreadProcessId, HWND_NOTOPMOST, HWND_TOPMOST,
        IsIconic, IsWindowVisible, IsZoomed, PostMessageW, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE,
        SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetForegroundWindow, SetWindowPos, ShowWindow,
        WM_CLOSE, WS_EX_TOPMOST,
    };
    use windows::core::{BOOL, GUID, PCWSTR, PWSTR};

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    fn hwnd(h: isize) -> HWND {
        HWND(h as *mut c_void)
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    fn text(buf: &[u16]) -> String {
        let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..n])
    }

    fn class_name(h: HWND) -> String {
        let mut buf = [0u16; 256];
        // SAFETY: a buffer we own; a stale handle just returns 0.
        unsafe { GetClassNameW(h, &mut buf) };
        text(&buf)
    }

    fn window_title(h: HWND) -> String {
        let mut buf = [0u16; 512];
        // SAFETY: as above.
        unsafe { GetWindowTextW(h, &mut buf) };
        text(&buf)
    }

    fn is_desktop(h: HWND) -> bool {
        let c = class_name(h);
        c == "Progman" || c == "WorkerW"
    }

    /// "chrome.exe" for a window of Chrome, empty when the process can't be opened.
    fn exe_of(h: HWND) -> String {
        let mut pid = 0u32;
        // SAFETY: pid outlives the call.
        unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
        if pid == 0 {
            return String::new();
        }
        // SAFETY: the handle is closed before returning.
        unsafe {
            let Ok(p) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
                return String::new();
            };
            let mut buf = [0u16; 1024];
            let mut n = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut n).is_ok();
            let _ = CloseHandle(p);
            if !ok {
                return String::new();
            }
            let full = String::from_utf16_lossy(&buf[..n as usize]);
            full.rsplit(['\\', '/']).next().unwrap_or("").to_string()
        }
    }

    /// Brings `h` to the front. Windows' focus rules can refuse; then input goes to the current
    /// foreground window.
    pub fn activate(h: isize) {
        if h == 0 {
            return;
        }
        let w = hwnd(h);
        if is_desktop(w) {
            return;
        }
        // SAFETY: plain window calls; stale handles fail harmlessly.
        unsafe {
            if GetForegroundWindow() == w {
                return;
            }
            if IsIconic(w).as_bool() {
                let _ = ShowWindow(w, SW_RESTORE);
            }
            let _ = SetForegroundWindow(w);
        }
        std::thread::sleep(Duration::from_millis(40));
    }

    pub fn window_op(h: isize, op: &str) -> Result<(), String> {
        let w = hwnd(h);
        if (h == 0 || is_desktop(w)) && op != "next" && op != "prev" {
            return Err("no window under the gesture".to_string());
        }
        // SAFETY: plain window calls on a handle that may be stale.
        unsafe {
            match op {
                "minimize" => {
                    let _ = ShowWindow(w, SW_MINIMIZE);
                }
                "maximize" => {
                    let _ = ShowWindow(w, if IsZoomed(w).as_bool() { SW_RESTORE } else { SW_MAXIMIZE });
                }
                "close" => {
                    let _ = PostMessageW(Some(w), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
                "topmost" => {
                    let ex = GetWindowLongPtrW(w, GWL_EXSTYLE) as u32;
                    let after = if ex & WS_EX_TOPMOST.0 != 0 { HWND_NOTOPMOST } else { HWND_TOPMOST };
                    let _ = SetWindowPos(w, Some(after), 0, 0, 0, 0, SWP_NOSIZE | SWP_NOMOVE | SWP_NOACTIVATE);
                }
                "next" => press_keys(&[0x12, 0x1B], true, true), // alt+esc
                "prev" => press_keys(&[0x12, 0x10, 0x1B], true, true), // alt+shift+esc
                _ => return Err(format!("unknown window operation {op:?}")),
            }
        }
        Ok(())
    }

    struct Find {
        want: String,
        found: Option<HWND>,
    }

    unsafe extern "system" fn enum_cb(h: HWND, lp: LPARAM) -> BOOL {
        // SAFETY: lp is the &mut Find that activate_matching keeps alive during EnumWindows.
        let f = unsafe { &mut *(lp.0 as *mut Find) };
        // SAFETY: plain query.
        if !unsafe { IsWindowVisible(h) }.as_bool() {
            return BOOL(1);
        }
        let t = window_title(h).to_lowercase();
        if !t.is_empty() && (t.contains(&f.want) || exe_of(h).to_lowercase() == f.want) {
            f.found = Some(h);
            return BOOL(0);
        }
        BOOL(1)
    }

    unsafe extern "system" fn list_cb(h: HWND, lp: LPARAM) -> BOOL {
        // SAFETY: lp is the &mut Vec that running_apps keeps alive during EnumWindows.
        let out = unsafe { &mut *(lp.0 as *mut Vec<String>) };
        // SAFETY: plain query.
        if unsafe { IsWindowVisible(h) }.as_bool() && !window_title(h).is_empty() {
            let exe = exe_of(h);
            if !exe.is_empty() {
                out.push(exe);
            }
        }
        BOOL(1)
    }

    pub fn running_apps() -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        // SAFETY: out outlives the synchronous enumeration.
        let _ = unsafe { EnumWindows(Some(list_cb), LPARAM(&mut out as *mut Vec<String> as isize)) };
        let own = std::env::current_exe()
            .ok()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
            .unwrap_or_default();
        out.retain(|e| !e.eq_ignore_ascii_case(&own));
        out.sort_by_key(|e| e.to_lowercase());
        out.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
        out
    }

    /// Brings up the first visible window whose title contains `s`, or whose program is `s`.
    pub fn activate_matching(s: &str) -> Result<(), String> {
        if s.is_empty() {
            return Err("need a window title or an exe name".to_string());
        }
        let mut f = Find { want: s.to_lowercase(), found: None };
        // SAFETY: f outlives the synchronous enumeration; stopping early makes EnumWindows
        // return an error, which is expected.
        let _ = unsafe { EnumWindows(Some(enum_cb), LPARAM(&mut f as *mut Find as isize)) };
        match f.found {
            Some(h) => {
                activate(h.0 as isize);
                Ok(())
            }
            None => Err(format!("no window found for {s:?}")),
        }
    }

    pub fn post_message(h: isize, m: WinMessage) {
        // SAFETY: a stale handle makes the post fail.
        let _ = unsafe { PostMessageW(Some(hwnd(h)), m.msg as u32, WPARAM(m.wparam), LPARAM(m.lparam as isize)) };
    }

    // ---- keyboard and mouse ----

    /// Extended keys need KEYEVENTF_EXTENDEDKEY, or arrows/Home/... arrive as numpad keys.
    fn is_extended(vk: u16) -> bool {
        matches!(vk, 0x21..=0x28 | 0x2D | 0x2E | 0x5B | 0x5D)
    }

    fn key_input(vk: u16, scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT { wVk: VIRTUAL_KEY(vk), wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: 0 },
            },
        }
    }

    fn send(inputs: &[INPUT]) {
        if inputs.is_empty() {
            return;
        }
        // SAFETY: a slice of whole INPUT structs and their size.
        unsafe { SendInput(inputs, size_of::<INPUT>() as i32) };
    }

    /// Presses the keys in order and/or releases them in reverse order.
    pub fn press_keys(vks: &[u16], down: bool, up: bool) {
        let flags = |vk: u16, base: KEYBD_EVENT_FLAGS| {
            if is_extended(vk) { KEYBD_EVENT_FLAGS(base.0 | KEYEVENTF_EXTENDEDKEY.0) } else { base }
        };
        let mut v = Vec::new();
        if down {
            v.extend(vks.iter().map(|&k| key_input(k, 0, flags(k, KEYBD_EVENT_FLAGS(0)))));
        }
        if up {
            v.extend(vks.iter().rev().map(|&k| key_input(k, 0, flags(k, KEYEVENTF_KEYUP))));
        }
        send(&v);
    }

    /// Types `s` as Unicode characters, so any language works; newlines press Enter.
    pub fn type_text(s: &str) {
        let s = s.replace("\r\n", "\n");
        let mut lines = s.split('\n').peekable();
        while let Some(line) = lines.next() {
            let mut v = Vec::new();
            for u in line.encode_utf16().filter(|&u| u != 0) {
                v.push(key_input(0, u, KEYEVENTF_UNICODE));
                v.push(key_input(0, u, KEYBD_EVENT_FLAGS(KEYEVENTF_UNICODE.0 | KEYEVENTF_KEYUP.0)));
            }
            send(&v);
            if lines.peek().is_some() {
                press_keys(&[0x0D], true, true);
            }
        }
    }

    fn mouse_input(flags: MOUSE_EVENT_FLAGS, data: i32) -> INPUT {
        INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT { dx: 0, dy: 0, mouseData: data as u32, dwFlags: flags, time: 0, dwExtraInfo: 0 },
            },
        }
    }

    pub fn mouse(op: &str) -> Result<(), String> {
        let click = |d: MOUSE_EVENT_FLAGS, u: MOUSE_EVENT_FLAGS| [mouse_input(d, 0), mouse_input(u, 0)];
        let v: Vec<INPUT> = match op {
            "left" => click(MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP).to_vec(),
            "right" => click(MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP).to_vec(),
            "middle" => click(MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP).to_vec(),
            "double" => {
                let c = click(MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP);
                vec![c[0], c[1], c[0], c[1]]
            }
            "wheelup" => vec![mouse_input(MOUSEEVENTF_WHEEL, 120)],
            "wheeldown" => vec![mouse_input(MOUSEEVENTF_WHEEL, -120)],
            _ => return Err(format!("unknown mouse action {op:?}")),
        };
        send(&v);
        Ok(())
    }

    // ---- programs ----

    /// Opens a program, file, URL or command line the way Win+R does, without a console window.
    pub fn start_shell(s: &str) -> Result<(), String> {
        if s.is_empty() {
            return Err("nothing to run".to_string());
        }
        let (line, dir) = shell_line(s);
        let mut cmd = Command::new("cmd");
        if let Some(d) = dir {
            cmd.current_dir(d);
        }
        cmd.raw_arg(format!("/c start \"\" {line}")).creation_flags(CREATE_NO_WINDOW);
        cmd.spawn().map(|_| ()).map_err(|e| e.to_string())
    }

    fn reg_string(root: windows::Win32::System::Registry::HKEY, sub: &str, value: Option<&str>) -> Option<String> {
        let sub = wide(sub);
        let val = value.map(wide);
        let val_p = val.as_ref().map_or(PCWSTR::null(), |v| PCWSTR(v.as_ptr()));
        let mut bytes = 0u32;
        // SAFETY: NUL-terminated strings that outlive the calls; first call only asks the size.
        unsafe {
            if RegGetValueW(root, PCWSTR(sub.as_ptr()), val_p, RRF_RT_REG_SZ, None, None, Some(&mut bytes)).is_err()
                || bytes == 0
            {
                return None;
            }
            let mut buf = vec![0u16; (bytes as usize).div_ceil(2) + 1];
            let mut cap = (buf.len() * 2) as u32;
            if RegGetValueW(root, PCWSTR(sub.as_ptr()), val_p, RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr().cast()), Some(&mut cap))
                .is_err()
            {
                return None;
            }
            Some(text(&buf))
        }
    }

    /// Starts the default web browser on its home page.
    pub fn open_browser() -> Result<(), String> {
        let prog = reg_string(
            HKEY_CURRENT_USER,
            r"Software\Microsoft\Windows\Shell\Associations\UrlAssociations\http\UserChoice",
            Some("ProgId"),
        )
        .ok_or("could not find the default browser")?;
        let cmdline = reg_string(HKEY_CLASSES_ROOT, &format!(r"{prog}\shell\open\command"), None)
            .ok_or("could not find the default browser's command")?;
        let exe = match cmdline.strip_prefix('"') {
            Some(rest) => rest.split('"').next().unwrap_or("").to_string(),
            None => cmdline.split(' ').next().unwrap_or("").to_string(),
        };
        Command::new(exe).creation_flags(0).spawn().map(|_| ()).map_err(|e| e.to_string())
    }

    fn powershell(script: &str) -> Result<String, String> {
        let out = Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", script])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| e.to_string())?;
        if !out.status.success() {
            return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    }

    /// WMI: laptops' built-in screens support it, most external monitors don't.
    pub fn set_brightness(arg: &str) -> Result<(), String> {
        let cur = powershell(
            "(Get-CimInstance -Namespace root/WMI -ClassName WmiMonitorBrightness -ErrorAction Stop | Select-Object -First 1).CurrentBrightness",
        )
        .ok()
        .and_then(|s| s.parse::<i32>().ok())
        .ok_or("this screen can't be dimmed through Windows (usually only laptop screens can)")?;
        let v = brightness_target(arg, cur)?;
        powershell(&format!(
            "Get-CimInstance -Namespace root/WMI -ClassName WmiMonitorBrightnessMethods | Invoke-CimMethod -MethodName WmiSetBrightness -Arguments @{{Timeout=1;Brightness={v}}} | Out-Null"
        ))
        .map(|_| ())
    }

    // ---- touch keyboard ----

    const CLSID_UIHOST_NO_LAUNCH: GUID = GUID::from_u128(0x4ce576fa_83dc_4f88_951c_9d0782b4e376);
    const IID_TIP_INVOCATION: GUID = GUID::from_u128(0x37c994e7_432b_4834_a2f7_dce1f13b834b);

    fn create_tip() -> Option<*mut c_void> {
        // SAFETY: IUnknown asked for, then the real interface through QueryInterface.
        unsafe {
            let unk: windows::core::IUnknown =
                CoCreateInstance(&CLSID_UIHOST_NO_LAUNCH, None, CLSCTX_LOCAL_SERVER).ok()?;
            let mut obj: *mut c_void = std::ptr::null_mut();
            use windows::core::Interface;
            if unk.query(&IID_TIP_INVOCATION, &mut obj).is_err() || obj.is_null() {
                return None;
            }
            Some(obj)
        }
    }

    /// Shows or hides the touch keyboard through ITipInvocation, starting TabTip first if needed.
    pub fn toggle_touch_keyboard() -> Result<(), String> {
        // SAFETY: apartment init is paired with CoUninitialize when it succeeded.
        let inited = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
        let r = (|| {
            let obj = match create_tip() {
                Some(o) => o,
                None => {
                    let common = std::env::var("CommonProgramW6432")
                        .or_else(|_| std::env::var("CommonProgramFiles"))
                        .unwrap_or_default();
                    Command::new(std::path::Path::new(&common).join(r"microsoft shared\ink\TabTip.exe"))
                        .spawn()
                        .map_err(|e| e.to_string())?;
                    std::thread::sleep(Duration::from_millis(600));
                    create_tip().ok_or("could not open the touch keyboard")?
                }
            };
            // SAFETY: obj is a live COM object whose vtable is IUnknown (3 slots) then
            // ITipInvocation::Toggle(HWND); we release the reference we own.
            unsafe {
                let vtbl = *(obj as *const *const usize);
                let toggle: unsafe extern "system" fn(*mut c_void, HWND) -> i32 = std::mem::transmute(*vtbl.add(3));
                let release: unsafe extern "system" fn(*mut c_void) -> u32 = std::mem::transmute(*vtbl.add(2));
                toggle(obj, GetDesktopWindow());
                release(obj);
            }
            Ok(())
        })();
        if inited {
            // SAFETY: paired with the successful init above.
            unsafe { CoUninitialize() };
        }
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_commands_are_caught_by_kind() {
        let cmd = |k: &str, a: &str| Command::new(k, a);
        assert_eq!(command_problem(&cmd("keys", "")).as_deref(), Some("Shortcut keys is empty"));
        assert_eq!(command_problem(&cmd("run", "  ")).as_deref(), Some("Run / open is empty"));
        assert_eq!(command_problem(&cmd("storeapp", "")).as_deref(), Some("Open Store app is empty"));
        assert_eq!(command_problem(&cmd("keys", "ctrl+w")), None);
        // Nothing to type for these.
        assert_eq!(command_problem(&cmd("browser", "")), None);
        assert_eq!(command_problem(&cmd("touchkb", "")), None);
        assert_eq!(first_problem(&[cmd("keys", "ctrl+w"), cmd("text", "")]).as_deref(), Some("Type text is empty"));
        assert_eq!(first_problem(&[]), None);
    }

    #[test]
    fn parse_keys_names() {
        let ok: &[(&str, &[u16])] = &[
            ("ctrl+w", &[0x11, b'W' as u16]),
            ("Ctrl+Shift+T", &[0x11, 0x10, b'T' as u16]),
            ("alt + left", &[0x12, 0x25]),
            ("f5", &[0x74]),
            ("win+d", &[0x5B, b'D' as u16]),
            ("f24", &[0x87]),
            ("vk115", &[115]),
        ];
        for (input, want) in ok {
            assert_eq!(parse_keys(input).as_deref(), Ok(*want), "{input}");
        }
        for bad in ["ctrl+", "f0", "f25", "f05", "hyper+x", "", "vk0", "vk255"] {
            assert!(parse_keys(bad).is_err(), "{bad:?} should fail");
        }
    }

    #[test]
    fn volume() {
        assert_eq!(volume_steps("+10"), Ok((0xAF, 5)));
        assert_eq!(volume_steps("-3"), Ok((0xAE, 2)));
        assert_eq!(volume_steps("Mute"), Ok((0xAD, 1)));
        for bad in ["", "0", "abc", "+500"] {
            assert!(volume_steps(bad).is_err(), "{bad:?} should fail");
        }
    }

    #[test]
    fn brightness() {
        for (arg, cur, want) in [("+10", 50, 60), ("-20", 10, 0), ("70", 20, 70), ("+30", 90, 100)] {
            assert_eq!(brightness_target(arg, cur), Ok(want), "{arg} from {cur}");
        }
        assert!(brightness_target("x", 5).is_err());
    }

    #[test]
    fn message() {
        assert_eq!(
            parse_message("0x0112 0xF060 0"),
            Ok(WinMessage { msg: 0x112, wparam: 0xF060, lparam: 0 })
        );
        assert_eq!(parse_message("16").unwrap().msg, 16);
        for bad in ["", "0", "x y", "1 2 3 4"] {
            assert!(parse_message(bad).is_err(), "{bad:?} should fail");
        }
    }

    #[test]
    fn shell_line_quotes_and_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("Riot Games");
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("League Client.exe");
        std::fs::write(&exe, b"").unwrap();
        let exe_s = exe.to_string_lossy().to_string();
        // a bare path with spaces gets quoted
        assert_eq!(shell_line(&exe_s), (format!("\"{exe_s}\""), Some(dir.clone())));
        // already quoted, with args
        let quoted = format!("\"{exe_s}\" --x");
        assert_eq!(shell_line(&quoted), (quoted.clone(), Some(dir)));
        assert_eq!(shell_line("notepad"), ("notepad".to_string(), None));
        assert_eq!(shell_line("https://example.com"), ("https://example.com".to_string(), None));
    }

    #[derive(Default)]
    struct Fake(std::cell::RefCell<Vec<String>>);
    impl Host for Fake {
        fn pause(&self, secs: u32) {
            self.0.borrow_mut().push(format!("pause {secs}"));
        }
        fn notify(&self, text: &str) {
            self.0.borrow_mut().push(format!("notify {text}"));
        }
    }

    #[test]
    fn host_commands_and_errors() {
        let h = Fake::default();
        let t = Target::default();
        let cmd = |k: &str, a: &str| Command { kind: k.into(), arg: a.into() };
        run_commands(&[cmd("pause", ""), cmd("pause", "5"), cmd("notify", " hi "), cmd("delay", "0")], &t, &h)
            .unwrap();
        assert_eq!(*h.0.borrow(), ["pause 30", "pause 5", "notify  hi "]);
        let e = run_commands(&[cmd("delay", "999999")], &t, &h).unwrap_err();
        assert!(e.starts_with("Wait (ms): "), "{e}");
        assert!(run_commands(&[cmd("pause", "-1")], &t, &h).is_err());
        assert!(run_commands(&[cmd("bogus", "")], &t, &h).is_err());
        assert!(run_commands(&[cmd("keys", "hyper+x")], &t, &h).is_err());
    }

    #[test]
    fn kinds_are_unique_and_english() {
        let mut ids: Vec<_> = COMMAND_KINDS.iter().map(|k| k.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), COMMAND_KINDS.len());
        assert_eq!(COMMAND_KINDS.len(), 17);
        assert_eq!(kind_of("nope").id, "keys");
    }
}
