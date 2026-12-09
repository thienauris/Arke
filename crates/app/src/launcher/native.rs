//! The few Win32 calls the quick actions need: the window that was in front before the palette,
//! sending Ctrl+C / Ctrl+V into it, the clipboard's change counter.
//!
//! Ported from Tinycast (owner's own project): `native.go`.

use std::ffi::c_void;

use windows::Win32::Foundation::HWND;
use windows::Win32::System::DataExchange::GetClipboardSequenceNumber;
use windows::Win32::UI::Input::KeyboardAndMouse::{KEYEVENTF_KEYUP, VK_CONTROL, keybd_event};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetForegroundWindow, SetForegroundWindow,
};

fn hwnd(h: usize) -> HWND {
    HWND(h as *mut c_void)
}

/// The window in front now (0 when none).
pub(super) fn foreground() -> usize {
    // SAFETY: no arguments; returns a handle or null.
    unsafe { GetForegroundWindow() }.0 as usize
}

/// Gives the focus to `h`.
pub(super) fn focus(h: usize) {
    if h != 0 {
        // SAFETY: a stale handle just makes the call fail.
        let _ = unsafe { SetForegroundWindow(hwnd(h)) };
    }
}

/// conhost (old cmd/PowerShell), Windows Terminal, mintty (Git Bash): Ctrl+C there INTERRUPTS the
/// running command instead of copying.
pub(super) fn is_terminal(h: usize) -> bool {
    if h == 0 {
        return false;
    }
    let mut buf = [0u16; 64];
    // SAFETY: the buffer is valid for its length.
    let n = unsafe { GetClassNameW(hwnd(h), &mut buf) };
    let name = String::from_utf16_lossy(&buf[..usize::try_from(n).unwrap_or(0)]);
    matches!(
        name.as_str(),
        "ConsoleWindowClass" | "CASCADIA_HOSTING_WINDOW_CLASS" | "mintty" | "VirtualConsoleClass"
    )
}

/// Types Ctrl+`key` into whatever has the focus.
pub(super) fn send_ctrl(key: u8) {
    let ctrl = VK_CONTROL.0 as u8;
    // SAFETY: plain keyboard events.
    unsafe {
        keybd_event(ctrl, 0, Default::default(), 0);
        keybd_event(key, 0, Default::default(), 0);
        keybd_event(key, 0, KEYEVENTF_KEYUP, 0);
        keybd_event(ctrl, 0, KEYEVENTF_KEYUP, 0);
    }
}

/// Grows whenever the clipboard changes: tells whether Ctrl+C copied anything without reading it.
pub(super) fn clipboard_sequence() -> u32 {
    // SAFETY: no arguments.
    unsafe { GetClipboardSequenceNumber() }
}

/// Gives the focus back to `target`, then types Ctrl+V into it. Sleeps: background thread.
pub(super) fn paste_into(target: usize) {
    focus(target);
    // Until the target really has the focus.
    std::thread::sleep(std::time::Duration::from_millis(80));
    send_ctrl(b'V');
}
