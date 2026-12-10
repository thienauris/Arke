//! The Win32 questions and keystrokes: pointer, foreground window, Ctrl+V, full-screen apps and
//! games, battery, screens. ported from Tinycast EdgeDrop (owner's own project): `native.go`.
//!
//! Nothing here moves or shows a window (that is `overlay.rs`, which defers).

use super::geometry::monitor_id;
use crate::clip::format::Monitor;
use crate::clip::model::RectI;

/// Games that count as "full screen" while they run, whatever mode their window is in.
const GAMES: [&str; 1] = ["League of Legends.exe"];

/// Every screen, primary first.
pub(crate) fn monitors() -> Vec<Monitor> {
    let rect = |r: crate::shot::Region| RectI { x: r.x, y: r.y, width: r.w, height: r.h };
    crate::shot::monitors()
        .into_iter()
        .map(|m| {
            let bounds = rect(m.bounds);
            let (device, name) = imp::device_names(bounds);
            Monitor {
                id: monitor_id(&device),
                bounds,
                work_area: rect(m.work),
                scale: f64::from(m.scale()),
                is_primary: m.primary,
                friendly: name,
            }
        })
        .collect()
}

pub(super) use imp::{
    activate, class_name, cursor, escape_down, foreground, fullscreen_app_active, game_running,
    is_tool_window, on_battery, own_window, send_paste,
};

