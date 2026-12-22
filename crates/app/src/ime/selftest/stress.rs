//! `arke.exe --ime-stress <folder>`: fast typing, as hard as a keyboard (and worse) can make it,
//! through the real hook into real apps, graded to the character. For CI runners only, like
//! `--ime-selftest`.
//!
//! What is typed (`script`): long seeded paragraphs from the corpora (prose in Telex order, every
//! tone, ươ/uơ, đ, qu/gi, capitals with Shift, punctuation, digits), English and code-like words,
//! `w` words, doubled tone and shape keys that undo (ss, ff, aa, dd...), a Backspace inside a
//! word, arrows/Home/End inside the text, Enter and Tab where the app takes them, and Ctrl+A,
//! Ctrl+C, Ctrl+End, Ctrl+V.
//!
//! How it is typed (`Speed`): 120, 30, 10 and 5 ms a key, bursts of 0-2 ms, and rollover (the
//! next key down before the last one is up, two or three keys held at once), with seeded jitter;
//! then again while the machine is busy (every core spinning, a big file copied over and over,
//! a walk of the system folder as an indexer does).
//!
//! What is graded: the app's text against [`Model`], which types the same keys into the same
//! engine session and applies them to a text with a caret. Measured: hook time per key (p50,
//! p99, max), how long the event waited before the hook got it, how long the app took to show
//! the final text. A wrong batch is typed again in shorter pieces to find the shortest key
//! sequence that still goes wrong. `stress.txt`, `stress.tsv` and `stress-misses.tsv` go into
//! the folder.

use crate::ime::engine::{KeyIn, Session};

/// One thing the typist does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Op {
    /// A key that types this character on a US keyboard (Shift when it needs it).
    Char(char),
    Space,
    Back,
    Left,
    Right,
    Home,
    End,
    Enter,
    Tab,
    /// Ctrl+A, Ctrl+C, Ctrl+End, Ctrl+V: the whole text once more at its end.
    Dup,
}

/// The notation of the corpora (`{bs}` and the like), for the report.
pub(crate) fn notation(ops: &[Op]) -> String {
    let mut out = String::new();
    for op in ops {
        match op {
            Op::Char(c) => out.push(*c),
            Op::Space => out.push(' '),
            Op::Back => out.push_str("{bs}"),
            Op::Left => out.push_str("{left}"),
            Op::Right => out.push_str("{right}"),
            Op::Home => out.push_str("{home}"),
            Op::End => out.push_str("{end}"),
            Op::Enter => out.push_str("{enter}"),
            Op::Tab => out.push_str("{tab}"),
            Op::Dup => out.push_str("{^a^c^end^v}"),
        }
    }
    out
}

/// A text box with a caret, fed through an engine session the way the hook feeds it.
pub(crate) struct Model {
    session: Session,
    text: Vec<char>,
    caret: usize,
}

impl Model {
    pub(crate) fn new(session: Session) -> Self {
        Model { session, text: Vec::new(), caret: 0 }
    }

    pub(crate) fn text(&self) -> String {
        self.text.iter().collect()
    }

    fn erase(&mut self, n: usize) {
        let n = n.min(self.caret);
        self.text.drain(self.caret - n..self.caret);
        self.caret -= n;
    }

    fn insert(&mut self, s: &str) {
        for c in s.chars().filter(|c| *c != '\r') {
            self.text.insert(self.caret, c);
            self.caret += 1;
        }
    }

    fn line_start(&self) -> usize {
        self.text[..self.caret].iter().rposition(|c| *c == '\n').map_or(0, |i| i + 1)
    }

    fn line_end(&self) -> usize {
        self.text[self.caret..].iter().position(|c| *c == '\n').map_or(self.text.len(), |i| self.caret + i)
    }

    /// Characters on the caret's line before it.
    pub(crate) fn column(&self) -> usize {
        self.caret - self.line_start()
    }

    pub(crate) fn len(&self) -> usize {
        self.text.len()
    }

    pub(crate) fn apply(&mut self, op: Op) {
        self.step(op);
    }

    /// [`Model::apply`], saying what the engine answered.
    pub(crate) fn step(&mut self, op: Op) -> String {
        let key = match op {
            Op::Char(c) => KeyIn::Char(c),
            Op::Space => KeyIn::Space,
            Op::Back => KeyIn::Backspace,
            Op::Enter => KeyIn::Enter,
            Op::Tab => KeyIn::Break,
            Op::Left | Op::Right | Op::Home | Op::End => KeyIn::Other,
            Op::Dup => {
                // Ctrl with a key is a shortcut for the hook: the word is dropped.
                self.session.reset();
                let all = self.text.clone();
                self.caret = self.text.len();
                self.text.extend(all);
                self.caret = self.text.len();
                return "copy".into();
            }
        };
        let out = self.session.key(key);
        let said = format!("bs {} insert {:?}{}", out.backspaces, out.insert, if out.passthrough { " +key" } else { "" });
        self.erase(out.backspaces);
        self.insert(&out.insert);
        if !out.passthrough {
            return said;
        }
        match op {
            Op::Char(c) => self.insert(c.encode_utf8(&mut [0; 4])),
            Op::Space => self.insert(" "),
            Op::Enter => self.insert("\n"),
            Op::Tab => self.insert("\t"),
            Op::Back => self.erase(1),
            Op::Left => self.caret = self.caret.saturating_sub(1),
            Op::Right => self.caret = (self.caret + 1).min(self.text.len()),
            Op::Home => self.caret = self.line_start(),
            Op::End => self.caret = self.line_end(),
            Op::Dup => {}
        }
        said
    }
}

/// Every op of a batch with the engine's answer and the text after it.
pub(crate) fn steps(words: &[Vec<Op>], session: Session) -> Vec<String> {
    let mut model = Model::new(session);
    words
        .iter()
        .flatten()
        .map(|op| {
            let said = model.step(*op);
            format!("{:<12} {said:<40} {:?}", notation(&[*op]), model.text())
        })
        .collect()
}

