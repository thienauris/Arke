//! Decides whether a finished word keeps its typed keys instead of the Telex
//! rendering: an English word from the embedded list, a rendering that is not
//! a valid Vietnamese syllable, or an English word whose rendering is no
//! syllable Vietnamese uses (prd.md § 6.1).

use std::sync::OnceLock;

use crate::telex::Letter;
use crate::tone::Tone;

const ENGLISH_WORDS: &str = include_str!("../data/english_words.txt");
static ENGLISH: OnceLock<Vec<&'static str>> = OnceLock::new();

// Sorted ignoring ASCII case, so a word end costs a binary search, not a scan.
fn english() -> &'static [&'static str] {
    ENGLISH.get_or_init(|| {
        let mut words: Vec<&'static str> = ENGLISH_WORDS.lines().collect();
        words.sort_unstable_by(|a, b| fold(a).cmp(fold(b)));
        words
    })
}

fn fold(word: &str) -> impl Iterator<Item = u8> + '_ {
    word.bytes().map(|b| b.to_ascii_lowercase())
}

// A lowercase list's binary search, keyed like `to_lowercase` without allocating for ASCII.
fn contains_lowercase(list: &[&str], word: &str) -> bool {
    if word.is_ascii() {
        list.binary_search_by(|entry| entry.bytes().cmp(fold(word))).is_ok()
    } else {
        list.binary_search(&word.to_lowercase().as_str()).is_ok()
    }
}

// Runs `f` on the letters with their marks, on the stack for a word that fits.
fn with_marked<R>(letters: &[Letter], f: impl FnOnce(&[char]) -> R) -> R {
    let mut stack = ['\0'; 24];
    if letters.len() <= stack.len() {
        for (slot, letter) in stack.iter_mut().zip(letters) {
            *slot = letter.marked();
        }
        f(&stack[..letters.len()])
    } else {
        let chars: Vec<char> = letters.iter().map(Letter::marked).collect();
        f(&chars)
    }
}

fn is_one_of(table: &[&str], part: &[char]) -> bool {
    table.iter().any(|entry| entry.chars().eq(part.iter().copied()))
}

// The 10,000 most frequent English words (Gõ Nhanh's english_100k.txt, BSD
// 3-Clause; ATTRIBUTION.md). Read to tell a Telex undo from a real double
// letter, and to let a common word of three letters or more win over a quick
// consonant (`dog`, not dong).
const COMMON_ENGLISH: &str = include_str!("../data/english_common_10k.txt");
static COMMON: OnceLock<Vec<&'static str>> = OnceLock::new();

fn common() -> &'static [&'static str] {
    COMMON.get_or_init(|| {
        let mut words: Vec<&'static str> = COMMON_ENGLISH.lines().collect();
        // The file is in frequency order; binary search needs it sorted.
        words.sort_unstable();
        words
    })
}

// The letters-only words of Gõ Nhanh's english_100k.txt, sorted (BSD 3-Clause;
// ATTRIBUTION.md). Only read to keep a real double letter (`berry`) after a
// cancelled tone key, so it never decides a word that has no undo key.
const DICTIONARY_ENGLISH: &str = include_str!("../data/english_100k.txt");
static DICTIONARY: OnceLock<Vec<&'static str>> = OnceLock::new();

fn dictionary() -> &'static [&'static str] {
    DICTIONARY.get_or_init(|| DICTIONARY_ENGLISH.lines().collect())
}

// The syllables of Hồ Ngọc Đức's Viet74K word list (GNU GPL; ATTRIBUTION.md)
// and a few it lacks, written by scripts/gen-syllables.py: the letters with
// their vowel marks, then the tone as a digit, sorted. A rendering not on it is
// likely no Vietnamese word, so only English keys are restored for it.
const SYLLABLES: &str = include_str!("../data/vietnamese_syllables.txt");
static SYLLABLE_LIST: OnceLock<Vec<&'static str>> = OnceLock::new();

fn syllables() -> &'static [&'static str] {
    SYLLABLE_LIST.get_or_init(|| SYLLABLES.lines().collect())
}