#[cfg(windows)]
mod imp {
    use windows::Win32::Foundation::{CloseHandle, HWND, POINT};
    use windows::Win32::Graphics::Gdi::{
        DISPLAY_DEVICEW, EnumDisplayDevicesW, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST,
        MONITORINFO, MONITORINFOEXW, MonitorFromPoint,
    };
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT,
        KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY, VK_CONTROL, VK_ESCAPE, VK_LWIN, VK_MENU, VK_SHIFT,
    };
    use windows::Win32::UI::Shell::{
        QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN,
        SHQueryUserNotificationState,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GetClassNameW, GetCursorPos, GetForegroundWindow, GetWindowLongPtrW,
        GetWindowThreadProcessId, SetForegroundWindow, WS_EX_TOOLWINDOW,
    };
    use windows::core::PCWSTR;

    use super::{GAMES, RectI};

    fn handle(hwnd: isize) -> HWND {
        HWND(hwnd as *mut _)
    }

    fn text(units: &[u16]) -> String {
        let len = units.iter().position(|&c| c == 0).unwrap_or(units.len());
        String::from_utf16_lossy(&units[..len])
    }

    /// The device name (`\\.\DISPLAY1`) and the monitor's name of the screen at `bounds`.
    pub(super) fn device_names(bounds: RectI) -> (String, String) {
        let centre = POINT {
            x: bounds.x + bounds.width / 2,
            y: bounds.y + bounds.height / 2,
        };
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        // SAFETY: a plain query; info says it is the extended struct through cbSize.
        let ok = unsafe {
            let monitor = MonitorFromPoint(centre, MONITOR_DEFAULTTONEAREST);
            GetMonitorInfoW(monitor, (&raw mut info).cast::<MONITORINFO>()).as_bool()
        };
        if !ok {
            return (String::new(), String::new());
        }
        let device = text(&info.szDevice);
        let mut display = DISPLAY_DEVICEW {
            cb: size_of::<DISPLAY_DEVICEW>() as u32,
            ..Default::default()
        };
        // SAFETY: szDevice is NUL-terminated and display has its size set.
        let found = unsafe {
            EnumDisplayDevicesW(PCWSTR(info.szDevice.as_ptr()), 0, &raw mut display, 0).as_bool()
        };
        let name = if found {
            text(&display.DeviceString)
        } else {
            String::new()
        };
        (device, name)
    }

    pub(in super::super) fn cursor() -> Option<(i32, i32)> {
        let mut p = POINT::default();
        // SAFETY: p is a valid out pointer.
        unsafe { GetCursorPos(&raw mut p) }.ok().map(|()| (p.x, p.y))
    }

    /// The window in front (0 when none).
    pub(in super::super) fn foreground() -> isize {
        // SAFETY: no arguments.
        unsafe { GetForegroundWindow() }.0 as isize
    }

    /// Whether the window belongs to this process.
    pub(in super::super) fn own_window(hwnd: isize) -> bool {
        let mut pid = 0u32;
        // SAFETY: pid is a valid out pointer; a stale handle leaves it 0.
        unsafe { GetWindowThreadProcessId(handle(hwnd), Some(&raw mut pid)) };
        pid == std::process::id()
    }

    /// A popup or palette: not a window anything is pasted into.
    pub(in super::super) fn is_tool_window(hwnd: isize) -> bool {
        // SAFETY: a plain query; a stale handle gives 0.
        let style = unsafe { GetWindowLongPtrW(handle(hwnd), GWL_EXSTYLE) };
        style as u32 & WS_EX_TOOLWINDOW.0 != 0
    }

    pub(in super::super) fn class_name(hwnd: isize) -> String {
        let mut buf = [0u16; 64];
        // SAFETY: the buffer is valid for its length.
        let n = unsafe { GetClassNameW(handle(hwnd), &mut buf) };
        String::from_utf16_lossy(&buf[..usize::try_from(n).unwrap_or(0)])
    }

    /// Gives `hwnd` the foreground. Windows allows it when we hold the foreground or the user
    /// has just clicked on us.
    pub(in super::super) fn activate(hwnd: isize) {
        if hwnd != 0 && foreground() != hwnd {
            // SAFETY: a stale handle just makes the call fail.
            let _ = unsafe { SetForegroundWindow(handle(hwnd)) };
        }
    }

    fn key(vk: VIRTUAL_KEY, up: bool) -> INPUT {
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: 0,
                    dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) },
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        }
    }

    /// Whether Esc is held (how a drag is given up).
    pub(in super::super) fn escape_down() -> bool {
        // SAFETY: a plain query.
        let state = unsafe { GetAsyncKeyState(i32::from(VK_ESCAPE.0)) };
        state < 0
    }

    /// Types Ctrl+V into the foreground app, releasing held modifiers that would spoil it.
    pub(in super::super) fn send_paste() {
        let mut keys = Vec::new();
        for vk in [VK_MENU, VK_SHIFT, VK_LWIN] {
            // SAFETY: a plain query.
            if unsafe { GetAsyncKeyState(i32::from(vk.0)) } < 0 {
                keys.push(key(vk, true));
            }
        }
        let v = VIRTUAL_KEY(u16::from(b'V'));
        keys.extend([
            key(VK_CONTROL, false),
            key(v, false),
            key(v, true),
            key(VK_CONTROL, true),
        ]);
        // SAFETY: a slice of whole INPUT structs and their size.
        let sent = unsafe { SendInput(&keys, size_of::<INPUT>() as i32) };
        if sent as usize != keys.len() {
            log::warn!("clip: Ctrl+V was not sent (an elevated window in front?)");
        }
    }

    /// A full-screen game, video or presentation is in front.
    pub(in super::super) fn fullscreen_app_active() -> bool {
        // SAFETY: no arguments.
        unsafe { SHQueryUserNotificationState() }.is_ok_and(|s| {
            s == QUNS_BUSY || s == QUNS_RUNNING_D3D_FULL_SCREEN || s == QUNS_PRESENTATION_MODE
        })
    }

    /// One of [`GAMES`] is running. Walks the process list: call it off the UI thread.
    pub(in super::super) fn game_running() -> bool {
        // SAFETY: a new snapshot handle, closed below.
        let Ok(snapshot) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
            return false;
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        // SAFETY: entry has its size set and outlives the walk.
        let mut more = unsafe { Process32FirstW(snapshot, &raw mut entry) }.is_ok();
        let mut found = false;
        while more && !found {
            let name = text(&entry.szExeFile);
            found = GAMES.iter().any(|g| g.eq_ignore_ascii_case(&name));
            // SAFETY: as above.
            more = unsafe { Process32NextW(snapshot, &raw mut entry) }.is_ok();
        }
        // SAFETY: the handle from above, closed once.
        let _ = unsafe { CloseHandle(snapshot) };
        found
    }

    pub(in super::super) fn on_battery() -> bool {
        let mut status = SYSTEM_POWER_STATUS::default();
        // SAFETY: a valid out pointer.
        unsafe { GetSystemPowerStatus(&raw mut status) }.is_ok() && status.ACLineStatus == 0
    }
}

#[cfg(not(windows))]
mod imp {
    use super::RectI;
    pub(super) fn device_names(_: RectI) -> (String, String) {
        (String::new(), String::new())
    }
    pub(in super::super) fn cursor() -> Option<(i32, i32)> {
        None
    }
    pub(in super::super) fn foreground() -> isize {
        0
    }
    pub(in super::super) fn own_window(_: isize) -> bool {
        false
    }
    pub(in super::super) fn is_tool_window(_: isize) -> bool {
        false
    }
    pub(in super::super) fn class_name(_: isize) -> String {
        String::new()
    }
    pub(in super::super) fn activate(_: isize) {}
    pub(in super::super) fn send_paste() {}
    pub(in super::super) fn escape_down() -> bool {
        false
    }
    pub(in super::super) fn fullscreen_app_active() -> bool {
        false
    }
    pub(in super::super) fn game_running() -> bool {
        false
    }
    pub(in super::super) fn on_battery() -> bool {
        false
    }
}