/// What a target takes besides letters, Space and Backspace.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Takes {
    pub(crate) arrows: bool,
    /// Home/End on short lines; `home_end_anywhere` on any line (no word wrap that would make
    /// them go to a visual line).
    pub(crate) home_end: bool,
    pub(crate) home_end_anywhere: bool,
    /// A Backspace of the user's inside a word. Not where the field completes inline: there
    /// the first Backspace only takes the completion away, with or without Typing.
    pub(crate) erase: bool,
    pub(crate) enter: bool,
    pub(crate) tab: bool,
    pub(crate) dup: bool,
    /// Characters a batch types, about.
    pub(crate) budget: usize,
}

/// A small seeded generator (xorshift64*): the same seed types the same keys at the same times.
#[derive(Clone, Debug)]
pub(crate) struct Rng(u64);

impl Rng {
    pub(crate) fn new(seed: u64) -> Self {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    pub(crate) fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    /// In `lo..=hi`.
    pub(crate) fn range(&mut self, lo: u64, hi: u64) -> u64 {
        if hi <= lo { lo } else { lo + self.next() % (hi - lo + 1) }
    }
    pub(crate) fn chance(&mut self, percent: u64) -> bool {
        self.next() % 100 < percent
    }
    pub(crate) fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.next() as usize % items.len()]
    }
}

/// Code-like words, numbers and symbols (every one typed with the US layout).
const CODE: [&str; 30] = [
    "fn", "main()", "x=1;", "a[i]", "i++", "foo.bar", "user_id", "v2.0", "http://vn.io", "<div>", "{ok}",
    "->", "#123", "@home", "50%", "$9", "a&b", "x*y", "'q'", "\"s\"", "a:b", "x|y", "~/src", "a+b=c", "1,000",
    "2026", "15h30", "0912345678", "if(x)", "ret!",
];
/// Doubled keys that undo a tone or a shape, and `w` in its many roles.
const UNDO: [&str; 22] = [
    "tass", "laff", "chorr", "xaxx", "naajj", "baaa", "cooo", "keee", "dddi", "huww", "muaa", "ww", "uw",
    "ow", "aw", "dduw", "nguwowif", "www", "awng", "huwowng", "thuowr", "khuyeen",
];
const QU_GI: [&str; 14] = [
    "quas", "quyeen", "quyeets", "quoocs", "gias", "giuwx", "gif", "giaf", "giuwowngf", "quaf", "quowr",
    "gieets", "quaay", "giooj",
];
const PUNCT: [char; 6] = [',', '.', '?', '!', ';', ':'];

/// The words to draw from: corpus keys (prose kept in order, as running text).
pub(crate) struct Pool {
    prose: Vec<String>,
    words: Vec<String>,
    english: Vec<String>,
}

impl Pool {
    pub(crate) fn new(groups: &[super::corpus::Group]) -> Self {
        let keys = |name: &str| -> Vec<String> {
            groups
                .iter()
                .filter(|g| g.name == name)
                .flat_map(|g| g.cases.iter())
                .map(|c| c.keys.clone())
                // Caps Lock and Escape stay out of the stress (Escape restores, Caps Lock is a
                // state the typist would have to follow).
                .filter(|k| !k.contains('{'))
                .collect()
        };
        let mut words = keys("telex");
        words.extend(keys("hard"));
        words.extend(keys("w"));
        Pool { prose: keys("prose"), words, english: keys("english") }
    }
}

/// One word's keys, with Shift for capitals where `upper` says so.
fn word_ops(keys: &str, upper: u8) -> Vec<Op> {
    keys.chars()
        .enumerate()
        .map(|(i, c)| {
            let c = match upper {
                1 if i == 0 => c.to_ascii_uppercase(),
                2 => c.to_ascii_uppercase(),
                _ => c,
            };
            Op::Char(c)
        })
        .collect()
}

/// A batch: words, each a list of ops ending with its Space. Its text stays within `takes.budget`
/// characters or so; the caret ends at the end of the text.
pub(crate) fn script(pool: &Pool, takes: Takes, rng: &mut Rng, start: &mut usize) -> Vec<Vec<Op>> {
    let mut words: Vec<Vec<Op>> = Vec::new();
    let mut typed = 0usize;
    let mut line = 0usize;
    let mut dup_done = !takes.dup;
    let mut sentence_start = true;
    while typed < takes.budget {
        let roll = rng.range(0, 99);
        let keys: String = if roll < 45 && !pool.prose.is_empty() {
            let k = pool.prose[*start % pool.prose.len()].clone();
            *start += 1;
            k
        } else if roll < 65 && !pool.words.is_empty() {
            rng.pick(pool.words.as_slice()).clone()
        } else if roll < 75 && !pool.english.is_empty() {
            rng.pick(pool.english.as_slice()).clone()
        } else if roll < 83 {
            rng.pick(UNDO.as_slice()).to_string()
        } else if roll < 91 {
            rng.pick(QU_GI.as_slice()).to_string()
        } else {
            rng.pick(CODE.as_slice()).to_string()
        };
        let upper = if keys.chars().all(|c| c.is_ascii_lowercase()) {
            if rng.chance(5) {
                2
            } else if sentence_start || rng.chance(12) {
                1
            } else {
                0
            }
        } else {
            0
        };
        sentence_start = false;
        let mut ops = word_ops(&keys, upper);
        // A Backspace inside the word, and the erased keys typed again.
        if takes.erase && ops.len() >= 3 && rng.chance(10) {
            let at = rng.range(1, ops.len() as u64 - 1) as usize;
            let n = rng.range(1, at.min(2) as u64) as usize;
            let again: Vec<Op> = ops[at - n..at].to_vec();
            let mut with = ops[..at].to_vec();
            with.extend(std::iter::repeat_n(Op::Back, n));
            with.extend(again);
            with.extend_from_slice(&ops[at..]);
            ops = with;
        }
        if rng.chance(8) {
            ops.push(Op::Char(*rng.pick(PUNCT.as_slice())));
            sentence_start = matches!(ops.last(), Some(Op::Char('.' | '?' | '!')));
        }
        typed += ops.len() + 1;
        line += ops.len() + 1;
        // The caret goes back into the text (never past the start of its line) and returns to
        // its end: by as many Rights, as End can go to the end of a wrapped row instead.
        if takes.arrows && line > 4 && rng.chance(9) {
            let n = rng.range(1, 3) as usize;
            match rng.range(0, 3) {
                0 => {
                    ops.extend(std::iter::repeat_n(Op::Left, n));
                    ops.extend(std::iter::repeat_n(Op::Right, n));
                }
                1 => {
                    ops.extend(std::iter::repeat_n(Op::Left, n));
                    ops.push(Op::Char(*rng.pick(['a', 'e', 'o', 's', 'w', 'd', 'x'].as_slice())));
                    ops.extend(std::iter::repeat_n(Op::Right, n));
                }
                2 if takes.home_end && (takes.home_end_anywhere || line < 25) => {
                    ops.push(Op::Home);
                    ops.push(Op::End);
                }
                _ => {
                    ops.push(Op::Left);
                    ops.push(Op::Back);
                    ops.push(Op::Right);
                }
            }
        }
        ops.push(Op::Space);
        if takes.enter && rng.chance(4) {
            ops.push(Op::Enter);
            line = 0;
            sentence_start = true;
        } else if takes.tab && rng.chance(3) {
            ops.push(Op::Tab);
        }
        if !dup_done && typed > takes.budget / 3 && rng.chance(25) {
            ops.push(Op::Dup);
            ops.push(Op::Space);
            dup_done = true;
            typed *= 2;
            // The last line may now be the whole text twice: no Home/End on it.
            line = 1000;
        }
        words.push(ops);
    }
    words
}