/// Whether Vietnamese uses this syllable, by the Viet74K list.
pub(crate) fn is_real_syllable(letters: &[Letter], tone: Option<Tone>) -> bool {
    let digit = match tone {
        None => '0',
        Some(Tone::Sac) => '1',
        Some(Tone::Huyen) => '2',
        Some(Tone::Hoi) => '3',
        Some(Tone::Nga) => '4',
        Some(Tone::Nang) => '5',
    };
    // The key is built on the stack: at most 4 bytes a letter, and the digit.
    let mut buffer = [0u8; 4 * 24 + 1];
    if letters.len() > 24 {
        let mut key: String = letters.iter().map(Letter::marked).collect();
        key.push(digit);
        return syllables().binary_search(&key.as_str()).is_ok();
    }
    let mut len = 0;
    for ch in letters.iter().map(Letter::marked).chain([digit]) {
        len += ch.encode_utf8(&mut buffer[len..]).len();
    }
    let key = std::str::from_utf8(&buffer[..len]).expect("built from chars");
    syllables().binary_search(&key).is_ok()
}

/// Splits the word lists up front, so no key pays for it.
pub(crate) fn load_dictionary() {
    dictionary();
    common();
    syllables();
    english();
}

pub(crate) fn is_dictionary_english(word: &str) -> bool {
    contains_lowercase(dictionary(), word)
}

// Short forms chat writes with marks (`đc`, `ể`): no syllable, or none the
// list holds, yet meant as shown. A handful of lines, so a scan is enough.
const CHAT_WORDS: &str = include_str!("../data/chat_words.txt");

/// Whether `rendered` is a chat word, ignoring case (`Đc`).
pub(crate) fn is_chat_word(rendered: &str) -> bool {
    !rendered.is_ascii()
        && CHAT_WORDS
            .lines()
            .any(|word| rendered.chars().flat_map(char::to_lowercase).eq(word.chars()))
}

const INITIALS: &[&str] = &[
    "", "b", "c", "ch", "d", "đ", "g", "gh", "gi", "h", "k", "kh", "l", "m", "n", "ng", "ngh",
    "nh", "p", "ph", "q", "qu", "r", "s", "t", "th", "tr", "v", "x",
];

const VOWELS: &[&str] = &[
    "a", "ă", "â", "e", "ê", "i", "o", "ô", "ơ", "u", "ư", "y", "ai", "ao", "au", "ay", "âu",
    "ây", "eo", "êu", "ia", "iê", "iu", "oa", "oă", "oe", "oi", "ôi", "ơi", "oo", "ua", "uâ",
    "uê", "ui", "uô", "uơ", "uy", "ưa", "ưi", "ưu", "ươ", "yê", "iêu", "oai", "oao", "oay",
    "oeo", "uây", "uôi", "uya", "uyê", "uyu", "ươi", "ươu", "yêu",
];

const FINALS: &[&str] = &["", "c", "ch", "m", "n", "ng", "nh", "p", "t"];

/// Whether `raw` is on the English list, ignoring ASCII case.
pub(crate) fn is_english(raw: &str) -> bool {
    english().binary_search_by(|word| fold(word).cmp(fold(raw))).is_ok()
}

pub(crate) fn is_common_english(word: &str) -> bool {
    contains_lowercase(common(), word)
}

/// A syllable ending in a stop (`c`, `ch`, `p`, `t`) takes only sắc or nặng.
pub(crate) fn is_valid_word(letters: &[Letter], tone: Option<Tone>) -> bool {
    with_marked(letters, |chars| {
        if !is_valid_split(chars) {
            return false;
        }
        !(ends_in_stop(letters, chars) && matches!(tone, Some(Tone::Huyen | Tone::Hoi | Tone::Nga)))
    })
}

/// Whether `tone` turns a valid toneless syllable into one Vietnamese can't
/// spell: huyền, hỏi or ngã on a `c`, `ch`, `p` or `t` ending.
pub(crate) fn tone_breaks_word(letters: &[Letter], tone: Tone) -> bool {
    matches!(tone, Tone::Huyen | Tone::Hoi | Tone::Nga)
        && with_marked(letters, |chars| is_valid_split(chars) && ends_in_stop(letters, chars))
}

