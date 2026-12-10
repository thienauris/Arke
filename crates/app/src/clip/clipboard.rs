//! PLACEHOLDER: writing an item to the clipboard comes with the history part.
//! ported from Tinycast EdgeDrop (owner's own project).

use super::model::ClipItem;

/// Whether the clipboard now holds the item.
pub fn write(item: &ClipItem) -> bool {
    log::warn!("clip: writing the clipboard is not built yet (item {})", item.id);
    false
}