/// The text a batch must leave, and the model's text after each word.
pub(crate) fn expected(words: &[Vec<Op>], session: Session) -> String {
    let mut model = Model::new(session);
    for op in words.iter().flatten() {
        model.apply(*op);
    }
    model.text()
}

/// How a key sequence went wrong, from the text alone.
pub(crate) fn kind_of_miss(want: &str, got: &str) -> &'static str {
    let mut a: Vec<char> = want.chars().collect();
    let mut b: Vec<char> = got.chars().collect();
    let sub = |small: &[char], big: &[char]| {
        let mut it = big.iter();
        small.iter().all(|c| it.any(|d| d == c))
    };
    if a.len() > b.len() && sub(&b, &a) {
        return "dropped";
    }
    if b.len() > a.len() && sub(&a, &b) {
        return "extra";
    }
    a.sort_unstable();
    b.sort_unstable();
    if a == b { "reordered" } else { "different" }
}

/// Where two texts part, in characters.
pub(crate) fn first_difference(want: &str, got: &str) -> usize {
    want.chars().zip(got.chars()).take_while(|(a, b)| a == b).count()
}

#[cfg(windows)]
pub(crate) use desktop::run;

#[cfg(not(windows))]
pub(crate) fn run(_dir: Option<String>) -> std::process::ExitCode {
    std::process::ExitCode::FAILURE
}

