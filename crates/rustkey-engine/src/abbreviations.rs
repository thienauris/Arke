//! Shortcut expansions applied when a word ends (prd.md § 5.2).

use std::fmt;
use std::sync::OnceLock;

/// The built-in list, in the same `shortcut<TAB>expansion` form users import.
pub const BUILTIN_TSV: &str = include_str!("../data/abbreviations.tsv");

const MAX_SHORTCUT: usize = 32;
const MAX_EXPANSION: usize = 500;

/// A list of shortcuts and their expansions.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Abbreviations {
    entries: Vec<(String, String)>,
}

/// Why a list was refused: the 1-based line and what is wrong with it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AbbreviationError {
    pub line: usize,
    pub reason: &'static str,
}

impl fmt::Display for AbbreviationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.reason)
    }
}

impl Abbreviations {
    /// Reads `shortcut<TAB>expansion` lines; `#` comments and blank lines are skipped.
    pub fn parse(text: &str) -> Result<Self, AbbreviationError> {
        let mut entries: Vec<(String, String)> = Vec::new();
        // Notepad and Excel start UTF-8 files with a byte-order mark.
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        for (index, line) in text.lines().enumerate() {
            let line = line.strip_suffix('\r').unwrap_or(line);
            if line.trim().is_empty() || line.starts_with('#') {
                continue;
            }
            let refuse = |reason| AbbreviationError { line: index + 1, reason };
            let (shortcut, expansion) = line.split_once('\t').ok_or_else(|| refuse("no tab"))?;
            if shortcut.is_empty()
                || shortcut.len() > MAX_SHORTCUT
                || !shortcut.chars().all(|ch| ch.is_ascii_alphanumeric())
            {
                return Err(refuse("a shortcut is 1–32 letters or digits"));
            }
            let length = expansion.chars().count();
            if length == 0 || length > MAX_EXPANSION {
                return Err(refuse("an expansion is 1–500 characters"));
            }
            // A tab would split the line on reading back; NUL, escapes and other
            // control characters would be typed into the app as they are.
            if expansion.chars().any(char::is_control) {
                return Err(refuse("a tab or control character in the expansion"));
            }
            if entries.iter().any(|(known, _)| known == shortcut) {
                return Err(refuse("a repeated shortcut"));
            }
            entries.push((shortcut.to_owned(), expansion.to_owned()));
        }
        Ok(Self { entries })
    }

    /// The built-in list.
    pub fn builtin() -> Self {
        Self::builtin_ref().clone()
    }

    // Parsed once: every word end without a user list reads it.
    pub(crate) fn builtin_ref() -> &'static Self {
        static BUILTIN: OnceLock<Abbreviations> = OnceLock::new();
        BUILTIN.get_or_init(|| Self::parse(BUILTIN_TSV).unwrap_or_default())
    }

    /// The expansion for exactly these typed keys.
    pub fn expand(&self, raw: &str) -> Option<&str> {
        self.entries
            .iter()
            .find(|(shortcut, _)| shortcut == raw)
            .map(|(_, expansion)| expansion.as_str())
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The list as `parse` reads it, one line per entry.
    pub fn to_tsv(&self) -> String {
        self.entries
            .iter()
            .map(|(shortcut, expansion)| format!("{shortcut}\t{expansion}\n"))
            .collect()
    }
}
