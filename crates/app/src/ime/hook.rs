//! The system-wide keyboard hook of Typing: every key press is turned into what the engine
//! session wants to hear ([`KeyIn`]) and handed to a [`Typist`]; when the typist replaced the
//! word itself the key is swallowed, otherwise it goes on to the app untouched.
//! vnkey and OpenKey (GPL-3.0) were read for the Windows side: the modifiers are asked with
//! GetAsyncKeyState, Caps Lock with GetKeyState.
//!
//! The hook runs on its own thread with a message loop, and everything it keeps is touched only
//! there. The typist is called inside the hook procedure and only queues its replacement: a
//! sender thread makes the `SendInput` calls (see `send::queue`), so a hook call is the engine
//! and little else.
//! Events carrying [`send::TAG`] are Typing's own and pass straight through; keys injected by
//! anything else (remote desktops, remappers, the self-test) are typed keys like any other.
//! While some of Typing's own events are still on their way, a key the user types is ahead of
//! them in the input stream: it is swallowed and sent again behind them ([`send::in_flight`]),
//! and the modifiers are followed from the events ([`ModTrack`]), as the keyboard's state lags.
//!
//! While a game or another full-screen app is in front the hooks are removed outright (watched
//! every 500 ms, see `apps::hook_off`), so its keys never pass through this process.
//!
//! [`ImeService`](super::ImeService) calls [`start`], [`stop`], [`set_opts`] and
//! [`mode_changed`]; none needs a GPUI `App` or reads the settings file.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use parking_lot::Mutex;

use super::ImeOpts;
use super::apps::{self, Foreground};
use super::engine::{KeyIn, Session};
use super::send::{self, AppProfile};
use super::settings::Shortcut;

/// A modifier tap longer than this is not the switch.
pub(crate) const TAP_MS: u32 = 1000;

/// After a click, Tab or Enter in a browser, the page's focus is asked about this much later.
const WEB_SETTLE_MS: u32 = 120;
/// While typing in a browser the answer is asked again when it is older than this.
const WEB_FRESH_MS: u32 = 1000;

/// A hook procedure slower than this is logged: Windows drops hooks that are slow.
pub(crate) const SLOW_MS: u32 = 20;
/// Input this much newer than the last event the hooks saw means Windows dropped them.
pub(crate) const DEAD_MS: u32 = 2000;

/// The hooks no longer hear the input: `last_input` (GetLastInputInfo) is more than
/// [`DEAD_MS`] after `last_seen`, the last event a hook procedure got. Both are tick counts
/// that wrap; input older than the last event is no sign of anything.
pub(crate) fn hooks_look_dead(last_input: u32, last_seen: u32) -> bool {
    let ahead = last_input.wrapping_sub(last_seen);
    ahead > DEAD_MS && ahead < u32::MAX / 2
}

/// What the watch counted, for the self-test and the log.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Health {
    /// Times the hooks were installed again because they had gone deaf.
    pub reinstalls: u32,
    /// Keyboard hook calls that took longer than [`SLOW_MS`].
    pub slow_calls: u32,
    /// The slowest keyboard hook call, in microseconds.
    pub slowest_us: u32,
    /// Times the shortcut switched Vietnamese/English.
    pub switches: u32,
}

static REINSTALLS: AtomicU32 = AtomicU32::new(0);
static SWITCHES: AtomicU32 = AtomicU32::new(0);
static SLOW_CALLS: AtomicU32 = AtomicU32::new(0);
static SLOWEST_US: AtomicU32 = AtomicU32::new(0);
/// Tick count of the last event a hook procedure got.
static LAST_SEEN: AtomicU32 = AtomicU32::new(0);

pub(crate) fn health() -> Health {
    Health {
        reinstalls: REINSTALLS.load(Ordering::Relaxed),
        slow_calls: SLOW_CALLS.load(Ordering::Relaxed),
        slowest_us: SLOWEST_US.load(Ordering::Relaxed),
        switches: SWITCHES.load(Ordering::Relaxed),
    }
}

/// Hook call times, for the stress test: 10 µs buckets up to 1 ms, then 1 ms buckets up to
/// 30 ms, then one for everything slower.
const FINE: usize = 100;
const COARSE: usize = 30;
static TIMES: [AtomicU32; FINE + COARSE + 1] = [const { AtomicU32::new(0) }; FINE + COARSE + 1];
/// Real (not Typing's own) key events the keyboard hook got, and how many were sent again
/// behind a replacement still on its way (see `send::in_flight`).
static REAL_EVENTS: AtomicU32 = AtomicU32::new(0);
static RESENT: AtomicU32 = AtomicU32::new(0);
/// The longest an event waited between happening and reaching the hook, in ms.
static WORST_QUEUE_MS: AtomicU32 = AtomicU32::new(0);

/// The last key events the keyboard hook got and what it did with them, for the stress test's
/// report of a wrong batch: one word each, (tick ms << 32) | (what << 24) | (down << 16) |
/// (vk << 8)... see [`trace`].
const TRACE_LEN: usize = 8192;
static TRACE: [std::sync::atomic::AtomicU64; TRACE_LEN] = [const { std::sync::atomic::AtomicU64::new(0) }; TRACE_LEN];
static TRACE_AT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// What the hook did with an event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Did {
    /// The user's key, let through.
    Passed = 1,
    /// The user's key, swallowed (the typist replaced the word, or the switch).
    Ate = 2,
    /// The user's key, swallowed and sent again behind Typing's own.
    Resent = 3,
    /// One of Typing's own events coming by (its number's low 16 bits in place of the scan).
    Ours = 4,
}

fn note(did: Did, vk: u32, down: bool, tick: u32, low: u32) {
    let word = u64::from(tick) << 32 | (did as u64) << 24 | u64::from(down) << 16 | u64::from(vk & 0xFF) << 8 | u64::from(low & 0xFF);
    let at = TRACE_AT.fetch_add(1, Ordering::Relaxed) % TRACE_LEN;
    TRACE[at].store(word, Ordering::Relaxed);
}

/// The events noted since [`reset_trace`] (the last [`TRACE_LEN`] of them), oldest first, as
/// "tick what down vk low".
pub(crate) fn trace() -> Vec<String> {
    let end = TRACE_AT.load(Ordering::Relaxed);
    let start = end.saturating_sub(TRACE_LEN);
    (start..end)
        .map(|i| {
            let w = TRACE[i % TRACE_LEN].load(Ordering::Relaxed);
            let what = match (w >> 24) & 0xFF {
                1 => "pass",
                2 => "ate",
                3 => "resent",
                4 => "ours",
                _ => "?",
            };
            format!("{} {what} {} vk={:#04x} n={}", w >> 32, if (w >> 16) & 1 == 1 { "down" } else { "up" }, (w >> 8) & 0xFF, w & 0xFF)
        })
        .collect()
}

pub(crate) fn reset_trace() {
    TRACE_AT.store(0, Ordering::Relaxed);
}

fn bucket_of(micros: u32) -> usize {
    let us = micros as usize;
    if us < FINE * 10 { us / 10 } else { (FINE + us / 1000 - 1).min(FINE + COARSE) }
}

/// The upper end of a bucket, in µs.
fn bucket_top(i: usize) -> u32 {
    if i < FINE { (i as u32 + 1) * 10 } else if i < FINE + COARSE { (i - FINE + 2) as u32 * 1000 } else { u32::MAX }
}

/// What the keyboard hook measured since [`reset_timing`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Timing {
    pub calls: u32,
    /// Hook call time at the 50th and 99th percentile (bucket tops) and the slowest, in µs.
    pub p50_us: u32,
    pub p99_us: u32,
    pub max_us: u32,
    pub real_events: u32,
    pub resent: u32,
    pub worst_queue_ms: u32,
}

pub(crate) fn timing() -> Timing {
    let counts: Vec<u32> = TIMES.iter().map(|c| c.load(Ordering::Relaxed)).collect();
    let calls: u32 = counts.iter().sum();
    let at = |q: f64| {
        let need = ((f64::from(calls) * q).ceil() as u32).max(1);
        let mut seen = 0;
        for (i, n) in counts.iter().enumerate() {
            seen += n;
            if seen >= need {
                return bucket_top(i);
            }
        }
        0
    };
    Timing {
        calls,
        p50_us: if calls == 0 { 0 } else { at(0.5) },
        p99_us: if calls == 0 { 0 } else { at(0.99) },
        max_us: SLOWEST_US.load(Ordering::Relaxed),
        real_events: REAL_EVENTS.load(Ordering::Relaxed),
        resent: RESENT.load(Ordering::Relaxed),
        worst_queue_ms: WORST_QUEUE_MS.load(Ordering::Relaxed),
    }
}

pub(crate) fn reset_timing() {
    for c in &TIMES {
        c.store(0, Ordering::Relaxed);
    }
    for c in [&SLOWEST_US, &REAL_EVENTS, &RESENT, &WORST_QUEUE_MS] {
        c.store(0, Ordering::Relaxed);
    }
}

/// Books one keyboard hook call; `true` when it was slow enough to say so.
fn book_call(micros: u32) -> bool {
    TIMES[bucket_of(micros)].fetch_add(1, Ordering::Relaxed);
    SLOWEST_US.fetch_max(micros, Ordering::Relaxed);
    let slow = micros > SLOW_MS * 1000;
    if slow {
        SLOW_CALLS.fetch_add(1, Ordering::Relaxed);
    }
    slow
}

/// What a key press means for the word being typed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mapped {
    /// Goes to the session: a character, an editing key, `Break` for Tab and the numeric
    /// keypad, `Other` for arrows, Home/End, Delete and function keys.
    Key(KeyIn),
    /// Pressed with Ctrl, Alt or Win (AltGr too): the word is dropped, the key passes.
    Shortcut,
    /// Changes nothing: the modifiers themselves, lock keys, volume and media keys.
    Ignore,
}

/// The modifiers held when a key goes down.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Mods {
    pub shift: bool,
    pub caps: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub win: bool,
}

/// The key as the hook got it, for sending it again after a replacement.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Raw {
    pub vk: u32,
    pub scan: u32,
    /// `LLKHF_EXTENDED`.
    pub extended: bool,
}

/// The receiver of the keys. All of it runs on the hook thread, inside the hook procedure.
pub(crate) trait Typist: Send + 'static {
    /// A key was pressed. `true` when the typist put the result into the app itself, so the key
    /// must not reach it; `false` to let the key through as typed.
    fn key(&mut self, key: KeyIn, raw: Raw) -> bool;
    /// The word is over and nothing is known about what is before the caret: a click, another
    /// window or control, a shortcut, a switch of language.
    fn reset(&mut self);
    /// Another app came to the front (also the first one). `reset` was already called.
    fn app_changed(&mut self, _app: &Foreground) {}
    /// New settings. The word is dropped.
    fn set_opts(&mut self, _opts: &ImeOpts) {}
}

/// The real typist: the engine session, and the sender for the app in front.
struct EngineTypist {
    session: Session,
    profile: AppProfile,
}

impl Typist for EngineTypist {
    fn key(&mut self, key: KeyIn, raw: Raw) -> bool {
        if send::take_lost() {
            // A replacement did not go in: the app's word is not the session's.
            self.session.reset();
        }
        let out = self.session.key(key);
        if out.is_plain() {
            // Nothing to send: the key passes, or (a key the engine took in without a visible
            // change) is dropped.
            return !out.passthrough;
        }
        // The key itself follows a restored English word or an expanded shortcut, in the same
        // batch, so that no later key can land in between.
        let again =
            out.passthrough.then_some(send::Again { vk: raw.vk as u16, scan: raw.scan as u16, extended: raw.extended });
        if send::replace_then(out.backspaces, &out.insert, &self.profile, again) {
            return true;
        }
        // Nothing could be injected (an elevated window): the key passes as typed and the word
        // is no longer what the session thinks.
        self.session.reset();
        false
    }

