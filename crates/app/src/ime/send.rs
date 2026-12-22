//! Typing's output: replaces the word being typed in the focused program.
//!
//! [`replace`] turns "erase `backspaces` characters, then type `text`" into ONE `SendInput`
//! call, so nothing the user types can land in the middle of it. Every event carries [`TAG`] in
//! `dwExtraInfo`; the keyboard hook passes those through untouched.
//!
//! How the word is erased depends on the program in front ([`Strategy`], chosen from its exe
//! name by [`AppProfile::for_exe`]). The strategies are the fixes OpenKey and vnkey arrived at;
//! each says why it exists. [`build`] is pure (no Windows calls) and is what the tests check.
//!
//! Nothing here blocks: the only wait (putting the clipboard back after a paste) runs on a
//! thread of its own, so `replace` may be called from the hook thread.

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use parking_lot::Mutex;

/// `dwExtraInfo` of every event Typing injects ("ARKE"), in its low 32 bits; the high 32 bits
/// number the event (see [`Flight`]). The hook must let these through.
pub(crate) const TAG: usize = 0x4152_4B45;

/// Whether an event's `dwExtraInfo` says it is one of Typing's own.
pub(crate) fn is_ours(extra: usize) -> bool {
    extra as u64 & 0xFFFF_FFFF == TAG as u64
}

fn number_of(extra: usize) -> u32 {
    (extra as u64 >> 32) as u32
}

fn extra_for(number: u32) -> usize {
    (TAG as u64 | u64::from(number) << 32) as usize
}

/// Typing's own events that are on their way: injected, not yet seen by the hook.
///
/// The keys of one replacement go in as one `SendInput` batch, but a key the user presses while
/// that batch is still queued (fast typing, two or three keys rolled over, a busy machine) can
/// be ahead of it: its letter would land before the backspaces that were meant for the word in
/// front of it ("gox" + "a" typed in a burst came out as "goaõ"-like mixes). So every event
/// carries a number, the hook says which one it saw last ([`arrived`]), and while the last one
/// sent has not come by ([`in_flight`]) the hook swallows the user's keys and sends them again
/// behind the batch ([`resend`]), in the order they came. The same is done by UniKey and
/// OpenKey, which queue keys typed during their own sending.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Flight {
    /// Jobs handed to the sender thread and not sent yet.
    queued: u32,
    /// The number of the last event sent, and of the last one the hook saw.
    sent: u32,
    seen: u32,
    /// When the last one was sent (tick count, ms).
    sent_at: u32,
}

/// An event that does not come by in this long is taken as lost (another hook swallowed it).
pub(crate) const STALE_MS: u32 = 500;

impl Flight {
    /// Numbers `n` events about to be sent at `now`; returns the first. Booked before they go
    /// in: the hook may be called while `SendInput` runs.
    pub(crate) fn reserve(&mut self, n: u32, now: u32) -> u32 {
        let first = self.sent.wrapping_add(1);
        if n > 0 {
            self.sent = first.wrapping_add(n - 1);
            self.sent_at = now;
        }
        first
    }

    /// Only `count` of the `n` events from `first` went in.
    pub(crate) fn went_in(&mut self, first: u32, n: u32, count: u32) {
        if count < n {
            self.sent = first.wrapping_add(count).wrapping_sub(1);
        }
    }

    pub(crate) fn arrived(&mut self, number: u32) {
        self.seen = number;
    }

    pub(crate) fn busy(&self, now: u32) -> bool {
        self.queued > 0 || (self.sent != self.seen && now.wrapping_sub(self.sent_at) < STALE_MS)
    }
}

static FLIGHT: Mutex<Flight> = Mutex::new(Flight { queued: 0, sent: 0, seen: 0, sent_at: 0 });

/// The hook saw one of Typing's own events.
pub(crate) fn arrived(extra: usize) {
    FLIGHT.lock().arrived(number_of(extra));
}

/// Some of Typing's own events are still on their way (`now`: the tick count).
pub(crate) fn in_flight(now: u32) -> bool {
    FLIGHT.lock().busy(now)
}

/// The Shift keys and Backspace held at the point of the input stream where the next batch
/// goes in, as the hook follows them; unknown (the keyboard is asked) until the hook says.
static HELD: AtomicU8 = AtomicU8::new(0);
const HELD_KNOWN: u8 = 8;

pub(crate) fn set_held(shift: Shift, back: bool) {
    let bits = HELD_KNOWN | u8::from(shift.left) | u8::from(shift.right) << 1 | u8::from(back) << 2;
    HELD.store(bits, Ordering::Relaxed);
}

fn known_held() -> Option<(Shift, bool)> {
    let bits = HELD.load(Ordering::Relaxed);
    (bits & HELD_KNOWN != 0).then_some((Shift { left: bits & 1 != 0, right: bits & 2 != 0 }, bits & 4 != 0))
}

/// A Backspace the user still holds (rolled over into the next key) is let go first when the
/// batch presses Backspace itself: pressed again on top of the user's, the program takes it for
/// the key repeating, and Notepad drops a repeat that comes that fast ("Thuow", Backspace held
/// into "w", "r" gave "Thuử" instead of "Thử"). The user's own release that comes later is a
/// release of a key that is up, which changes nothing.
pub(crate) fn release_held_back(events: &mut Vec<Event>, back_held: bool) {
    if back_held && events.iter().any(|e| *e == Event::Key { vk: VK_BACK, up: false }) {
        events.insert(0, Event::Key { vk: VK_BACK, up: true });
    }
}

/// True while [`replace`] is inside `SendInput`.
static SENDING: AtomicBool = AtomicBool::new(false);

/// Whether Typing is injecting right now. A second way for the hook to know its own events:
/// remote desktops and virtual machines don't always keep `dwExtraInfo`, and when `replace`
/// runs on the hook's thread Windows calls the hook from inside `SendInput`.
pub(crate) fn is_sending() -> bool {
    SENDING.load(Ordering::Relaxed)
}

