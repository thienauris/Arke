use crate::auto_restore::tone_breaks_word;
use crate::tone::{self, Tone};
use crate::ToneStyle;

mod vni;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Modifier {
    None,
    Circumflex,
    Breve,
    Horn,
    Stroke,
}

const INLINE_KEYS: usize = 4;

// Room a cleared word keeps: longer than any Vietnamese or common English word.
const KEPT_LETTERS: usize = 64;

/// A short list of indices (a letter's raw keys, or the letters a mark
/// targets), held inline up to `INLINE_KEYS` so it costs no allocation; a
/// longer list (an undone mark's keys) moves to the heap.
#[derive(Clone, Debug, Default)]
pub(crate) struct Keys {
    inline: [usize; INLINE_KEYS],
    len: usize,
    // Holds every key once `len` passes `INLINE_KEYS`.
    spill: Vec<usize>,
}

impl Keys {
    fn one(key: usize) -> Self {
        let mut keys = Self::default();
        keys.push(key);
        keys
    }

    pub(crate) fn as_slice(&self) -> &[usize] {
        if self.len <= INLINE_KEYS {
            &self.inline[..self.len]
        } else {
            &self.spill
        }
    }

    fn as_mut_slice(&mut self) -> &mut [usize] {
        if self.len <= INLINE_KEYS {
            &mut self.inline[..self.len]
        } else {
            &mut self.spill
        }
    }

    fn push(&mut self, key: usize) {
        if self.len < INLINE_KEYS {
            self.inline[self.len] = key;
        } else {
            if self.len == INLINE_KEYS {
                self.spill.extend_from_slice(&self.inline);
            }
            self.spill.push(key);
        }
        self.len += 1;
    }

    fn extend(&mut self, keys: impl IntoIterator<Item = usize>) {
        for key in keys {
            self.push(key);
        }
    }

    fn truncate(&mut self, len: usize) {
        if len >= self.len {
            return;
        }
        if self.len > INLINE_KEYS {
            self.spill.truncate(len);
            if len <= INLINE_KEYS {
                self.inline[..len].copy_from_slice(&self.spill);
                self.spill.clear();
            }
        }
        self.len = len;
    }

    fn first(&self) -> Option<usize> {
        self.as_slice().first().copied()
    }

    fn len(&self) -> usize {
        self.len
    }

    fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn into_vec(self) -> Vec<usize> {
        if self.len <= INLINE_KEYS {
            self.inline[..self.len].to_vec()
        } else {
            self.spill
        }
    }
}

/// Up to `SHORT_BYTES` of text on the stack, to match a letter run against
/// the spelling tables without allocating. A longer run reads as `"\0"`,
/// which no table holds, as no run that long matches one.
struct Short {
    bytes: [u8; SHORT_BYTES],
    len: usize,
}

const SHORT_BYTES: usize = 16;

impl Short {
    fn of(chars: impl IntoIterator<Item = char>) -> Self {
        let mut short = Self {
            bytes: [0; SHORT_BYTES],
            len: 0,
        };
        for ch in chars {
            if short.len + ch.len_utf8() > SHORT_BYTES {
                short.len = usize::MAX;
                break;
            }
            short.len += ch.encode_utf8(&mut short.bytes[short.len..]).len();
        }
        short
    }

