//! The only place the Windows part reads inside a [`ClipItem`]: if the model's data changes
//! shape, this is what changes.

use std::path::PathBuf;

use super::drag::DragContent;
use crate::clip::model::{self, ClipItem, ItemData};
use crate::clip::images;

pub(super) fn content(item: &ClipItem) -> DragContent {
    match &item.data {
        ItemData::Text { text, .. } => DragContent::Text(text.clone()),
        ItemData::Image(_) | ItemData::ImageCollection { .. } => {
            let Some(dir) = model::data_dir().map(|d| model::images_dir(&d)) else {
                return DragContent::Images(Vec::new());
            };
            DragContent::Images(
                item.data
                    .image_refs()
                    .iter()
                    .map(|r| images::image_path(&dir, &r.image_id, &r.ext))
                    .collect(),
            )
        }
        ItemData::Files { paths } => DragContent::Files(paths.iter().map(PathBuf::from).collect()),
    }
}