/// How the typed word is erased and rewritten in one kind of program.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Strategy {
    /// Backspace × n, then the text as `KEYEVENTF_UNICODE` characters.
    ///
    /// The default (UniKey's and OpenKey's too): Backspace and Unicode characters are understood
    /// by every Win32, WPF, Qt, Java and Electron text box, and one batch keeps their order.
    #[default]
    Direct,
    /// One Shift+Left, then the backspaces. For Chromium browsers (Chrome, Edge, Brave, Cốc Cốc).
    ///
    /// The address bar shows its completion as a selection after the typed letters ("g" →
    /// "g[oogle.com]"), and the first Backspace only removes that selection: "gox" came out as
    /// "goõ" instead of "gõ". The selection is anchored at its far end, so Shift+Left grows it
    /// over the last typed letter; the first Backspace then removes completion and letter
    /// together, and with one character to erase the new text simply replaces the selection. In
    /// a plain text box the same keys select one character and erase it, so nothing changes
    /// there. This is OpenKey's `vFixChromiumBrowser`; vnkey selects the whole word with
    /// Shift+Left instead, which is what breaks its typing while Shift is held. Here Shift is
    /// only pressed when the user isn't holding it, and at most one character is selected.
    SelectLeft,
    /// A narrow no-break space (U+202F) first, then one more Backspace. For Firefox and Excel.
    ///
    /// The same completion problem (Firefox's address bar, Excel's cell AutoComplete), but
    /// Shift+Left is unreliable in both: Firefox's selection isn't anchored like Chromium's, and
    /// in Excel it leaves the cell. Typing any character makes the program drop its completion;
    /// the extra Backspace removes that character again. This is OpenKey's
    /// `vFixRecommendBrowser` (`SendEmptyCharacter`), which vnkey copied for Firefox.
    EmptyChar,
    /// For consoles and terminals (conhost, Windows Terminal, cmd, PowerShell): what [`Direct`]
    /// sends, and never anything else.
    ///
    /// A terminal has no selection to replace (Shift+Left is passed to the shell as a key) and a
    /// paste would trip the shell's bracketed-paste and multi-line warnings, so no fix of the
    /// other strategies may be applied here, including the automatic paste for non-Unicode
    /// windows. Plain Backspace + Unicode characters is the path that works: Windows Terminal
    /// and conhost both turn `VK_PACKET` into key events carrying the character, which cmd's
    /// line editor and PSReadLine 2 (shipped with Windows 10 1809 and later) accept.
    ///
    /// vnkey writes the characters with `AttachConsole` + `WriteConsoleInputW` instead. That is
    /// left out on purpose: it fails for Windows Terminal (the window isn't a console client's),
    /// it splits Backspaces and characters over two channels that can arrive out of order, a
    /// process has only one console and Arke may be attached to the terminal that started it,
    /// and while attached Arke would receive that console's Ctrl+C and close events.
    ///
    /// [`Direct`]: Strategy::Direct
    Console,
    /// Backspaces, then the text through the clipboard (Ctrl+V). The clipboard is put back.
    ///
    /// For programs that can't take `KEYEVENTF_UNICODE`: a window with an ANSI window procedure
    /// gets each character converted to the system code page, and Vietnamese letters arrive as
    /// "?". [`replace`] detects that case by itself (`IsWindowUnicode` of the focused control)
    /// for any text that isn't plain ASCII; this variant is for listing a program by hand. Used
    /// only there: a paste is slower, touches the user's clipboard for a moment, and isn't
    /// understood by every program.
    Paste,
}

/// What [`replace`] needs to know about the program in front.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct AppProfile {
    /// How the word is erased and rewritten there.
    pub(crate) strategy: Strategy,
}

/// Chromium browsers with an address bar. `browser` is Cốc Cốc's (and Yandex's) exe name.
const CHROMIUM: [&str; 13] = [
    "chrome", "msedge", "brave", "browser", "coccoc", "opera", "opera_gx", "vivaldi", "chromium",
    "arc", "thorium", "whale", "iridium",
];
/// Firefox and its forks (Tor Browser runs as `firefox`), and Excel's cell AutoComplete.
const EMPTY_CHAR: [&str; 8] =
    ["firefox", "zen", "librewolf", "waterfox", "floorp", "palemoon", "mullvadbrowser", "excel"];
/// Console hosts, shells that own a classic console window, and terminal emulators.
const CONSOLES: [&str; 14] = [
    "cmd", "powershell", "pwsh", "windowsterminal", "wt", "conhost", "openconsole", "wsl", "bash",
    "alacritty", "wezterm-gui", "mintty", "putty", "kitty",
];

impl AppProfile {
    /// The profile for a program by its exe: "chrome.exe", any case; a full path works too.
    pub(crate) fn for_exe(exe: &str) -> Self {
        let name = exe.rsplit(['\\', '/']).next().unwrap_or(exe).to_ascii_lowercase();
        let stem = name.strip_suffix(".exe").unwrap_or(&name);
        let strategy = if CHROMIUM.contains(&stem) {
            Strategy::SelectLeft
        } else if EMPTY_CHAR.contains(&stem) {
            Strategy::EmptyChar
        } else if CONSOLES.contains(&stem) {
            Strategy::Console
        } else {
            Strategy::Direct
        };
        Self { strategy }
    }
}

/// Which Shift keys the user is holding while the word is replaced.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Shift {
    pub(crate) left: bool,
    pub(crate) right: bool,
}

impl Shift {
    const fn any(self) -> bool {
        self.left || self.right
    }
}

/// One keyboard event of a batch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Event {
    /// A virtual key going down or up.
    Key { vk: u16, up: bool },
    /// One UTF-16 unit as a `KEYEVENTF_UNICODE` event.
    Unicode { unit: u16, up: bool },
    /// The user's own key, sent again after the replacement with the scan code it came with.
    Again { key: Again, up: bool },
}

/// A key the hook swallowed and wants typed after the replacement (the Space that ended a
/// restored English word), as `KBDLLHOOKSTRUCT` gave it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Again {
    pub(crate) vk: u16,
    pub(crate) scan: u16,
    /// `LLKHF_EXTENDED`.
    pub(crate) extended: bool,
}

const VK_BACK: u16 = 0x08;
const VK_RETURN: u16 = 0x0D;
const VK_LEFT: u16 = 0x25;
const VK_V: u16 = 0x56;
const VK_LSHIFT: u16 = 0xA0;
const VK_RSHIFT: u16 = 0xA1;
const VK_LCONTROL: u16 = 0xA2;
/// The character [`Strategy::EmptyChar`] types and erases: a narrow no-break space.
const EMPTY: u16 = 0x202F;

fn tap(events: &mut Vec<Event>, vk: u16) {
    events.push(Event::Key { vk, up: false });
    events.push(Event::Key { vk, up: true });
}

fn tap_unit(events: &mut Vec<Event>, unit: u16) {
    events.push(Event::Unicode { unit, up: false });
    events.push(Event::Unicode { unit, up: true });
}

