//! Presses keys as a person at a keyboard does: `SendInput` with the virtual key and its scan
//! code, key down and key up apart, on a fixed beat. The events carry no `dwExtraInfo`, so the
//! IME's hook sees them as it sees a keyboard (with `LLKHF_INJECTED` set, which it must not
//! filter on).

use std::time::{Duration, Instant};

use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBD_EVENT_FLAGS, KEYBDINPUT,
    KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, MAPVK_VK_TO_VSC, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP,
    MOUSEINPUT, MapVirtualKeyW, SendInput, VIRTUAL_KEY, VkKeyScanW,
};

pub(crate) const VK_BACK: u16 = 0x08;
pub(crate) const VK_RETURN: u16 = 0x0D;
pub(crate) const VK_SHIFT: u16 = 0x10;
pub(crate) const VK_CONTROL: u16 = 0x11;
pub(crate) const VK_MENU: u16 = 0x12;
pub(crate) const VK_CAPITAL: u16 = 0x14;
pub(crate) const VK_ESCAPE: u16 = 0x1B;
pub(crate) const VK_SPACE: u16 = 0x20;
pub(crate) const VK_DELETE: u16 = 0x2E;
pub(crate) const VK_F8: u16 = 0x77;

/// How fast and how cleanly the keys are pressed.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Cadence {
    pub(crate) name: &'static str,
    /// From one key down to the next.
    pub(crate) key_ms: u64,
    /// How long a key stays down.
    pub(crate) hold_ms: u64,
    /// The next key goes down before the previous one comes up, as fast typists do.
    pub(crate) rollover: bool,
}

pub(crate) const HUMAN: Cadence = Cadence { name: "120ms", key_ms: 120, hold_ms: 40, rollover: false };
pub(crate) const BURST: Cadence = Cadence { name: "15ms", key_ms: 15, hold_ms: 5, rollover: false };
pub(crate) const ROLL: Cadence = Cadence { name: "15ms-rollover", key_ms: 15, hold_ms: 20, rollover: true };

/// One press: a key with or without Shift.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Stroke {
    pub(crate) vk: u16,
    pub(crate) shift: bool,
}

/// The strokes for a corpus key string (see `corpus.rs` for the notation). Characters the
/// keyboard layout cannot type are returned in the error.
pub(crate) fn strokes(keys: &str) -> Result<Vec<Stroke>, String> {
    let mut out = Vec::new();
    let mut rest = keys;
    while let Some(ch) = rest.chars().next() {
        if ch == '{'
            && let Some(end) = rest.find('}')
        {
            let vk = match &rest[1..end] {
                "bs" => VK_BACK,
                "esc" => VK_ESCAPE,
                "caps" => VK_CAPITAL,
                other => return Err(format!("unknown key {{{other}}}")),
            };
            out.push(Stroke { vk, shift: false });
            rest = &rest[end + 1..];
            continue;
        }
        rest = &rest[ch.len_utf8()..];
        out.push(stroke_for(ch).ok_or_else(|| format!("no key types {ch:?}"))?);
    }
    Ok(out)
}

pub(crate) fn stroke_for(ch: char) -> Option<Stroke> {
    if ch == ' ' {
        return Some(Stroke { vk: VK_SPACE, shift: false });
    }
    let unit = u16::try_from(u32::from(ch)).ok()?;
    // SAFETY: only looks the character up in the thread's keyboard layout.
    let found = unsafe { VkKeyScanW(unit) };
    if found == -1 {
        return None;
    }
    let [vk, state] = found.to_le_bytes();
    // Shift only: a character behind Ctrl or AltGr is not on a US keyboard.
    (state & !1 == 0).then_some(Stroke { vk: u16::from(vk), shift: state & 1 == 1 })
}

