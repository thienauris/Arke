//! One typing session over the Rustkey engine: keys in, "delete n characters, type this" out.
//! ported from Rustkey (GPL-3.0, bigin-guild): `rust/ffi/src/lib.rs` (`process`, `finish_word`),
//! the bridge its macOS shell drives the engine through. The engine itself is the vendored
//! `rustkey-engine` crate (its one change is listed in its `VENDORED.md`).
//!
//! The session mirrors what the focused text field shows for the word being typed (`shown`).
//! A key either passes to the app as typed, or is swallowed and answered with the smallest
//! edit that turns the shown word into the new one.

use rustkey_engine::{Abbreviations, Engine, InputMethod, Key, ToneStyle};
use serde::{Deserialize, Serialize};

/// How marks are typed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Method {
    /// `aa` → â, `s` → sắc.
    #[default]
    Telex,
    /// `a6` → â, `a1` → sắc.
    Vni,
}

/// Where the tone mark sits in `oa`, `oe`, `uy`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Tone {
    /// `hòa`, `khỏe` (UniKey's default).
    #[default]
    Old,
    /// `hoà`, `khoẻ`.
    New,
}

/// What the session types with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    pub method: Method,
    pub tone: Tone,
    /// `cc` → ch, `nn` → ng and the other doubled consonants.
    pub quick_telex: bool,
    /// An English word typed in Vietnamese mode gets its keys back when the word ends.
    pub restore_english: bool,
    /// Escape gives back the keys of the word being typed.
    pub escape_restores: bool,
    /// Shortcuts and what they expand to at the end of a word; none when empty.
    pub abbreviations: Vec<(String, String)>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            method: Method::Telex,
            tone: Tone::Old,
            quick_telex: false,
            restore_english: true,
            escape_restores: true,
            abbreviations: Vec::new(),
        }
    }
}

/// One key, as the hook saw it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyIn {
    /// A character of the main block as it will be typed, Shift and Caps Lock applied: a letter
    /// (`a`, `A`), a top-row digit, or punctuation (`.`, `@`, `!`).
    Char(char),
    Backspace,
    Escape,
    Space,
    Enter,
    /// A key that types something outside a word and still reaches the app (Tab, the numeric
    /// keypad): the word ends as it does on punctuation, so English is restored.
    Break,
    /// Anything that moves the caret or is not typing (arrows, Home/End, Delete, function keys):
    /// the word is dropped, nothing is restored.
    Other,
}

/// What to do with the key.
///
/// - `passthrough` with nothing to send ([`is_plain`](Self::is_plain)): let the key through.
/// - `!passthrough`: swallow the key, delete `backspaces` characters, type `insert`.
/// - `passthrough` with something to send: swallow the key, do the replacement, then send the
///   key itself again (tagged), so it lands after the replacement (a restored English word
///   keeps the user's own Space, Enter or punctuation).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Output {
    /// Characters to delete before the caret.
    pub backspaces: usize,
    /// Text to type after deleting.
    pub insert: String,
    /// The key itself reaches the app.
    pub passthrough: bool,
}

impl Output {
    /// The key passes and nothing is sent.
    pub fn pass() -> Self {
        Self { backspaces: 0, insert: String::new(), passthrough: true }
    }

    /// Nothing is deleted or typed.
    pub fn is_plain(&self) -> bool {
        self.backspaces == 0 && self.insert.is_empty()
    }

    /// The edit turning `shown` into `word`, keeping the characters they start with.
    fn edit(shown: &str, word: &str, passthrough: bool) -> Self {
        let kept = shown.chars().zip(word.chars()).take_while(|(a, b)| a == b).count();
        Self {
            backspaces: shown.chars().count() - kept,
            insert: word.chars().skip(kept).collect(),
            passthrough,
        }
    }
}

/// The characters that join the parts of a domain, path, URL or email address: a shortcut right
/// after one is part of a name (`google.vn`), and one right before waits for Space (`vn.`).
fn joins(ch: char) -> bool {
    matches!(ch, '.' | '@' | '/' | '\\' | ':' | '-' | '_' | '=' | '&' | '?' | '#')
}

/// The word being typed in the focused field.
pub struct Session {
    opts: Options,
    engine: Engine,
    abbreviations: Abbreviations,
    /// What the field shows for this word.
    shown: String,
    /// The word follows a joining character with no space.
    joined: bool,
    /// A shortcut ended by a joining character (`vn.`): its expansion with that character, and
    /// how many characters it replaces. Space or Enter next expands it; any other key drops it.
    waiting: Option<(String, usize)>,
}