/// The events that erase `backspaces` characters before the caret and type `text`, in order.
///
/// With [`Strategy::Paste`] the text itself is not in the events: the caller puts it on the
/// clipboard first and the events end with Ctrl+V.
pub(crate) fn build(backspaces: usize, text: &str, strategy: Strategy, shift: Shift) -> Vec<Event> {
    let mut events = Vec::with_capacity(backspaces * 2 + text.len() * 2 + 8);
    let mut erase = backspaces;
    let mut lifted = false;
    match strategy {
        Strategy::SelectLeft if erase > 0 => {
            // Shift is pressed only when it isn't already down: releasing it here would turn the
            // rest of a word typed with Shift held into lower case.
            if !shift.any() {
                events.push(Event::Key { vk: VK_LSHIFT, up: false });
            }
            tap(&mut events, VK_LEFT);
            if !shift.any() {
                events.push(Event::Key { vk: VK_LSHIFT, up: true });
            }
            // One character to erase and something to type: the text replaces the selection.
            // Otherwise the first Backspace removes the selection, which is one character too.
            if erase == 1 && !text.is_empty() {
                erase = 0;
            }
        }
        Strategy::EmptyChar if erase > 0 => {
            // Firefox's address bar loses a Backspace pressed with Shift down ("VIEETJ" typed
            // with Shift held gave "VIEỆT"): a held Shift is let go for the erasing and pressed
            // again right after, inside this one batch, so no key of the user's falls between.
            set_shift(&mut events, shift, true);
            lifted = shift.any();
            tap_unit(&mut events, EMPTY);
            erase += 1;
        }
        _ => {}
    }
    for _ in 0..erase {
        tap(&mut events, VK_BACK);
    }
    if lifted {
        set_shift(&mut events, shift, false);
    }
    if strategy == Strategy::Paste {
        if !text.is_empty() {
            paste_chord(&mut events, shift);
        }
        return events;
    }
    let mut units = [0u16; 2];
    for c in text.chars() {
        match c {
            // A line break inside an abbreviation's text: programs ignore a typed U+000A.
            '\n' => tap(&mut events, VK_RETURN),
            '\r' => {}
            // A character outside the BMP is two events pairs, high surrogate first; the
            // program joins them like the halves an IME or the emoji panel sends.
            _ => {
                for &unit in c.encode_utf16(&mut units).iter() {
                    tap_unit(&mut events, unit);
                }
            }
        }
    }
    events
}

/// Ctrl+V. A held Shift is released around it and pressed again (Ctrl+Shift+V means something
/// else, or nothing); the batch can't be interleaved with real keys, so the user's Shift ends
/// exactly as it was.
fn paste_chord(events: &mut Vec<Event>, shift: Shift) {
    set_shift(events, shift, true);
    events.push(Event::Key { vk: VK_LCONTROL, up: false });
    tap(events, VK_V);
    events.push(Event::Key { vk: VK_LCONTROL, up: true });
    set_shift(events, shift, false);
}

/// Lets go of (`up`) or presses again the Shift keys the user holds.
fn set_shift(events: &mut Vec<Event>, shift: Shift, up: bool) {
    for (held, vk) in [(shift.left, VK_LSHIFT), (shift.right, VK_RSHIFT)] {
        if held {
            events.push(Event::Key { vk, up });
        }
    }
}

/// Erases `backspaces` characters before the caret of the focused program and types `text`.
///
/// One `SendInput` call, made by the sender thread (see [`queue`]): returns false only when that
/// thread is gone. When Windows takes none or only part of the events (nothing in front, the
/// input desktop locked away) [`take_lost`] says so at the next key.
pub(crate) fn replace(backspaces: usize, text: &str, profile: &AppProfile) -> bool {
    replace_then(backspaces, text, profile, None)
}

/// [`replace`], then `key` pressed and released, all in the same batch: for a key the hook
/// swallowed that must land after the replacement (a word restored or expanded at Space, Enter
/// or punctuation). Sending it in a call of its own would let a fast next key slip in between.
#[cfg(windows)]
pub(crate) fn replace_then(backspaces: usize, text: &str, profile: &AppProfile, key: Option<Again>) -> bool {
    if backspaces == 0 && text.is_empty() && key.is_none() {
        return true;
    }
    // The Shift held at this point of the input stream, as the hook follows it now.
    let (shift, back) = known_held().unwrap_or_else(|| (win::held_shift(), false));
    queue(Job::Replace { backspaces, text: text.to_string(), strategy: profile.strategy, key, shift, back })
}

/// What the sender thread is asked to type.
#[cfg(windows)]
enum Job {
    Replace { backspaces: usize, text: String, strategy: Strategy, key: Option<Again>, shift: Shift, back: bool },
    Events(Vec<Event>),
}

/// The events of a replacement, the strategy settled at the moment they are sent.
#[cfg(windows)]
fn replacement(backspaces: usize, text: &str, strategy: Strategy, key: Option<Again>, shift: Shift, back: bool) -> Vec<Event> {
    let mut strategy = strategy;
    // A window that can't take Unicode characters (see `Strategy::Paste`). ASCII always fits.
    if matches!(strategy, Strategy::Direct | Strategy::SelectLeft | Strategy::EmptyChar)
        && !text.is_ascii()
        && win::focus_is_ansi()
    {
        strategy = Strategy::Paste;
    }
    // The clipboard is busy or holds more than is worth copying: type the characters anyway.
    if strategy == Strategy::Paste && (text.is_empty() || !clipboard::stage(text)) {
        strategy = Strategy::Direct;
    }
    let mut events = build(backspaces, text, strategy, shift);
    release_held_back(&mut events, back);
    if let Some(key) = key {
        events.push(Event::Again { key, up: false });
        events.push(Event::Again { key, up: true });
    }
    events
}

/// A batch Windows did not take whole since the last call.
static LOST: AtomicBool = AtomicBool::new(false);

/// Whether a batch went missing since the last call: the word in the app is then not what the
/// session thinks.
pub(crate) fn take_lost() -> bool {
    LOST.load(Ordering::Relaxed) && LOST.swap(false, Ordering::Relaxed)
}