fn key_event(vk: u16, up: bool) -> INPUT {
    // SAFETY: a table lookup.
    let scan = unsafe { MapVirtualKeyW(u32::from(vk), MAPVK_VK_TO_VSC) };
    let mut flags = 0;
    if up {
        flags |= KEYEVENTF_KEYUP.0;
    }
    if vk == VK_DELETE {
        flags |= KEYEVENTF_EXTENDEDKEY.0;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                wScan: u16::try_from(scan).unwrap_or(0),
                dwFlags: KEYBD_EVENT_FLAGS(flags),
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn send(events: &[INPUT]) {
    // SAFETY: complete inputs and their size.
    unsafe { SendInput(events, size_of::<INPUT>() as i32) };
}

pub(crate) fn down(vk: u16) {
    send(&[key_event(vk, false)]);
}

pub(crate) fn up(vk: u16) {
    send(&[key_event(vk, true)]);
}

/// A key pressed and let go, slowly: for the harness's own needs (clearing a field), not graded.
pub(crate) fn tap(vk: u16) {
    down(vk);
    std::thread::sleep(Duration::from_millis(20));
    up(vk);
    std::thread::sleep(Duration::from_millis(30));
}

/// Ctrl with a key, slowly.
pub(crate) fn ctrl(vk: u16) {
    down(VK_CONTROL);
    std::thread::sleep(Duration::from_millis(20));
    tap(vk);
    up(VK_CONTROL);
    std::thread::sleep(Duration::from_millis(30));
}

/// A left click where the pointer is.
pub(crate) fn click() {
    let event = |flags| INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT { dx: 0, dy: 0, mouseData: 0, dwFlags: flags, time: 0, dwExtraInfo: 0 },
        },
    };
    send(&[event(MOUSEEVENTF_LEFTDOWN)]);
    std::thread::sleep(Duration::from_millis(30));
    send(&[event(MOUSEEVENTF_LEFTUP)]);
    std::thread::sleep(Duration::from_millis(80));
}

pub(crate) fn caps_lock_on() -> bool {
    // SAFETY: reads this thread's view of a toggle key.
    unsafe { GetKeyState(i32::from(VK_CAPITAL)) & 1 == 1 }
}

/// Caps Lock off and the modifiers up, whatever a broken run left behind.
pub(crate) fn calm() {
    for vk in [VK_SHIFT, VK_CONTROL, VK_MENU] {
        up(vk);
    }
    std::thread::sleep(Duration::from_millis(30));
    if caps_lock_on() {
        tap(VK_CAPITAL);
    }
}

fn wait_until(when: Instant) {
    let now = Instant::now();
    if when > now {
        let left = when - now;
        if left > Duration::from_millis(2) {
            std::thread::sleep(left.checked_sub(Duration::from_millis(1)).unwrap_or_default());
        }
        while Instant::now() < when {
            std::hint::spin_loop();
        }
    }
}

/// Types the strokes on `cadence`'s beat. Returns the time from the first key down to the last
/// key up.
pub(crate) fn type_strokes(strokes: &[Stroke], cadence: Cadence) -> Duration {
    let start = Instant::now();
    let beat = Duration::from_millis(cadence.key_ms);
    let hold = Duration::from_millis(cadence.hold_ms);
    let mut shift = false;
    // The key still down (rollover only).
    let mut held: Option<u16> = None;
    for (i, stroke) in strokes.iter().enumerate() {
        let at = start + beat * u32::try_from(i).unwrap_or(u32::MAX);
        wait_until(at);
        // A hand cannot press the key it still holds, and lets go before moving Shift.
        if let Some(prev) = held
            && (prev == stroke.vk || shift != stroke.shift)
        {
            up(prev);
            held = None;
        }
        if shift != stroke.shift {
            if stroke.shift { down(VK_SHIFT) } else { up(VK_SHIFT) }
            shift = stroke.shift;
        }
        down(stroke.vk);
        if cadence.rollover {
            if let Some(prev) = held.take() {
                wait_until(at + beat / 3);
                up(prev);
            }
            held = Some(stroke.vk);
        } else {
            wait_until(at + hold);
            up(stroke.vk);
        }
    }
    if let Some(prev) = held {
        wait_until(Instant::now() + hold);
        up(prev);
    }
    if shift {
        up(VK_SHIFT);
    }
    start.elapsed()
}
