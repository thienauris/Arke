//! The panel's wording about files and the line under a card. Ported from Tinycast EdgeDrop
//! (owner's own project): the meta line of `view.go`.

use std::path::Path;

use arke_core::filetype::{FileKind, kind_for_extension};

use super::entry::{Content, Entry};
use crate::clip::format;

pub(super) fn file_name(path: &Path) -> String {
    path.file_name()
        .map_or_else(|| path.to_string_lossy(), |n| n.to_string_lossy())
        .into_owned()
}

pub(super) fn file_kind(path: &Path) -> FileKind {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    kind_for_extension(&ext)
}

/// "PDF", "Word", "Archive"…
pub(super) fn kind_name(path: &Path) -> &'static str {
    format::FileKind::of(&path.to_string_lossy()).label()
}

/// The line under a card: what it is, when, how often, how big.
pub(super) fn meta(entry: &Entry, now: i64) -> String {
    let what = match &entry.content {
        Content::Text { is_url: true, .. } => "link".to_owned(),
        Content::Text { .. } => "text".to_owned(),
        Content::Image(_) => "image".to_owned(),
        Content::Images(images) => format!("{} images", images.len()),
        Content::Files(files) => match files.as_slice() {
            [one] => kind_name(&one.path).to_owned(),
            many => format!("{} files", many.len()),
        },
    };
    let mut out = format!("{what} · {}", format::relative_time(entry.created, now));
    if entry.hits > 1 {
        out.push_str(&format!(" · ×{}", entry.hits));
    }
    if let Content::Image(p) = &entry.content {
        out.push_str(&format!(" · {}×{} · {}", p.width, p.height, format::format_bytes(p.bytes)));
    }
    out
}
