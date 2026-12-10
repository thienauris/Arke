//! Ported from Tinycast (owner's own project): emoji.go. Type ":name" to find an emoji. Rows
//! show the English name; the Vietnamese one (without diacritics too) is a hidden alias that
//! finds them as well. Data: assets/emoji.tsv.

use std::sync::{Arc, OnceLock};

use crate::item::{Action, Item, Provider};
use crate::text::norm;
use crate::usage::Usage;

/// The character that starts emoji mode.
pub const EMOJI_PREFIX: char = ':';

const TSV: &str = include_str!("../assets/emoji.tsv");
const MAX_ROWS: usize = 50;

// The rows, and for each the normalized Vietnamese name it is also found by (never shown).
// Parsed the first time ":" is typed, not at startup.
fn all() -> &'static (Vec<Item>, Vec<String>) {
    static ALL: OnceLock<(Vec<Item>, Vec<String>)> = OnceLock::new();
    ALL.get_or_init(|| {
        let mut list = Vec::new();
        let mut aliases = Vec::new();
        for line in TSV.split('\n') {
            let f: Vec<&str> = line.trim_end_matches('\r').split('\t').collect();
            if f.len() < 4 {
                continue;
            }
            let (emoji, en, vi, vi_keys) = (f[0], f[1], f[2], f[3]);
            let mut it = Item::new(en, "Emoji", Action::Paste(emoji.to_owned()), &format!("{en} {vi_keys}"));
            aliases.push(norm(vi));
            it.glyph = emoji.to_owned();
            it.run_alt = Some(Action::Copy(emoji.to_owned()));
            it.action_label = "Paste".into();
            it.alt_label = "Copy only".into();
            list.push(it);
        }
        (list, aliases)
    })
}

// Matches by words, not necessarily adjacent: "trai tim do" matches "trái tim màu đỏ". No scattered
// character matching: with ~1900 emoji it only finds junk.
fn emoji_score(q: &str, words: &[&str], name: &str, i: &Item) -> i32 {
    if name == q {
        return 1000;
    }
    if name.starts_with(q) {
        return 900;
    }
    let any_prefix = |text: &str, w: &str| text.split(' ').any(|n| n.starts_with(w));
    let (mut in_name, mut in_all) = (true, true);
    for w in words {
        if !any_prefix(name, w) {
            in_name = false;
            if !any_prefix(&i.keywords, w) {
                in_all = false;
            }
        }
    }
    match (in_name, in_all) {
        (true, _) => 800,
        (_, true) => 600,
        _ => 0,
    }
}

/// ":trai tim do" lists the emoji; a bare ":" lists the recent and then the first ones.
pub struct EmojiProvider {
    usage: Arc<Usage>,
}

impl EmojiProvider {
    /// `usage` ranks the favorites first.
    pub fn new(usage: Arc<Usage>) -> Self {
        Self { usage }
    }

    /// What `:` alone (typed in an empty box, not here) would be: the catalog row that fills ":".
    pub fn entry_row() -> Item {
        let mut it = Item::new("Emoji", "Tinycast", Action::None, "bieu tuong cam xuc icon");
        it.fill = Some(EMOJI_PREFIX.to_string());
        it.glyph = "😀".into();
        it
    }
}

impl Provider for EmojiProvider {
    fn id(&self) -> &'static str {
        "emoji"
    }

    fn search(&self, raw: &str) -> Vec<Item> {
        let Some(query) = raw.strip_prefix(EMOJI_PREFIX) else {
            return Vec::new();
        };
        let q = norm(query.trim());
        let (all, aliases) = all();
        if q.is_empty() {
            let recent = self.usage.top(all, 16);
            return if recent.is_empty() { all[..all.len().min(40)].to_vec() } else { recent };
        }
        let words: Vec<&str> = q.split_whitespace().collect();
        // Each row is scored under both names; ties go to the shorter of the names that matched.
        let mut res: Vec<(usize, Item)> = all
            .iter()
            .zip(aliases)
            .filter_map(|(i, alias)| {
                let (s, len) = [i.key.as_str(), alias.as_str()]
                    .into_iter()
                    .filter(|name| !name.is_empty())
                    .map(|name| (emoji_score(&q, &words, name, i), name.chars().count()))
                    .max_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)))?;
                (s > 0).then(|| (len, Item { score: s + self.usage.bonus(&i.title), ..i.clone() }))
            })
            .collect();
        res.sort_by(|a, b| b.1.score.cmp(&a.1.score).then(a.0.cmp(&b.0)));
        res.truncate(MAX_ROWS);
        res.into_iter().map(|(_, i)| i).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn provider() -> EmojiProvider {
        EmojiProvider::new(Arc::new(Usage::in_memory()))
    }

    fn top(q: &str, e: &str, n: usize) -> bool {
        let bare = |s: &str| s.replace('\u{FE0F}', "");
        let r = provider().search(q);
        r.iter().take(n).any(|i| bare(&i.glyph) == bare(e))
    }

    #[test]
    fn finds_vietnamese_and_english() {
        assert!(top(":trai tim do", "❤️", 3));
        assert!(top(":red heart", "❤️", 3));
        assert!(top(":co viet nam", "🇻🇳", 1));
        assert!(top(":cuoi", "😀", 10));
    }

    #[test]
    fn empty_and_none() {
        assert!(!provider().search(":").is_empty());
        assert!(provider().search(":zzqqxx").is_empty());
        assert!(provider().search("trai tim").is_empty(), "no prefix, no emoji mode");
    }

    #[test]
    fn row_shape() {
        let r = provider().search(":trai tim do");
        let first = &r[0];
        assert_eq!(first.group, "Emoji");
        assert_eq!(first.title, "red heart", "the English name is shown, whatever was typed");
        assert_eq!(first.alt_label, "Copy only");
        assert_eq!(first.run, Action::Paste(first.glyph.clone()));
        assert_eq!(first.run_alt, Some(Action::Copy(first.glyph.clone())));
        assert!(r.len() <= MAX_ROWS);
    }

    #[test]
    fn favorites_rise_within_a_tier() {
        let usage = Arc::new(Usage::in_memory());
        let p = EmojiProvider::new(Arc::clone(&usage));
        let before = p.search(":tim");
        let last = before[before.len() - 1].clone();
        for _ in 0..10 {
            usage.hit(&last);
        }
        let after = p.search(":tim");
        let pos = |v: &[Item]| v.iter().position(|i| i.title == last.title);
        assert!(pos(&after) <= pos(&before));
    }
}