fn style(tone: Tone) -> ToneStyle {
    match tone {
        Tone::Old => ToneStyle::Old,
        Tone::New => ToneStyle::New,
    }
}

fn method(method: Method) -> InputMethod {
    match method {
        Method::Telex => InputMethod::Telex,
        Method::Vni => InputMethod::Vni,
    }
}

/// The engine's shortcut list from pairs; pairs it refuses (not letters or digits, repeated,
/// control characters) are left out.
fn shortcut_list(pairs: &[(String, String)]) -> Abbreviations {
    let mut tsv = String::new();
    for (shortcut, expansion) in pairs {
        let line = format!("{shortcut}\t{expansion}\n");
        let mut tried = tsv.clone();
        tried.push_str(&line);
        if Abbreviations::parse(&tried).is_ok() {
            tsv = tried;
        }
    }
    Abbreviations::parse(&tsv).unwrap_or_default()
}

/// Why a shortcut cannot be used, in the engine's words; `None` when it is fine on its own.
pub fn shortcut_error(shortcut: &str, expansion: &str) -> Option<&'static str> {
    Abbreviations::parse(&format!("{shortcut}\t{expansion}\n")).err().map(|e| e.reason)
}

/// Rustkey's built-in shortcuts (`vn` → Việt Nam, `ko` → không, ...), offered as a starting list.
pub fn builtin_shortcuts() -> Vec<(String, String)> {
    rustkey_engine::BUILTIN_TSV
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .filter_map(|l| l.split_once('\t'))
        .map(|(a, b)| (a.to_owned(), b.to_owned()))
        .collect()
}

impl Session {
    pub fn new(opts: Options) -> Self {
        let mut engine = Engine::with_method(style(opts.tone), method(opts.method));
        engine.set_quick_telex(opts.quick_telex);
        let abbreviations = shortcut_list(&opts.abbreviations);
        Self { opts, engine, abbreviations, shown: String::new(), joined: false, waiting: None }
    }

    /// Types on with new options; the word in progress is dropped.
    pub fn set_options(&mut self, opts: Options) {
        if opts.abbreviations != self.opts.abbreviations {
            self.abbreviations = shortcut_list(&opts.abbreviations);
        }
        self.opts = opts;
        self.reset();
    }

    pub fn options(&self) -> &Options {
        &self.opts
    }

    /// Drops the word without typing anything: the caret moved (mouse click, focus change,
    /// arrows) or a Ctrl/Alt/Win combination was pressed.
    pub fn reset(&mut self) {
        self.engine.reset(style(self.opts.tone), method(self.opts.method));
        self.engine.set_quick_telex(self.opts.quick_telex);
        self.shown.clear();
        self.shown.shrink_to(256);
        self.joined = false;
        self.waiting = None;
    }

    /// What the field shows for the word being typed.
    pub fn word(&self) -> &str {
        &self.shown
    }

    /// A word is in progress (a reset now would lose something).
    pub fn in_word(&self) -> bool {
        !self.shown.is_empty()
    }

    /// The word's keys as typed, when they differ from what is shown: what
    /// [`escape_restore`](Self::escape_restore) would give back.
    pub fn raw_keys(&self) -> Option<String> {
        let raw = self.engine.raw();
        (raw != self.shown).then_some(raw)
    }

    /// Gives back the keys of the word being typed (`việt` → `vieejt`) and ends the word; a
    /// plain pass when there is nothing to give back. The Escape key does this by itself when
    /// the option is on; this is for a shortcut of the app's own.
    pub fn escape_restore(&mut self) -> Output {
        self.waiting = None;
        let raw = self.engine.raw();
        if raw == self.shown {
            self.reset();
            return Output::pass();
        }
        let out = Output::edit(&self.shown, &raw, false);
        self.reset();
        out
    }

