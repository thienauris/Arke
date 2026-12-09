//! Ported from Tinycast (owner's own project): norm_, score, matchItem, fmtNum of search.go.

use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

/// Lowercase without Vietnamese diacritics ("Nửa trái" -> "nua trai").
pub fn norm(s: &str) -> String {
    s.to_lowercase()
        .nfd()
        .filter(|c| !is_combining_mark(*c))
        .map(|c| if c == 'đ' { 'd' } else { c })
        .collect()
}

/// Highest score of the "scattered match" tier.
pub(crate) const SCATTERED_MAX: i32 = 300;

fn rlen(s: &str) -> i32 {
    i32::try_from(s.chars().count()).unwrap_or(i32::MAX)
}

fn initials(s: &str) -> String {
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

/// Tiers: exact > prefix > word start > initials > contains > scattered. Both sides normalized.
pub fn score(q: &str, s: &str) -> i32 {
    if q.is_empty() || s.is_empty() {
        return 0;
    }
    if s == q {
        return 1000;
    }
    if s.starts_with(q) {
        return 900 - (rlen(s) - rlen(q)).min(50);
    }
    if let Some(w) = s.find(&format!(" {q}")) {
        return 800 - rlen(&s[..w]).min(50);
    }
    if initials(s).starts_with(q) {
        return 700;
    }
    if let Some(c) = s.find(q) {
        return 600 - rlen(&s[..c]).min(50);
    }
    let qr: Vec<char> = q.chars().collect();
    let (mut j, mut gaps) = (0, 0);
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
        return SCATTERED_MAX - gaps.min(250);
    }
    0
}

/// Title, keywords (100 less than the title), and an exact keyword (950): a user's own keyword
/// ("sig") must beat being a prefix of "sign out".
pub fn match_item(q: &str, key: &str, keywords: &str) -> i32 {
    let s = score(q, key).max(score(q, keywords) - 100);
    if s < 950 && keywords.split(' ').any(|k| k == q) {
        return 950;
    }
    s
}

/// Formats like .NET's "#,0.###": `min_dec..=max_dec` decimals, optional thousands commas.
pub fn fmt_num(v: f64, min_dec: usize, max_dec: usize, group: bool) -> String {
    let s = format!("{v:.max_dec$}");
    let neg = s.starts_with('-');
    let s = s.trim_start_matches('-');
    let (whole, frac) = s.split_once('.').unwrap_or((s, ""));
    let mut frac = frac.to_owned();
    while frac.len() > min_dec && frac.ends_with('0') {
        frac.pop();
    }
    let mut whole = whole.to_owned();
    if group {
        let mut i = whole.len();
        while i > 3 {
            i -= 3;
            whole.insert(i, ',');
        }
    }
    if !frac.is_empty() {
        whole.push('.');
        whole.push_str(&frac);
    }
    if neg && whole.trim_matches(['0', '.', ',']) != "" {
        whole.insert(0, '-');
    }
    whole
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn norm_strips_vietnamese() {
        assert_eq!(norm("Nửa trái Đà Nẵng"), "nua trai da nang");
    }

    #[test]
    fn fmt_num_like_dotnet() {
        assert_eq!(fmt_num(1234567.5, 0, 10, true), "1,234,567.5");
        assert_eq!(fmt_num(-0.0000001, 0, 2, true), "0");
        assert_eq!(fmt_num(2.0, 2, 2, true), "2.00");
        assert_eq!(fmt_num(-1234.5, 0, 2, true), "-1,234.5");
    }

    #[test]
    fn score_tiers() {
        assert_eq!(score("chrome", "chrome"), 1000);
        assert!(score("chr", "chrome") > score("rome", "chrome"));
        assert!(score("gc", "google chrome") >= 700);
        assert!(score("edge", "internet download manager") <= SCATTERED_MAX);
        assert_eq!(score("xyz", "chrome"), 0);
    }

    #[test]
    fn exact_keyword_beats_prefix() {
        let sig = match_item("sig", "chu ky email", "sig snippet chu ky");
        let out = match_item("sig", "dang xuat sign out", "");
        assert!(sig > out);
        assert_eq!(sig, 950);
    }
}
