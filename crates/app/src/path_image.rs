//! Pictures drawn from a file path (Clip's tiles and previews, the folder backdrop, app icons),
//! decoded at the size they are drawn and kept in a bounded cache.
//!
//! GPUI's own `img(path)` decodes the whole file and keeps it until Arke exits: a copied
//! 24-megapixel photo cost about 100 MB in Clip, for a tile 40 pixels wide.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{App, Global, ImageCacheError, ImageSource, Pixels, RenderImage, Window};

/// Decoded bytes kept; the least recently drawn go first.
const BUDGET: usize = 24 << 20;
/// Longest side ever decoded, in pixels (a backdrop on a 4K screen still looks right).
const MAX_SIDE: u32 = 2048;

enum Slot {
    Loading,
    Failed,
    Ready {
        image: Arc<RenderImage>,
        bytes: usize,
        used: u64,
    },
}

#[derive(Default)]
struct PathImages {
    slots: HashMap<(PathBuf, u32), Slot>,
    clock: u64,
    bytes: usize,
}

impl Global for PathImages {}

/// What to give `img()` for the picture at `path`, drawn at most `side` (logical) on its longest
/// side.
pub(crate) fn source(path: impl Into<PathBuf>, side: Pixels) -> ImageSource {
    let path = path.into();
    ImageSource::Custom(Arc::new(move |window: &mut Window, cx: &mut App| {
        load(&path, side_px(f32::from(side), window.scale_factor()), window, cx)
    }))
}

/// Pixels to decode for `logical` at `scale`: rounded up to a multiple of 64, so a window being
/// resized doesn't decode the picture again for every size.
fn side_px(logical: f32, scale: f32) -> u32 {
    let px = (logical.max(1.) * scale.max(1.)).ceil() as u32;
    px.div_ceil(64).saturating_mul(64).clamp(64, MAX_SIDE)
}

fn load(
    path: &Path,
    side: u32,
    window: &mut Window,
    cx: &mut App,
) -> Option<Result<Arc<RenderImage>, ImageCacheError>> {
    let key = (path.to_path_buf(), side);
    let images = cx.default_global::<PathImages>();
    images.clock += 1;
    let now = images.clock;
    match images.slots.get_mut(&key) {
        Some(Slot::Ready { image, used, .. }) => {
            *used = now;
            return Some(Ok(Arc::clone(image)));
        }
        Some(Slot::Failed) => {
            return Some(Err(ImageCacheError::Asset("the picture could not be read".into())));
        }
        Some(Slot::Loading) => return None,
        None => {}
    }
    images.slots.insert(key.clone(), Slot::Loading);
    let shown_in = window.window_handle();
    let decoded = cx
        .background_executor()
        .spawn({
            let path = key.0.clone();
            async move { decode(&path, side) }
        });
    cx.spawn(async move |cx| {
        let image = decoded.await;
        cx.update(|cx| {
            put(key, image, cx);
            let _ = shown_in.update(cx, |_, window, _| window.refresh());
        });
    })
    .detach();
    None
}

fn decode(path: &Path, side: u32) -> Option<Arc<RenderImage>> {
    let bytes = std::fs::read(path).ok()?;
    let thumb = arke_core::thumbs::decode_thumbnail(&bytes, side).ok()?;
    crate::media::to_render_image(thumb)
}

fn put(key: (PathBuf, u32), image: Option<Arc<RenderImage>>, cx: &mut App) {
    let images = cx.default_global::<PathImages>();
    // Released meanwhile: the slot is gone, the picture is asked for again when drawn.
    if !matches!(images.slots.get(&key), Some(Slot::Loading)) {
        return;
    }
    let Some(image) = image else {
        images.slots.insert(key, Slot::Failed);
        return;
    };
    let size = image.size(0);
    let bytes = (size.width.0 as usize) * (size.height.0 as usize) * 4;
    images.clock += 1;
    let used = images.clock;
    images.slots.insert(key, Slot::Ready { image, bytes, used });
    images.bytes += bytes;
    let evicted = evict(images, BUDGET);
    for image in evicted {
        crate::media::drop_image_later(image, cx);
    }
}