    fn reset(&mut self) {
        self.session.reset();
    }

    fn app_changed(&mut self, app: &Foreground) {
        self.profile = app.profile;
    }

    fn set_opts(&mut self, opts: &ImeOpts) {
        self.session.set_options(opts.engine_options());
    }
}

// ---- virtual keys (the ones that matter here) ----

const VK_BACK: u32 = 0x08;
const VK_TAB: u32 = 0x09;
const VK_RETURN: u32 = 0x0D;
const VK_SHIFT: u32 = 0x10;
const VK_CONTROL: u32 = 0x11;
const VK_MENU: u32 = 0x12;
const VK_PAUSE: u32 = 0x13;
const VK_CAPITAL: u32 = 0x14;
const VK_ESCAPE: u32 = 0x1B;
const VK_SPACE: u32 = 0x20;
const VK_SNAPSHOT: u32 = 0x2C;
const VK_LWIN: u32 = 0x5B;
const VK_RWIN: u32 = 0x5C;
const VK_NUMLOCK: u32 = 0x90;
const VK_SCROLL: u32 = 0x91;
const VK_LSHIFT: u32 = 0xA0;
/// Unassigned; injected as the key that makes a lone Alt or Win do nothing.
const VK_MASK: u32 = 0xE8;
const VK_RSHIFT: u32 = 0xA1;
const VK_LCONTROL: u32 = 0xA2;
const VK_RCONTROL: u32 = 0xA3;
const VK_LMENU: u32 = 0xA4;
const VK_RMENU: u32 = 0xA5;

/// Shift, Ctrl, Alt, Win: on their own they neither type nor end a word.
pub(crate) fn is_modifier(vk: u32) -> bool {
    matches!(vk, VK_SHIFT | VK_CONTROL | VK_MENU | VK_LWIN | VK_RWIN | VK_LSHIFT..=VK_RMENU)
}

/// The punctuation keys of the US layout: (virtual key, plain, with Shift).
const OEM: [(u32, char, char); 11] = [
    (0xBA, ';', ':'),
    (0xBB, '=', '+'),
    (0xBC, ',', '<'),
    (0xBD, '-', '_'),
    (0xBE, '.', '>'),
    (0xBF, '/', '?'),
    (0xC0, '`', '~'),
    (0xDB, '[', '{'),
    (0xDC, '\\', '|'),
    (0xDD, ']', '}'),
    (0xDE, '\'', '"'),
];

const SHIFTED_DIGITS: [char; 10] = [')', '!', '@', '#', '$', '%', '^', '&', '*', '('];

/// A key going down, as the session should hear it. The US layout is assumed for digits and
/// punctuation; letters follow the virtual key, which is the letter on every Latin layout.
pub(crate) fn map_vk(vk: u32, m: Mods) -> Mapped {
    if is_modifier(vk) {
        return Mapped::Ignore;
    }
    match vk {
        // Lock keys, Pause, Print Screen, browser/volume/media/launch keys, F13-F24, and the
        // "no key" codes some drivers send.
        VK_CAPITAL | VK_NUMLOCK | VK_SCROLL | VK_PAUSE | VK_SNAPSHOT | 0 | 0xFF | VK_MASK | 0xA6..=0xB7 | 0x7C..=0x87 => {
            return Mapped::Ignore;
        }
        _ => {}
    }
    // A shortcut, or AltGr (Ctrl+Alt): not typing.
    if m.ctrl || m.alt || m.win {
        return Mapped::Shortcut;
    }
    Mapped::Key(match vk {
        0x41..=0x5A => {
            let lower = (vk as u8 + 32) as char;
            KeyIn::Char(if m.shift != m.caps { lower.to_ascii_uppercase() } else { lower })
        }
        0x30..=0x39 => {
            let n = (vk - 0x30) as usize;
            KeyIn::Char(if m.shift { SHIFTED_DIGITS[n] } else { (b'0' + n as u8) as char })
        }
        VK_SPACE => KeyIn::Space,
        VK_RETURN => KeyIn::Enter,
        VK_BACK => KeyIn::Backspace,
        VK_ESCAPE => KeyIn::Escape,
        // Tab and the numeric keypad type something that is not part of a word.
        VK_TAB | 0x60..=0x6F => KeyIn::Break,
        _ => match OEM.iter().find(|(code, _, _)| *code == vk) {
            Some(&(_, plain, shifted)) => KeyIn::Char(if m.shift { shifted } else { plain }),
            // Arrows, Home/End, Page Up/Down, Insert/Delete, F1-F12, the menu key, another
            // IME's keys (VK_PROCESSKEY), someone else's Unicode packets.
            None => KeyIn::Other,
        },
    })
}

// ---- the switch: a tap of modifier keys ----

const L_SHIFT: u8 = 1;
const R_SHIFT: u8 = 2;
const L_CTRL: u8 = 4;
const R_CTRL: u8 = 8;
const L_ALT: u8 = 16;
const R_ALT: u8 = 32;
const L_WIN: u8 = 64;
const R_WIN: u8 = 128;

fn mod_bit(vk: u32) -> u8 {
    match vk {
        VK_LSHIFT | VK_SHIFT => L_SHIFT,
        VK_RSHIFT => R_SHIFT,
        VK_LCONTROL | VK_CONTROL => L_CTRL,
        VK_RCONTROL => R_CTRL,
        VK_LMENU | VK_MENU => L_ALT,
        VK_RMENU => R_ALT,
        VK_LWIN => L_WIN,
        VK_RWIN => R_WIN,
        _ => 0,
    }
}

/// The modifiers of a shortcut without a key, each as "its left or its right key"; empty for a
/// shortcut with a key, or none at all.
fn tap_groups(s: &Shortcut) -> Vec<u8> {
    if s.vk != 0 {
        return Vec::new();
    }
    [(s.ctrl, L_CTRL | R_CTRL), (s.shift, L_SHIFT | R_SHIFT), (s.alt, L_ALT | R_ALT), (s.win, L_WIN | R_WIN)]
        .into_iter()
        .filter_map(|(on, keys)| on.then_some(keys))
        .collect()
}

/// The keys to ask about for each bit of [`mod_bit`], lowest bit first: the key of that side,
/// and the plain code an injected key may have been sent as.
const MOD_KEYS: [(u32, u32); 8] = [
    (VK_LSHIFT, VK_SHIFT),
    (VK_RSHIFT, VK_SHIFT),
    (VK_LCONTROL, VK_CONTROL),
    (VK_RCONTROL, VK_CONTROL),
    (VK_LMENU, VK_MENU),
    (VK_RMENU, VK_MENU),
    (VK_LWIN, VK_LWIN),
    (VK_RWIN, VK_RWIN),
];

/// The modifiers and Caps Lock as the input stream has them at the event the hook is looking at.
///
/// The keyboard's own state (GetAsyncKeyState) is the state after the last event Windows has
/// finished with. While Typing's events are on their way the hook swallows the user's keys and
/// sends them again behind them (`send::in_flight`), so a Shift pressed meanwhile is not yet in
/// the keyboard's state when the next letter reaches the hook: a capital came out small, and a
/// batch built for "no Shift held" pressed and released a Shift the user was holding. So the hook
/// follows the keys itself from the events it sees, and takes the keyboard's word for them
/// whenever nothing of Typing's is on its way (which also forgets releases it never saw).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct ModTrack {
    /// [`mod_bit`]s of the modifiers down.
    held: u8,
    caps: bool,
    /// Caps Lock is down (its auto-repeat toggles nothing).
    caps_down: bool,
    /// Backspace is down (see `send::release_held_back`).
    back: bool,
}

impl ModTrack {
    /// The keyboard's state, when it can be trusted: `down` for each of [`MOD_KEYS`]' side keys,
    /// and Caps Lock's toggle.
    pub fn sync(&mut self, down: impl Fn(u32) -> bool, caps: bool) {
        self.held = 0;
        for (i, (side, _)) in MOD_KEYS.iter().enumerate() {
            if down(*side) {
                self.held |= 1 << i;
            }
        }
        self.back = down(VK_BACK);
        self.caps = caps;
    }

    /// A key event of the user's.
    pub fn feed(&mut self, vk: u32, down: bool) {
        let bit = mod_bit(vk);
        if bit != 0 {
            if down { self.held |= bit } else { self.held &= !bit }
        } else if vk == VK_CAPITAL {
            if down && !self.caps_down {
                self.caps = !self.caps;
            }
            self.caps_down = down;
        } else if vk == VK_BACK {
            self.back = down;
        }
    }

    pub fn mods(&self) -> Mods {
        Mods {
            shift: self.held & (L_SHIFT | R_SHIFT) != 0,
            caps: self.caps,
            ctrl: self.held & (L_CTRL | R_CTRL) != 0,
            alt: self.held & (L_ALT | R_ALT) != 0,
            win: self.held & (L_WIN | R_WIN) != 0,
        }
    }

    pub fn back(&self) -> bool {
        self.back
    }

    pub fn shift(&self) -> send::Shift {
        send::Shift { left: self.held & L_SHIFT != 0, right: self.held & R_SHIFT != 0 }
    }
}

/// Codes that are no key at all: what some keyboards and drivers send for Fn and the like, and
/// the "mask" key programs inject so that a lone Alt or Win does nothing. They never spoil a tap.
fn is_no_key(vk: u32) -> bool {
    matches!(vk, 0 | 0xFF | VK_MASK)
}

/// Recognizes the switch: only its keys go down, in any order, and all come up again, in any
/// order, within [`TAP_MS`] of the first press; no other key goes down and no mouse button is
/// pressed meanwhile. It fires on the last release. Ctrl+Shift+T is not a tap; neither is
/// Ctrl+Shift held for long. The keys repeating while held change nothing, and a key from
/// before that comes up during the tap (fast typing) does not spoil it.
#[derive(Debug, Default)]
pub(crate) struct TapDetector {
    /// Every group needs one of its keys down at some point of the tap.
    groups: Vec<u8>,
    /// The wanted keys that are down.
    held: u8,
    start: u32,
    /// Every group had a key down.
    complete: bool,
    /// Another key or a mouse button went down since the first key did.
    spoiled: bool,
}

impl TapDetector {
    pub fn new(shortcut: &Shortcut) -> Self {
        TapDetector { groups: tap_groups(shortcut), ..Default::default() }
    }

    /// Forget everything (the hook was away and missed keys).
    pub fn clear(&mut self) {
        *self = TapDetector { groups: std::mem::take(&mut self.groups), ..Default::default() };
    }

    /// A mouse button went down: the tap in progress no longer counts.
    pub fn cancel(&mut self) {
        if self.held != 0 {
            self.spoiled = true;
        }
    }

    fn wants(&self, bit: u8) -> bool {
        self.groups.iter().any(|g| g & bit != 0)
    }

