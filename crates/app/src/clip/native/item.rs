//! A history item as something to drag. ported from Tinycast EdgeDrop (owner's own project):
//! `core.go` (`stageDrag`).

use std::path::{Path, PathBuf};

use super::drag::DragContent;
use crate::clip::images;
use crate::clip::model::{ClipItem, ItemData};

/// `images_dir` is where Clip keeps its pictures.
pub(super) fn content(item: &ClipItem, images_dir: &Path) -> DragContent {
    match &item.data {
        ItemData::Text { text, .. } => DragContent::Text(text.clone()),
        ItemData::Image(_) | ItemData::ImageCollection { .. } => DragContent::Images(
            item.data
                .image_refs()
                .iter()
                .map(|r| images::image_path(images_dir, &r.image_id, &r.ext))
                .filter(|p| p.is_file())
                .collect(),
        ),
        ItemData::Files { paths } => DragContent::Files(paths.iter().map(PathBuf::from).collect()),
    }
}
