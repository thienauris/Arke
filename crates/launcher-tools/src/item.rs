//! Ported from Tinycast (owner's own project): `Item` of search.go, with data actions.

/// What Enter (or Ctrl+Enter) does with a row. The host runs it.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum Action {
    /// Nothing (a placeholder row).
    #[default]
    None,
    /// Put the text on the clipboard.
    Copy(String),
    /// Put the text on the clipboard and paste it into the window used before the palette.
    Paste(String),
    /// Open a file, folder, URL or `shell:` target as Explorer would.
    Open(String),
}

/// One row of the palette.
#[derive(Clone, Debug, Default)]
pub struct Item {
    /// Shown text.
    pub title: String,
    /// Small text beside the title.
    pub kind: String,
    /// Group header; defaults to the kind.
    pub group: String,
    /// Footer text for Enter.
    pub action_label: String,
    /// Footer text for Ctrl+Enter.
    pub alt_label: String,
    /// Emoji or glyph drawn as the icon.
    pub glyph: String,
    /// Counted in "Hay dùng" (most used).
    pub tracked: bool,
    /// When set, Enter puts this text in the search box instead of running.
    pub fill: Option<String>,
    /// Enter.
    pub run: Action,
    /// Ctrl+Enter.
    pub run_alt: Option<Action>,
    /// Normalized title.
    pub key: String,
    /// Normalized keywords.
    pub keywords: String,
    /// Rank among all providers' rows, higher first.
    pub score: i32,
}

impl Item {
    /// Like Tinycast's `newItem`.
    pub fn new(title: &str, kind: &str, run: Action, keywords: &str) -> Self {
        Self {
            title: title.to_owned(),
            kind: kind.to_owned(),
            group: kind.to_owned(),
            tracked: true,
            run,
            key: crate::text::norm(title),
            keywords: crate::text::norm(keywords),
            ..Self::default()
        }
    }
}

/// A source of rows for the palette.
pub trait Provider: Send + Sync {
    /// Stable name, for logs and settings.
    fn id(&self) -> &'static str;
    /// Rows for what was typed (the raw text, not trimmed). Cheap: called on every keystroke.
    fn search(&self, raw: &str) -> Vec<Item>;
}
