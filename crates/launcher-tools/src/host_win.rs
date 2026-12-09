//! Ported from Tinycast (owner's own project): native.go `pasteInto`, `openTarget`, `setClipboard`.
//! Runs an [`Action`] on Windows, and fetches the rates over WinHTTP.

use std::ffi::c_void;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::time::Duration;

use windows::Win32::Foundation::HWND;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput,
    VIRTUAL_KEY,
};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, SetForegroundWindow};

use crate::item::Action;
use crate::snippets::LocalTime;

const VK_CONTROL: u16 = 0x11;
const VK_V: u16 = 0x56;

fn key(vk: u16, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS::default() },
                ..Default::default()
            },
        },
    }
}

/// Types Ctrl+V into whatever has the focus.
fn send_ctrl_v() {
    let keys = [key(VK_CONTROL, false), key(VK_V, false), key(VK_V, true), key(VK_CONTROL, true)];
    #[expect(clippy::cast_possible_wrap, reason = "size_of::<INPUT>() is a few dozen bytes")]
    let size = std::mem::size_of::<INPUT>() as i32;
    // SAFETY: four fully initialised keyboard inputs.
    let _ = unsafe { SendInput(&keys, size) };
}

/// Puts the text on the clipboard.
pub fn set_clipboard(text: &str) {
    if let Err(err) = arke_platform::windows::fileops::set_clipboard_text(text) {
        log::warn!("launcher: clipboard: {err}");
    }
}

/// Opens a file, folder, URL or `shell:` target as Explorer would.
pub fn open_target(target: &str) {
    if let Err(err) = Command::new("explorer.exe").arg(target).spawn() {
        log::warn!("launcher: cannot open {target}: {err}");
    }
}

/// The local wall clock, for snippet placeholders.
pub fn local_time() -> LocalTime {
    // SAFETY: no arguments; returns the current local time by value.
    let t = unsafe { GetLocalTime() };
    LocalTime {
        year: i32::from(t.wYear),
        month: u32::from(t.wMonth),
        day: u32::from(t.wDay),
        hour: u32::from(t.wHour),
        minute: u32::from(t.wMinute),
    }
}

/// GETs a URL's body as text over WinHTTP; hand this to `Rates::new`.
pub fn http_get(url: &str) -> Option<String> {
    arke_platform::windows::http::get_text("Arke", url, &[]).ok()
}

/// Runs the actions of launcher rows. Remembers the window that had the focus before the palette
/// opened, so a paste lands there.
#[derive(Clone, Default)]
pub struct WinHost {
    previous: Arc<AtomicIsize>,
}

impl WinHost {
    /// A host with no previous window yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Call right before the palette takes the focus.
    pub fn remember_foreground(&self) {
        // SAFETY: no arguments; returns the current foreground window or null.
        let hwnd = unsafe { GetForegroundWindow() };
        self.previous.store(hwnd.0 as isize, Ordering::SeqCst);
    }

    /// Sets the window a paste goes to.
    pub fn set_previous_window(&self, hwnd: isize) {
        self.previous.store(hwnd, Ordering::SeqCst);
    }

    /// Runs one action. Paste hands the focus back to the old window first, then types Ctrl+V; the
    /// palette is expected to hide itself right away.
    pub fn execute(&self, action: &Action) {
        match action {
            Action::None => {}
            Action::Copy(text) => set_clipboard(text),
            Action::Open(target) => open_target(target),
            Action::Paste(text) => {
                set_clipboard(text);
                let target = self.previous.load(Ordering::SeqCst);
                std::thread::spawn(move || {
                    if target != 0 {
                        // SAFETY: a window handle remembered earlier; a stale one just fails.
                        let _ = unsafe { SetForegroundWindow(HWND(target as *mut c_void)) };
                    }
                    std::thread::sleep(Duration::from_millis(80)); // until the target really has the focus
                    send_ctrl_v();
                });
            }
        }
    }
}