#[cfg(windows)]
mod desktop {
    use std::path::{Path, PathBuf};
    use std::process::ExitCode;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    use windows::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP,
        MAPVK_VK_TO_VSC, MapVirtualKeyW, SendInput, VIRTUAL_KEY,
    };

    use super::super::targets::{self, Kind, Stage, Target};
    use super::super::{corpus, typist};
    use super::{Op, Pool, Rng, Takes, expected, first_difference, kind_of_miss, notation, script, steps};
    use crate::ime::engine::Session;
    use crate::ime::{ImeService, hook};

    /// How the keys are timed. Times in µs.
    #[derive(Clone, Copy, Debug)]
    pub(crate) struct Speed {
        pub(crate) name: &'static str,
        /// From one key down to the next, drawn in this range.
        gap: (u64, u64),
        /// How long a key stays down: µs, or with `roll` a multiple (in %) of the gap.
        hold: (u64, u64),
        roll: bool,
        /// Events put in per `SendInput` call. One `SendInput` waits for the hooks to take its
        /// event; several in one call are queued at once, as the keys of a keyboard are when
        /// they come faster than the hook answers: the case where a key overtakes Typing's own.
        group: usize,
    }

    const SPEEDS: [Speed; 8] = [
        Speed { name: "120ms", gap: (108_000, 132_000), hold: (30_000, 60_000), roll: false, group: 1 },
        Speed { name: "30ms", gap: (24_000, 36_000), hold: (8_000, 18_000), roll: false, group: 1 },
        Speed { name: "10ms", gap: (8_000, 12_000), hold: (3_000, 7_000), roll: false, group: 1 },
        Speed { name: "5ms", gap: (4_000, 6_000), hold: (1_500, 3_500), roll: false, group: 1 },
        Speed { name: "0-2ms", gap: (0, 2_000), hold: (0, 2_000), roll: false, group: 1 },
        // Two or three keys down at once, as a fast typist's fingers.
        Speed { name: "rollover", gap: (15_000, 45_000), hold: (130, 280), roll: true, group: 1 },
        Speed { name: "rollover-fast", gap: (3_000, 12_000), hold: (150, 300), roll: true, group: 1 },
        // Rolled-over keys arriving while the hook is still busy with the one before.
        Speed { name: "queued", gap: (0, 1_500), hold: (130, 250), roll: true, group: 6 },
    ];

    /// The speeds typed again while the machine is busy.
    const UNDER_LOAD: [&str; 5] = ["10ms", "0-2ms", "rollover", "rollover-fast", "queued"];

    fn batches_at(speed: &str) -> usize {
        match speed {
            "120ms" => 1,
            "30ms" => 2,
            _ => 4,
        }
    }

    fn takes(kind: Kind) -> Takes {
        let none = Takes::default();
        match kind {
            Kind::Edit => Takes { arrows: true, home_end: true, enter: true, erase: true, budget: 240, ..none },
            Kind::Notepad => {
                Takes { arrows: true, home_end: true, enter: true, tab: true, dup: true, erase: true, budget: 240, ..none }
            }
            // The host's RichEdit leaves the arrows alone (with or without Typing: they pass the
            // hook untouched), and its copy of the whole text ends with the paragraph mark.
            Kind::Rich => Takes { enter: true, tab: true, erase: true, budget: 240, ..none },
            Kind::Web(0) => {
                Takes { arrows: true, home_end: true, home_end_anywhere: true, dup: true, erase: true, budget: 180, ..none }
            }
            Kind::Web(_) => Takes { budget: 60, ..none },
            Kind::Console | Kind::Terminal => {
                Takes { arrows: true, home_end: true, home_end_anywhere: true, erase: true, budget: 50, ..none }
            }
            Kind::Bar => Takes { budget: 24, ..none },
        }
    }

    // ---- the keys ----

    #[derive(Clone, Copy, Debug)]
    struct Event {
        at_us: u64,
        vk: u16,
        up: bool,
    }

    const VK_SHIFT: u16 = 0x10;
    const VK_CONTROL: u16 = 0x11;

    fn is_extended(vk: u16) -> bool {
        // Arrows, Home/End, Page Up/Down, Insert/Delete: without the flag they are the keypad.
        matches!(vk, 0x21..=0x28 | 0x2D | 0x2E)
    }

    fn input(vk: u16, up: bool) -> INPUT {
        // SAFETY: a table lookup.
        let scan = unsafe { MapVirtualKeyW(u32::from(vk), MAPVK_VK_TO_VSC) };
        let mut flags = 0;
        if up {
            flags |= KEYEVENTF_KEYUP.0;
        }
        if is_extended(vk) {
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

    fn stroke(op: Op) -> Option<(u16, bool)> {
        Some(match op {
            Op::Char(c) => {
                let s = typist::stroke_for(c)?;
                (s.vk, s.shift)
            }
            Op::Space => (0x20, false),
            Op::Back => (0x08, false),
            Op::Left => (0x25, false),
            Op::Right => (0x27, false),
            Op::Home => (0x24, false),
            Op::End => (0x23, false),
            Op::Enter => (0x0D, false),
            Op::Tab => (0x09, false),
            Op::Dup => return None,
        })
    }

    /// Every key down and up of `ops`, timed by `speed`. Shift goes down before a capital and
    /// up before the next key that has none; a key cannot go down while it is still down (its
    /// up comes first); Ctrl chords start with Shift and the letters up.
    fn schedule(ops: &[Op], speed: Speed, rng: &mut Rng) -> Result<Vec<Event>, String> {
        let mut events: Vec<(u64, usize, u16, bool)> = Vec::new();
        // The order of events at the same time is the order they were pushed in.
        fn push(events: &mut Vec<(u64, usize, u16, bool)>, at: u64, vk: u16, up: bool) {
            let seq = events.len();
            events.push((at, seq, vk, up));
        }
        // Keys down and when they come up (index into `events` of the up).
        let mut held: Vec<(u16, usize)> = Vec::new();
        let mut shift = false;
        let mut t = 0u64;
        for (i, op) in ops.iter().enumerate() {
            if i > 0 {
                t += rng.range(speed.gap.0, speed.gap.1);
            }
            if *op == Op::Dup {
                // Everything up first, then four chords, slowly enough for the app to copy.
                for (_, at) in held.drain(..) {
                    events[at].0 = events[at].0.min(t);
                }
                if shift {
                    push(&mut events, t, VK_SHIFT, true);
                    shift = false;
                }
                for vk in [0x41u16, 0x43, 0x23, 0x56] {
                    t += 2_000;
                    push(&mut events, t, VK_CONTROL, false);
                    push(&mut events, t, vk, false);
                    push(&mut events, t + 1_000, vk, true);
                    push(&mut events, t + 1_500, VK_CONTROL, true);
                    t += 2_000;
                }
                continue;
            }
            let (vk, needs_shift) = stroke(*op).ok_or_else(|| format!("no key types {op:?}"))?;
            if needs_shift != shift {
                push(&mut events, t, VK_SHIFT, !needs_shift);
                shift = needs_shift;
            }
            // Pushed earlier, the up sorts before this down when both are at `t`.
            if let Some(pos) = held.iter().position(|(v, _)| *v == vk) {
                let (_, at) = held.remove(pos);
                events[at].0 = events[at].0.min(t);
            }
            push(&mut events, t, vk, false);
            let hold = if speed.roll {
                let gap = (speed.gap.0 + speed.gap.1) / 2;
                gap * rng.range(speed.hold.0, speed.hold.1) / 100
            } else {
                rng.range(speed.hold.0, speed.hold.1)
            };
            push(&mut events, t + hold, vk, true);
            held.push((vk, events.len() - 1));
            held.retain(|(_, at)| events[*at].0 > t);
        }
        if shift {
            let end = events.iter().map(|e| e.0).max().unwrap_or(t);
            push(&mut events, end, VK_SHIFT, true);
        }
        events.sort_by_key(|e| (e.0, e.1));
        Ok(events.into_iter().map(|(at_us, _, vk, up)| Event { at_us, vk, up }).collect())
    }

    fn wait_until(when: Instant) {
        loop {
            let now = Instant::now();
            if now >= when {
                return;
            }
            let left = when - now;
            if left > Duration::from_millis(3) {
                std::thread::sleep(left - Duration::from_millis(2));
            } else {
                std::hint::spin_loop();
            }
        }
    }

    /// Plays the events, `group` per `SendInput` call; returns when the last one went in.
    fn play(events: &[Event], group: usize) -> Instant {
        let start = Instant::now();
        for chunk in events.chunks(group.max(1)) {
            wait_until(start + Duration::from_micros(chunk[0].at_us));
            let inputs: Vec<INPUT> = chunk.iter().map(|e| input(e.vk, e.up)).collect();
            // SAFETY: complete inputs and their size.
            unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
        }
        Instant::now()
    }

    // ---- the load ----

    /// Every core spinning, a big file copied over and over, the system folder walked.
    struct Load {
        stop: Arc<AtomicBool>,
        threads: Vec<std::thread::JoinHandle<()>>,
        dir: PathBuf,
    }

    impl Load {
        fn start(dir: &Path) -> Load {
            let stop = Arc::new(AtomicBool::new(false));
            let dir = dir.join("load");
            let _ = std::fs::create_dir_all(&dir);
            let mut threads = Vec::new();
            let cores = std::thread::available_parallelism().map_or(2, |n| n.get());
            for _ in 0..cores {
                let stop = stop.clone();
                threads.push(std::thread::spawn(move || {
                    let mut x = 1u64;
                    while !stop.load(Ordering::Relaxed) {
                        for _ in 0..100_000 {
                            x = std::hint::black_box(x.wrapping_mul(6364136223846793005).wrapping_add(1));
                        }
                    }
                }));
            }
            {
                let stop = stop.clone();
                let dir = dir.clone();
                threads.push(std::thread::spawn(move || {
                    let a = dir.join("big-a.bin");
                    let b = dir.join("big-b.bin");
                    let chunk = vec![0x5Au8; 4 << 20];
                    if let Ok(mut f) = std::fs::File::create(&a) {
                        use std::io::Write;
                        for _ in 0..128 {
                            if stop.load(Ordering::Relaxed) || f.write_all(&chunk).is_err() {
                                break;
                            }
                        }
                    }
                    while !stop.load(Ordering::Relaxed) {
                        if std::fs::copy(&a, &b).is_err() {
                            std::thread::sleep(Duration::from_millis(200));
                        }
                        let _ = std::fs::remove_file(&b);
                    }
                }));
            }
            {
                let stop = stop.clone();
                threads.push(std::thread::spawn(move || {
                    let root = PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into()));
                    while !stop.load(Ordering::Relaxed) {
                        let mut todo = vec![root.join("System32")];
                        while let Some(d) = todo.pop() {
                            if stop.load(Ordering::Relaxed) {
                                return;
                            }
                            let Ok(entries) = std::fs::read_dir(&d) else { continue };
                            for e in entries.flatten() {
                                if let Ok(m) = e.metadata()
                                    && m.is_dir()
                                    && todo.len() < 4000
                                {
                                    todo.push(e.path());
                                }
                            }
                        }
                    }
                }));
            }
            Load { stop, threads, dir }
        }

        fn end(self) {
            self.stop.store(true, Ordering::Relaxed);
            for t in self.threads {
                let _ = t.join();
            }
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    // ---- typing a batch ----

    struct Typed {
        got: String,
        /// From the last key to the final text; none when it never came.
        settle: Option<Duration>,
    }

    fn sleep(ms: u64) {
        std::thread::sleep(Duration::from_millis(ms));
    }

    fn clean(s: &str) -> String {
        s.replace('\r', "")
    }

    /// Types `ops` into the emptied target and reads it back once it stands still.
    fn type_ops(target: &Target, ops: &[Op], want: &str, speed: Speed, seed: u64) -> Result<Typed, String> {
        let mut rng = Rng::new(seed);
        let events = schedule(ops, speed, &mut rng)?;
        let mut why = "the target did not come to the front".to_string();
        for _ in 0..3 {
            typist::calm();
            if !target.focus() {
                continue;
            }
            if !target.clear() {
                why = "the target could not be emptied".into();
                continue;
            }
            sleep(120);
            hook::reset_trace();
            let end = play(&events, speed.group);
            let still = Duration::from_millis(target.still_ms.max(250));
            let mut last: Option<String> = None;
            let mut changed = Instant::now();
            let got = loop {
                let Some(text) = target.read().map(|t| clean(&t)) else {
                    return Err("the target cannot be read any more".into());
                };
                if text == want {
                    let settle = end.elapsed();
                    sleep(80);
                    if target.read().map(|t| clean(&t)).as_deref() == Some(want) {
                        if targets::front() != target.top() {
                            why = "another window took the keyboard".into();
                            break None;
                        }
                        return Ok(Typed { got: text, settle: Some(settle) });
                    }
                }
                if last.as_deref() != Some(text.as_str()) {
                    last = Some(text);
                    changed = Instant::now();
                } else if changed.elapsed() >= still || end.elapsed() > Duration::from_secs(5) {
                    break Some(text);
                }
                sleep(5);
            };
            let Some(got) = got else { continue };
            if targets::front() != target.top() {
                why = "another window took the keyboard while typing".into();
                continue;
            }
            // Nothing at all arrived: the keys went to another field of the window (Firefox's
            // page says its input has the focus while the keyboard is still in the address bar,
            // and a busy machine is slow to move it). Typed again, after a longer wait.
            if got.is_empty() && !want.is_empty() {
                why = "nothing arrived in the field (the keyboard was in another one)".into();
                sleep(600);
                continue;
            }
            return Ok(Typed { got, settle: None });
        }
        Err(why)
    }

    /// One target at one speed, loaded or not.
    #[derive(Default)]
    struct Tally {
        batches: usize,
        exact: usize,
        keys: usize,
        settle_sum: Duration,
        settle_max: Duration,
        settled: u32,
        broken: usize,
        error: Option<String>,
        timing: hook::Timing,
        kinds: Vec<&'static str>,
    }

    struct Miss {
        target: &'static str,
        speed: &'static str,
        load: bool,
        seed: u64,
        kind: &'static str,
        at: usize,
        keys: String,
        want: String,
        got: String,
        repro: String,
    }

    fn session() -> Session {
        Session::new(super::super::opts().engine_options())
    }

    /// The shortest run of words, ending where the batch first went wrong, that goes wrong again.
    fn shrink(target: &Target, words: &[Vec<Op>], want: &str, got: &str, speed: Speed, seed: u64, deadline: Instant) -> String {
        // The word that typed the first character that differs.
        let at = first_difference(want, got);
        let end = (1..=words.len())
            .find(|&k| expected(&words[..k], session()).chars().count() > at)
            .unwrap_or(words.len());
        let mut tries = 0;
        for back in [1usize, 2, 4, 8, words.len()] {
            if Instant::now() > deadline || tries >= 6 {
                break;
            }
            let from = end.saturating_sub(back);
            let piece = &words[from..end];
            let ops: Vec<Op> = piece.iter().flatten().copied().collect();
            let want = expected(piece, session());
            for attempt in 0..2u64 {
                tries += 1;
                match type_ops(target, &ops, &want, speed, seed ^ (attempt + 1)) {
                    Ok(t) if t.got != want => {
                        return format!("words {from}..{end} {:?} want {want:?} got {:?}", notation(&ops), t.got);
                    }
                    _ => {}
                }
            }
            if from == 0 {
                break;
            }
        }
        format!("did not go wrong again when typed in pieces (timing): words ..{end}")
    }

    struct Run<'a> {
        pool: &'a Pool,
        dir: PathBuf,
        traces: usize,
        /// Targets whose wrong batches were traced, two each.
        traced: Vec<&'static str>,
        seed: u64,
        deadline: Instant,
        misses: Vec<Miss>,
        rows: Vec<String>,
        lines: Vec<String>,
        failed: bool,
        /// (target, speed, load) -> "exact/batches", for the table.
        cells: Vec<(String, String, bool, String)>,
    }

    impl Run<'_> {
        fn group(&mut self, target: &Target, speed: Speed, load: bool, prose_at: &mut usize) {
            let t = takes(target.kind);
            let mut tally = Tally::default();
            let mut repros = 0;
            hook::reset_timing();
            for b in 0..batches_at(speed.name) {
                if Instant::now() > self.deadline {
                    break;
                }
                let seed = self.seed ^ (b as u64 + 1).wrapping_mul(0x100_0193) ^ u64::from(load) << 40
                    ^ (speed.gap.1 << 8) ^ target.name.len() as u64;
                let mut rng = Rng::new(seed);
                let mut budget = t;
                if speed.name == "120ms" {
                    budget.budget = (t.budget / 2).max(20);
                }
                let words = script(self.pool, budget, &mut rng, prose_at);
                let ops: Vec<Op> = words.iter().flatten().copied().collect();
                let want = expected(&words, session());
                match type_ops(target, &ops, &want, speed, seed) {
                    Err(err) => {
                        tally.broken += 1;
                        tally.error = Some(err);
                        if tally.broken >= 2 {
                            break;
                        }
                    }
                    Ok(typed) => {
                        tally.batches += 1;
                        tally.keys += ops.len();
                        if let Some(s) = typed.settle {
                            tally.settle_sum += s;
                            tally.settle_max = tally.settle_max.max(s);
                            tally.settled += 1;
                        }
                        if typed.got == want {
                            tally.exact += 1;
                            continue;
                        }
                        let kind = kind_of_miss(&want, &typed.got);
                        tally.kinds.push(kind);
                        // What the hook did with each event, and what the engine said for each
                        // key, before the batch is typed again.
                        if self.traces < 24 && self.traced.iter().filter(|t| **t == target.name).count() < 2 {
                            self.traces += 1;
                            self.traced.push(target.name);
                            let mut text = format!(
                                "{} at {}{} (seed {seed})\nwant {want:?}\ngot  {:?}\n\n-- the engine, key by key\n",
                                target.name,
                                speed.name,
                                if load { " under load" } else { "" },
                                typed.got
                            );
                            text.push_str(&steps(&words, session()).join("\n"));
                            text.push_str("\n\n-- the hook, event by event (ms, what, key, scan or number)\n");
                            text.push_str(&hook::trace().join("\n"));
                            let name = format!("trace-{}-{}-{}.txt", self.traces, speed.name, target.name.replace([' ', '(', ')'], ""));
                            let _ = std::fs::write(self.dir.join(name), text);
                        }
                        let repro = if repros < 2 && Instant::now() < self.deadline {
                            repros += 1;
                            shrink(target, &words, &want, &typed.got, speed, seed, self.deadline)
                        } else {
                            String::new()
                        };
                        self.misses.push(Miss {
                            target: target.name,
                            speed: speed.name,
                            load,
                            seed,
                            kind,
                            at: first_difference(&want, &typed.got),
                            keys: notation(&ops),
                            want,
                            got: typed.got,
                            repro,
                        });
                    }
                }
            }
            tally.timing = hook::timing();
            self.book(target, speed, load, tally);
        }

        fn book(&mut self, target: &Target, speed: Speed, load: bool, tally: Tally) {
            let tm = tally.timing;
            let settle_avg = tally.settle_sum.as_millis() / u128::from(tally.settled.max(1));
            let busy = if load { " under load" } else { "" };
            let mut line = format!(
                "{} at {}{busy}: {}/{} batches exact, {} keys; hook p50 {} us, p99 {} us, max {} us over {} calls, events waited up to {} ms, {} keys sent again behind a replacement; text final {} ms after the last key (worst {} ms)",
                target.name, speed.name, tally.exact, tally.batches, tally.keys, tm.p50_us, tm.p99_us, tm.max_us,
                tm.calls, tm.worst_queue_ms, tm.resent, settle_avg, tally.settle_max.as_millis()
            );
            if !tally.kinds.is_empty() {
                line.push_str(&format!(", misses: {}", tally.kinds.join(" ")));
            }
            if tally.broken > 0 {
                line.push_str(&format!(", {} batches not typed ({})", tally.broken, tally.error.clone().unwrap_or_default()));
            }
            let ok = tally.batches > 0 && tally.exact == tally.batches;
            if tally.batches == 0 && tally.broken == 0 {
                self.lines.push(format!("skip: {} at {}{busy}: out of time", target.name, speed.name));
                return;
            }
            self.failed |= !ok;
            self.lines.push(format!("{}: {line}", if ok { "ok" } else { "FAIL" }));
            self.rows.push(format!(
                "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                target.name, speed.name, load, tally.batches, tally.exact, tally.keys, tm.p50_us, tm.p99_us, tm.max_us,
                tm.worst_queue_ms, tm.resent, settle_avg, tally.settle_max.as_millis()
            ));
            let cell = if tally.batches == 0 { "-".to_string() } else { format!("{}/{}", tally.exact, tally.batches) };
            self.cells.push((target.name.to_string(), speed.name.to_string(), load, cell));
        }
    }

    fn table(cells: &[(String, String, bool, String)]) -> String {
        let mut targets: Vec<&str> = Vec::new();
        for c in cells {
            if !targets.contains(&c.0.as_str()) {
                targets.push(&c.0);
            }
        }
        let mut cols: Vec<(String, bool)> = SPEEDS.iter().map(|s| (s.name.to_string(), false)).collect();
        cols.extend(UNDER_LOAD.iter().map(|s| (s.to_string(), true)));
        let mut out = String::from("target");
        for (name, load) in &cols {
            out.push_str(&format!(" | {name}{}", if *load { "+load" } else { "" }));
        }
        out.push('\n');
        for t in targets {
            out.push_str(t);
            for (name, load) in &cols {
                let cell = cells.iter().find(|c| c.0 == t && &c.1 == name && c.2 == *load).map_or("-", |c| c.3.as_str());
                out.push_str(&format!(" | {cell}"));
            }
            out.push('\n');
        }
        out
    }

    pub(crate) fn run(dir: Option<String>) -> ExitCode {
        let dir = PathBuf::from(dir.unwrap_or_else(|| std::env::temp_dir().join("arke-ime-stress").to_string_lossy().into_owned()));
        let _ = std::fs::create_dir_all(&dir);
        let allowed = std::env::var_os("CI").is_some() || std::env::var_os("ARKE_IME_SELFTEST").is_some();
        let mut head: Vec<String> = Vec::new();
        if !allowed {
            let text = "FAIL: refused: this test types into the desktop for minutes; it runs on CI only (set ARKE_IME_SELFTEST=1 to force it)\n";
            let _ = std::fs::write(dir.join("stress.txt"), text);
            return ExitCode::FAILURE;
        }
        let minutes: u64 = std::env::var("ARKE_IME_STRESS_MINUTES").ok().and_then(|m| m.parse().ok()).unwrap_or(40);
        let seed: u64 = std::env::var("ARKE_IME_STRESS_SEED").ok().and_then(|m| m.parse().ok()).unwrap_or(20_261_222);
        let only: Option<String> = std::env::var("ARKE_IME_STRESS_TARGETS").ok();
        let deadline = Instant::now() + Duration::from_secs(minutes * 60);
        let groups = corpus::groups();
        let pool = Pool::new(&groups);
        head.push(format!("info: seed {seed} (ARKE_IME_STRESS_SEED types the same keys at the same times again)"));

        let mut stage = Stage::open(&dir);
        for missing in std::mem::take(&mut stage.missing) {
            head.push(format!("skip: target {missing}"));
        }
        for note in std::mem::take(&mut stage.notes) {
            head.push(format!("info: {note}"));
        }
        typist::calm();
        let service = ImeService::global();
        let started = service.start(&super::super::opts());
        let mut failed = started.is_err();
        head.push(format!("{}: ImeService starts ({started:?})", if started.is_ok() { "ok" } else { "FAIL" }));
        sleep(1500);
        if !service.is_vietnamese() {
            service.set_vietnamese(true);
            sleep(200);
        }

        let mut run = Run { pool: &pool, dir: dir.clone(), traces: 0, traced: Vec::new(), seed, deadline, misses: Vec::new(), rows: Vec::new(), lines: Vec::new(), failed: false, cells: Vec::new() };
        let targets: Vec<&Target> = stage
            .targets
            .iter()
            .filter(|t| only.as_deref().is_none_or(|o| o.split(',').any(|n| t.name.to_lowercase().contains(&n.trim().to_lowercase()))))
            .collect();
        // Is the IME typing at all?
        let alive = targets.first().is_some_and(|first| {
            let ops: Vec<Op> = "vieetj".chars().map(Op::Char).chain([Op::Space]).collect();
            let want = expected(&[ops.clone()], session());
            let got = type_ops(first, &ops, &want, SPEEDS[0], 1).map(|t| t.got);
            let alive = got.as_ref().is_ok_and(|g| *g == want);
            head.push(format!("{}: the IME is typing: \"vieetj\" into {} gives {got:?}", if alive { "ok" } else { "FAIL" }, first.name));
            alive
        });
        failed |= !alive;
        if alive {
            let mut prose_at = 0usize;
            for speed in SPEEDS {
                for target in &targets {
                    run.group(target, speed, false, &mut prose_at);
                }
            }
            let load = Load::start(&dir);
            sleep(1500);
            for speed in SPEEDS.iter().filter(|s| UNDER_LOAD.contains(&s.name)) {
                for target in &targets {
                    run.group(target, *speed, true, &mut prose_at);
                }
            }
            load.end();
        }
        service.stop();
        typist::calm();
        stage.close();
        failed |= run.failed;

        let health = hook::health();
        head.push(format!(
            "info: hook health: {} reinstalls, {} calls over {} ms, slowest {} us",
            health.reinstalls,
            health.slow_calls,
            hook::SLOW_MS,
            health.slowest_us
        ));
        let mut text = head.join("\n");
        text.push_str("\n\nexact batches, speeds x targets:\n");
        text.push_str(&table(&run.cells));
        text.push('\n');
        text.push_str(&run.lines.join("\n"));
        text.push('\n');
        for m in run.misses.iter().take(40) {
            text.push_str(&format!(
                "note: miss, {} at {}{} (seed {}): {} at character {}; repro: {}\n      want {:?}\n      got  {:?}\n",
                m.target,
                m.speed,
                if m.load { " under load" } else { "" },
                m.seed,
                m.kind,
                m.at,
                if m.repro.is_empty() { "-" } else { &m.repro },
                m.want,
                m.got
            ));
        }
        let _ = std::fs::write(dir.join("stress.txt"), &text);
        let mut rows = String::from("target\tspeed\tload\tbatches\texact\tkeys\thook p50 us\thook p99 us\thook max us\tworst queue ms\tresent\tsettle avg ms\tsettle max ms\n");
        rows.push_str(&run.rows.join("\n"));
        let _ = std::fs::write(dir.join("stress.tsv"), rows + "\n");
        let mut misses = String::from("target\tspeed\tload\tseed\tkind\tat\tkeys\twant\tgot\trepro\n");
        for m in &run.misses {
            misses.push_str(&format!(
                "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
                m.target, m.speed, m.load, m.seed, m.kind, m.at, m.keys, m.want.replace('\n', "\\n"), m.got.replace('\n', "\\n"), m.repro
            ));
        }
        let _ = std::fs::write(dir.join("stress-misses.tsv"), misses);
        let _ = std::io::Write::write_all(&mut std::io::stdout(), (text + "\n").as_bytes());
        let report_only = std::env::var_os("ARKE_IME_SELFTEST_REPORT_ONLY").is_some();
        if failed && !report_only { ExitCode::FAILURE } else { ExitCode::SUCCESS }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ime::engine::Session;

    fn session() -> Session {
        Session::new(super::super::opts().engine_options())
    }

    fn ops(s: &str) -> Vec<Op> {
        s.chars().map(|c| if c == ' ' { Op::Space } else { Op::Char(c) }).collect()
    }

    #[test]
    fn the_model_types_as_the_engine_does() {
        let mut m = Model::new(session());
        for op in ops("vieetj gox ") {
            m.apply(op);
        }
        assert_eq!(m.text(), "việt gõ ");
    }

    #[test]
    fn the_model_follows_the_caret() {
        let mut m = Model::new(session());
        for op in ops("abc") {
            m.apply(op);
        }
        m.apply(Op::Left);
        m.apply(Op::Left);
        m.apply(Op::Char('x'));
        assert_eq!(m.text(), "axbc");
        m.apply(Op::End);
        m.apply(Op::Back);
        assert_eq!(m.text(), "axb");
        m.apply(Op::Space);
        m.apply(Op::Enter);
        for op in ops("dd") {
            m.apply(op);
        }
        m.apply(Op::Home);
        m.apply(Op::Char('q'));
        m.apply(Op::End);
        assert_eq!(m.text(), "axb \nqđ");
        m.apply(Op::Space);
        m.apply(Op::Dup);
        assert_eq!(m.text(), "axb \nqđ axb \nqđ ");
        assert_eq!(m.column(), 3);
    }

    /// Without the caret moving, the model is `engine::simulate`.
    #[test]
    fn the_model_is_the_engines_simulation() {
        let groups = super::super::corpus::groups();
        let pool = Pool::new(&groups);
        let takes = Takes { budget: 200, erase: true, ..Takes::default() };
        for seed in 0..100 {
            let mut at = 0;
            let words = script(&pool, takes, &mut Rng::new(seed), &mut at);
            let mut keys = String::new();
            for op in words.iter().flatten() {
                match op {
                    Op::Char(c) => keys.push(*c),
                    Op::Space => keys.push(' '),
                    Op::Back => keys.push('\u{8}'),
                    other => panic!("{other:?} without arrows"),
                }
            }
            let want = crate::ime::engine::simulate(&mut session(), &keys);
            assert_eq!(expected(&words, session()), want, "seed {seed}: {keys:?}");
        }
    }

    #[test]
    fn scripts_are_seeded_and_end_with_the_caret_at_the_end() {
        let groups = super::super::corpus::groups();
        let pool = Pool::new(&groups);
        let takes = Takes { arrows: true, enter: true, tab: true, dup: true, budget: 240, home_end: true, home_end_anywhere: false, erase: true };
        let (mut a, mut b) = (0, 0);
        let one = script(&pool, takes, &mut Rng::new(7), &mut a);
        let two = script(&pool, takes, &mut Rng::new(7), &mut b);
        assert_eq!(one, two);
        assert!(one.len() > 10);
        // Every word ends with its Space (and maybe Enter, Tab or the copy after it).
        for w in &one {
            assert!(w.iter().any(|o| *o == Op::Space), "{w:?}");
        }
        let mut m = Model::new(session());
        for op in one.iter().flatten() {
            m.apply(*op);
        }
        assert_eq!(m.caret, m.len());
        // Many seeds: the expected text is never empty, and the caret ends at the end.
        for seed in 0..200 {
            let mut at = 0;
            let words = script(&pool, takes, &mut Rng::new(seed), &mut at);
            let mut m = Model::new(session());
            for op in words.iter().flatten() {
                m.apply(*op);
            }
            assert!(m.len() > 0);
            assert_eq!(m.caret, m.len(), "seed {seed}: {}", notation(&words.concat()));
        }
    }

    #[test]
    fn misses_are_told_apart() {
        assert_eq!(kind_of_miss("việt ", "vit "), "dropped");
        assert_eq!(kind_of_miss("gõ ", "gõõ "), "extra");
        assert_eq!(kind_of_miss("ab ", "ba "), "reordered");
        assert_eq!(kind_of_miss("gõ ", "goõ"), "different");
        assert_eq!(first_difference("việt", "viêt"), 2);
    }

    #[test]
    fn the_rng_stays_in_range() {
        let mut r = Rng::new(1);
        for _ in 0..1000 {
            let v = r.range(3, 5);
            assert!((3..=5).contains(&v));
        }
        assert_eq!(r.range(4, 4), 4);
    }
}
