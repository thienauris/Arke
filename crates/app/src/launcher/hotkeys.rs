//! Several global keys on one thread (ported from Tinycast `main.go`: window and command keys act
//! without opening the palette). One `GetMessageW` loop owns every registration, so a dozen keys
//! cost one sleeping thread, not a dozen.

use crate::platform::hotkey::{Chord, HotkeyError};

/// Tinycast spells keys `Ctrl+Alt+Left`; the app stores `ctrl-alt-left`. `None` when it isn't one
/// key with a command modifier.
pub(crate) fn to_stored(spec: &str) -> Option<String> {
    let spec = spec.trim();
    if spec.is_empty() {
        return None;
    }
    let stored = spec
        .split('+')
        .map(|part| part.trim().to_lowercase())
        .map(|part| match part.as_str() {
            "control" => "ctrl".to_owned(),
            "esc" => "escape".to_owned(),
            "return" => "enter".to_owned(),
            "del" => "delete".to_owned(),
            "pgup" => "pageup".to_owned(),
            "pgdn" => "pagedown".to_owned(),
            _ => part,
        })
        .collect::<Vec<_>>()
        .join("-");
    Chord::parse(&stored)
        .filter(Chord::has_command_modifier)
        .map(|_| stored)
}

#[cfg(windows)]
pub(crate) use sys::{Registrations, register_all};

#[cfg(windows)]
mod sys {
    use std::thread::JoinHandle;

    use windows::Win32::Foundation::{ERROR_HOTKEY_ALREADY_REGISTERED, LPARAM, WPARAM};
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey,
        UnregisterHotKey,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetMessageW, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, WM_HOTKEY, WM_QUIT,
    };

    use super::{Chord, HotkeyError};
    use crate::platform::hotkey::virtual_key;

    /// The keys registered together; dropping gives them all back.
    pub(crate) struct Registrations {
        thread_id: u32,
        thread: Option<JoinHandle<()>>,
    }

    /// Registers every `(id, chord)`. Each press sends its id on `tx`. Returns the registrations
    /// and the ids that could not be registered (taken by another program...).
    pub(crate) fn register_all(
        keys: Vec<(u32, Chord)>,
        tx: flume::Sender<u32>,
    ) -> Result<(Registrations, Vec<(u32, HotkeyError)>), HotkeyError> {
        let (ready_tx, ready_rx) = flume::bounded::<(u32, Vec<(u32, HotkeyError)>)>(1);
        let thread = std::thread::Builder::new()
            .name("launcher-hotkeys".into())
            .spawn(move || run(&keys, &tx, &ready_tx))
            .map_err(|err| HotkeyError::Failed(err.to_string()))?;
        match ready_rx.recv() {
            Ok((thread_id, failed)) => Ok((
                Registrations {
                    thread_id,
                    thread: Some(thread),
                },
                failed,
            )),
            Err(_) => Err(HotkeyError::Failed("the hotkey thread ended".into())),
        }
    }

    fn modifiers(chord: &Chord) -> HOT_KEY_MODIFIERS {
        let mut bits = MOD_NOREPEAT.0;
        for (on, flag) in [
            (chord.ctrl, MOD_CONTROL),
            (chord.alt, MOD_ALT),
            (chord.shift, MOD_SHIFT),
            (chord.win, MOD_WIN),
        ] {
            if on {
                bits |= flag.0;
            }
        }
        HOT_KEY_MODIFIERS(bits)
    }

    fn run(
        keys: &[(u32, Chord)],
        tx: &flume::Sender<u32>,
        ready: &flume::Sender<(u32, Vec<(u32, HotkeyError)>)>,
    ) {
        let mut msg = MSG::default();
        // Makes this thread's message queue, so a quit posted right after `ready` isn't lost.
        // SAFETY: msg is a valid out pointer; PM_NOREMOVE leaves the queue as it is.
        let _ = unsafe { PeekMessageW(&raw mut msg, None, 0, 0, PM_NOREMOVE) };
        let mut failed = Vec::new();
        let mut done = Vec::new();
        for (id, chord) in keys {
            let Some(vk) = virtual_key(&chord.key) else {
                failed.push((*id, HotkeyError::Unsupported));
                continue;
            };
            // SAFETY: no window: the key is posted to this thread's queue, which it reads below.
            let result =
                unsafe { RegisterHotKey(None, i32::try_from(*id).unwrap_or(0), modifiers(chord), vk) };
            match result {
                Ok(()) => done.push(*id),
                Err(err) => {
                    let taken = err.code() == ERROR_HOTKEY_ALREADY_REGISTERED.to_hresult();
                    failed.push((
                        *id,
                        if taken {
                            HotkeyError::Taken
                        } else {
                            HotkeyError::Failed(err.to_string())
                        },
                    ));
                }
            }
        }
        // SAFETY: no arguments.
        let thread_id = unsafe { GetCurrentThreadId() };
        let _ = ready.send((thread_id, failed));
        // GetMessageW is positive for every message but WM_QUIT (0) and an error (-1).
        // SAFETY: msg is a valid out pointer for this thread's own queue.
        while unsafe { GetMessageW(&raw mut msg, None, 0, 0) }.0 > 0 {
            if msg.message == WM_HOTKEY {
                let _ = tx.try_send(u32::try_from(msg.wParam.0).unwrap_or(0));
            }
        }
        for id in done {
            // SAFETY: a key this thread registered above.
            if let Err(err) = unsafe { UnregisterHotKey(None, i32::try_from(id).unwrap_or(0)) } {
                log::debug!("launcher hotkey: could not unregister: {err}");
            }
        }
    }

    impl Drop for Registrations {
        fn drop(&mut self) {
            // SAFETY: plain call; a thread that already ended just makes it fail.
            let posted =
                unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) };
            if let Err(err) = posted {
                log::warn!("launcher hotkey: could not stop its thread: {err}");
                return;
            }
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_tinycast_spelling() {
        assert_eq!(to_stored("Ctrl+Alt+Left").as_deref(), Some("ctrl-alt-left"));
        assert_eq!(to_stored("Ctrl+Alt+Win+Right").as_deref(), Some("ctrl-alt-win-right"));
        assert_eq!(to_stored("Ctrl+Alt+Enter").as_deref(), Some("ctrl-alt-enter"));
    }

    #[test]
    fn refuses_what_cannot_be_a_global_key() {
        assert_eq!(to_stored(""), None);
        assert_eq!(to_stored("Shift+A"), None);
        assert_eq!(to_stored("Ctrl+Nonsense"), None);
    }
}