    /// Call before feeding a key going down. A release the hook never saw (the keys went to an
    /// elevated window, the lock screen, Ctrl+Shift+Esc) would leave its key "held" for good
    /// and no tap would ever end: when a wanted key goes down while others are thought held,
    /// the keyboard is asked, and the ones that are not down are let go.
    pub fn drop_stale(&mut self, vk: u32, is_down: impl Fn(u32) -> bool) {
        if self.held == 0 || !self.wants(mod_bit(vk)) {
            return;
        }
        for (i, (side, plain)) in MOD_KEYS.iter().enumerate() {
            let bit = 1u8 << i;
            if self.held & bit != 0 && !is_down(*side) && !is_down(*plain) {
                self.held &= !bit;
            }
        }
        if self.held == 0 {
            self.complete = false;
            self.spoiled = false;
        }
    }

    /// Feed every key event (`time` in milliseconds, may wrap). `true` on the release that
    /// completes a tap.
    pub fn feed(&mut self, vk: u32, down: bool, time: u32) -> bool {
        if self.groups.is_empty() || is_no_key(vk) {
            return false;
        }
        let bit = mod_bit(vk);
        if !self.wants(bit) {
            // Another key going down. Its release says nothing: it may be a key from before.
            if down && self.held != 0 {
                self.spoiled = true;
            }
            return false;
        }
        if down {
            if self.held & bit != 0 {
                return false; // auto-repeat
            }
            if self.held == 0 {
                self.start = time;
                self.complete = false;
                self.spoiled = false;
            }
            self.held |= bit;
            if self.groups.iter().all(|g| self.held & g != 0) {
                self.complete = true;
            }
            return false;
        }
        if self.held & bit == 0 {
            return false; // its press was never seen
        }
        self.held &= !bit;
        if self.held != 0 {
            return false;
        }
        let tapped = self.complete && !self.spoiled && time.wrapping_sub(self.start) <= TAP_MS;
        self.complete = false;
        self.spoiled = false;
        tapped
    }
}

// ---- what ImeService says to the hook thread ----

/// The mode was set from outside the hook (the indicator, Settings): the app typed in next
/// takes it over instead of bringing back what it remembered.
static CARRY: AtomicBool = AtomicBool::new(false);
/// Settings waiting for the hook thread, which takes them at its next key or watch.
static NEW_OPTS: Mutex<Option<ImeOpts>> = Mutex::new(None);
static OPTS_WAITING: AtomicBool = AtomicBool::new(false);

/// New settings for a running hook (engine options, shortcut, per-app modes, blacklist,
/// full screen); the word in progress is dropped.
pub(crate) fn set_opts(opts: &ImeOpts) {
    apps::set_opts(opts);
    *NEW_OPTS.lock() = Some(opts.clone());
    OPTS_WAITING.store(true, Ordering::Release);
}

/// The mode changed (the indicator, Settings, or the hook's own switch). The hook thread reads
/// the mode at every key and drops the word when it differs from the key before, so nothing
/// is done to it from here: this may be called on the hook thread itself.
pub(crate) fn mode_changed() {
    CARRY.store(true, Ordering::Relaxed);
}

/// What the hook thread asks of the rest: the mode (the service) and the window in front
/// (`apps`). Stand-ins under test.
#[derive(Clone, Copy)]
struct Env {
    mode: fn() -> bool,
    set_mode: fn(bool),
    foreground: fn() -> isize,
    info: fn(isize) -> Arc<Foreground>,
    focus: fn(isize) -> Option<(isize, bool)>,
    /// The last answer about the focused element of a web page, and the request for a new one
    /// in so many milliseconds (answered on another thread).
    web_password: fn() -> bool,
    ask_web_password: fn(u32),
    /// The key is down now, as the keyboard says.
    key_down: fn(u32) -> bool,
    /// Injects the mask key, so that the Alt or Win of a swallowed shortcut does not open a menu.
    mask: fn(),
}

impl Env {
    fn real() -> Self {
        Env {
            mode: super::is_vietnamese,
            set_mode: |on| super::ImeService::global().set_vietnamese(on),
            foreground: apps::foreground_window,
            info: apps::info_of,
            focus: apps::focus,
            web_password: apps::web_password,
            ask_web_password: apps::ask_web_password,
            key_down,
            mask: send_mask,
        }
    }
}

/// What the hook thread keeps between keys.
struct State {
    typist: Box<dyn Typist>,
    env: Env,
    shortcut: Shortcut,
    tap: TapDetector,
    /// The key of a shortcut with a key is down (it repeats while held).
    combo_down: bool,
    /// The foreground window the word belongs to, and what is known about it.
    fg: isize,
    app: Arc<Foreground>,
    /// The control with the focus there, and whether it is a password box.
    focus: isize,
    password: bool,
    /// The mode at the last key: a change ends the word.
    vietnamese: bool,
    /// The page's focused element was a password field at the last key, and when that was
    /// last asked (the event clock).
    web_password: bool,
    web_asked: u32,
}

impl State {
    fn new(typist: Box<dyn Typist>, opts: &ImeOpts, env: Env) -> Self {
        State {
            typist,
            env,
            shortcut: opts.shortcut,
            tap: TapDetector::new(&opts.shortcut),
            combo_down: false,
            fg: 0,
            app: Default::default(),
            focus: 0,
            password: false,
            vietnamese: (env.mode)(),
            web_password: false,
            web_asked: 0,
        }
    }

    /// Takes the settings `set_opts` left, if any. One atomic read when there are none.
    fn take_opts(&mut self) {
        if !OPTS_WAITING.load(Ordering::Relaxed) || !OPTS_WAITING.swap(false, Ordering::Acquire) {
            return;
        }
        let Some(opts) = NEW_OPTS.lock().take() else { return };
        self.shortcut = opts.shortcut;
        self.tap = TapDetector::new(&opts.shortcut);
        self.combo_down = false;
        self.typist.set_opts(&opts);
        // The blacklist may have changed: look at the app in front again.
        self.fg = 0;
    }

    /// Another window in front ends the word and brings its own Vietnamese/English.
    fn sync_app(&mut self, fg: isize) {
        if fg == 0 || fg == self.fg {
            return;
        }
        self.fg = fg;
        self.app = (self.env.info)(fg);
        self.focus = 0;
        self.password = false;
        self.typist.reset();
        self.typist.app_changed(&self.app);
        apps::clear_web_password();
        self.web_password = false;
        if self.app.blocked {
            return;
        }
        self.ask_web(WEB_SETTLE_MS);
        if CARRY.swap(false, Ordering::Relaxed) {
            apps::remember(&self.app.exe, (self.env.mode)());
        } else if let Some(on) = apps::remembered(&self.app.exe) {
            self.switch_to(on);
        }
    }

    /// Switches the mode from the hook thread.
    fn switch_to(&mut self, on: bool) {
        (self.env.set_mode)(on);
        CARRY.store(false, Ordering::Relaxed); // it was the hook's own change
    }

    /// The user pressed the switch.
    fn toggle(&mut self) {
        let on = !(self.env.mode)();
        self.switch_to(on);
        apps::remember(&self.app.exe, on);
        SWITCHES.fetch_add(1, Ordering::Relaxed);
        log::info!("typing: the shortcut switched to {}", if on { "Vietnamese" } else { "English" });
    }

    /// Another control ends the word too. A failed lookup changes nothing: it must not end
    /// words at random.
    fn sync_focus(&mut self) {
        let Some((focus, password)) = (self.env.focus)(self.fg) else { return };
        if focus != self.focus {
            self.focus = focus;
            self.typist.reset();
        }
        self.password = password;
    }

    /// In a browser: ask again, in `wait` ms, whether the page's focused element is a password
    /// field. The focus moves a moment after the click or key that moves it.
    fn ask_web(&mut self, wait: u32) {
        if self.app.kind == apps::AppKind::Browser {
            (self.env.ask_web_password)(wait);
        }
    }

    /// The page's password fields, from the last answer. Asked again when the answer is old:
    /// a page can move the focus by itself.
    fn in_web_password(&mut self, time: u32) -> bool {
        if self.app.kind != apps::AppKind::Browser {
            return false;
        }
        if time.wrapping_sub(self.web_asked) > WEB_FRESH_MS {
            self.web_asked = time;
            (self.env.ask_web_password)(0);
        }
        let password = (self.env.web_password)();
        if password != self.web_password {
            self.web_password = password;
            self.typist.reset();
        }
        password
    }

    /// A key event; `true` to swallow it. `mods` is asked only when the answer matters.
    fn on_key(&mut self, raw: Raw, down: bool, time: u32, mods: impl Fn() -> Mods) -> bool {
        let vk = raw.vk;
        self.take_opts();
        if down {
            self.sync_app((self.env.foreground)());
        }
        if self.app.blocked {
            return false;
        }
        if down {
            self.tap.drop_stale(vk, self.env.key_down);
        }
        if self.tap.feed(vk, down, time) {
            self.toggle();
        }
        // A shortcut with a key (Alt+Z): the key is swallowed, held or not.
        if self.shortcut.vk != 0 && vk == self.shortcut.vk {
            if !down {
                self.combo_down = false;
                return false;
            }
            let m = mods();
            let s = self.shortcut;
            if (m.ctrl, m.shift, m.alt, m.win) == (s.ctrl, s.shift, s.alt, s.win) {
                if !std::mem::replace(&mut self.combo_down, true) {
                    self.toggle();
                    if s.alt || s.win {
                        (self.env.mask)();
                    }
                }
                return true;
            }
        }
        if !down {
            return false;
        }
        let on = (self.env.mode)();
        if on != self.vietnamese {
            self.vietnamese = on;
            self.typist.reset();
        }
        if !on || is_modifier(vk) {
            return false;
        }
        self.sync_focus();
        if self.password || self.in_web_password(time) {
            return false;
        }
        match map_vk(vk, mods()) {
            Mapped::Ignore => false,
            Mapped::Shortcut => {
                self.typist.reset();
                false
            }
            Mapped::Key(key) => {
                // Tab and Enter move the focus in a page (the next field, the next step of a
                // sign-in).
                if matches!(key, KeyIn::Break | KeyIn::Enter) {
                    self.ask_web(WEB_SETTLE_MS);
                }
                self.typist.key(key, raw)
            }
        }
    }

    /// A mouse button went down: the caret may be anywhere now.
    fn on_click(&mut self) {
        self.tap.cancel();
        self.typist.reset();
        self.ask_web(WEB_SETTLE_MS);
    }

    /// The hooks were away (a game was in front): nothing from before still holds.
    fn forget(&mut self) {
        self.tap.clear();
        self.combo_down = false;
        self.typist.reset();
    }
}

#[cfg(windows)]
pub(crate) use win::{start, stop};

#[cfg(windows)]
mod win {
    use super::*;
    use std::cell::RefCell;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::sync::mpsc;
    use std::thread::JoinHandle;
    use std::mem::size_of;
    use std::time::{Duration, Instant};

    use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::SystemInformation::GetTickCount;
    use windows::Win32::System::Threading::{
        GetCurrentThread, GetCurrentThreadId, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetKeyState, GetLastInputInfo, LASTINPUTINFO,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, GetMessageW, HHOOK, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, SetTimer,
        SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL, WH_MOUSE_LL,
    };

    const HC_ACTION: i32 = 0;
    const LLKHF_EXTENDED: u32 = 0x01;
    const WM_QUIT: u32 = 0x12;
    const WM_TIMER: u32 = 0x113;
    const WM_KEYDOWN: u32 = 0x100;
    const WM_SYSKEYDOWN: u32 = 0x104;
    const WM_LBUTTONDOWN: u32 = 0x201;
    const WM_RBUTTONDOWN: u32 = 0x204;
    const WM_MBUTTONDOWN: u32 = 0x207;
    const WM_XBUTTONDOWN: u32 = 0x20B;

