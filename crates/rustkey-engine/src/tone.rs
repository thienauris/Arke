use crate::telex::{Letter, Modifier};
use crate::ToneStyle;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tone {
    Sac,
    Huyen,
    Hoi,
    Nga,
    Nang,
}

impl Tone {
    pub(crate) fn of_key(key: char) -> Option<Tone> {
        match key {
            's' => Some(Tone::Sac),
            'f' => Some(Tone::Huyen),
            'r' => Some(Tone::Hoi),
            'x' => Some(Tone::Nga),
            'j' => Some(Tone::Nang),
            _ => None,
        }
    }
}

/// Index of the letter that carries the tone, or None when the word has no vowel.
pub(crate) fn tone_index(letters: &[Letter], style: ToneStyle) -> Option<usize> {
    // In `qu` and `gi` the u and i belong to the initial consonant. `gi` keeps
    // its i when no other vowel follows (gì); a lone `qu` has no vowel to mark.
    let qu = letters.len() >= 2
        && letters[0].base == 'q'
        && letters[1].base == 'u'
        && letters[1].modifier == Modifier::None;
    let gi = letters.len() >= 2
        && letters[0].base == 'g'
        && letters[1].base == 'i'
        && letters.iter().filter(|letter| letter.is_vowel()).count() > 1;
    // Walked again for each rule below rather than collected, so placing the
    // tone allocates nothing.
    let vowels = || {
        (0..letters.len()).filter(move |&index| letters[index].is_vowel() && !((qu || gi) && index == 1))
    };
    let count = vowels().count();
    if count == 0 {
        return None;
    }

    for marked in ['ê', 'ơ'] {
        if let Some(index) = vowels().find(|&i| letters[i].marked() == marked) {
            return Some(index);
        }
    }
    for marked in ['â', 'ă', 'ô'] {
        if let Some(index) = vowels().find(|&i| letters[i].marked() == marked) {
            return Some(index);
        }
    }
    if let Some(index) = vowels().find(|&i| letters[i].marked() == 'ư') {
        return Some(index);
    }

    if count == 3 {
        return vowels().nth(1);
    }
    // A closed syllable takes the tone on its last vowel in both styles
    // (hoàng, huỳnh); old and new style differ only in open oa/oe/uy.
    let ends_in_consonant = letters.last().is_some_and(|letter| !letter.is_vowel());
    if ends_in_consonant {
        return vowels().next_back();
    }
    let first = vowels().next()?;
    if count == 2 {
        let second = vowels().nth(1)?;
        let pair = (letters[first].marked(), letters[second].marked());
        if matches!(pair, ('o', 'a') | ('o', 'e') | ('u', 'y')) && second == first + 1 {
            return Some(match style {
                ToneStyle::Old => first,
                ToneStyle::New => second,
            });
        }
    }
    Some(first)
}

/// The vowel with its modifier and `tone` written on it.
pub(crate) fn accented(letter: &Letter, tone: Tone) -> char {
    match (letter.marked(), tone) {
        ('a', Tone::Sac) => 'á',
        ('a', Tone::Huyen) => 'à',
        ('a', Tone::Hoi) => 'ả',
        ('a', Tone::Nga) => 'ã',
        ('a', Tone::Nang) => 'ạ',
        ('â', Tone::Sac) => 'ấ',
        ('â', Tone::Huyen) => 'ầ',
        ('â', Tone::Hoi) => 'ẩ',
        ('â', Tone::Nga) => 'ẫ',
        ('â', Tone::Nang) => 'ậ',
        ('ă', Tone::Sac) => 'ắ',
        ('ă', Tone::Huyen) => 'ằ',
        ('ă', Tone::Hoi) => 'ẳ',
        ('ă', Tone::Nga) => 'ẵ',
        ('ă', Tone::Nang) => 'ặ',
        ('e', Tone::Sac) => 'é',
        ('e', Tone::Huyen) => 'è',
        ('e', Tone::Hoi) => 'ẻ',
        ('e', Tone::Nga) => 'ẽ',
        ('e', Tone::Nang) => 'ẹ',
        ('ê', Tone::Sac) => 'ế',
        ('ê', Tone::Huyen) => 'ề',
        ('ê', Tone::Hoi) => 'ể',
        ('ê', Tone::Nga) => 'ễ',
        ('ê', Tone::Nang) => 'ệ',
        ('i', Tone::Sac) => 'í',
        ('i', Tone::Huyen) => 'ì',
        ('i', Tone::Hoi) => 'ỉ',
        ('i', Tone::Nga) => 'ĩ',
        ('i', Tone::Nang) => 'ị',
        ('o', Tone::Sac) => 'ó',
        ('o', Tone::Huyen) => 'ò',
        ('o', Tone::Hoi) => 'ỏ',
        ('o', Tone::Nga) => 'õ',
        ('o', Tone::Nang) => 'ọ',
        ('ô', Tone::Sac) => 'ố',
        ('ô', Tone::Huyen) => 'ồ',
        ('ô', Tone::Hoi) => 'ổ',
        ('ô', Tone::Nga) => 'ỗ',
        ('ô', Tone::Nang) => 'ộ',
        ('ơ', Tone::Sac) => 'ớ',
        ('ơ', Tone::Huyen) => 'ờ',
        ('ơ', Tone::Hoi) => 'ở',
        ('ơ', Tone::Nga) => 'ỡ',
        ('ơ', Tone::Nang) => 'ợ',
        ('u', Tone::Sac) => 'ú',
        ('u', Tone::Huyen) => 'ù',
        ('u', Tone::Hoi) => 'ủ',
        ('u', Tone::Nga) => 'ũ',
        ('u', Tone::Nang) => 'ụ',
        ('ư', Tone::Sac) => 'ứ',
        ('ư', Tone::Huyen) => 'ừ',
        ('ư', Tone::Hoi) => 'ử',
        ('ư', Tone::Nga) => 'ữ',
        ('ư', Tone::Nang) => 'ự',
        ('y', Tone::Sac) => 'ý',
        ('y', Tone::Huyen) => 'ỳ',
        ('y', Tone::Hoi) => 'ỷ',
        ('y', Tone::Nga) => 'ỹ',
        ('y', Tone::Nang) => 'ỵ',
        (other, _) => other,
    }
}
