//! Accent-blind text for the launcher: ported from Tinycast's `norm_` (owner's own project).
//! "Hợp đồng" becomes "hop dong", so typing without accents finds it, in names and in contents.

/// Lowercase, accents removed (Vietnamese and the common Latin ones), `đ` as `d`. Combining marks
/// (text stored decomposed) are dropped too.
pub(crate) fn fold(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .filter(|c| !('\u{300}'..='\u{36F}').contains(c))
        .map(base)
        .collect()
}

/// How many characters `c` becomes in [`fold`] (0 for a combining mark).
pub(crate) fn fold_len(c: char) -> usize {
    c.to_lowercase()
        .filter(|c| !('\u{300}'..='\u{36F}').contains(c))
        .count()
}

/// The words of a folded query.
pub(crate) fn words(query: &str) -> Vec<String> {
    fold(query)
        .split_whitespace()
        .map(str::to_owned)
        .collect()
}

fn base(c: char) -> char {
    match c {
        'à' | 'á' | 'ả' | 'ã' | 'ạ' | 'ă' | 'ằ' | 'ắ' | 'ẳ' | 'ẵ' | 'ặ' | 'â' | 'ầ' | 'ấ'
        | 'ẩ' | 'ẫ' | 'ậ' | 'ä' | 'å' => 'a',
        'è' | 'é' | 'ẻ' | 'ẽ' | 'ẹ' | 'ê' | 'ề' | 'ế' | 'ể' | 'ễ' | 'ệ' | 'ë' => 'e',
        'ì' | 'í' | 'ỉ' | 'ĩ' | 'ị' | 'î' | 'ï' => 'i',
        'ò' | 'ó' | 'ỏ' | 'õ' | 'ọ' | 'ô' | 'ồ' | 'ố' | 'ổ' | 'ỗ' | 'ộ' | 'ơ' | 'ờ' | 'ớ'
        | 'ở' | 'ỡ' | 'ợ' | 'ö' => 'o',
        'ù' | 'ú' | 'ủ' | 'ũ' | 'ụ' | 'ư' | 'ừ' | 'ứ' | 'ử' | 'ữ' | 'ự' | 'û' | 'ü' => 'u',
        'ỳ' | 'ý' | 'ỷ' | 'ỹ' | 'ỵ' | 'ÿ' => 'y',
        'đ' => 'd',
        'ç' => 'c',
        'ñ' => 'n',
        other => other,
    }
}

/// The query as letters the index can match whatever the accents: vowels and `d` (the letters
/// that carry accents) dropped from each word, so "hop dong" asks for "hp ng", which the names
/// "Hợp đồng" and "hop dong" both hold in order. `None` when nothing is left. The caller
/// keeps only the hits whose [`fold`]ed name holds every word.
pub(crate) fn skeleton(query: &str) -> Option<String> {
    let words: Vec<String> = words(query)
        .into_iter()
        .map(|w| w.chars().filter(|c| !"aeiouyd".contains(*c)).collect::<String>())
        .filter(|w| !w.is_empty())
        .collect();
    (!words.is_empty()).then(|| words.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accents_and_d_bar_fold_away() {
        assert_eq!(fold("Hợp Đồng"), "hop dong");
        assert_eq!(fold("Nửa trái"), "nua trai");
        assert_eq!(fold("Cafe\u{301}"), "cafe");
    }

    #[test]
    fn a_skeleton_keeps_the_consonants() {
        assert_eq!(skeleton("hop dong").as_deref(), Some("hp ng"));
        assert_eq!(skeleton("Hợp đồng").as_deref(), Some("hp ng"));
        assert_eq!(skeleton("ai"), None);
    }
}