    #[repr(C)]
    struct KbdLlHook {
        vk: u32,
        scan: u32,
        flags: u32,
        time: u32,
        extra: usize,
    }

    #[repr(C)]
    struct MsLlHook {
        x: i32,
        y: i32,
        mouse_data: u32,
        flags: u32,
        time: u32,
        extra: usize,
    }

    struct Running {
        thread_id: u32,
        thread: JoinHandle<()>,
    }

    static RUNNING: Mutex<Option<Running>> = Mutex::new(None);

    thread_local! {
        static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
        static TRACK: std::cell::Cell<ModTrack> =
            const { std::cell::Cell::new(ModTrack { held: 0, caps: false, caps_down: false, back: false }) };
    }

    /// Installs the hook and starts typing with `opts`. A second call only applies `opts`.
    pub(crate) fn start(opts: &ImeOpts) -> std::io::Result<()> {
        let mut running = RUNNING.lock();
        if running.is_some() {
            set_opts(opts);
            return Ok(());
        }
        apps::set_opts(opts);
        *NEW_OPTS.lock() = None;
        OPTS_WAITING.store(false, Ordering::Release);
        CARRY.store(false, Ordering::Relaxed);
        let typist =
            Box::new(EngineTypist { session: Session::new(opts.engine_options()), profile: AppProfile::default() });
        let state = State::new(typist, opts, Env::real());
        let (id_tx, id_rx) = mpsc::channel::<u32>();
        let thread = std::thread::Builder::new().name("ime-hook".into()).spawn(move || hook_thread(state, id_tx))?;
        // The thread answers as soon as it has a message queue, before it installs anything.
        let thread_id = id_rx
            .recv_timeout(Duration::from_secs(2))
            .map_err(|_| std::io::Error::other("the typing hook thread did not start"))?;
        *running = Some(Running { thread_id, thread });
        Ok(())
    }

    /// Removes the hooks and ends the thread; returns when it is gone. Safe when not started.
    pub(crate) fn stop() {
        let Some(running) = RUNNING.lock().take() else { return };
        // SAFETY: posts to a thread id; a dead thread just makes it fail.
        let posted = unsafe { PostThreadMessageW(running.thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) };
        if posted.is_ok() {
            let _ = running.thread.join();
        }
    }

    struct Hooks {
        keyboard: Option<HHOOK>,
        mouse: Option<HHOOK>,
    }

    impl Hooks {
        fn install(&mut self) {
            if self.keyboard.is_none() {
                // SAFETY: a low-level hook needs no module; the procedure lives as long as the program.
                self.keyboard = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), None, 0) }.ok();
                if self.keyboard.is_none() {
                    log::warn!("typing: could not install the keyboard hook");
                }
            }
            if self.keyboard.is_some() && self.mouse.is_none() {
                // SAFETY: as above.
                self.mouse = unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), None, 0) }.ok();
            }
            seen(); // nothing was missed before now
        }

        fn remove(&mut self) {
            for hook in [self.keyboard.take(), self.mouse.take()].into_iter().flatten() {
                // SAFETY: a hook this thread installed, removed once.
                let _ = unsafe { UnhookWindowsHookEx(hook) };
            }
        }

        fn installed(&self) -> bool {
            self.keyboard.is_some()
        }

        /// Windows drops a low-level hook whose thread answered too late, without a word: the
        /// handle stays, the calls stop. When input arrives that no hook procedure saw, both
        /// hooks are put in again.
        fn revive_if_deaf(&mut self) {
            if !self.installed() {
                return;
            }
            let mut info = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
            // SAFETY: the struct has its size set and outlives the call.
            if !unsafe { GetLastInputInfo(&mut info) }.as_bool() {
                return;
            }
            if !hooks_look_dead(info.dwTime, LAST_SEEN.load(Ordering::Relaxed)) {
                return;
            }
            self.remove();
            self.install();
            seen();
            with_state((), |st| st.forget());
            let n = REINSTALLS.fetch_add(1, Ordering::Relaxed) + 1;
            log::warn!("typing: the keyboard hook had stopped hearing keys; installed again ({n})");
        }
    }

    fn hook_thread(state: State, id_tx: mpsc::Sender<u32>) {
        // Every key press waits for this thread, also while Arke has no window and the rest of
        // it is throttled.
        crate::platform::sys::refuse_thread_throttling();
        // Every key waits for this thread: it goes first, also when every core is busy.
        // SAFETY: the current thread's pseudo handle.
        let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL) };
        let mut msg = MSG::default();
        // SAFETY: a valid out pointer; the call gives this thread its message queue, so that
        // `stop` can post to it from now on.
        let _ = unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE) };
        // SAFETY: no arguments.
        if id_tx.send(unsafe { GetCurrentThreadId() }).is_err() {
            return;
        }
        STATE.with(|s| *s.borrow_mut() = Some(state));
        let mut hooks = Hooks { keyboard: None, mouse: None };
        watch(&mut hooks);
        // SAFETY: a thread timer (no window); it dies with the thread.
        unsafe { SetTimer(None, 0, 500, None) };
        let mut ticks = 0u32;
        loop {
            // SAFETY: a valid out pointer. The hook procedures are called from inside this call.
            let got = unsafe { GetMessageW(&mut msg, None, 0, 0) };
            if got.0 <= 0 {
                break;
            }
            if msg.hwnd.0.is_null() && msg.message == WM_TIMER {
                watch(&mut hooks);
                ticks = ticks.wrapping_add(1);
                if ticks % 4 == 0 {
                    hooks.revive_if_deaf(); // every 2 s
                }
            }
        }
        hooks.remove();
        STATE.with(|s| *s.borrow_mut() = None);
    }

    /// Every 500 ms: the hooks come out while a game or full-screen app is in front and go back
    /// in after; meanwhile a switch of app is noticed without waiting for a key (the indicator).
    fn watch(hooks: &mut Hooks) {
        with_state((), |st| st.take_opts());
        let fg = apps::foreground_window();
        if apps::hook_off(fg) {
            if hooks.installed() {
                hooks.remove();
                with_state((), |st| st.forget());
            }
            return;
        }
        if !hooks.installed() {
            with_state((), |st| st.forget());
            hooks.install();
        }
        with_state((), |st| st.sync_app(fg));
    }

    /// Runs `f` on the thread's state. A panic or a re-entrant call gives `fallback`: neither
    /// may cross into Windows.
    fn with_state<R>(fallback: R, f: impl FnOnce(&mut State) -> R) -> R {
        let run = AssertUnwindSafe(|| {
            STATE.with(|s| {
                let Ok(mut st) = s.try_borrow_mut() else { return None };
                st.as_mut().map(f)
            })
        });
        catch_unwind(run).ok().flatten().unwrap_or(fallback)
    }

    /// A hook procedure got an event now.
    fn seen() {
        // SAFETY: no arguments.
        LAST_SEEN.store(unsafe { GetTickCount() }, Ordering::Relaxed);
    }

    /// Follows the modifiers through one event of the user's (see [`ModTrack`]).
    fn track(vk: u32, is_down: bool) {
        let mut t = TRACK.get();
        t.feed(vk, is_down);
        TRACK.set(t);
    }

    /// The modifiers for a key going down, asked only when it matters: the keyboard's state
    /// when nothing of Typing's is on its way (it is behind otherwise), what was followed then.
    /// The Shift a replacement starts from is set here too.
    fn mods_now(flight: bool) -> Mods {
        let mut t = TRACK.get();
        if !flight {
            // SAFETY: reads the keyboard state; the low bit is the toggle.
            let caps = unsafe { GetKeyState(VK_CAPITAL as i32) } & 1 != 0;
            t.sync(key_down, caps);
            TRACK.set(t);
        }
        send::set_held(t.shift(), t.back());
        t.mods()
    }

    unsafe extern "system" fn keyboard_proc(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
        // SAFETY: the arguments are passed on as they came.
        let pass = || unsafe { CallNextHookEx(None, code, w, l) };
        if code != HC_ACTION || l.0 == 0 {
            return pass();
        }
        seen();
        // SAFETY: for HC_ACTION Windows passes a KBDLLHOOKSTRUCT that lives for this call.
        let k = unsafe { &*(l.0 as *const KbdLlHook) };
        let message = w.0 as u32;
        let is_down = message == WM_KEYDOWN || message == WM_SYSKEYDOWN;
        if send::is_ours(k.extra) {
            send::arrived(k.extra);
            note(Did::Ours, k.vk, is_down, k.time, (k.extra as u64 >> 32) as u32);
            return pass(); // Typing's own backspaces and letters, and the keys it sent again
        }
        let began = Instant::now();
        REAL_EVENTS.fetch_add(1, Ordering::Relaxed);
        // SAFETY: no arguments.
        let now = unsafe { GetTickCount() };
        let queued = now.wrapping_sub(k.time);
        if queued < u32::MAX / 2 {
            WORST_QUEUE_MS.fetch_max(queued, Ordering::Relaxed);
        }
        let raw = Raw { vk: k.vk, scan: k.scan, extended: k.flags & LLKHF_EXTENDED != 0 };
        let flight = send::in_flight(now);
        track(k.vk, is_down);
        let eaten = with_state(false, |st| st.on_key(raw, is_down, k.time, || mods_now(flight)));
        // Typing's events still on their way are behind this key in the input stream: it would
        // land before them. It goes again, behind them.
        let resent = !eaten
            && send::in_flight(now)
            && send::resend(k.vk as u16, k.scan as u16, raw.extended, !is_down);
        if resent {
            RESENT.fetch_add(1, Ordering::Relaxed);
        }
        let did = if resent { Did::Resent } else if eaten { Did::Ate } else { Did::Passed };
        note(did, k.vk, is_down, k.time, k.scan);
        let micros = began.elapsed().as_micros().min(u128::from(u32::MAX)) as u32;
        if book_call(micros) {
            log::warn!("typing: a key took {} ms in the hook (vk {:#x})", micros / 1000, k.vk);
        }
        if eaten || resent { LRESULT(1) } else { pass() }
    }

    unsafe extern "system" fn mouse_proc(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
        if code == HC_ACTION && l.0 != 0 {
            seen();
            let message = w.0 as u32;
            if matches!(message, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN) {
                // SAFETY: for HC_ACTION Windows passes an MSLLHOOKSTRUCT that lives for this call.
                let m = unsafe { &*(l.0 as *const MsLlHook) };
                if !send::is_ours(m.extra) {
                    with_state((), |st| st.on_click());
                }
            }
        }
        // SAFETY: the arguments are passed on as they came. The mouse is never swallowed.
        unsafe { CallNextHookEx(None, code, w, l) }
    }
}

#[cfg(windows)]
fn key_down(vk: u32) -> bool {
    // SAFETY: reads the keyboard state.
    unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(vk as i32) as u16 & 0x8000 != 0 }
}

#[cfg(windows)]
fn send_mask() {
    let vk = VK_MASK as u16;
    send::send_events(&[send::Event::Key { vk, up: false }, send::Event::Key { vk, up: true }]);
}

#[cfg(not(windows))]
fn key_down(_: u32) -> bool {
    false
}
#[cfg(not(windows))]
fn send_mask() {}