/// Takes the least recently drawn pictures out until `budget` holds the rest (the newest always
/// stays).
fn evict(images: &mut PathImages, budget: usize) -> Vec<Arc<RenderImage>> {
    let mut out = Vec::new();
    while images.bytes > budget {
        let ready = images.slots.iter().filter_map(|(key, slot)| match slot {
            Slot::Ready { used, .. } => Some((*used, key)),
            _ => None,
        });
        let mut count = 0;
        let mut oldest: Option<(u64, &(PathBuf, u32))> = None;
        for (used, key) in ready {
            count += 1;
            if oldest.is_none_or(|(u, _)| used < u) {
                oldest = Some((used, key));
            }
        }
        let Some((_, key)) = oldest.filter(|_| count > 1) else {
            break;
        };
        let key = key.clone();
        if let Some(Slot::Ready { image, bytes, .. }) = images.slots.remove(&key) {
            images.bytes -= bytes;
            out.push(image);
        }
    }
    out
}

/// Decoded bytes held (the memory report).
pub(crate) fn bytes(cx: &App) -> usize {
    cx.try_global::<PathImages>().map_or(0, |images| images.bytes)
}

/// Frees every picture (no window open). They are decoded again when drawn.
pub(crate) fn release_all(cx: &mut App) {
    if !cx.has_global::<PathImages>() {
        return;
    }
    let images = cx.global_mut::<PathImages>();
    let freed: Vec<_> = images
        .slots
        .drain()
        .filter_map(|(_, slot)| match slot {
            Slot::Ready { image, .. } => Some(image),
            _ => None,
        })
        .collect();
    images.bytes = 0;
    for image in freed {
        crate::media::drop_image_later(image, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(side: u32) -> Arc<RenderImage> {
        let buffer = image::RgbaImage::new(side, side);
        Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]))
    }

    fn ready(images: &mut PathImages, name: &str, side: u32) {
        images.clock += 1;
        let bytes = (side * side * 4) as usize;
        images.bytes += bytes;
        images.slots.insert(
            (PathBuf::from(name), side),
            Slot::Ready { image: picture(side), bytes, used: images.clock },
        );
    }

    #[test]
    fn the_least_recently_drawn_go_first_and_the_newest_stays() {
        let mut images = PathImages::default();
        ready(&mut images, "a", 64);
        ready(&mut images, "b", 64);
        ready(&mut images, "c", 64);
        // "a" drawn again: "b" is now the oldest.
        if let Some(Slot::Ready { used, .. }) = images.slots.get_mut(&(PathBuf::from("a"), 64)) {
            images.clock += 1;
            *used = images.clock;
        }
        let one = 64 * 64 * 4;
        assert_eq!(evict(&mut images, 2 * one).len(), 1);
        assert!(!images.slots.contains_key(&(PathBuf::from("b"), 64)));
        assert_eq!(images.bytes, 2 * one);
        // Bigger than the budget alone: kept, it is being drawn.
        let mut images = PathImages::default();
        ready(&mut images, "big", 512);
        assert!(evict(&mut images, one).is_empty());
        assert_eq!(images.slots.len(), 1);
    }

    #[test]
    fn sides_are_rounded_and_capped() {
        assert_eq!(side_px(40., 1.), 64);
        assert_eq!(side_px(40., 2.), 128);
        assert_eq!(side_px(130., 1.), 192);
        assert_eq!(side_px(5000., 1.5), MAX_SIDE);
    }

    #[test]
    fn a_photo_is_decoded_at_the_size_drawn() {
        let dir = std::env::temp_dir().join(format!("arke-path-image-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("photo.png");
        image::RgbaImage::from_pixel(3000, 2000, image::Rgba([10, 20, 30, 255]))
            .save(&file)
            .unwrap();
        let image = decode(&file, 128).unwrap();
        let size = image.size(0);
        assert!(size.width.0 <= 128 && size.height.0 <= 128, "{size:?}");
        assert!(decode(&dir.join("missing.png"), 128).is_none());
        let _ = std::fs::remove_dir_all(dir);
    }
}