/// Hands a job to the sender thread, which makes the `SendInput` calls one after the other in
/// the order they were asked for. The hook procedure only queues: a `SendInput` call takes up
/// to a millisecond or two, and Windows drops a hook that keeps keys waiting. The job counts as
/// on its way ([`in_flight`]) from now, so the user's next keys queue behind it.
#[cfg(windows)]
fn queue(job: Job) -> bool {
    use std::sync::OnceLock;
    use std::sync::mpsc::{Sender, channel};
    static QUEUE: OnceLock<Option<Sender<Job>>> = OnceLock::new();
    let tx = QUEUE.get_or_init(|| {
        let (tx, rx) = channel::<Job>();
        std::thread::Builder::new()
            .name("ime-send".into())
            .spawn(move || {
                crate::platform::sys::refuse_thread_throttling();
                win::first_in_line();
                while let Ok(job) = rx.recv() {
                    let events = match job {
                        Job::Replace { backspaces, text, strategy, key, shift, back } => {
                            replacement(backspaces, &text, strategy, key, shift, back)
                        }
                        Job::Events(events) => events,
                    };
                    if !win::inject(&events, true) {
                        LOST.store(true, Ordering::Relaxed);
                    }
                }
            })
            .ok()
            .map(|_| tx)
    });
    let Some(tx) = tx else { return false };
    FLIGHT.lock().queued += 1;
    if tx.send(job).is_err() {
        let mut flight = FLIGHT.lock();
        flight.queued = flight.queued.saturating_sub(1);
        return false;
    }
    true
}

/// Sends `events` as one batch, behind everything queued before.
#[cfg(windows)]
pub(crate) fn send_events(events: &[Event]) -> bool {
    queue(Job::Events(events.to_vec()))
}

/// A key event of the user's, swallowed by the hook, sent again (tagged) so that it lands
/// behind Typing's events still on their way. `VK_PACKET` (someone's Unicode character) goes
/// again as that character.
#[cfg(windows)]
pub(crate) fn resend(vk: u16, scan: u16, extended: bool, up: bool) -> bool {
    const VK_PACKET: u16 = 0xE7;
    let event = if vk == VK_PACKET {
        Event::Unicode { unit: scan, up }
    } else {
        Event::Again { key: Again { vk, scan, extended }, up }
    };
    queue(Job::Events(vec![event]))
}

/// Arke only types on Windows.
#[cfg(not(windows))]
pub(crate) fn replace_then(_backspaces: usize, _text: &str, _profile: &AppProfile, _key: Option<Again>) -> bool {
    false
}

/// Scan code and extended flag of the keys [`build`] uses, so programs that read scan codes
/// (games, remote desktops) see real keys.
const fn scan_of(vk: u16) -> (u16, bool) {
    match vk {
        VK_BACK => (0x0E, false),
        VK_RETURN => (0x1C, false),
        // Without the extended flag this is numpad 4, which types "4" when Num Lock is on.
        VK_LEFT => (0x4B, true),
        VK_V => (0x2F, false),
        VK_LSHIFT => (0x2A, false),
        VK_RSHIFT => (0x36, false),
        VK_LCONTROL => (0x1D, false),
        _ => (0, false),
    }
}

#[cfg(windows)]
mod win {
    use std::sync::atomic::Ordering;

    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT,
        KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, SendInput, VIRTUAL_KEY,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GUITHREADINFO, GetForegroundWindow, GetGUIThreadInfo, GetWindowThreadProcessId,
        IsWindowUnicode,
    };

    use windows::Win32::System::SystemInformation::GetTickCount;

    use super::{Again, Event, FLIGHT, SENDING, Shift, VK_LSHIFT, VK_RSHIFT, extra_for, scan_of};

    pub(super) fn to_input(event: Event, extra: usize) -> INPUT {
        let (vk, scan, flags) = match event {
            Event::Key { vk, up } | Event::Again { key: Again { vk, .. }, up } => {
                let (scan, extended) = match event {
                    Event::Again { key, .. } => (key.scan, key.extended),
                    _ => scan_of(vk),
                };
                let mut flags = 0;
                if extended {
                    flags |= KEYEVENTF_EXTENDEDKEY.0;
                }
                if up {
                    flags |= KEYEVENTF_KEYUP.0;
                }
                (vk, scan, flags)
            }
            // wVk must be 0: Windows delivers the unit as VK_PACKET.
            Event::Unicode { unit, up } => {
                (0, unit, if up { KEYEVENTF_UNICODE.0 | KEYEVENTF_KEYUP.0 } else { KEYEVENTF_UNICODE.0 })
            }
        };
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(vk),
                    wScan: scan,
                    dwFlags: KEYBD_EVENT_FLAGS(flags),
                    time: 0,
                    dwExtraInfo: extra,
                },
            },
        }
    }

    /// The sender thread goes first, also when every core is busy: the user's keys wait for it.
    pub(super) fn first_in_line() {
        use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL};
        // SAFETY: the current thread's pseudo handle.
        let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL) };
    }

    /// The whole batch in one call: Windows guarantees no other input lands inside it. Every
    /// event is numbered, and the batch booked as on its way (see `Flight`); `dequeued`: it was
    /// a queued job, no longer waiting.
    pub(super) fn inject(events: &[Event], dequeued: bool) -> bool {
        let n = events.len() as u32;
        let first = {
            let mut flight = FLIGHT.lock();
            if dequeued {
                flight.queued = flight.queued.saturating_sub(1);
            }
            // SAFETY: no arguments.
            flight.reserve(n, unsafe { GetTickCount() })
        };
        if events.is_empty() {
            return true;
        }
        let inputs: Vec<INPUT> = events
            .iter()
            .enumerate()
            .map(|(i, e)| to_input(*e, extra_for(first.wrapping_add(i as u32))))
            .collect();
        SENDING.store(true, Ordering::Relaxed);
        // SAFETY: a slice of whole INPUT structs and their size.
        let sent = unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
        SENDING.store(false, Ordering::Relaxed);
        FLIGHT.lock().went_in(first, n, sent);
        sent as usize == inputs.len()
    }

    fn is_down(vk: u16) -> bool {
        // SAFETY: only reads the key state.
        unsafe { GetAsyncKeyState(i32::from(vk)) < 0 }
    }

    pub(super) fn held_shift() -> Shift {
        Shift { left: is_down(VK_LSHIFT), right: is_down(VK_RSHIFT) }
    }

    /// Whether the control with the keyboard focus has an ANSI window procedure.
    pub(super) fn focus_is_ansi() -> bool {
        // SAFETY: no arguments.
        let front = unsafe { GetForegroundWindow() };
        if front.0.is_null() {
            return false;
        }
        // SAFETY: a stale handle returns 0.
        let thread = unsafe { GetWindowThreadProcessId(front, None) };
        let mut info = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        // SAFETY: `info` is ours and says its size.
        let focus = if thread != 0 && unsafe { GetGUIThreadInfo(thread, &mut info) }.is_ok() {
            info.hwndFocus
        } else {
            front
        };
        let target = if focus.0.is_null() { front } else { focus };
        // SAFETY: a stale handle returns false, which reads as ANSI; such a window takes no
        // input either way.
        !unsafe { IsWindowUnicode(target) }.as_bool()
    }
}

