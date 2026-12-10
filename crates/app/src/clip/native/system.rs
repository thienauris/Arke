//! Screen changes, sleep and the lock screen, heard by a hidden window on its own thread.
//! ported from Tinycast EdgeDrop (owner's own project): `native.go` (`startHelper`).

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Event {
    /// Screens, resolution, scale or the taskbar changed.
    Screens,
    /// Going to sleep, or the session was locked.
    Away,
    /// Awake or unlocked again.
    Back,
}

/// What a window message means; `None` for the ones that say nothing here.
fn meaning(message: u32, wparam: usize) -> Option<Event> {
    match (message, wparam) {
        // WM_DISPLAYCHANGE, WM_SETTINGCHANGE (the work area)
        (0x007E | 0x001A, _) => Some(Event::Screens),
        // WM_POWERBROADCAST: PBT_APMSUSPEND; PBT_APMRESUMESUSPEND, PBT_APMRESUMEAUTOMATIC
        (0x0218, 4) => Some(Event::Away),
        (0x0218, 7 | 0x12) => Some(Event::Back),
        // WM_WTSSESSION_CHANGE: WTS_SESSION_LOCK, WTS_SESSION_UNLOCK
        (0x02B1, 7) => Some(Event::Away),
        (0x02B1, 8) => Some(Event::Back),
        _ => None,
    }
}

#[cfg(windows)]
pub(super) fn listen(events: flume::Sender<Event>) {
    use std::sync::OnceLock;

    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::RemoteDesktop::WTSRegisterSessionNotification;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, MSG, RegisterClassW,
        WINDOW_EX_STYLE, WINDOW_STYLE, WNDCLASSW,
    };
    use windows::core::w;

    static EVENTS: OnceLock<flume::Sender<Event>> = OnceLock::new();

    unsafe extern "system" fn procedure(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if let Some(event) = meaning(message, wparam.0)
            && let Some(tx) = EVENTS.get()
        {
            let _ = tx.try_send(event);
        }
        // SAFETY: default handling (it answers WM_POWERBROADCAST with TRUE).
        unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
    }

    if EVENTS.set(events).is_err() {
        return; // already listening
    }
    let started = std::thread::Builder::new()
        .name("clip-system".into())
        .spawn(|| {
            // SAFETY: the module handle of this exe.
            let Ok(module) = (unsafe { GetModuleHandleW(None) }) else {
                return;
            };
            let class = WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hInstance: module.into(),
                lpszClassName: w!("ArkeClipSystem"),
                ..Default::default()
            };
            // SAFETY: the class struct is whole and the procedure is a 'static fn.
            unsafe { RegisterClassW(&raw const class) };
            // A hidden top-level window, not a message-only one: broadcasts such as
            // WM_DISPLAYCHANGE reach only top-level windows.
            // SAFETY: a window of the class registered above, on this thread.
            let created = unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    w!("ArkeClipSystem"),
                    w!("Clip"),
                    WINDOW_STYLE(0),
                    0,
                    0,
                    0,
                    0,
                    None,
                    None,
                    Some(module.into()),
                    None,
                )
            };
            let Ok(hwnd) = created else {
                log::warn!("clip: cannot listen for screen and lock changes");
                return;
            };
            // SAFETY: our window; 0 = this session only.
            let _ = unsafe { WTSRegisterSessionNotification(hwnd, 0) };
            let mut message = MSG::default();
            // SAFETY: message is a valid out pointer; the loop ends with the process.
            while unsafe { GetMessageW(&raw mut message, None, 0, 0) }.0 > 0 {
                // SAFETY: a message GetMessageW filled in.
                unsafe { DispatchMessageW(&raw const message) };
            }
        });
    if let Err(err) = started {
        log::warn!("clip: cannot start the system thread: {err}");
    }
}

#[cfg(not(windows))]
pub(super) fn listen(_: flume::Sender<Event>) {
    let _ = meaning;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lock_and_sleep_mean_away() {
        assert_eq!(meaning(0x02B1, 7), Some(Event::Away));
        assert_eq!(meaning(0x02B1, 8), Some(Event::Back));
        assert_eq!(meaning(0x0218, 4), Some(Event::Away));
        assert_eq!(meaning(0x0218, 0x12), Some(Event::Back));
        assert_eq!(meaning(0x007E, 32), Some(Event::Screens));
        assert_eq!(meaning(0x0200, 0), None);
    }
}
