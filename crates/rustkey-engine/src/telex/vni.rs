//! VNI: digits after the letters add the marks (prd.md § 5.2). A child of the
//! Telex word model, so tone placement, Backspace and Escape work the same.

use super::{Keys, Letter, Modifier, Short, Word};
use crate::auto_restore::tone_breaks_word;
use crate::tone::Tone;

enum Outcome {
    Applied,
    // The key had nothing to mark: it is a digit in the word.
    Literal,
    // The same mark again: it is undone and the digit stays. The digit takes
    // these keys too, so Backspace removes the undone mark's keys with it.
    Undone(Vec<usize>),
}

const FINALS: [&str; 9] = ["", "c", "ch", "m", "n", "ng", "nh", "p", "t"];

impl Word {
    pub(crate) fn press_vni(&mut self, key: char, raw_index: usize) {
        self.press_unless_english(raw_index, key, |word| word.press_vni_key(key, raw_index));
    }

    fn press_vni_key(&mut self, key: char, raw_index: usize) {
        let lower = key.to_lowercase().next().unwrap_or(key);
        let upper = lower != key;
        let outcome = match lower {
            '1' => self.vni_tone(Tone::Sac, raw_index),
            '2' => self.vni_tone(Tone::Huyen, raw_index),
            '3' => self.vni_tone(Tone::Hoi, raw_index),
            '4' => self.vni_tone(Tone::Nga, raw_index),
            '5' => self.vni_tone(Tone::Nang, raw_index),
            '0' => self.vni_clear_tone(raw_index),
            '6' => self.vni_mark(Self::circumflex_targets, Modifier::Circumflex, raw_index),
            '7' => self.vni_mark(Self::horn_targets, Modifier::Horn, raw_index),
            '8' => self.vni_mark(Self::breve_targets, Modifier::Breve, raw_index),
            '9' => self.vni_mark(Self::stroke_targets, Modifier::Stroke, raw_index),
            _ => Outcome::Literal,
        };
        match outcome {
            Outcome::Applied => {}
            Outcome::Literal => self.letters.push(Letter::plain(lower, upper, raw_index)),
            Outcome::Undone(keys) => {
                self.cancel_keys.push(raw_index);
                let mut digit = Letter::plain(lower, upper, raw_index);
                digit.keys = Keys::default();
                digit.keys.extend(keys);
                digit.keys.push(raw_index);
                self.letters.push(digit);
            }
        }
        self.complete_uo();
    }

    fn vni_tone(&mut self, tone: Tone, raw_index: usize) -> Outcome {
        if !self.letters.iter().any(Letter::is_vowel)
            || (self.tone != Some(tone) && tone_breaks_word(&self.letters, tone))
        {
            return Outcome::Literal;
        }
        if self.tone == Some(tone) {
            self.tone = None;
            // A copy, so `tone_keys` keeps its buffer for the next tone.
            let keys = self.tone_keys.clone();
            self.tone_keys.clear();
            self.english = true;
            return Outcome::Undone(keys);
        }
        self.tone = Some(tone);
        self.tone_keys.push(raw_index);
        Outcome::Applied
    }

    // 0 takes the tone off and is not typed; with no tone it is a digit. The
    // last letter takes the tone's keys and the 0, so Backspace removes them.
    fn vni_clear_tone(&mut self, raw_index: usize) -> Outcome {
        if self.tone.is_none() {
            return Outcome::Literal;
        }
        self.tone = None;
        if let Some(last) = self.letters.last_mut() {
            last.keys.extend(self.tone_keys.drain(..));
            last.keys.push(raw_index);
        } else {
            self.tone_keys.clear();
        }
        Outcome::Applied
    }

    fn vni_mark(
        &mut self,
        targets: fn(&Self) -> Option<Keys>,
        modifier: Modifier,
        raw_index: usize,
    ) -> Outcome {
        let Some(targets) = targets(self) else {
            return Outcome::Literal;
        };
        let targets = targets.as_slice();
        if targets.iter().all(|&index| self.letters[index].modifier == modifier) {
            // Every key after a target's own letter added a mark or cleared
            // a tone on it; they all leave with the digit that undid it.
            let mut keys = Vec::new();
            for &index in targets {
                let letter = &mut self.letters[index];
                letter.modifier = Modifier::None;
                keys.extend_from_slice(&letter.keys.as_slice()[1..]);
                letter.keys.truncate(1);
            }
            keys.sort_unstable();
            return Outcome::Undone(keys);
        }
        for &index in targets {
            self.letters[index].modifier = modifier;
        }
        self.letters[targets[0]].keys.push(raw_index);
        Outcome::Applied
    }

    // The vowel group by its plain letters, so a mark already there can be
    // replaced (`a8` then 6 → â) or undone, and the letters after it.
    fn plain_group(&self) -> Option<(usize, Short, Short)> {
        let (start, last_vowel) = self.vowel_group()?;
        let group = Short::of(self.letters[start..=last_vowel].iter().map(|l| l.base));
        let tail = Short::of(self.letters[last_vowel + 1..].iter().map(|l| l.base));
        Some((start, group, tail))
    }

    fn circumflex_targets(&self) -> Option<Keys> {
        let (start, group, tail) = self.plain_group()?;
        if !FINALS.contains(&tail.as_str()) {
            return None;
        }
        let offset = match group.as_str() {
            "a" | "ay" | "au" | "e" | "eu" | "o" | "oi" => 0,
            "ua" | "uay" | "ie" | "ye" | "ue" | "ieu" | "yeu" | "uo" | "uoi" => 1,
            "uye" => 2,
            _ => return None,
        };
        Some(Keys::one(start + offset))
    }

    fn horn_targets(&self) -> Option<Keys> {
        let (start, group, tail) = self.plain_group()?;
        if !FINALS.contains(&tail.as_str()) {
            return None;
        }
        let open = tail.as_str().is_empty();
        Some(match group.as_str() {
            "o" | "u" | "oi" | "ui" | "uu" => Keys::one(start),
            "ua" if open => Keys::one(start),
            // An open `uơ` is a word of its own (huơ, thuở).
            "uo" if open => Keys::one(start + 1),
            "uo" | "uoi" | "uou" => {
                let mut both = Keys::one(start);
                both.push(start + 1);
                both
            }
            _ => return None,
        })
    }

    fn breve_targets(&self) -> Option<Keys> {
        let (start, group, tail) = self.plain_group()?;
        if !FINALS.contains(&tail.as_str()) {
            return None;
        }
        Some(match group.as_str() {
            "a" => Keys::one(start),
            "oa" => Keys::one(start + 1),
            _ => return None,
        })
    }

    // `đ` is only ever an initial.
    fn stroke_targets(&self) -> Option<Keys> {
        (self.letters.first()?.base == 'd').then(|| Keys::one(0))
    }
}