    fn as_str(&self) -> &str {
        if self.len == usize::MAX {
            return "\0";
        }
        std::str::from_utf8(&self.bytes[..self.len]).expect("whole chars were written")
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Letter {
    pub base: char,
    pub modifier: Modifier,
    // `base` is always lowercase so the Telex and syllable tables stay
    // case-free; the typed case is put back when the word is rendered.
    upper: bool,
    keys: Keys,
}

impl Letter {
    fn plain(base: char, upper: bool, key: usize) -> Self {
        Self {
            base,
            modifier: Modifier::None,
            upper,
            keys: Keys::one(key),
        }
    }

    pub(crate) fn is_vowel(&self) -> bool {
        matches!(self.base, 'a' | 'e' | 'i' | 'o' | 'u' | 'y')
    }

    /// The letter with its vowel modifier applied and no tone mark.
    pub(crate) fn marked(&self) -> char {
        match (self.base, self.modifier) {
            ('a', Modifier::Circumflex) => 'â',
            ('a', Modifier::Breve) => 'ă',
            ('e', Modifier::Circumflex) => 'ê',
            ('o', Modifier::Circumflex) => 'ô',
            ('o', Modifier::Horn) => 'ơ',
            ('u', Modifier::Horn) => 'ư',
            ('d', Modifier::Stroke) => 'đ',
            (base, _) => base,
        }
    }
}

/// The Quick settings: Quick Telex pairs (`cc` → ch) and quick consonants
/// (`f` → ph to start a word, `g` → ng to end one).
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Quick {
    pub telex: bool,
    pub consonants: bool,
}

pub(crate) struct Word {
    letters: Vec<Letter>,
    tone: Option<Tone>,
    // Every key that set the current tone: a changed tone (`sf`) keeps the
    // earlier key, which goes with the tone when its vowel is deleted.
    tone_keys: Vec<usize>,
    // Raw indices of keys that undid a transform (`rr`, `aaa`, `ww`): Telex
    // commands, not letters the user meant to type.
    cancel_keys: Vec<usize>,
    // Raw indices of keys whose circumflex a later repeat took off (`thêm` +
    // `e` → theme), so the word's spellings leave them out.
    undone_marks: Vec<usize>,
    // Raw indices of the second keys of Quick Telex pairs (`cc` → ch), so a
    // third key can undo the pair.
    quick_keys: Vec<usize>,
    // A tone key pressed again to give back its letter (`ss` → s) means the
    // user is typing English: the rest of the word is plain letters until a
    // Backspace. Other undos (`ooo` → oo) are Vietnamese too: boóng, soóc.
    english: bool,
}

impl Word {
    pub(crate) fn new() -> Self {
        Self {
            letters: Vec::new(),
            tone: None,
            tone_keys: Vec::new(),
            cancel_keys: Vec::new(),
            undone_marks: Vec::new(),
            quick_keys: Vec::new(),
            english: false,
        }
    }

    /// Empties the word, keeping its buffers for the next one; a very long
    /// word's are given back, so it doesn't hold its memory until the app quits.
    pub(crate) fn clear(&mut self) {
        self.letters.clear();
        self.letters.shrink_to(KEPT_LETTERS);
        self.tone = None;
        self.tone_keys.clear();
        self.cancel_keys.clear();
        self.undone_marks.clear();
        self.quick_keys.clear();
        self.english = false;
    }

    pub(crate) fn press(&mut self, key: char, raw_index: usize, quick: Quick) {
        self.press_unless_english(raw_index, key, |word| word.press_telex(key, raw_index, quick));
    }

    /// Runs `press` on the word, or adds `key` as a plain letter once an undone
    /// tone has made the word English.
    pub(crate) fn press_unless_english(&mut self, raw_index: usize, key: char, press: impl FnOnce(&mut Self)) {
        if self.english {
            let lower = key.to_lowercase().next().unwrap_or(key);
            self.letters.push(Letter::plain(lower, lower != key, raw_index));
            return;
        }
        press(self);
    }

    fn press_telex(&mut self, key: char, raw_index: usize, quick: Quick) {
        let lower = key.to_lowercase().next().unwrap_or(key);
        let upper = lower != key;
        if (quick.consonants && self.press_consonant(lower, upper, raw_index))
            || (quick.telex && self.press_quick(lower, upper, raw_index))
        {
            self.complete_uo();
            return;
        }
        match lower {
            's' | 'f' | 'r' | 'x' | 'j' => self.press_tone(lower, upper, raw_index),
            'w' => self.press_w(upper, raw_index),
            'a' => self.press_doubling('a', Modifier::Circumflex, upper, raw_index),
            'e' => self.press_doubling('e', Modifier::Circumflex, upper, raw_index),
            'o' => self.press_doubling('o', Modifier::Circumflex, upper, raw_index),
            'd' => self.press_doubling('d', Modifier::Stroke, upper, raw_index),
            _ => self.letters.push(Letter::plain(lower, upper, raw_index)),
        }
        self.complete_uo();
    }

    // `f` → ph, `j` → gi, `w` → qu to start a word; `g` → ng, `h` → nh,
    // `k` → ch after a vowel. The pair's second letter holds no key, so
    // Backspace takes both; the same key again undoes the pair (`ff` → f).
    fn press_consonant(&mut self, key: char, upper: bool, raw_index: usize) -> bool {
        let (first, second, second_upper) = match key {
            'f' => ('p', 'h', false),
            'j' => ('g', 'i', false),
            'w' => ('q', 'u', false),
            'g' => ('n', 'g', upper),
            'h' => ('n', 'h', upper),
            'k' => ('c', 'h', upper),
            _ => return false,
        };
        let count = self.letters.len();
        if count >= 2 {
            let (before, last) = (&self.letters[count - 2], &self.letters[count - 1]);
            if last.keys.is_empty() && before.base == first && last.base == second {
                self.letters.pop();
                let letter = self.letters.last_mut().expect("checked above");
                letter.base = key;
                letter.keys.push(raw_index);
                self.cancel_keys.push(raw_index);
                // `jf` → gì, then `j`: the tone had only the pair's i to sit on.
                self.drop_stranded_tone();
                return true;
            }
        }
        let opens = matches!(key, 'f' | 'j' | 'w') && self.letters.is_empty();
        // The u of qu and the i of gi are part of the initial, not a vowel to close.
        let initial_only = count == 2
            && matches!((self.letters[0].base, self.letters[1].base), ('q', 'u') | ('g', 'i'));
        let closes = matches!(key, 'g' | 'h' | 'k')
            && !initial_only
            && self.letters.last().is_some_and(Letter::is_vowel);
        if !opens && !closes {
            return false;
        }
        self.letters.push(Letter::plain(first, upper, raw_index));
        self.letters.push(Letter {
            base: second,
            modifier: Modifier::None,
            upper: second_upper,
            keys: Keys::default(),
        });
        true
    }

    // `cc` → ch, `gg` → gi, `kk` → kh, `nn` → ng, `pp` → ph, `qq` → qu,
    // `tt` → th; the same key again undoes the pair (`ccc` → cc).
    fn press_quick(&mut self, key: char, upper: bool, raw_index: usize) -> bool {
        let second = match key {
            'c' | 'k' | 'p' | 't' => 'h',
            'g' => 'i',
            'n' => 'g',
            'q' => 'u',
            _ => return false,
        };
        let count = self.letters.len();
        let Some(last) = self.letters.last() else {
            return false;
        };
        let undo = count >= 2
            && last.base == second
            && last.keys.len() == 1
            && last.keys.first().is_some_and(|first| self.quick_keys.contains(&first))
            && self.letters[count - 2].base == key;
        if undo {
            let last = self.letters.last_mut().expect("checked above");
            last.base = key;
            last.upper = upper;
            last.keys.push(raw_index);
            self.cancel_keys.push(raw_index);
            // `ggf` → gì, then `g`: the tone had only the pair's i to sit on.
            self.drop_stranded_tone();
            return true;
        }
        // A letter a pair made starts no pair of its own (`nng` stays ngg).
        if last.base != key
            || last.modifier != Modifier::None
            || last.keys.len() != 1
            || last.keys.first().is_some_and(|first| self.quick_keys.contains(&first))
        {
            return false;
        }
        self.letters.push(Letter::plain(second, upper, raw_index));
        self.quick_keys.push(raw_index);
        true
    }

    fn press_tone(&mut self, key: char, upper: bool, raw_index: usize) {
        let tone = Tone::of_key(key).expect("a tone key maps to a tone");
        if !self.letters.iter().any(Letter::is_vowel)
            || (self.tone != Some(tone) && tone_breaks_word(&self.letters, tone))
        {
            self.letters.push(Letter::plain(key, upper, raw_index));
            return;
        }
        if self.tone == Some(tone) {
            self.tone = None;
            self.tone_keys.clear();
            self.cancel_keys.push(raw_index);
            self.letters.push(Letter::plain(key, upper, raw_index));
            self.english = true;
        } else {
            self.tone = Some(tone);
            self.tone_keys.push(raw_index);
        }
    }

    fn press_doubling(&mut self, base: char, modifier: Modifier, upper: bool, raw_index: usize) {
        let undo = self.circumflex_undo_target(base);
        match self.letters.last_mut() {
            Some(last) if last.base == base && last.modifier == Modifier::None => {
                last.modifier = modifier;
                last.keys.push(raw_index);
            }
            Some(last) if last.base == base && last.modifier == modifier => {
                last.modifier = Modifier::None;
                self.cancel_keys.push(raw_index);
                self.letters.push(Letter::plain(base, upper, raw_index));
            }
            _ if let Some(index) = undo => {
                // `thêm` + `e` → `theme`: the repeat undoes the circumflex it
                // would have made, as an adjacent one does (`eee` → `ee`). A
                // vowel after the final is no Vietnamese syllable, so the rest
                // of the word is plain letters (`theemes` → themes).
                let target = &mut self.letters[index];
                target.modifier = Modifier::None;
                self.undone_marks.extend(target.keys.as_slice().last());
                self.letters.push(Letter::plain(base, upper, raw_index));
                self.english = true;
            }
            _ => match self
                .circumflex_target(base)
                .or_else(|| self.switch_target(base))
                .or_else(|| self.stroke_target(base))
            {
                Some(index) => {
                    self.letters[index].modifier = modifier;
                    self.letters[index].keys.push(raw_index);
                }
                None => self.letters.push(Letter::plain(base, upper, raw_index)),
            },
        }
    }

    // A repeated a/e/o reaches back over a trailing glide or final consonant
    // to the vowel group, like `w` (`tienge` → tiêng, `homo` → hôm). Only
    // groups with a Vietnamese reading take it, so `seven` and `people` don't.
    fn circumflex_target(&self, base: char) -> Option<usize> {
        if !matches!(base, 'a' | 'e' | 'o') {
            return None;
        }
        let (start, last_vowel) = self.vowel_group()?;
        let tail = Short::of(self.letters[last_vowel + 1..].iter().map(|l| l.base));
        if !matches!(tail.as_str(), "" | "c" | "ch" | "m" | "n" | "ng" | "nh" | "p" | "t") {
            return None;
        }
        let group = Short::of(self.letters[start..=last_vowel].iter().map(Letter::marked));
        let target = start + circumflex_offset(base, group.as_str())?;
        // An adjacent repeat is the ordinary doubling (or its escape).
        (target + 1 < self.letters.len()).then_some(target)
    }

    // The vowel a repeated a/e/o would reach back to when it already carries
    // that circumflex (`thêm` + `e`), so the repeat undoes it.
    fn circumflex_undo_target(&self, base: char) -> Option<usize> {
        if !matches!(base, 'a' | 'e' | 'o') {
            return None;
        }
        let (start, last_vowel) = self.vowel_group()?;
        let tail = Short::of(self.letters[last_vowel + 1..].iter().map(|l| l.base));
        if !matches!(tail.as_str(), "" | "c" | "ch" | "m" | "n" | "ng" | "nh" | "p" | "t") {
            return None;
        }
        let group = Short::of(self.letters[start..=last_vowel].iter().map(|letter| {
            if letter.modifier == Modifier::Circumflex { letter.base } else { letter.marked() }
        }));
        let target = start + circumflex_offset(base, group.as_str())?;
        let letter = &self.letters[target];
        let undoes = letter.base == base && letter.modifier == Modifier::Circumflex;
        // An adjacent repeat is the ordinary escape (`eee` → `ee`).
        (undoes && target + 1 < self.letters.len()).then_some(target)
    }

    // A repeated a or o turns ă into â and ơ into ô (`tawsta` → tất), as `w`
    // turns them back (`taastw` → tắt).
    fn switch_target(&self, base: char) -> Option<usize> {
        let (start, last_vowel) = self.vowel_group()?;
        let tail = Short::of(self.letters[last_vowel + 1..].iter().map(|l| l.base));
        if !matches!(tail.as_str(), "" | "c" | "ch" | "m" | "n" | "ng" | "nh" | "p" | "t") {
            return None;
        }
        let group = Short::of(self.letters[start..=last_vowel].iter().map(Letter::marked));
        match (base, group.as_str()) {
            ('a', "ă") | ('o', "ơ" | "ơi") => Some(start),
            _ => None,
        }
    }

    // `đ` is only ever an initial, so a later `d` reaches back to a leading
    // plain `d` (`doand` → đoan), but only over a vowel run and a valid final:
    // `demand` and `dated` stay letters while they are typed.
    fn stroke_target(&self, base: char) -> Option<usize> {
        let first = self.letters.first()?;
        if base != 'd' || first.base != 'd' || first.modifier != Modifier::None {
            return None;
        }
        let rest = &self.letters[1..];
        let vowels = rest.iter().take_while(|l| l.is_vowel()).count();
        let tail = Short::of(rest[vowels..].iter().map(|l| l.base));
        let final_ok = matches!(tail.as_str(), "" | "c" | "ch" | "m" | "n" | "ng" | "nh" | "p" | "t");
        (vowels > 0 && final_ok).then_some(0)
    }

    // The word's last vowel group, without the u of `qu` or the i of `gi`.
    fn vowel_group(&self) -> Option<(usize, usize)> {
        let last_vowel = self.letters.iter().rposition(Letter::is_vowel)?;
        let mut start = last_vowel;
        while start > 0 && self.letters[start - 1].is_vowel() {
            start -= 1;
        }
        if start == 1
            && last_vowel > 1
            && matches!((self.letters[0].base, self.letters[1].base), ('q', 'u') | ('g', 'i'))
        {
            start = 2;
        }
        Some((start, last_vowel))
    }

    fn press_w(&mut self, upper: bool, raw_index: usize) {
        if let Some(last) = self.letters.last_mut()
            && matches!(
                (last.base, last.modifier),
                ('a', Modifier::Breve) | ('o' | 'u', Modifier::Horn)
            )
        {
            last.modifier = Modifier::None;
            self.cancel_keys.push(raw_index);
            self.letters.push(Letter::plain('w', upper, raw_index));
            return;
        }
        let Some((targets, modifier)) = self.w_targets() else {
            self.letters.push(Letter::plain('w', upper, raw_index));
            return;
        };
        for &index in targets.as_slice() {
            self.letters[index].modifier = modifier;
        }
        self.letters[targets.as_slice()[0]].keys.push(raw_index);
    }

    // The letters `w` marks: it reaches back over a trailing glide or final
    // consonant to the word's vowel group (`oiw` → ơi, `truongw` → trương).
    // A group with no Telex reading for `w` gets none, and the `w` is a letter.
    fn w_targets(&self) -> Option<(Keys, Modifier)> {
        let (start, last_vowel) = self.vowel_group()?;
        let group = Short::of(self.letters[start..=last_vowel].iter().map(Letter::marked));
        let open = last_vowel + 1 == self.letters.len();
        let horn = Modifier::Horn;
        Some(match group.as_str() {
            "a" | "â" => (Keys::one(start), Modifier::Breve),
            "ô" | "ôi" => (Keys::one(start), horn),
            "o" | "u" | "oi" | "ui" | "uu" => (Keys::one(start), horn),
            "ua" if open => (Keys::one(start), horn),
            "oa" => (Keys::one(start + 1), Modifier::Breve),
            // An open `uơ` is a word of its own (huơ, thuở); anything after
            // it makes the pair ươ.
            "uo" if open => (Keys::one(start + 1), horn),
            "uo" | "uoi" | "uou" => {
                let mut both = Keys::one(start);
                both.push(start + 1);
                (both, horn)
            }
            "ưo" | "ưoi" | "ưou" => (Keys::one(start + 1), horn),
            _ => return None,
        })
    }

    // `uơ` followed by another letter is always `ươ` (đươc → được, ngươi).
    fn complete_uo(&mut self) {
        let skip_qu = self.letters.first().is_some_and(|first| first.base == 'q');
        for index in 0..self.letters.len().saturating_sub(2) {
            if index == 1 && skip_qu {
                continue;
            }
            let (u, o) = (&self.letters[index], &self.letters[index + 1]);
            if (u.base, u.modifier, o.base, o.modifier)
                == ('u', Modifier::None, 'o', Modifier::Horn)
            {
                self.letters[index].modifier = Modifier::Horn;
            }
        }
    }

    // Removes the last visible letter and returns the raw key indices it took.
    pub(crate) fn backspace(&mut self, style: ToneStyle) -> Vec<usize> {
        self.english = false;
        let Some(last_index) = self.letters.len().checked_sub(1) else {
            return Vec::new();
        };
        let target = tone::tone_index(&self.letters, style);
        let last_is_vowel = self.letters[last_index].is_vowel();
        let mut removed = self.letters.pop().expect("checked above").keys.into_vec();
        // A quick consonant's second letter holds no key: the pair goes together.
        if removed.is_empty()
            && let Some(first) = self.letters.pop()
        {
            removed = first.keys.into_vec();
        }
        if self.tone.is_some() && (target == Some(last_index) || (target.is_none() && last_is_vowel))
        {
            self.tone = None;
            removed.append(&mut self.tone_keys);
        }
        removed
    }

    pub(crate) fn remap(&mut self, removed: &[usize]) {
        let mut sorted = removed.to_vec();
        sorted.sort_unstable();
        let shift = |index: usize| index - sorted.iter().filter(|&&r| r < index).count();
        for letter in &mut self.letters {
            for key in letter.keys.as_mut_slice() {
                *key = shift(*key);
            }
        }
        for key in &mut self.tone_keys {
            *key = shift(*key);
        }
        self.cancel_keys.retain(|key| !sorted.contains(key));
        for key in &mut self.cancel_keys {
            *key = shift(*key);
        }
        self.undone_marks.retain(|key| !sorted.contains(key));
        for key in &mut self.undone_marks {
            *key = shift(*key);
        }
        self.quick_keys.retain(|key| !sorted.contains(key));
        for key in &mut self.quick_keys {
            *key = shift(*key);
        }
    }

    pub(crate) fn letters(&self) -> &[Letter] {
        &self.letters
    }

    pub(crate) fn tone(&self) -> Option<Tone> {
        self.tone
    }

    // An undone pair that leaves no vowel drops the tone; its keys join the
    // last letter, so Backspace removes them with it.
    fn drop_stranded_tone(&mut self) {
        if self.tone.is_none() || self.letters.iter().any(Letter::is_vowel) {
            return;
        }
        self.tone = None;
        self.cancel_keys.extend(&self.tone_keys);
        if let Some(last) = self.letters.last_mut() {
            last.keys.extend(self.tone_keys.drain(..));
        } else {
            self.tone_keys.clear();
        }
    }

    /// True when a quick consonant made part of the word (`f` → ph, `g` → ng).
    pub(crate) fn has_quick_consonant(&self) -> bool {
        self.letters.iter().any(|letter| letter.keys.is_empty())
    }

    pub(crate) fn cancel_keys(&self) -> &[usize] {
        &self.cancel_keys
    }

    pub(crate) fn undone_marks(&self) -> &[usize] {
        &self.undone_marks
    }

    #[cfg(test)]
    pub(crate) fn render(&self, style: ToneStyle) -> String {
        let mut shown = String::new();
        self.render_into(style, &mut shown);
        shown
    }

    /// Writes the word into `out`, replacing what it held and keeping its buffer.
    pub(crate) fn render_into(&self, style: ToneStyle, out: &mut String) {
        out.clear();
        let target = self
            .tone
            .and_then(|tone| Some((tone::tone_index(&self.letters, style)?, tone)));
        for (index, letter) in self.letters.iter().enumerate() {
            let shown = match target {
                Some((target_index, tone)) if target_index == index => tone::accented(letter, tone),
                _ => letter.marked(),
            };
            out.push(if letter.upper {
                shown.to_uppercase().next().unwrap_or(shown)
            } else {
                shown
            });
        }
    }
}

// Where in a plain vowel group a repeated a/e/o puts its circumflex, for the
// groups with a Vietnamese reading (`ie` + `e` → iê), so `seven` doesn't.
fn circumflex_offset(base: char, group: &str) -> Option<usize> {
    match (base, group) {
        ('a', "a" | "ay" | "au") | ('e', "e" | "eu") | ('o', "o" | "oi") => Some(0),
        ('a', "ua" | "uay") | ('e', "ie" | "ye" | "ue" | "ieu" | "yeu") | ('o', "uo" | "uoi") => Some(1),
        ('e', "uye") => Some(2),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clearing_a_very_long_word_gives_its_memory_back() {
        let mut word = Word::new();
        for index in 0..10_000 {
            word.press('b', index, Quick::default());
        }
        word.clear();
        assert!(word.letters.capacity() <= KEPT_LETTERS, "kept {} letters", word.letters.capacity());
        word.press('b', 0, Quick::default());
        word.clear();
        assert!(word.letters.capacity() > 0, "an ordinary word's buffer was dropped");
    }

    #[test]
    fn keys_spill_past_the_inline_room_and_come_back() {
        let mut keys = Keys::one(0);
        keys.extend(1..10);
        assert_eq!(keys.as_slice(), &(0..10).collect::<Vec<_>>()[..]);
        keys.truncate(2);
        assert_eq!(keys.as_slice(), &[0, 1]);
        keys.push(7);
        assert_eq!(keys.into_vec(), vec![0, 1, 7]);
    }
}
