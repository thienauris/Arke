//! Folding and scoring (ported from Tinycast `search.go`: `norm_`, `score`, `initials`,
//! `matchItem`; owner's own project). Same tiers and numbers, so ranking feels the same.

/// Highest score of the "scattered match" tier.
pub(crate) const SCATTERED_MAX: i32 = 300;

/// Letters with diacritics → base letter (Vietnamese and the usual Latin ones), lowercase.
const FOLD: &[(&str, char)] = &[
    ("àáảãạăằắẳẵặâầấẩẫậäåāąá", 'a'),
    ("èéẻẽẹêềếểễệëēęěé", 'e'),
    ("ìíỉĩịïīîı", 'i'),
    ("òóỏõọôồốổỗộơờớởỡợöøōő", 'o'),
    ("ùúủũụưừứửữựüūůű", 'u'),
    ("ỳýỷỹỵÿ", 'y'),
    ("đďð", 'd'),
    ("çćč", 'c'),
    ("ñńň", 'n'),
    ("śšş", 's'),
    ("źżž", 'z'),
    ("łľ", 'l'),
    ("řŕ", 'r'),
    ("ťţ", 't'),
    ("ğ", 'g'),
];

fn fold_char(c: char) -> char {
    for (set, base) in FOLD {
        if set.contains(c) {
            return *base;
        }
    }
    c
}

/// Lowercase without diacritics (`đ` → `d`); also drops combining marks (U+0300–U+036F) so
/// decomposed Vietnamese text folds the same. Done once when indexing, not per keystroke.
pub(crate) fn norm(s: &str) -> String {
    s.chars()
        .flat_map(char::to_lowercase)
        .filter(|c| !('\u{300}'..='\u{36f}').contains(c))
        .map(fold_char)
        .collect()
}

/// Number of characters.
pub(crate) fn rune_len(s: &str) -> usize {
    s.chars().count()
}

/// First letters of the words ("visual studio code" → "vsc").
pub(crate) fn initials(s: &str) -> String {
    let sep = |c: char| matches!(c, ' ' | '-' | '_' | '.');
    let mut out = String::new();
    let mut prev = ' ';
    for (i, c) in s.chars().enumerate() {
        if !sep(c) && (i == 0 || sep(prev)) {
            out.push(c);
        }
        prev = c;
    }
    out
}

/// Tiers: exact 1000 > prefix 900 > word start 800 > initials 700 > contains 600 > scattered ≤300.
/// Both arguments must be `norm`ed.
pub(crate) fn score(q: &str, s: &str) -> i32 {
    if q.is_empty() || s.is_empty() {
        return 0;
    }
    let cap = |n: usize| i32::try_from(n.min(50)).unwrap_or(50);
    if s == q {
        return 1000;
    }
    if s.starts_with(q) {
        return 900 - cap(rune_len(s) - rune_len(q));
    }
    if let Some(w) = s.find(&format!(" {q}")) {
        return 800 - cap(rune_len(&s[..w]));
    }
    if initials(s).starts_with(q) {
        return 700;
    }
    if let Some(c) = s.find(q) {
        return 600 - cap(rune_len(&s[..c]));
    }
    let qr: Vec<char> = q.chars().collect();
    let (mut j, mut gaps) = (0usize, 0usize);
    for c in s.chars() {
        if j >= qr.len() {
            break;
        }
        if c == qr[j] {
            j += 1;
        } else if j > 0 {
            gaps += 1;
        }
    }
    if j == qr.len() {
        return SCATTERED_MAX - i32::try_from(gaps.min(250)).unwrap_or(250);
    }
    0
}

/// Title (`key`), keywords (100 less than the title), and an exact keyword (950): typing a
/// user's own keyword must beat being a prefix of some longer title. Arguments `norm`ed.
pub(crate) fn match_item(q: &str, key: &str, keywords: &str) -> i32 {
    let s = score(q, key).max(score(q, keywords) - 100);
    if s < 950 && keywords.split(' ').any(|k| k == q) {
        return 950;
    }
    s
}

/// Bundled "Uninstall" / "Uninstall nvm" shortcuts are dropped; "IObit Uninstaller" is kept.
pub(crate) fn is_uninstall_shortcut(name: &str) -> bool {
    let l = name.to_lowercase();
    l == "uninstall" || l.starts_with("uninstall ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folds_vietnamese() {
        assert_eq!(norm("Nửa Trái"), "nua trai");
        assert_eq!(norm("Đổi Đơn Vị"), "doi don vi");
        // decomposed (NFD) input folds the same
        assert_eq!(norm("Nu\u{0309}a"), "nua");
    }

    #[test]
    fn tiers_order() {
        let t = "visual studio code";
        assert_eq!(score("visual studio code", t), 1000);
        assert!(score("vis", t) >= 880);
        assert!(score("vis", t) < 900);
        assert_eq!(score("studio", t), 800 - 6);
        assert_eq!(score("vsc", t), 700);
        assert_eq!(score("udio", t), 600 - 9);
        assert!(score("vsde", t) > 0 && score("vsde", t) <= SCATTERED_MAX);
        assert_eq!(score("zzz", t), 0);
    }

    #[test]
    fn keyword_beats_prefix() {
        assert_eq!(match_item("sig", "sign out", "sig"), 950);
        assert!(match_item("sig", "sign out", "") < 950);
    }

    #[test]
    fn uninstall_shortcuts() {
        assert!(is_uninstall_shortcut("Uninstall nvm"));
        assert!(is_uninstall_shortcut("uninstall"));
        assert!(!is_uninstall_shortcut("IObit Uninstaller"));
    }
}