    /// Applies one key. A panic inside the engine drops the word and passes the key.
    pub fn key(&mut self, k: KeyIn) -> Output {
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.key_inner(k))) {
            Ok(out) => out,
            Err(_) => {
                self.engine = Engine::with_method(style(self.opts.tone), method(self.opts.method));
                self.reset();
                Output::pass()
            }
        }
    }

    fn key_inner(&mut self, k: KeyIn) -> Output {
        let waiting = self.waiting.take();
        match k {
            KeyIn::Char(ch) if ch.is_ascii_alphabetic() => self.letter(ch),
            KeyIn::Char(ch) if ch.is_ascii_digit() && self.opts.method == Method::Vni => {
                self.letter(ch)
            }
            KeyIn::Char(ch) if ch.is_ascii_digit() || ch.is_ascii_punctuation() => {
                let joiner = joins(ch).then_some(ch);
                let out = self.finish_word(joiner);
                self.joined = joiner.is_some();
                out
            }
            KeyIn::Break => self.finish_word(None),
            KeyIn::Char(_) | KeyIn::Other => {
                self.reset();
                Output::pass()
            }
            KeyIn::Backspace => {
                if self.shown.is_empty() {
                    // Deleting text before the caret: what precedes it is unknown.
                    self.joined = false;
                }
                let word = self.engine.press(Key::Backspace);
                // The key passes when the word is what was shown less its last character.
                let last = self.shown.char_indices().next_back().map_or(0, |(i, _)| i);
                let passed = word == self.shown[..last];
                let out =
                    if passed { Output::pass() } else { Output::edit(&self.shown, &word, false) };
                self.shown.clear();
                self.shown.push_str(&word);
                out
            }
            KeyIn::Escape => {
                // Escape is an undo, not a key to own: with nothing transformed, or with the
                // option off, it only ends the word and reaches the app.
                if !self.opts.escape_restores || self.engine.raw() == self.shown {
                    self.reset();
                    return Output::pass();
                }
                self.escape_restore()
            }
            KeyIn::Space | KeyIn::Enter => match waiting {
                Some((text, backspaces)) => {
                    self.reset();
                    Output { backspaces, insert: text, passthrough: true }
                }
                None => self.finish_word(None),
            },
        }
    }

    /// A letter (or a VNI digit) of the word.
    fn letter(&mut self, ch: char) -> Output {
        let word = self.engine.press_char(ch);
        // The key passes when the word is what was shown plus this character.
        let passed = word.strip_suffix(ch) == Some(self.shown.as_str());
        let out = if passed { Output::pass() } else { Output::edit(&self.shown, word, false) };
        self.shown.clear();
        self.shown.push_str(word);
        out
    }

    /// Ends the word on a key that still reaches the app: a shortcut's expansion or the English
    /// keys replace what is shown first. A shortcut ended by `joiner` waits instead.
    fn finish_word(&mut self, joiner: Option<char>) -> Output {
        let none = Abbreviations::default();
        let list = if self.joined { &none } else { &self.abbreviations };
        let raw = self.engine.raw();
        let waiting = joiner
            .and_then(|j| list.expand(&raw).map(|expansion| format!("{expansion}{j}")));
        let restored = if waiting.is_some() {
            if self.opts.restore_english { self.engine.end_word_with(&none) } else { None }
        } else if self.opts.restore_english {
            self.engine.end_word_with(list)
        } else {
            list.expand(&raw).map(str::to_owned)
        };
        let out = match &restored {
            Some(text) if !self.shown.is_empty() => Output::edit(&self.shown, text, true),
            _ => Output::pass(),
        };
        let shown = restored.as_deref().unwrap_or(&self.shown).chars().count();
        self.reset();
        self.waiting = waiting.map(|text| (text, shown + 1));
        out
    }
}

/// Types `keys` into an empty field through a session and returns what the field shows: the
/// same edits the hook sends, applied to a string. `\u{8}` is Backspace, `\u{1b}` Escape, `\n`
/// Enter, `\t` a [`KeyIn::Break`]. For tests of every layer.
pub fn simulate(session: &mut Session, keys: &str) -> String {
    let mut field: Vec<char> = Vec::new();
    for ch in keys.chars() {
        let (key, typed) = match ch {
            '\u{8}' => (KeyIn::Backspace, None),
            '\u{1b}' => (KeyIn::Escape, None),
            ' ' => (KeyIn::Space, Some(' ')),
            '\n' => (KeyIn::Enter, Some('\n')),
            '\t' => (KeyIn::Break, Some('\t')),
            c => (KeyIn::Char(c), Some(c)),
        };
        let out = session.key(key);
        field.truncate(field.len().saturating_sub(out.backspaces));
        field.extend(out.insert.chars());
        if out.passthrough {
            match (key, typed) {
                (KeyIn::Backspace, _) => {
                    field.pop();
                }
                (_, Some(c)) => field.push(c),
                _ => {}
            }
        }
    }
    field.into_iter().collect()
}

#[cfg(test)]
mod tests;