#[cfg(not(windows))]
pub(crate) fn start(_: &ImeOpts) -> std::io::Result<()> {
    Ok(())
}
#[cfg(not(windows))]
pub(crate) fn stop() {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicIsize;

    const PLAIN: Mods = Mods { shift: false, caps: false, ctrl: false, alt: false, win: false };
    const SHIFT: Mods = Mods { shift: true, ..PLAIN };
    const CAPS: Mods = Mods { caps: true, ..PLAIN };

    fn ch(c: char) -> Mapped {
        Mapped::Key(KeyIn::Char(c))
    }

    #[test]
    fn letters_follow_shift_and_caps_lock() {
        assert_eq!(map_vk(0x41, PLAIN), ch('a'));
        assert_eq!(map_vk(0x5A, PLAIN), ch('z'));
        assert_eq!(map_vk(0x41, SHIFT), ch('A'));
        assert_eq!(map_vk(0x57, CAPS), ch('W'));
        // Shift undoes Caps Lock.
        assert_eq!(map_vk(0x57, Mods { shift: true, caps: true, ..PLAIN }), ch('w'));
        for vk in 0x41..=0x5Au32 {
            let Mapped::Key(KeyIn::Char(c)) = map_vk(vk, PLAIN) else { panic!("vk {vk:#x}") };
            assert_eq!(c as u32, vk + 32);
        }
    }

    #[test]
    fn digits_and_punctuation_are_the_us_layout() {
        assert_eq!(map_vk(0x31, PLAIN), ch('1'));
        assert_eq!(map_vk(0x31, SHIFT), ch('!'));
        assert_eq!(map_vk(0x32, SHIFT), ch('@'));
        assert_eq!(map_vk(0x30, SHIFT), ch(')'));
        assert_eq!(map_vk(0x39, SHIFT), ch('('));
        // Caps Lock does not shift digits or punctuation.
        assert_eq!(map_vk(0x31, CAPS), ch('1'));
        assert_eq!(map_vk(0xDB, CAPS), ch('['));
        assert_eq!(map_vk(0xDB, PLAIN), ch('['));
        assert_eq!(map_vk(0xDD, PLAIN), ch(']'));
        assert_eq!(map_vk(0xDB, SHIFT), ch('{'));
        assert_eq!(map_vk(0xDD, SHIFT), ch('}'));
        assert_eq!(map_vk(0xBA, PLAIN), ch(';'));
        assert_eq!(map_vk(0xBA, SHIFT), ch(':'));
        assert_eq!(map_vk(0xBC, PLAIN), ch(','));
        assert_eq!(map_vk(0xBE, PLAIN), ch('.'));
        assert_eq!(map_vk(0xBF, SHIFT), ch('?'));
        assert_eq!(map_vk(0xDE, PLAIN), ch('\''));
        assert_eq!(map_vk(0xDE, SHIFT), ch('"'));
        assert_eq!(map_vk(0xBD, PLAIN), ch('-'));
        assert_eq!(map_vk(0xBB, SHIFT), ch('+'));
        assert_eq!(map_vk(0xC0, PLAIN), ch('`'));
        assert_eq!(map_vk(0xDC, SHIFT), ch('|'));
    }

    #[test]
    fn editing_keys_go_to_the_session() {
        assert_eq!(map_vk(0x08, PLAIN), Mapped::Key(KeyIn::Backspace));
        assert_eq!(map_vk(0x08, SHIFT), Mapped::Key(KeyIn::Backspace));
        assert_eq!(map_vk(0x20, PLAIN), Mapped::Key(KeyIn::Space));
        assert_eq!(map_vk(0x20, SHIFT), Mapped::Key(KeyIn::Space));
        assert_eq!(map_vk(0x0D, PLAIN), Mapped::Key(KeyIn::Enter));
        assert_eq!(map_vk(0x0D, SHIFT), Mapped::Key(KeyIn::Enter));
        assert_eq!(map_vk(0x1B, PLAIN), Mapped::Key(KeyIn::Escape));
    }

    #[test]
    fn tab_and_keypad_end_the_word_navigation_drops_it() {
        assert_eq!(map_vk(0x09, PLAIN), Mapped::Key(KeyIn::Break));
        // The numeric keypad: digits and operators.
        for vk in 0x60..=0x6F {
            assert_eq!(map_vk(vk, PLAIN), Mapped::Key(KeyIn::Break), "vk {vk:#x}");
        }
        // Left, Up, Right, Down, Page Up/Down, End, Home, Insert, Delete.
        for vk in [0x25, 0x26, 0x27, 0x28, 0x21, 0x22, 0x23, 0x24, 0x2D, 0x2E] {
            assert_eq!(map_vk(vk, PLAIN), Mapped::Key(KeyIn::Other), "vk {vk:#x}");
            assert_eq!(map_vk(vk, SHIFT), Mapped::Key(KeyIn::Other), "vk {vk:#x}");
        }
        // F1-F12, the menu key, VK_PROCESSKEY, VK_PACKET.
        for vk in (0x70..=0x7B).chain([0x5D, 0xE5, 0xE7]) {
            assert_eq!(map_vk(vk, PLAIN), Mapped::Key(KeyIn::Other), "vk {vk:#x}");
        }
    }

    #[test]
    fn shortcuts_pass_and_end_the_word() {
        let ctrl = Mods { ctrl: true, ..PLAIN };
        let alt = Mods { alt: true, ..PLAIN };
        let win = Mods { win: true, ..PLAIN };
        let alt_gr = Mods { ctrl: true, alt: true, ..PLAIN };
        for m in [ctrl, alt, win, alt_gr, Mods { shift: true, ..ctrl }] {
            assert_eq!(map_vk(0x41, m), Mapped::Shortcut); // Ctrl+A
            assert_eq!(map_vk(0x56, m), Mapped::Shortcut); // Ctrl+V
            assert_eq!(map_vk(0x08, m), Mapped::Shortcut); // Ctrl+Backspace
            assert_eq!(map_vk(0x20, m), Mapped::Shortcut);
            assert_eq!(map_vk(0xDB, m), Mapped::Shortcut);
            assert_eq!(map_vk(0x25, m), Mapped::Shortcut); // Ctrl+Left
        }
    }

    #[test]
    fn modifiers_and_locks_change_nothing() {
        for vk in [0x10, 0x11, 0x12, 0x5B, 0x5C, 0xA0, 0xA1, 0xA2, 0xA3, 0xA4, 0xA5] {
            assert!(is_modifier(vk));
            assert_eq!(map_vk(vk, PLAIN), Mapped::Ignore, "vk {vk:#x}");
            // Also while another modifier is down (Ctrl then Shift).
            assert_eq!(map_vk(vk, Mods { ctrl: true, ..PLAIN }), Mapped::Ignore, "vk {vk:#x}");
        }
        // Caps Lock, Num Lock, Scroll Lock, Pause, Print Screen, volume keys, play/pause, F13, no key.
        for vk in [0x14, 0x90, 0x91, 0x13, 0x2C, 0xAD, 0xAE, 0xAF, 0xB3, 0x7C, 0x00, 0xFF, 0xE8] {
            assert!(!is_modifier(vk));
            assert_eq!(map_vk(vk, PLAIN), Mapped::Ignore, "vk {vk:#x}");
            assert_eq!(map_vk(vk, Mods { ctrl: true, ..PLAIN }), Mapped::Ignore, "vk {vk:#x}");
        }
    }

    // ---- the tap ----

    const LCTRL: u32 = 0xA2;
    const RCTRL: u32 = 0xA3;
    const LSHIFT: u32 = 0xA0;
    const RSHIFT: u32 = 0xA1;
    const LALT: u32 = 0xA4;
    const KEY_A: u32 = 0x41;
    const KEY_Z: u32 = 0x5A;

    const NO_KEYS: Shortcut = Shortcut { ctrl: false, shift: false, alt: false, win: false, vk: 0 };
    const CTRL_SHIFT: Shortcut = Shortcut { ctrl: true, shift: true, ..NO_KEYS };
    const SHIFT_ALONE: Shortcut = Shortcut { shift: true, ..NO_KEYS };
    const ALT_Z: Shortcut = Shortcut { alt: true, vk: KEY_Z, ..NO_KEYS };

    /// Feeds (vk, down, time) and says at which events the tap fired.
    fn run(shortcut: Shortcut, events: &[(u32, bool, u32)]) -> Vec<usize> {
        let mut tap = TapDetector::new(&shortcut);
        events.iter().enumerate().filter(|(_, e)| tap.feed(e.0, e.1, e.2)).map(|(i, _)| i).collect()
    }

    #[test]
    fn the_default_shortcut_is_a_ctrl_shift_tap() {
        assert_eq!(Shortcut::default(), CTRL_SHIFT);
        assert_eq!(tap_groups(&CTRL_SHIFT), [L_CTRL | R_CTRL, L_SHIFT | R_SHIFT]);
        assert!(tap_groups(&ALT_Z).is_empty());
        assert!(tap_groups(&NO_KEYS).is_empty());
    }

    #[test]
    fn ctrl_shift_tap_switches() {
        let k = CTRL_SHIFT;
        assert_eq!(run(k, &[(LCTRL, true, 0), (LSHIFT, true, 40), (LSHIFT, false, 120), (LCTRL, false, 130)]), [3]);
        // Either order, either side.
        assert_eq!(run(k, &[(RSHIFT, true, 0), (RCTRL, true, 40), (RSHIFT, false, 120), (RCTRL, false, 130)]), [3]);
        // Ctrl repeats while it is held.
        assert_eq!(
            run(k, &[(LCTRL, true, 0), (LCTRL, true, 30), (LCTRL, true, 60), (LSHIFT, true, 90), (LCTRL, false, 100), (LSHIFT, false, 110)]),
            [5]
        );
        // Twice in a row switches twice.
        let twice = [
            (LCTRL, true, 0),
            (LSHIFT, true, 10),
            (LSHIFT, false, 20),
            (LCTRL, false, 30),
            (LCTRL, true, 300),
            (LSHIFT, true, 310),
            (LCTRL, false, 320),
            (LSHIFT, false, 330),
        ];
        assert_eq!(run(k, &twice), [3, 7]);
    }

    #[test]
    fn one_key_of_two_is_not_a_tap() {
        let k = CTRL_SHIFT;
        assert!(run(k, &[(LCTRL, true, 0), (LCTRL, false, 50)]).is_empty());
        assert!(run(k, &[(LSHIFT, true, 0), (LSHIFT, false, 50)]).is_empty());
        // One after the other, never down together.
        assert!(run(k, &[(LCTRL, true, 0), (LCTRL, false, 50), (LSHIFT, true, 60), (LSHIFT, false, 90)]).is_empty());
    }

    #[test]
    fn every_order_and_side_of_ctrl_shift_is_a_tap() {
        // Ctrl and Shift as the low-level hook names them (left, right), and the plain codes an
        // injected key may carry.
        for ctrl in [LCTRL, RCTRL, 0x11] {
            for shift in [LSHIFT, RSHIFT, 0x10] {
                let orders = [
                    [(ctrl, true), (shift, true), (shift, false), (ctrl, false)],
                    [(ctrl, true), (shift, true), (ctrl, false), (shift, false)],
                    [(shift, true), (ctrl, true), (ctrl, false), (shift, false)],
                    [(shift, true), (ctrl, true), (shift, false), (ctrl, false)],
                ];
                for order in orders {
                    // Quick, relaxed, and slow but still a tap.
                    for step in [15, 120, 260] {
                        let events: Vec<(u32, bool, u32)> =
                            order.iter().enumerate().map(|(i, (vk, down))| (*vk, *down, 5000 + i as u32 * step)).collect();
                        assert_eq!(run(CTRL_SHIFT, &events), [3], "{events:x?}");
                    }
                }
            }
        }
    }

    #[test]
    fn keys_repeating_while_held_are_still_a_tap() {
        // Ctrl repeats until Shift goes down, then Shift repeats (only the last key repeats).
        let mut events = vec![(LCTRL, true, 0)];
        events.extend((1..=10).map(|i| (LCTRL, true, 250 + i * 33)));
        events.push((LSHIFT, true, 600));
        events.extend((1..=5).map(|i| (LSHIFT, true, 600 + i * 33)));
        events.push((LSHIFT, false, 800));
        events.push((LCTRL, false, 830));
        let last = events.len() - 1;
        assert_eq!(run(CTRL_SHIFT, &events), [last]);
    }

    #[test]
    fn what_is_not_a_key_does_not_spoil_a_tap() {
        let k = CTRL_SHIFT;
        // Codes with no key behind them, between the presses.
        for vk in [0xFF, 0x00, 0xE8] {
            let events =
                [(LCTRL, true, 0), (vk, true, 5), (vk, false, 6), (LSHIFT, true, 40), (LSHIFT, false, 120), (LCTRL, false, 130)];
            assert_eq!(run(k, &events), [5], "vk {vk:#x}");
        }
        // The last letter of the word comes up after Ctrl went down (fast typing).
        assert_eq!(
            run(k, &[(KEY_A, true, 0), (LCTRL, true, 30), (KEY_A, false, 50), (LSHIFT, true, 80), (LSHIFT, false, 150), (LCTRL, false, 170)]),
            [5]
        );
        // A letter going down is another matter.
        assert!(
            run(k, &[(LCTRL, true, 0), (LSHIFT, true, 40), (KEY_A, true, 60), (LSHIFT, false, 150), (LCTRL, false, 170), (KEY_A, false, 200)])
                .is_empty()
        );
    }

    #[test]
    fn a_release_the_hook_missed_does_not_break_the_switch() {
        // Ctrl+Shift+Esc: Task Manager (elevated) takes the keyboard, the releases never come.
        let mut tap = TapDetector::new(&CTRL_SHIFT);
        tap.feed(RCTRL, true, 0);
        tap.feed(RSHIFT, true, 20);
        tap.feed(0x1B, true, 40);
        // Later, a tap with the left keys. Without asking the keyboard the right keys would
        // count as held for ever and no tap would end.
        let events = [(LCTRL, true, 60_000), (LSHIFT, true, 60_050), (LSHIFT, false, 60_150), (LCTRL, false, 60_200)];
        let mut fired = Vec::new();
        for (i, (vk, down, time)) in events.into_iter().enumerate() {
            if down {
                // The keys of this tap that already went down are down; the old ones are not.
                let pressed: Vec<u32> = events[..i].iter().filter(|e| e.1).map(|e| e.0).collect();
                tap.drop_stale(vk, |k| pressed.contains(&k));
            }
            if tap.feed(vk, down, time) {
                fired.push(i);
            }
        }
        assert_eq!(fired, [3]);

        // Keys really held are kept: Ctrl held, Shift repeating, is one tap.
        let mut tap = TapDetector::new(&CTRL_SHIFT);
        tap.feed(LCTRL, true, 0);
        tap.drop_stale(LSHIFT, |k| k == LCTRL);
        tap.feed(LSHIFT, true, 100);
        tap.drop_stale(LSHIFT, |k| k == LCTRL || k == LSHIFT);
        tap.feed(LSHIFT, true, 400);
        assert!(!tap.feed(LSHIFT, false, 500));
        assert!(tap.feed(LCTRL, false, 520));
        // A key that is not the shortcut's asks nothing.
        tap.feed(LCTRL, true, 1000);
        tap.drop_stale(KEY_A, |_| panic!("the keyboard was asked for a letter"));
        tap.clear();
        tap.drop_stale(LCTRL, |_| panic!("the keyboard was asked with nothing held"));
    }

    #[test]
    fn slow_tap_does_not_switch() {
        let k = CTRL_SHIFT;
        assert!(run(k, &[(LCTRL, true, 0), (LSHIFT, true, 100), (LSHIFT, false, 400), (LCTRL, false, 1001)]).is_empty());
        assert_eq!(run(k, &[(LCTRL, true, 0), (LSHIFT, true, 100), (LSHIFT, false, 400), (LCTRL, false, 1000)]), [3]);
        // A relaxed press: 800 ms from the first key down to the last key up.
        assert_eq!(run(k, &[(LCTRL, true, 0), (LSHIFT, true, 300), (LSHIFT, false, 700), (LCTRL, false, 800)]), [3]);
        // The clock wraps.
        let t = u32::MAX - 20;
        assert_eq!(
            run(k, &[(LCTRL, true, t), (LSHIFT, true, t.wrapping_add(10)), (LSHIFT, false, t.wrapping_add(60)), (LCTRL, false, t.wrapping_add(80))]),
            [3]
        );
    }

    #[test]
    fn shortcut_is_not_a_tap() {
        let k = CTRL_SHIFT;
        // Ctrl+Shift+A
        let shortcut =
            [(LCTRL, true, 0), (LSHIFT, true, 10), (KEY_A, true, 20), (KEY_A, false, 60), (LSHIFT, false, 70), (LCTRL, false, 80)];
        assert!(run(k, &shortcut).is_empty());
        // Another modifier joins: Ctrl+Shift+Alt.
        assert!(
            run(k, &[(LCTRL, true, 0), (LSHIFT, true, 10), (LALT, true, 20), (LALT, false, 30), (LSHIFT, false, 40), (LCTRL, false, 50)])
                .is_empty()
        );
        // The next clean tap works again.
        let mut again = shortcut.to_vec();
        again.extend([(LCTRL, true, 2000), (LSHIFT, true, 2010), (LSHIFT, false, 2020), (LCTRL, false, 2030)]);
        assert_eq!(run(k, &again), [9]);
    }

    #[test]
    fn typing_capitals_is_not_a_shift_tap() {
        let k = SHIFT_ALONE;
        assert_eq!(run(k, &[(RSHIFT, true, 0), (RSHIFT, false, 80)]), [1]);
        assert_eq!(run(k, &[(LSHIFT, true, 0), (LSHIFT, false, 80)]), [1]);
        // Shift+A
        assert!(run(k, &[(RSHIFT, true, 0), (KEY_A, true, 30), (KEY_A, false, 60), (RSHIFT, false, 90)]).is_empty());
        // Two capitals in a row.
        assert!(
            run(k, &[(RSHIFT, true, 0), (KEY_A, true, 30), (KEY_A, false, 60), (KEY_Z, true, 90), (KEY_Z, false, 120), (RSHIFT, false, 150)])
                .is_empty()
        );
        // A letter typed and released well before does not matter.
        assert_eq!(run(k, &[(KEY_A, true, 0), (KEY_A, false, 40), (RSHIFT, true, 60), (RSHIFT, false, 120)]), [3]);
        // Ctrl+Shift is not a tap of Shift alone.
        assert!(run(k, &[(RSHIFT, true, 0), (LCTRL, true, 20), (LCTRL, false, 40), (RSHIFT, false, 60)]).is_empty());
    }

    #[test]
    fn click_cancels_and_no_shortcut_never_fires() {
        let mut tap = TapDetector::new(&CTRL_SHIFT);
        tap.feed(LCTRL, true, 0);
        tap.feed(LSHIFT, true, 10);
        tap.cancel(); // Ctrl+Shift+click
        assert!(!tap.feed(LSHIFT, false, 20));
        assert!(!tap.feed(LCTRL, false, 30));
        // A click with nothing held spoils nothing.
        tap.cancel();
        tap.feed(LCTRL, true, 100);
        tap.feed(LSHIFT, true, 110);
        assert!(!tap.feed(LCTRL, false, 120));
        assert!(tap.feed(LSHIFT, false, 130));

        let tap_events = [(LCTRL, true, 0), (LSHIFT, true, 10), (LSHIFT, false, 20), (LCTRL, false, 30)];
        assert!(run(NO_KEYS, &tap_events).is_empty());
        // A shortcut with a key is not a tap of its modifiers.
        assert!(run(Shortcut { vk: KEY_Z, ..CTRL_SHIFT }, &tap_events).is_empty());
    }

    #[test]
    fn releases_without_presses_are_ignored() {
        // The hook came back while the keys were down.
        assert!(run(CTRL_SHIFT, &[(LSHIFT, false, 0), (LCTRL, false, 10)]).is_empty());
        let mut tap = TapDetector::new(&CTRL_SHIFT);
        tap.feed(LCTRL, true, 0);
        tap.feed(LSHIFT, true, 5);
        tap.clear();
        assert!(!tap.feed(LSHIFT, false, 10));
        assert!(!tap.feed(LCTRL, false, 15));
        // And it still works after.
        tap.feed(LCTRL, true, 100);
        tap.feed(LSHIFT, true, 110);
        tap.feed(LSHIFT, false, 120);
        assert!(tap.feed(LCTRL, false, 130));
    }

    // ---- the key flow, with a typist that records and a made-up desktop ----

    #[derive(Default)]
    struct Log {
        keys: Vec<KeyIn>,
        resets: usize,
        apps: Vec<String>,
    }

    struct Recorder {
        log: Arc<Mutex<Log>>,
        /// Swallows this key (as if the session replaced the word).
        eat: Option<KeyIn>,
    }

    impl Typist for Recorder {
        fn key(&mut self, key: KeyIn, _: Raw) -> bool {
            self.log.lock().keys.push(key);
            self.eat == Some(key)
        }
        fn reset(&mut self) {
            self.log.lock().resets += 1;
        }
        fn app_changed(&mut self, app: &Foreground) {
            self.log.lock().apps.push(app.exe.clone());
        }
    }

    /// The made-up desktop is one for the whole process: these tests take turns.
    static TURN: Mutex<()> = Mutex::new(());
    static MODE: AtomicBool = AtomicBool::new(false);
    static FG: AtomicIsize = AtomicIsize::new(0);
    static FOCUS: AtomicIsize = AtomicIsize::new(0);
    static PASSWORD: AtomicBool = AtomicBool::new(false);
    static WEB_PASSWORD: AtomicBool = AtomicBool::new(false);
    /// The keys the made-up keyboard says are down, and the mask keys sent.
    static KEYS_DOWN: Mutex<Vec<u32>> = Mutex::new(Vec::new());
    static MASKS: AtomicU32 = AtomicU32::new(0);
    /// The waits of the questions asked about the page's focused element.
    static WEB_ASKS: Mutex<Vec<u32>> = Mutex::new(Vec::new());

    /// Windows 1 and 2 are editors, 4 is a browser, 3 is the game.
    fn info(hwnd: isize) -> Arc<Foreground> {
        let exe = match hwnd {
            1 => "hook-test-one.exe",
            2 => "hook-test-two.exe",
            4 => "chrome.exe",
            _ => "league of legends.exe",
        };
        Arc::new(apps::describe(hwnd, exe, "", &apps::Gate::default()))
    }

    fn env() -> Env {
        Env {
            mode: || MODE.load(Ordering::Relaxed),
            set_mode: |on| {
                MODE.store(on, Ordering::Relaxed);
                mode_changed(); // as the service does
            },
            foreground: || FG.load(Ordering::Relaxed),
            info,
            focus: |_| match FOCUS.load(Ordering::Relaxed) {
                0 => None,
                focus => Some((focus, PASSWORD.load(Ordering::Relaxed))),
            },
            web_password: || WEB_PASSWORD.load(Ordering::Relaxed),
            ask_web_password: |wait| WEB_ASKS.lock().push(wait),
            key_down: |vk| KEYS_DOWN.lock().contains(&vk),
            mask: || {
                MASKS.fetch_add(1, Ordering::Relaxed);
            },
        }
    }

    /// A state in Vietnamese with window 1 in front and nothing typed yet.
    fn state(shortcut: Shortcut, eat: Option<KeyIn>) -> (State, Arc<Mutex<Log>>) {
        MODE.store(true, Ordering::Relaxed);
        FG.store(1, Ordering::Relaxed);
        FOCUS.store(10, Ordering::Relaxed);
        PASSWORD.store(false, Ordering::Relaxed);
        WEB_PASSWORD.store(false, Ordering::Relaxed);
        KEYS_DOWN.lock().clear();
        CARRY.store(false, Ordering::Relaxed);
        *NEW_OPTS.lock() = None;
        OPTS_WAITING.store(false, Ordering::Release);
        for exe in ["hook-test-one.exe", "hook-test-two.exe"] {
            apps::forget(exe);
        }
        let log = Arc::new(Mutex::new(Log::default()));
        let opts = ImeOpts { shortcut, ..ImeOpts::default() };
        let mut st = State::new(Box::new(Recorder { log: log.clone(), eat }), &opts, env());
        // Meeting the app and its control ends "the word" once each: done before the test starts.
        st.sync_app(1);
        st.sync_focus();
        *log.lock() = Log::default();
        WEB_ASKS.lock().clear();
        (st, log)
    }

    /// (keys given to the typist, resets)
    fn counts(log: &Mutex<Log>) -> (usize, usize) {
        let log = log.lock();
        (log.keys.len(), log.resets)
    }

    fn key(vk: u32) -> Raw {
        Raw { vk, scan: 0, extended: false }
    }

    /// A key event through the hook's flow, with the made-up keyboard kept in step (as
    /// GetAsyncKeyState is inside a hook: the state before the event).
    fn press(st: &mut State, vk: u32, down: bool, t: u32) -> bool {
        let eaten = st.on_key(key(vk), down, t, || panic!("modifiers read for a modifier key"));
        let mut keys = KEYS_DOWN.lock();
        keys.retain(|k| *k != vk);
        if down {
            keys.push(vk);
        }
        eaten
    }

    fn tap_ctrl_shift(st: &mut State, t: u32) {
        for (vk, down, dt) in [(LCTRL, true, 0), (LSHIFT, true, 10), (LSHIFT, false, 50), (LCTRL, false, 60)] {
            // The modifiers are never swallowed: apps see them.
            assert!(!press(st, vk, down, t + dt));
        }
    }

    #[test]
    fn the_switch_works_in_every_order_through_the_hook() {
        let _turn = TURN.lock();
        let (mut st, _log) = state(CTRL_SHIFT, None);
        let before = health().switches;
        let orders = [
            [(LCTRL, true), (LSHIFT, true), (LSHIFT, false), (LCTRL, false)],
            [(LCTRL, true), (LSHIFT, true), (LCTRL, false), (LSHIFT, false)],
            [(RSHIFT, true), (RCTRL, true), (RCTRL, false), (RSHIFT, false)],
            [(LSHIFT, true), (RCTRL, true), (LSHIFT, false), (RCTRL, false)],
        ];
        let mut t = 10_000;
        let mut on = true;
        for order in orders {
            // Held 800 ms in all, with the first key repeating.
            for (i, (vk, down)) in order.into_iter().enumerate() {
                if i == 1 {
                    for r in 1..=4 {
                        assert!(!press(&mut st, order[0].0, true, t + r * 40));
                    }
                }
                assert!(!press(&mut st, vk, down, t + [0, 300, 700, 800][i]));
            }
            on = !on;
            assert_eq!(MODE.load(Ordering::Relaxed), on, "{order:x?}");
            t += 5000;
        }
        assert_eq!(health().switches, before + 4);

        // A release that never came (the keys went to an elevated window): the next tap works.
        press(&mut st, RCTRL, true, t);
        press(&mut st, RSHIFT, true, t + 20);
        KEYS_DOWN.lock().clear();
        tap_ctrl_shift(&mut st, t + 30_000);
        assert_eq!(MODE.load(Ordering::Relaxed), !on);
        // Longer than a second is not a tap.
        for (vk, down, dt) in [(LCTRL, true, 0), (LSHIFT, true, 300), (LSHIFT, false, 900), (LCTRL, false, 1100)] {
            press(&mut st, vk, down, t + 60_000 + dt);
        }
        assert_eq!(MODE.load(Ordering::Relaxed), !on);
    }

    #[test]
    fn keys_reach_the_typist_only_in_vietnamese() {
        let _turn = TURN.lock();
        let (mut st, log) = state(CTRL_SHIFT, Some(KeyIn::Char('s')));
        assert!(!st.on_key(key(0x41), true, 0, || PLAIN));
        assert!(!st.on_key(key(0x41), false, 10, || PLAIN));
        // The typist replaced the word: the key is swallowed, its release is not.
        assert!(st.on_key(key(0x53), true, 20, || PLAIN));
        assert!(!st.on_key(key(0x53), false, 30, || PLAIN));
        assert!(!st.on_key(key(0x41), true, 40, || SHIFT));
        // Rollover: the next key goes down before the one before comes up.
        assert!(!st.on_key(key(0x42), true, 45, || PLAIN));
        assert!(!st.on_key(key(0x41), false, 50, || PLAIN));
        assert_eq!(log.lock().keys, [KeyIn::Char('a'), KeyIn::Char('s'), KeyIn::Char('A'), KeyIn::Char('b')]);
        assert_eq!(log.lock().resets, 0);
        // An arrow goes to the session, which drops the word.
        assert!(!st.on_key(key(0x25), true, 60, || PLAIN));
        assert_eq!(log.lock().keys.last(), Some(&KeyIn::Other));
        // Ctrl+S is a shortcut even though the typist would have swallowed s.
        assert!(!st.on_key(key(0x53), true, 70, || Mods { ctrl: true, ..PLAIN }));
        assert_eq!(counts(&log), (5, 1));

        // English: nothing is asked (not even the modifiers), one reset for the change.
        MODE.store(false, Ordering::Relaxed);
        assert!(!st.on_key(key(0x53), true, 80, || panic!("modifiers read in English mode")));
        assert!(!st.on_key(key(0x41), true, 90, || panic!("modifiers read in English mode")));
        assert_eq!(counts(&log), (5, 2));
    }

    #[test]
    fn tap_switches_the_mode_and_ends_the_word() {
        let _turn = TURN.lock();
        let (mut st, log) = state(CTRL_SHIFT, None);
        st.on_key(key(KEY_A), true, 0, || PLAIN);
        st.on_key(key(KEY_A), false, 5, || PLAIN);
        tap_ctrl_shift(&mut st, 100);
        assert!(!MODE.load(Ordering::Relaxed));
        // Remembered for this app; the hook's own switch is not carried to the next app.
        assert_eq!(apps::remembered("hook-test-one.exe"), Some(false));
        assert!(!CARRY.load(Ordering::Relaxed));
        st.on_key(key(KEY_A), true, 200, || PLAIN);
        st.on_key(key(KEY_A), false, 205, || PLAIN);
        assert_eq!(counts(&log), (1, 1));
        tap_ctrl_shift(&mut st, 2000);
        assert!(MODE.load(Ordering::Relaxed));
        st.on_key(key(0x42), true, 2400, || PLAIN);
        assert_eq!(log.lock().keys, [KeyIn::Char('a'), KeyIn::Char('b')]);
        assert_eq!(log.lock().resets, 2);
        // Ctrl+Shift+A is not the switch.
        st.on_key(key(0x42), false, 2405, || PLAIN);
        st.on_key(key(LCTRL), true, 4000, || PLAIN);
        st.on_key(key(LSHIFT), true, 4010, || PLAIN);
        st.on_key(key(KEY_A), true, 4020, || Mods { ctrl: true, shift: true, ..PLAIN });
        st.on_key(key(KEY_A), false, 4030, || PLAIN);
        st.on_key(key(LSHIFT), false, 4040, || PLAIN);
        st.on_key(key(LCTRL), false, 4050, || PLAIN);
        assert!(MODE.load(Ordering::Relaxed));
    }

    #[test]
    fn shortcut_with_a_key_switches_once_and_is_swallowed() {
        let _turn = TURN.lock();
        let (mut st, log) = state(ALT_Z, None);
        let alt = Mods { alt: true, ..PLAIN };
        let masks = MASKS.load(Ordering::Relaxed);
        assert!(st.on_key(key(KEY_Z), true, 0, || alt));
        assert!(!MODE.load(Ordering::Relaxed));
        // The lone Alt the app is left with must not open its menu.
        assert_eq!(MASKS.load(Ordering::Relaxed), masks + 1);
        // Held: it repeats, swallowed, without switching back.
        assert!(st.on_key(key(KEY_Z), true, 300, || alt));
        assert!(!MODE.load(Ordering::Relaxed));
        assert!(!st.on_key(key(KEY_Z), false, 320, || alt));
        assert!(st.on_key(key(KEY_Z), true, 600, || alt));
        assert!(MODE.load(Ordering::Relaxed));
        st.on_key(key(KEY_Z), false, 620, || alt);
        // A plain z is a letter; Ctrl+Alt+Z is another shortcut.
        assert!(!st.on_key(key(KEY_Z), true, 700, || PLAIN));
        assert_eq!(log.lock().keys, [KeyIn::Char('z')]);
        assert!(!st.on_key(key(KEY_Z), true, 800, || Mods { ctrl: true, ..alt }));
        assert!(MODE.load(Ordering::Relaxed));
        // The modifier tap is off with such a shortcut.
        st.on_key(key(KEY_Z), false, 810, || PLAIN);
        for (vk, down, t) in [(LCTRL, true, 3000), (LSHIFT, true, 3010), (LSHIFT, false, 3050), (LCTRL, false, 3060)] {
            st.on_key(key(vk), down, t, || PLAIN);
        }
        assert!(MODE.load(Ordering::Relaxed));
    }

    #[test]
    fn another_app_ends_the_word_and_brings_its_mode() {
        let _turn = TURN.lock();
        let (mut st, log) = state(CTRL_SHIFT, None);
        st.on_key(key(KEY_A), true, 0, || PLAIN);
        st.on_key(key(KEY_A), false, 5, || PLAIN);
        // English in window 1.
        tap_ctrl_shift(&mut st, 100);
        apps::remember("hook-test-two.exe", true);
        // Window 2 comes to the front: its Vietnamese is back before the key is typed.
        FG.store(2, Ordering::Relaxed);
        FOCUS.store(20, Ordering::Relaxed);
        assert!(!st.on_key(key(0x42), true, 1000, || PLAIN));
        assert!(MODE.load(Ordering::Relaxed));
        assert_eq!(log.lock().apps, ["hook-test-two.exe"]);
        assert_eq!(log.lock().keys, [KeyIn::Char('a'), KeyIn::Char('b')]);
        // Back in window 1: English again, nothing reaches the typist.
        FG.store(1, Ordering::Relaxed);
        FOCUS.store(10, Ordering::Relaxed);
        st.on_key(key(0x43), true, 2000, || panic!("modifiers read in English mode"));
        assert!(!MODE.load(Ordering::Relaxed));
        assert_eq!(log.lock().keys.len(), 2);

        // Switched from outside (the indicator): the app typed in next keeps the new mode.
        (env().set_mode)(true);
        assert!(CARRY.load(Ordering::Relaxed));
        FG.store(2, Ordering::Relaxed);
        st.on_key(key(0x44), true, 3000, || PLAIN);
        FG.store(1, Ordering::Relaxed);
        apps::remember("hook-test-one.exe", false);
        (env().set_mode)(false);
        (env().set_mode)(true);
        st.on_key(key(0x45), true, 4000, || PLAIN);
        assert!(MODE.load(Ordering::Relaxed));
        assert_eq!(apps::remembered("hook-test-one.exe"), Some(true));
    }

    #[test]
    fn another_control_ends_the_word_and_a_failed_lookup_does_not() {
        let _turn = TURN.lock();
        let (mut st, log) = state(CTRL_SHIFT, None);
        st.on_key(key(KEY_A), true, 0, || PLAIN);
        assert_eq!(log.lock().resets, 0);
        FOCUS.store(11, Ordering::Relaxed);
        st.on_key(key(KEY_A), true, 10, || PLAIN);
        assert_eq!(log.lock().resets, 1);
        // The lookup fails for a moment: the word goes on.
        FOCUS.store(0, Ordering::Relaxed);
        st.on_key(key(KEY_A), true, 20, || PLAIN);
        FOCUS.store(11, Ordering::Relaxed);
        st.on_key(key(KEY_A), true, 30, || PLAIN);
        assert_eq!(counts(&log), (4, 1));
    }

    #[test]
    fn game_and_password_box_get_nothing() {
        let _turn = TURN.lock();
        let (mut st, log) = state(CTRL_SHIFT, Some(KeyIn::Char('a')));
        FOCUS.store(12, Ordering::Relaxed);
        PASSWORD.store(true, Ordering::Relaxed);
        assert!(!st.on_key(key(KEY_A), true, 0, || panic!("modifiers read in a password box")));
        assert!(log.lock().keys.is_empty());
        // Out of the password box it types again.
        FOCUS.store(10, Ordering::Relaxed);
        PASSWORD.store(false, Ordering::Relaxed);
        assert!(st.on_key(key(KEY_A), true, 10, || PLAIN));
        st.on_key(key(KEY_A), false, 15, || PLAIN);

        // The game in front: no key is looked at, not even the switch.
        FG.store(3, Ordering::Relaxed);
        assert!(!st.on_key(key(KEY_A), true, 100, || panic!("modifiers read in a game")));
        st.on_key(key(KEY_A), false, 105, || PLAIN);
        for (vk, down, t) in [(LCTRL, true, 1000), (LSHIFT, true, 1010), (LSHIFT, false, 1050), (LCTRL, false, 1060)] {
            assert!(!st.on_key(key(vk), down, t, || panic!("modifiers read in a game")));
        }
        assert!(MODE.load(Ordering::Relaxed));
        assert_eq!(log.lock().keys, [KeyIn::Char('a')]);
        assert_eq!(apps::remembered("league of legends.exe"), None);
    }

    #[test]
    fn click_ends_the_word_and_new_settings_change_the_shortcut() {
        let _turn = TURN.lock();
        let (mut st, log) = state(CTRL_SHIFT, None);
        st.on_click();
        assert_eq!(log.lock().resets, 1);
        // Ctrl+Shift+click is not the switch.
        st.on_key(key(LCTRL), true, 0, || PLAIN);
        st.on_key(key(LSHIFT), true, 10, || PLAIN);
        st.on_click();
        st.on_key(key(LSHIFT), false, 20, || PLAIN);
        st.on_key(key(LCTRL), false, 30, || PLAIN);
        assert!(MODE.load(Ordering::Relaxed));

        *NEW_OPTS.lock() = Some(ImeOpts { shortcut: ALT_Z, ..ImeOpts::default() });
        OPTS_WAITING.store(true, Ordering::Release);
        assert!(st.on_key(key(KEY_Z), true, 1000, || Mods { alt: true, ..PLAIN }));
        assert!(!MODE.load(Ordering::Relaxed));
        assert!(NEW_OPTS.lock().is_none());
    }

    #[test]
    fn web_password_field_gets_nothing_and_is_asked_about_off_the_hook() {
        let _turn = TURN.lock();
        let (mut st, log) = state(CTRL_SHIFT, Some(KeyIn::Char('s')));
        // An editor never asks.
        st.on_key(key(KEY_A), true, 5000, || PLAIN);
        st.on_click();
        assert!(WEB_ASKS.lock().is_empty());
        *log.lock() = Log::default();

        // The browser comes to the front: asked once the focus has settled, and again (at once)
        // because nothing was asked for a while.
        FG.store(4, Ordering::Relaxed);
        FOCUS.store(40, Ordering::Relaxed);
        assert!(!st.on_key(key(KEY_A), true, 10_000, || PLAIN));
        assert_eq!(*WEB_ASKS.lock(), [WEB_SETTLE_MS, 0]);
        // Typing on: no question per key.
        assert!(st.on_key(key(0x53), true, 10_100, || PLAIN));
        assert_eq!(WEB_ASKS.lock().len(), 2);
        // A second later the answer is old.
        st.on_key(key(KEY_A), true, 11_200, || PLAIN);
        assert_eq!(*WEB_ASKS.lock(), [WEB_SETTLE_MS, 0, 0]);
        // A click, Tab and Enter move the focus: asked after a moment.
        st.on_click();
        st.on_key(key(0x09), true, 11_300, || PLAIN);
        st.on_key(key(0x0D), true, 11_400, || PLAIN);
        assert_eq!(WEB_ASKS.lock()[3..], [WEB_SETTLE_MS; 3]);

        // The answer comes: a password field. Keys pass, the word is dropped once.
        let before = counts(&log);
        WEB_PASSWORD.store(true, Ordering::Relaxed);
        assert!(!st.on_key(key(0x53), true, 11_500, || panic!("modifiers read in a password field")));
        assert!(!st.on_key(key(0x53), true, 11_600, || panic!("modifiers read in a password field")));
        assert_eq!(counts(&log), (before.0, before.1 + 1));
        // Out of it: typing again.
        WEB_PASSWORD.store(false, Ordering::Relaxed);
        assert!(st.on_key(key(0x53), true, 11_700, || PLAIN));
        assert_eq!(counts(&log), (before.0 + 1, before.1 + 2));

        // The same answer means nothing in an app that is not a browser.
        WEB_PASSWORD.store(true, Ordering::Relaxed);
        FG.store(1, Ordering::Relaxed);
        FOCUS.store(10, Ordering::Relaxed);
        assert!(st.on_key(key(0x53), true, 12_000, || PLAIN));
        WEB_PASSWORD.store(false, Ordering::Relaxed);
    }

    #[test]
    fn deaf_hooks_are_told_from_idle_ones() {
        // Every input passes a hook first: the two clocks agree.
        assert!(!hooks_look_dead(10_000, 10_000));
        assert!(!hooks_look_dead(10_015, 10_000));
        assert!(!hooks_look_dead(10_000 + DEAD_MS, 10_000));
        // Keys keep coming and no hook hears them.
        assert!(hooks_look_dead(10_001 + DEAD_MS, 10_000));
        assert!(hooks_look_dead(900_000, 10_000));
        // Nobody at the keyboard: the last input is older than the last event seen (a key of
        // Typing's own, or the stamp set when the hooks went in).
        assert!(!hooks_look_dead(10_000, 50_000));
        assert!(!hooks_look_dead(10_000, 10_000 + 3 * DEAD_MS));
        // The tick count wraps after 49 days.
        assert!(hooks_look_dead(DEAD_MS + 5, u32::MAX - 5));
        assert!(!hooks_look_dead(5, u32::MAX - 5));
        assert!(!hooks_look_dead(u32::MAX - 5, 5));
    }

    #[test]
    fn modifiers_are_followed_through_the_events() {
        let mut t = ModTrack::default();
        t.feed(LSHIFT, true);
        assert!(t.mods().shift);
        assert_eq!(t.shift(), send::Shift { left: true, right: false });
        // A letter changes nothing; its auto-repeat neither.
        t.feed(KEY_A, true);
        t.feed(KEY_A, true);
        assert_eq!(t.mods(), SHIFT);
        t.feed(RSHIFT, true);
        t.feed(LSHIFT, false);
        assert!(t.mods().shift);
        assert_eq!(t.shift(), send::Shift { left: false, right: true });
        t.feed(RSHIFT, false);
        assert_eq!(t.mods(), PLAIN);
        // The plain codes an injected key may carry.
        t.feed(0x10, true);
        t.feed(0x11, true);
        assert_eq!(t.mods(), Mods { shift: true, ctrl: true, ..PLAIN });
        t.feed(0x10, false);
        t.feed(0x11, false);
        t.feed(LALT, true);
        t.feed(0x5C, true);
        assert_eq!(t.mods(), Mods { alt: true, win: true, ..PLAIN });
        t.feed(LALT, false);
        t.feed(0x5C, false);
        // Caps Lock toggles on its press, not on its repeat or release.
        t.feed(0x14, true);
        t.feed(0x14, true);
        t.feed(0x14, false);
        assert_eq!(t.mods(), CAPS);
        t.feed(0x14, true);
        t.feed(0x14, false);
        assert_eq!(t.mods(), PLAIN);
    }

    #[test]
    fn the_keyboard_state_overrides_what_was_followed() {
        let mut t = ModTrack::default();
        // A release the hook never saw (an elevated window had the keyboard).
        t.feed(LCTRL, true);
        t.sync(|vk| vk == RSHIFT, true);
        assert_eq!(t.mods(), Mods { shift: true, caps: true, ..PLAIN });
        assert_eq!(t.shift(), send::Shift { left: false, right: true });
        t.sync(|_| false, false);
        assert_eq!(t.mods(), PLAIN);
        // Every side key is asked.
        let asked = std::cell::RefCell::new(Vec::new());
        t.sync(
            |vk| {
                asked.borrow_mut().push(vk);
                false
            },
            false,
        );
        assert_eq!(asked.into_inner(), [0xA0, 0xA1, 0xA2, 0xA3, 0xA4, 0xA5, 0x5B, 0x5C, 0x08]);
        // Backspace held, then let go; the keyboard's word for it.
        t.feed(0x08, true);
        assert!(t.back());
        t.feed(0x08, false);
        assert!(!t.back());
        t.sync(|vk| vk == 0x08, false);
        assert!(t.back());
        assert_eq!(t.mods(), PLAIN);
    }

    #[test]
    fn hook_times_fall_in_their_buckets() {
        assert_eq!(bucket_of(0), 0);
        assert_eq!(bucket_of(9), 0);
        assert_eq!(bucket_of(10), 1);
        assert_eq!(bucket_of(999), FINE - 1);
        assert_eq!(bucket_of(1000), FINE);
        assert_eq!(bucket_of(1999), FINE);
        assert_eq!(bucket_of(2000), FINE + 1);
        assert_eq!(bucket_of(10_000_000), FINE + COARSE);
        for us in [0, 5, 10, 250, 999, 1000, 1500, 29_999, 30_000] {
            assert!(bucket_top(bucket_of(us)) > us, "{us}");
        }
    }

    #[test]
    fn slow_hook_calls_are_counted() {
        let before = health();
        assert!(!book_call(300));
        assert!(!book_call(SLOW_MS * 1000));
        assert_eq!(health().slow_calls, before.slow_calls);
        assert!(book_call(SLOW_MS * 1000 + 1));
        assert!(book_call(45_000));
        let after = health();
        assert_eq!(after.slow_calls, before.slow_calls + 2);
        assert!(after.slowest_us >= 45_000);
        assert_eq!(after.reinstalls, before.reinstalls);
    }
}