fn ends_in_stop(letters: &[Letter], chars: &[char]) -> bool {
    letters
        .iter()
        .rposition(Letter::is_vowel)
        .is_some_and(|last_vowel| matches!(&chars[last_vowel + 1..], ['c'] | ['c', 'h'] | ['p'] | ['t']))
}

fn is_vowel(c: char) -> bool {
    matches!(c, 'a' | 'ă' | 'â' | 'e' | 'ê' | 'i' | 'o' | 'ô' | 'ơ' | 'u' | 'ư' | 'y')
}

// A multi-vowel rhyme ending in a glide (i, o, u, y) is open in Vietnamese, so
// it takes no final consonant; `uynh`, `uych`, `uyt` (buýt), `uyp` (tuýp) and
// the Telex `oo` escape are the exceptions.
fn takes_no_final(vowel: &[char], final_consonant: &[char]) -> bool {
    let multi = vowel.len() > 1;
    let glide = matches!(vowel.last(), Some('i' | 'o' | 'u' | 'y'));
    multi
        && glide
        && vowel != ['o', 'o']
        && !final_consonant.is_empty()
        && !(vowel == ['u', 'y'] && matches!(final_consonant, ['n', 'h'] | ['c', 'h'] | ['t'] | ['p']))
}

// A word is valid when it is `initial + vowel cluster + final`, each from the
// Vietnamese tables. The tone mark does not change that structure.
fn is_valid_split(chars: &[char]) -> bool {
    let Some(first_vowel) = chars.iter().position(|&c| is_vowel(c)) else {
        return false;
    };
    let last_vowel = chars
        .iter()
        .rposition(|&c| is_vowel(c))
        .expect("the first vowel exists");

    // `gi` and `qu` are initials, so the vowel after them starts the rhyme.
    let mut initial_end = first_vowel;
    let mut vowel_start = first_vowel;
    if first_vowel == 1
        && chars.len() > 2
        && chars[2..=last_vowel].iter().any(|&c| is_vowel(c))
        && ((chars[0] == 'g' && chars[1] == 'i') || (chars[0] == 'q' && chars[1] == 'u'))
    {
        initial_end = 2;
        vowel_start = 2;
    }

    // A consonant between the first and last vowel means there is no single rhyme.
    if chars[vowel_start..=last_vowel].iter().any(|&c| !is_vowel(c)) {
        return false;
    }

    let initial = &chars[..initial_end];
    let vowel = &chars[vowel_start..=last_vowel];
    let final_consonant = &chars[last_vowel + 1..];
    is_one_of(INITIALS, initial)
        && is_one_of(VOWELS, vowel)
        && is_one_of(FINALS, final_consonant)
        && !takes_no_final(vowel, final_consonant)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ToneStyle;
    use crate::telex;

    #[test]
    fn common_english_matches_the_list() {
        for word in COMMON_ENGLISH.lines() {
            assert!(is_common_english(word), "{word} is on the list");
            assert!(is_common_english(&word.to_uppercase()), "{word} in capitals");
        }
        for word in ["worrk", "vieejt", "zzzz", ""] {
            assert!(!is_common_english(word), "{word} is not on the list");
        }
    }

    // The binary search answers what the old line-by-line scan answered.
    #[test]
    fn english_lookup_matches_a_scan_in_any_case() {
        let scan = |raw: &str| ENGLISH_WORDS.lines().any(|word| word.eq_ignore_ascii_case(raw));
        let mut probes: Vec<String> = Vec::new();
        for word in ENGLISH_WORDS.lines() {
            probes.push(word.to_string());
            probes.push(word.to_ascii_uppercase());
            let mut mixed: Vec<char> = word.chars().collect();
            if let Some(first) = mixed.first_mut() {
                *first = first.to_ascii_uppercase();
            }
            probes.push(mixed.into_iter().collect());
            probes.push(format!("{word}s"));
            probes.push(word[..word.len().saturating_sub(1)].to_string());
        }
        probes.extend(["", "vieejt", "zzzz", "đường", "ĐƯỜNG", "a"].map(String::from));
        for probe in &probes {
            assert_eq!(is_english(probe), scan(probe), "{probe:?}");
        }
    }

    // Past the stack buffers' 24 letters the checks take the heap path.
    #[test]
    fn long_words_take_the_heap_path() {
        let word = letters_of(&"nguwowif".repeat(6));
        assert!(word.letters().len() > 24, "{} letters", word.letters().len());
        assert!(!is_valid_word(word.letters(), word.tone()));
        assert!(!is_real_syllable(word.letters(), word.tone()));
    }

    #[test]
    fn lowercase_lookups_fold_like_to_lowercase() {
        for word in ["Hello", "WORLD", "berry", "Berry"] {
            assert_eq!(
                is_dictionary_english(word),
                dictionary().binary_search(&word.to_lowercase().as_str()).is_ok(),
                "{word}"
            );
            assert_eq!(
                is_common_english(word),
                common().binary_search(&word.to_lowercase().as_str()).is_ok(),
                "{word}"
            );
        }
    }

    fn letters_of(keys: &str) -> telex::Word {
        let mut word = telex::Word::new();
        for (index, ch) in keys.chars().enumerate() {
            word.press(ch, index, crate::telex::Quick::default());
        }
        word
    }

    #[test]
    fn real_syllables() {
        for keys in ["hoaf", "vieetj", "nguwowif", "khuya", "giuwx", "xawng", "quyeenf", "ror", "roo", "uwmf", "owmf"] {
            let word = letters_of(keys);
            assert!(is_real_syllable(word.letters(), word.tone()), "{keys} is a real syllable");
        }
        // Each follows the spelling rules, but Vietnamese has no such syllable.
        for keys in ["more", "moer", "boer"] {
            let word = letters_of(keys);
            assert!(is_valid_word(word.letters(), word.tone()), "{keys} follows the spelling rules");
            assert!(!is_real_syllable(word.letters(), word.tone()), "{keys} is not a real syllable");
        }
        // Only a consonant that takes either spelling gets the other one.
        let list: Vec<&str> = SYLLABLES.lines().collect();
        for absent in ["chy0", "try0", "nhy2", "gy0"] {
            assert!(!list.contains(&absent), "{absent} is not Vietnamese");
        }
    }

    #[test]
    fn syllable_list_is_sorted_lowercase() {
        let lines: Vec<&str> = SYLLABLES.lines().collect();
        assert!(lines.len() > 8_000, "{} syllables", lines.len());
        assert!(lines.windows(2).all(|pair| pair[0] < pair[1]), "sorted and unique");
        for line in lines {
            let (letters, tone) = line.split_at(line.len() - 1);
            assert!(matches!(tone, "0" | "1" | "2" | "3" | "4" | "5"), "{line} ends in a tone digit");
            assert!(
                !letters.is_empty() && letters.chars().all(|c| "abcdeghiklmnopqrstuvxyăâđêôơư".contains(c)),
                "{line} is lowercase Vietnamese letters"
            );
        }
    }

    // Entries whose rendering is a real syllable but whose English reading is
    // the likely one (prd.md § 6.3). Each was checked against Vietnamese: the
    // rendering is not a lexical word, or (`is`, `us`, `test`, `texts`) the
    // English reading deliberately wins. Every other entry that renders a
    // real syllable must be dropped instead, or a Vietnamese word is corrupted.
    const ALLOWED_REAL_SYLLABLES: &[&str] = &[
        "dad", "deed", "deeds", "defend", "did", "her", "is", "per", "pest", "photos", "sense", "term", "test", "texts", "us",
    ];

    #[test]
    fn every_list_entry_is_triaged() {
        let mut wrong = Vec::new();
        for raw in ENGLISH_WORDS.lines() {
            let mut word = telex::Word::new();
            for (index, ch) in raw.chars().enumerate() {
                word.press(ch, index, crate::telex::Quick::default());
            }
            let real = word.render(ToneStyle::Old) != raw && is_real_syllable(word.letters(), word.tone());
            if real != ALLOWED_REAL_SYLLABLES.contains(&raw) {
                wrong.push(raw);
            }
        }
        // A word that renders a real syllable is allowed explicitly or dropped from the list,
        // and an allowed word that no longer renders one comes off the allow list.
        assert!(wrong.is_empty(), "triage these: {wrong:?}");
    }
}
