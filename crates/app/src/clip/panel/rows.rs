//! The list's rows: the type filter, the search, the pinned group, and which card the arrow
//! keys go to. Ported from Tinycast EdgeDrop (owner's own project): `rows` in `core.go`.

use arke_core::filetype::FileKind;

use super::entry::{Content, Entry};
use super::text;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Filter {
    #[default]
    All,
    Text,
    Links,
    Images,
    Files,
}

impl Filter {
    pub(super) const EVERY: [Self; 5] = [
        Self::All,
        Self::Text,
        Self::Links,
        Self::Images,
        Self::Files,
    ];

    /// The name EdgeDrop used in `ui-state.json`.
    pub(super) const fn key(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Text => "text",
            Self::Links => "link",
            Self::Images => "image",
            Self::Files => "file",
        }
    }

    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Text => "Text",
            Self::Links => "Links",
            Self::Images => "Images",
            Self::Files => "Files",
        }
    }

    pub(super) fn matches(self, content: &Content) -> bool {
        match self {
            Self::All => true,
            Self::Text => matches!(content, Content::Text { is_url: false, .. }),
            Self::Links => matches!(content, Content::Text { is_url: true, .. }),
            Self::Images => is_picture(content),
            Self::Files => matches!(content, Content::Files(_)) && !is_picture(content),
        }
    }
}

/// An image, a collection, or a file list made only of image files.
fn is_picture(content: &Content) -> bool {
    match content {
        Content::Image(_) | Content::Images(_) => true,
        Content::Files(files) => {
            !files.is_empty()
                && files
                    .iter()
                    .all(|f| text::file_kind(&f.path) == FileKind::Image)
        }
        Content::Text { .. } => false,
    }
}

/// Whether the item holds `needle` (already lower case).
fn found(entry: &Entry, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    match &entry.content {
        Content::Text { text, .. } => text.to_lowercase().contains(needle),
        Content::Files(files) => files
            .iter()
            .any(|f| f.path.to_string_lossy().to_lowercase().contains(needle)),
        // Pictures have no words.
        Content::Image(_) | Content::Images(_) => false,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Row {
    /// The first-run notes.
    Intro,
    Empty,
    PinnedHeader { count: usize, open: bool },
    RecentLabel,
    /// The item at this index.
    Card(usize),
}

/// The rows to show, and how many items match.
pub(super) fn build(
    items: &[Entry],
    filter: Filter,
    query: &str,
    pinned_open: bool,
    intro: bool,
) -> (Vec<Row>, usize) {
    let needle = query.trim().to_lowercase();
    let (pinned, recent): (Vec<usize>, Vec<usize>) = (0..items.len())
        .filter(|&i| filter.matches(&items[i].content) && found(&items[i], &needle))
        .partition(|&i| items[i].pinned);
    let total = pinned.len() + recent.len();
    let mut rows = Vec::with_capacity(total + 3);
    if intro {
        rows.push(Row::Intro);
    }
    if total == 0 {
        rows.push(Row::Empty);
    }
    if !pinned.is_empty() {
        // A search shows what it found, folded or not.
        let open = pinned_open || !needle.is_empty();
        rows.push(Row::PinnedHeader {
            count: pinned.len(),
            open,
        });
        if open {
            rows.extend(pinned.iter().map(|&i| Row::Card(i)));
        }
        if !recent.is_empty() {
            rows.push(Row::RecentLabel);
        }
    }
    rows.extend(recent.into_iter().map(Row::Card));
    (rows, total)
}

/// The card `by` places from the selected one (it stops at the ends); the first card when
/// nothing is selected or the selected one is not listed.
pub(super) fn step<'a>(
    rows: &[Row],
    items: &'a [Entry],
    selected: Option<&str>,
    by: isize,
) -> Option<&'a str> {
    let cards: Vec<&str> = rows
        .iter()
        .filter_map(|row| match row {
            Row::Card(i) => items.get(*i).map(|e| e.id.as_str()),
            _ => None,
        })
        .collect();
    let at = selected.and_then(|id| cards.iter().position(|c| *c == id));
    let next = match at {
        Some(at) => at
            .saturating_add_signed(by)
            .min(cards.len().saturating_sub(1)),
        None => 0,
    };
    cards.get(next).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str, pinned: bool, text: &str) -> Entry {
        Entry {
            id: id.to_owned(),
            created: 0,
            hits: 1,
            pinned,
            content: Content::Text {
                text: text.to_owned(),
                is_url: text.starts_with("http"),
            },
        }
    }

    #[test]
    fn pinned_fold_and_search_unfolds() {
        let items = [
            entry("a", false, "xin chào"),
            entry("b", true, "https://example.com"),
        ];
        let (rows, total) = build(&items, Filter::All, "", false, false);
        assert_eq!(total, 2);
        assert_eq!(
            rows,
            [
                Row::PinnedHeader {
                    count: 1,
                    open: false
                },
                Row::RecentLabel,
                Row::Card(0)
            ]
        );
        let (rows, total) = build(&items, Filter::All, "EXAMPLE", false, false);
        assert_eq!(total, 1);
        assert_eq!(rows.last(), Some(&Row::Card(1)));
        let (rows, total) = build(&items, Filter::Images, "", false, false);
        assert_eq!((rows, total), (vec![Row::Empty], 0));
    }

    #[test]
    fn arrows_stop_at_the_ends() {
        let items = [entry("a", false, "1"), entry("b", false, "2")];
        let (rows, _) = build(&items, Filter::All, "", false, true);
        assert_eq!(step(&rows, &items, None, 1), Some("a"));
        assert_eq!(step(&rows, &items, Some("a"), 1), Some("b"));
        assert_eq!(step(&rows, &items, Some("b"), 1), Some("b"));
        assert_eq!(step(&rows, &items, Some("a"), -1), Some("a"));
    }
}
