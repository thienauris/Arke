//! The only place the Windows part reads inside a [`ClipItem`]: if the model's data changes
//! shape, this is what changes.

use super::drag::DragContent;
use crate::clip::model::{ClipItem, ClipKind};

pub(super) fn content(item: &ClipItem) -> DragContent {
    match item.kind {
        ClipKind::Text => DragContent::Text(item.data.text.clone().unwrap_or_default()),
        ClipKind::Image | ClipKind::ImageCollection => DragContent::Images(item.data.images.clone()),
        ClipKind::Files => DragContent::Files(item.data.paths.clone()),
    }
}