/// [`Strategy::Paste`]'s clipboard: the text goes on it marked "don't record", and what was
/// there comes back shortly after the program has pasted.
#[cfg(windows)]
mod clipboard {
    use std::time::Duration;

    use parking_lot::Mutex;
    use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData,
        GetClipboardSequenceNumber, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
    };
    use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock};
    use windows::core::w;

    const CF_UNICODETEXT: u32 = 13;
    /// More than this on the clipboard (a large picture) isn't copied aside; no paste then.
    const MAX_SAVED_BYTES: usize = 16 << 20;
    /// How long the program gets to read the pasted text before the old content returns. Each
    /// further paste starts the wait again, so a run of words costs one restore.
    const RESTORE_AFTER: Duration = Duration::from_millis(350);

    /// The user's clipboard, as (format, bytes).
    type Saved = Vec<(u32, Vec<u8>)>;

    struct Pending {
        /// What to put back; none when nothing of ours is on the clipboard.
        saved: Option<Saved>,
        /// The clipboard's sequence number after our last write: a different one means someone
        /// copied since, and their content stays.
        sequence: u32,
        /// Counts pastes, so only the last one's timer restores.
        generation: u64,
    }

    static PENDING: Mutex<Pending> = Mutex::new(Pending { saved: None, sequence: 0, generation: 0 });

    /// The open clipboard, closed on drop.
    struct Opened;

    impl Opened {
        /// A few quick tries: another program may hold it for a moment, and the caller may be
        /// the keyboard hook, which can't wait long.
        fn new() -> Option<Self> {
            for attempt in 0..4u64 {
                // SAFETY: no owner window; data set this way stays valid after closing.
                if unsafe { OpenClipboard(None) }.is_ok() {
                    return Some(Self);
                }
                std::thread::sleep(Duration::from_millis(1 + attempt));
            }
            None
        }
    }

    impl Drop for Opened {
        fn drop(&mut self) {
            // SAFETY: this thread opened it.
            let _ = unsafe { CloseClipboard() };
        }
    }

    /// Formats whose handle is a block of memory. Bitmaps, metafiles, palettes and the private
    /// and GDI ranges hold other kinds of handles; Windows rebuilds `CF_BITMAP` from the DIB.
    pub(super) fn is_memory_format(format: u32) -> bool {
        !(matches!(format, 2 | 3 | 9 | 14 | 0x80 | 0x82 | 0x83 | 0x8E) || (0x200..=0x3FF).contains(&format))
    }

    /// Copies the open clipboard aside. None when it holds more than [`MAX_SAVED_BYTES`].
    fn snapshot() -> Option<Saved> {
        let mut saved = Saved::new();
        let mut total = 0usize;
        let mut format = 0u32;
        loop {
            // SAFETY: the clipboard is open on this thread.
            format = unsafe { EnumClipboardFormats(format) };
            if format == 0 {
                return Some(saved);
            }
            if !is_memory_format(format) {
                continue;
            }
            // SAFETY: the clipboard is open; the handle stays the clipboard's.
            let Ok(handle) = (unsafe { GetClipboardData(format) }) else { continue };
            let memory = HGLOBAL(handle.0);
            // SAFETY: a handle that isn't a memory block gives 0.
            let size = unsafe { GlobalSize(memory) };
            if size == 0 {
                continue;
            }
            total += size;
            if total > MAX_SAVED_BYTES {
                return None;
            }
            // SAFETY: a memory block of the clipboard; unlocked below.
            let ptr = unsafe { GlobalLock(memory) }.cast::<u8>();
            if ptr.is_null() {
                continue;
            }
            // SAFETY: the block is `size` bytes and stays locked while it is copied.
            let bytes = unsafe { std::slice::from_raw_parts(ptr, size) }.to_vec();
            // SAFETY: pairs with the lock.
            let _ = unsafe { GlobalUnlock(memory) };
            saved.push((format, bytes));
        }
    }

    /// Puts one format on the open, emptied clipboard.
    fn set_bytes(format: u32, bytes: &[u8]) -> bool {
        // SAFETY: allocates movable memory, freed below unless the clipboard takes it.
        let Ok(memory) = (unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1)) }) else {
            return false;
        };
        // SAFETY: just allocated; unlocked below.
        let ptr = unsafe { GlobalLock(memory) }.cast::<u8>();
        if !ptr.is_null() {
            // SAFETY: the block has room for `bytes` and can't overlap it.
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len()) };
            // SAFETY: pairs with the lock.
            let _ = unsafe { GlobalUnlock(memory) };
            // SAFETY: the clipboard is open on this thread and owns the memory on success.
            if unsafe { SetClipboardData(format, Some(HANDLE(memory.0))) }.is_ok() {
                return true;
            }
        }
        // SAFETY: still ours: the clipboard did not take it.
        let _ = unsafe { GlobalFree(Some(memory)) };
        false
    }

    /// Puts `text` on the clipboard for the Ctrl+V that follows, keeping what was there for
    /// [`restore`]. False when the clipboard can't be used; nothing has changed then.
    pub(super) fn stage(text: &str) -> bool {
        let mut pending = PENDING.lock();
        let Some(open) = Opened::new() else { return false };
        // SAFETY: only reads a counter.
        let now = unsafe { GetClipboardSequenceNumber() };
        // Our own text from the previous word is still there: the user's content is already
        // saved, and a snapshot now would save our text in its place.
        if pending.saved.is_none() || pending.sequence != now {
            let Some(saved) = snapshot() else { return false };
            pending.saved = Some(saved);
        }
        // SAFETY: the clipboard is open on this thread.
        if unsafe { EmptyClipboard() }.is_err() {
            pending.saved = None;
            return false;
        }
        let wide: Vec<u8> = text.encode_utf16().chain(Some(0)).flat_map(u16::to_le_bytes).collect();
        let ok = set_bytes(CF_UNICODETEXT, &wide);
        // Clipboard histories (Windows' Win+V, Arke's Clip) must not record every word.
        for name in [
            w!("ExcludeClipboardContentFromMonitorProcessing"),
            w!("CanIncludeInClipboardHistory"),
            w!("CanUploadToCloudClipboard"),
        ] {
            // SAFETY: a constant, NUL-terminated name.
            let format = unsafe { RegisterClipboardFormatW(name) };
            if format != 0 {
                set_bytes(format, &0u32.to_le_bytes());
            }
        }
        drop(open);
        // SAFETY: only reads a counter.
        pending.sequence = unsafe { GetClipboardSequenceNumber() };
        pending.generation += 1;
        let generation = pending.generation;
        drop(pending);
        // Without the thread the user's clipboard would stay replaced: the next paste, or a
        // copy of theirs, sorts it out.
        let _ = std::thread::Builder::new().name("ime-clipboard".into()).spawn(move || {
            std::thread::sleep(RESTORE_AFTER);
            restore(generation);
        });
        ok
    }

    /// Puts the user's clipboard back, unless a later paste took over or they copied meanwhile.
    /// The lock is held to the end: a paste starting now must not take our text for theirs.
    fn restore(generation: u64) {
        for _ in 0..5 {
            let mut pending = PENDING.lock();
            if pending.generation != generation || pending.saved.is_none() {
                return;
            }
            // SAFETY: only reads a counter.
            if unsafe { GetClipboardSequenceNumber() } != pending.sequence {
                pending.saved = None;
                return;
            }
            if let Some(_open) = Opened::new() {
                let saved = pending.saved.take().unwrap_or_default();
                // SAFETY: the clipboard is open on this thread.
                if unsafe { EmptyClipboard() }.is_ok() {
                    for (format, bytes) in &saved {
                        set_bytes(*format, bytes);
                    }
                }
                return;
            }
            // Another program holds the clipboard: try again shortly.
            drop(pending);
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: Shift = Shift { left: false, right: false };
    const LEFT_HELD: Shift = Shift { left: true, right: false };

    fn key(vk: u16) -> [Event; 2] {
        [Event::Key { vk, up: false }, Event::Key { vk, up: true }]
    }

    fn unit(unit: u16) -> [Event; 2] {
        [Event::Unicode { unit, up: false }, Event::Unicode { unit, up: true }]
    }

    fn typed(text: &str) -> Vec<Event> {
        text.encode_utf16().flat_map(unit).collect()
    }

    fn backspaces(events: &[Event]) -> usize {
        events.iter().filter(|e| matches!(e, Event::Key { vk: VK_BACK, up: false })).count()
    }

    #[test]
    fn direct_is_backspaces_then_the_text() {
        let events = build(2, "ờ", Strategy::Direct, NONE);
        let mut want = Vec::new();
        want.extend(key(VK_BACK));
        want.extend(key(VK_BACK));
        want.extend(unit(0x1EDD));
        assert_eq!(events, want);
    }

    #[test]
    fn counts_are_two_events_per_backspace_and_per_unit() {
        let text = "tiếng Việt";
        let events = build(5, text, Strategy::Direct, NONE);
        assert_eq!(events.len(), 5 * 2 + text.encode_utf16().count() * 2);
        assert_eq!(backspaces(&events), 5);
        // All backspaces come before the first character.
        let first_char = events.iter().position(|e| matches!(e, Event::Unicode { .. })).unwrap();
        assert_eq!(first_char, 10);
        assert_eq!(events[first_char..], typed(text));
    }

    #[test]
    fn only_text_or_only_backspaces() {
        assert_eq!(build(0, "a", Strategy::Direct, NONE), unit(u16::from(b'a')));
        assert_eq!(build(1, "", Strategy::Direct, NONE), key(VK_BACK));
        assert!(build(0, "", Strategy::Direct, NONE).is_empty());
    }

    #[test]
    fn a_character_outside_the_bmp_is_high_then_low_surrogate() {
        let events = build(0, "😀", Strategy::Direct, NONE);
        let mut want = Vec::new();
        want.extend(unit(0xD83D));
        want.extend(unit(0xDE00));
        assert_eq!(events, want);
        // Precomposed and combining forms pass as they are.
        assert_eq!(build(0, "e\u{0302}", Strategy::Direct, NONE), typed("e\u{0302}"));
    }

    #[test]
    fn a_line_break_is_the_enter_key() {
        let events = build(0, "a\r\nb", Strategy::Direct, NONE);
        let mut want = Vec::new();
        want.extend(unit(u16::from(b'a')));
        want.extend(key(VK_RETURN));
        want.extend(unit(u16::from(b'b')));
        assert_eq!(events, want);
    }

    #[test]
    fn chromium_selects_one_character_and_types_over_it() {
        // "gox" in the address bar: one character to erase, the text replaces the selection.
        let events = build(1, "õ", Strategy::SelectLeft, NONE);
        let mut want = vec![Event::Key { vk: VK_LSHIFT, up: false }];
        want.extend(key(VK_LEFT));
        want.push(Event::Key { vk: VK_LSHIFT, up: true });
        want.extend(unit(0x00F5));
        assert_eq!(events, want);
        assert_eq!(backspaces(&events), 0);
    }

    #[test]
    fn chromium_keeps_every_backspace_when_more_is_erased() {
        // The first backspace removes the selection (one character), the others one each.
        let events = build(3, "ướ", Strategy::SelectLeft, NONE);
        assert_eq!(events[..4], [
            Event::Key { vk: VK_LSHIFT, up: false },
            Event::Key { vk: VK_LEFT, up: false },
            Event::Key { vk: VK_LEFT, up: true },
            Event::Key { vk: VK_LSHIFT, up: true },
        ]);
        assert_eq!(backspaces(&events), 3);
        assert_eq!(events[10..], typed("ướ"));
        // Nothing to type: the one backspace must remove the selection.
        assert_eq!(backspaces(&build(1, "", Strategy::SelectLeft, NONE)), 1);
        // Nothing to erase: no selection is made.
        assert_eq!(build(0, "a", Strategy::SelectLeft, NONE), unit(u16::from(b'a')));
    }

    #[test]
    fn chromium_leaves_a_held_shift_alone() {
        for shift in [LEFT_HELD, Shift { left: false, right: true }] {
            let events = build(1, "Õ", Strategy::SelectLeft, shift);
            let mut want = Vec::new();
            want.extend(key(VK_LEFT));
            want.extend(unit(0x00D5));
            assert_eq!(events, want);
        }
    }

    #[test]
    fn firefox_types_an_empty_character_and_erases_one_more() {
        let events = build(1, "õ", Strategy::EmptyChar, NONE);
        let mut want = Vec::new();
        want.extend(unit(EMPTY));
        want.extend(key(VK_BACK));
        want.extend(key(VK_BACK));
        want.extend(unit(0x00F5));
        assert_eq!(events, want);
        // Nothing to erase: nothing to fix.
        assert_eq!(build(0, "a", Strategy::EmptyChar, NONE), unit(u16::from(b'a')));
    }

    #[test]
    fn firefox_erases_without_a_held_shift_and_puts_it_back() {
        let events = build(1, "Ê", Strategy::EmptyChar, LEFT_HELD);
        let mut want = vec![Event::Key { vk: VK_LSHIFT, up: true }];
        want.extend(unit(EMPTY));
        want.extend(key(VK_BACK));
        want.extend(key(VK_BACK));
        want.push(Event::Key { vk: VK_LSHIFT, up: false });
        want.extend(unit(0x00CA));
        assert_eq!(events, want);
        // Nothing to erase: Shift is left alone.
        assert_eq!(build(0, "A", Strategy::EmptyChar, LEFT_HELD), unit(u16::from(b'A')));
    }

    #[test]
    fn console_is_plain_backspaces_and_characters() {
        for shift in [NONE, LEFT_HELD] {
            assert_eq!(build(2, "ệ", Strategy::Console, shift), build(2, "ệ", Strategy::Direct, NONE));
        }
    }

    #[test]
    fn paste_is_backspaces_then_ctrl_v_without_the_text() {
        let events = build(2, "ệ", Strategy::Paste, NONE);
        let mut want = Vec::new();
        want.extend(key(VK_BACK));
        want.extend(key(VK_BACK));
        want.push(Event::Key { vk: VK_LCONTROL, up: false });
        want.extend(key(VK_V));
        want.push(Event::Key { vk: VK_LCONTROL, up: true });
        assert_eq!(events, want);
        // Nothing to paste: only the backspaces.
        assert_eq!(build(1, "", Strategy::Paste, NONE), key(VK_BACK));
    }

    #[test]
    fn paste_lifts_a_held_shift_and_puts_it_back() {
        let events = build(0, "Ệ", Strategy::Paste, Shift { left: true, right: true });
        assert_eq!(events, [
            Event::Key { vk: VK_LSHIFT, up: true },
            Event::Key { vk: VK_RSHIFT, up: true },
            Event::Key { vk: VK_LCONTROL, up: false },
            Event::Key { vk: VK_V, up: false },
            Event::Key { vk: VK_V, up: true },
            Event::Key { vk: VK_LCONTROL, up: true },
            Event::Key { vk: VK_LSHIFT, up: false },
            Event::Key { vk: VK_RSHIFT, up: false },
        ]);
    }

    /// No key is left down and none is released twice, whatever the strategy; a Shift the user
    /// holds ends down.
    #[test]
    fn every_batch_leaves_the_keyboard_as_it_found_it() {
        let strategies =
            [Strategy::Direct, Strategy::SelectLeft, Strategy::EmptyChar, Strategy::Console, Strategy::Paste];
        for strategy in strategies {
            for shift in [NONE, LEFT_HELD, Shift { left: true, right: true }] {
                for n in 0..4 {
                    for text in ["", "a", "ướ😀\n"] {
                        let mut down: Vec<Event> = Vec::new();
                        if shift.left {
                            down.push(Event::Key { vk: VK_LSHIFT, up: false });
                        }
                        if shift.right {
                            down.push(Event::Key { vk: VK_RSHIFT, up: false });
                        }
                        let held = down.clone();
                        for event in build(n, text, strategy, shift) {
                            let (pressed, up) = match event {
                                Event::Key { vk, up } => (Event::Key { vk, up: false }, up),
                                Event::Unicode { unit, up } => (Event::Unicode { unit, up: false }, up),
                                Event::Again { key, up } => (Event::Again { key, up: false }, up),
                            };
                            if up {
                                let at = down.iter().position(|e| *e == pressed);
                                assert!(at.is_some(), "{strategy:?} {n} {text:?}: {event:?} released but not down");
                                down.remove(at.unwrap());
                            } else {
                                assert!(!down.contains(&pressed), "{strategy:?} {n} {text:?}: {event:?} pressed twice");
                                down.push(pressed);
                            }
                        }
                        assert_eq!(down, held, "{strategy:?} {n} {text:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn profiles_by_exe_name() {
        let strategy = |exe: &str| AppProfile::for_exe(exe).strategy;
        for exe in ["chrome.exe", "msedge.exe", "brave.exe", "browser.exe", "CHROME.EXE", "coccoc"] {
            assert_eq!(strategy(exe), Strategy::SelectLeft, "{exe}");
        }
        // The owner's browser (Thorium) and the other Chromium ones by name.
        for exe in ["thorium.exe", "Thorium.exe", "vivaldi.exe", "opera.exe", "opera_gx.exe", "chromium.exe"] {
            assert_eq!(strategy(exe), Strategy::SelectLeft, "{exe}");
        }
        for exe in ["firefox.exe", "zen.exe", "EXCEL.EXE"] {
            assert_eq!(strategy(exe), Strategy::EmptyChar, "{exe}");
        }
        for exe in ["conhost.exe", "WindowsTerminal.exe", "powershell.exe", "pwsh.exe", "cmd.exe"] {
            assert_eq!(strategy(exe), Strategy::Console, "{exe}");
        }
        for exe in ["notepad.exe", "WINWORD.EXE", "Code.exe", "Zalo.exe", "", "chrome_proxy.exe"] {
            assert_eq!(strategy(exe), Strategy::Direct, "{exe}");
        }
        assert_eq!(strategy(r"C:\Program Files\Google\Chrome\Application\chrome.exe"), Strategy::SelectLeft);
        assert_eq!(AppProfile::default().strategy, Strategy::Direct);
    }

    #[test]
    fn a_backspace_the_user_holds_is_let_go_before_the_batch_presses_it() {
        let mut events = build(2, "ư", Strategy::Direct, NONE);
        let plain = events.clone();
        release_held_back(&mut events, true);
        assert_eq!(events[0], Event::Key { vk: VK_BACK, up: true });
        assert_eq!(events[1..], plain[..]);
        // Not held, or no Backspace in the batch: nothing changes.
        let mut events = plain.clone();
        release_held_back(&mut events, false);
        assert_eq!(events, plain);
        let mut events = build(0, "a", Strategy::Direct, NONE);
        release_held_back(&mut events, true);
        assert_eq!(events, build(0, "a", Strategy::Direct, NONE));
        // Chromium with one character: the text types over the selection, no Backspace.
        let mut events = build(1, "õ", Strategy::SelectLeft, NONE);
        release_held_back(&mut events, true);
        assert_eq!(events, build(1, "õ", Strategy::SelectLeft, NONE));
    }

    #[test]
    fn own_events_are_told_by_the_tag_whatever_their_number() {
        for n in [0, 1, 0x1234, u32::MAX] {
            assert!(is_ours(extra_for(n)));
            assert_eq!(number_of(extra_for(n)), n);
        }
        assert!(is_ours(TAG));
        assert!(!is_ours(0));
        assert!(!is_ours(0x4152_4B46));
    }

    #[test]
    fn a_batch_is_in_flight_until_its_last_event_comes_by() {
        let mut f = Flight::default();
        assert!(!f.busy(1000));
        let first = f.reserve(4, 1000);
        assert!(f.busy(1000));
        // The first three come by: still on its way.
        for n in first..first + 3 {
            f.arrived(n);
            assert!(f.busy(1001));
        }
        f.arrived(first + 3);
        assert!(!f.busy(1002));
        // Two batches: only the last event of the second one ends it.
        let a = f.reserve(2, 2000);
        let b = f.reserve(3, 2001);
        assert_eq!(b, a + 2);
        f.arrived(a + 1);
        assert!(f.busy(2002));
        f.arrived(b + 2);
        assert!(!f.busy(2003));
        // Nothing went in: nothing on its way, and the numbers go on from before.
        let c = f.reserve(5, 3000);
        f.went_in(c, 5, 0);
        assert!(!f.busy(3000));
        assert_eq!(f.reserve(0, 3001), c);
        // Part of it: the last that went in ends it.
        let d = f.reserve(5, 4000);
        f.went_in(d, 5, 2);
        f.arrived(d + 1);
        assert!(!f.busy(4001));
    }

    #[test]
    fn a_queued_job_is_on_its_way_before_it_is_sent() {
        let mut f = Flight::default();
        f.queued = 1;
        // However long the sender thread takes.
        assert!(f.busy(0));
        assert!(f.busy(10 * STALE_MS));
        f.queued = 0;
        let first = f.reserve(2, 50);
        assert!(f.busy(50));
        f.arrived(first + 1);
        assert!(!f.busy(51));
    }

    #[test]
    fn a_lost_event_stops_counting_after_a_while() {
        let mut f = Flight::default();
        let first = f.reserve(2, 10_000);
        f.arrived(first);
        assert!(f.busy(10_000 + STALE_MS - 1));
        assert!(!f.busy(10_000 + STALE_MS));
        // The tick count wraps.
        let mut f = Flight::default();
        f.reserve(1, u32::MAX - 10);
        assert!(f.busy(5));
        assert!(!f.busy(STALE_MS));
        // The numbers wrap too.
        let mut f = Flight { queued: 0, sent: u32::MAX - 1, seen: u32::MAX - 1, sent_at: 0 };
        assert_eq!(f.reserve(3, 100), u32::MAX);
        assert_eq!(f.sent, 1);
        f.arrived(1);
        assert!(!f.busy(101));
    }

    #[test]
    fn the_keys_used_have_scan_codes() {
        for vk in [VK_BACK, VK_RETURN, VK_LEFT, VK_V, VK_LSHIFT, VK_RSHIFT, VK_LCONTROL] {
            assert_ne!(scan_of(vk).0, 0, "{vk:#x}");
        }
        assert!(scan_of(VK_LEFT).1);
        assert!(!scan_of(VK_BACK).1);
    }

    #[cfg(windows)]
    #[test]
    fn every_input_is_tagged_and_flagged() {
        use windows::Win32::UI::Input::KeyboardAndMouse::{
            INPUT_KEYBOARD, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE,
        };
        let mut events = build(2, "ờ😀", Strategy::SelectLeft, NONE);
        events.extend(build(1, "x", Strategy::Paste, LEFT_HELD));
        let space = Again { vk: 0x20, scan: 0x39, extended: false };
        let enter = Again { vk: 0x0D, scan: 0x1C, extended: true };
        for key in [space, enter] {
            events.push(Event::Again { key, up: false });
            events.push(Event::Again { key, up: true });
        }
        for (i, event) in events.into_iter().enumerate() {
            let input = win::to_input(event, extra_for(i as u32 + 7));
            assert_eq!(input.r#type, INPUT_KEYBOARD);
            // SAFETY: a keyboard input, so `ki` is the live field.
            let ki = unsafe { input.Anonymous.ki };
            assert!(is_ours(ki.dwExtraInfo), "{event:?}");
            assert_eq!(number_of(ki.dwExtraInfo), i as u32 + 7);
            let has = |flag: u32| ki.dwFlags.0 & flag != 0;
            match event {
                Event::Key { vk, up } => {
                    assert_eq!(ki.wVk.0, vk);
                    assert_eq!(ki.wScan, scan_of(vk).0);
                    assert!(!has(KEYEVENTF_UNICODE.0));
                    assert_eq!(has(KEYEVENTF_KEYUP.0), up);
                    assert_eq!(has(KEYEVENTF_EXTENDEDKEY.0), vk == VK_LEFT);
                }
                Event::Again { key, up } => {
                    assert_eq!((ki.wVk.0, ki.wScan), (key.vk, key.scan));
                    assert!(!has(KEYEVENTF_UNICODE.0));
                    assert_eq!(has(KEYEVENTF_KEYUP.0), up);
                    assert_eq!(has(KEYEVENTF_EXTENDEDKEY.0), key.extended);
                }
                Event::Unicode { unit, up } => {
                    assert_eq!(ki.wVk.0, 0);
                    assert_eq!(ki.wScan, unit);
                    assert!(has(KEYEVENTF_UNICODE.0));
                    assert_eq!(has(KEYEVENTF_KEYUP.0), up);
                }
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn only_memory_formats_are_saved() {
        // Text, DIB, file lists and registered formats are memory; bitmaps and metafiles aren't.
        for format in [1, 7, 8, 13, 15, 16, 17, 0xC000, 0xC123] {
            assert!(clipboard::is_memory_format(format), "{format}");
        }
        for format in [2, 3, 9, 14, 0x80, 0x82, 0x83, 0x8E, 0x200, 0x2FF, 0x300, 0x3FF] {
            assert!(!clipboard::is_memory_format(format), "{format}");
        }
    }
}
