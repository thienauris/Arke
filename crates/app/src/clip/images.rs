//! Stored pictures and their 240 px previews, DIB ⇄ pixels, and a small cache.
//! ported from Tinycast EdgeDrop (owner's own project): `images.go`
//!
//! `<images>/<id>.<ext>` is the picture, `<images>/<id>.thumb.png` its preview, made when the
//! picture is stored so that opening the panel never decodes a full image.

use std::collections::VecDeque;
use std::io::Cursor;
use std::path::{Path, PathBuf};

use image::RgbaImage;
use image::imageops::FilterType;

use super::model::{self, ImageRef};

/// A preview is at most this wide (and four times as tall).
pub const THUMB_SIZE: u32 = 240;
/// How many decoded previews [`Lru`] keeps by default.
pub const THUMB_CACHE_MAX: usize = 64;
/// Wider or taller than this is not read from a DIB.
const MAX_SIDE: u32 = 32_768;

/// The picture `id`; without `ext`, whatever file has that name, else `<id>.png`.
pub fn image_path(dir: &Path, id: &str, ext: &str) -> PathBuf {
    let ext = ext.trim_start_matches('.');
    if !ext.is_empty() {
        return dir.join(format!("{id}.{ext}"));
    }
    // `<id>.thumb.png` is the preview, never the original.
    files_of(dir, id)
        .into_iter()
        .find(|p| !p.to_string_lossy().ends_with(".thumb.png"))
        .unwrap_or_else(|| dir.join(format!("{id}.png")))
}

/// Where the preview of picture `id` is.
pub fn thumb_path(dir: &Path, id: &str) -> PathBuf {
    dir.join(format!("{id}.thumb.png"))
}

/// Every file named `<id>.*`.
fn files_of(dir: &Path, id: &str) -> Vec<PathBuf> {
    if id.is_empty() {
        return Vec::new();
    }
    let prefix = format!("{id}.");
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(&prefix))
        .map(|e| e.path())
        .collect()
}

/// Deletes a picture and its preview.
pub fn remove(dir: &Path, id: &str) {
    for path in files_of(dir, id) {
        if let Err(err) = std::fs::remove_file(&path) {
            log::warn!("clip: could not delete {}: {err}", path.display());
        }
    }
}

/// Keeps a new picture and makes its preview. Slow for big pictures: not on the UI thread.
pub fn stage(dir: &Path, id: &str, bytes: &[u8], ext: &str) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    std::fs::write(image_path(dir, id, ext), bytes)?;
    // A format that can't be decoded just has no preview.
    write_thumb(bytes, &thumb_path(dir, id));
    Ok(())
}

/// Keeps pixels (from the clipboard) as a PNG.
pub fn stage_pixels(dir: &Path, pixels: &RgbaImage) -> std::io::Result<ImageRef> {
    let png = encode_png(pixels).ok_or_else(|| std::io::Error::other("PNG encoding failed"))?;
    let id = model::content_id(&png);
    stage(dir, &id, &png, "png")?;
    Ok(ImageRef {
        image_id: id,
        width: pixels.width(),
        height: pixels.height(),
        bytes: png.len() as u64,
        ext: "png".into(),
    })
}

/// Width and height without decoding the pixels; SVG from its attributes (300 when absent).
pub fn dims(bytes: &[u8]) -> Option<(u32, u32)> {
    let read = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()
        .and_then(|r| r.into_dimensions().ok());
    if read.is_some() {
        return read;
    }
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(2048)]);
    if !head.contains("<svg") {
        return None;
    }
    let attr = |name: &str| -> u32 {
        let key = format!("{name}=\"");
        head.find(&key)
            .and_then(|i| head[i + key.len()..].split_once('"'))
            .and_then(|(v, _)| v.trim_end_matches("px").parse::<f64>().ok())
            .map_or(300, |v| v as u32)
    };
    Some((attr("width"), attr("height")))
}

/// Decodes, and shrinks to fit `max` × 4·`max` keeping the shape.
pub fn decode_fit(bytes: &[u8], max: u32) -> Option<RgbaImage> {
    let img = image::load_from_memory(bytes).ok()?;
    let (w, h) = (img.width(), img.height());
    if w <= max && h <= max.saturating_mul(4) {
        return Some(img.into_rgba8());
    }
    let scale = (f64::from(max) / f64::from(w)).min(f64::from(max) * 4.0 / f64::from(h));
    let nw = ((f64::from(w) * scale) as u32).max(1);
    let nh = ((f64::from(h) * scale) as u32).max(1);
    Some(image::imageops::resize(&img.into_rgba8(), nw, nh, FilterType::CatmullRom))
}

pub fn encode_png(pixels: &RgbaImage) -> Option<Vec<u8>> {
    let mut out = Cursor::new(Vec::new());
    pixels.write_to(&mut out, image::ImageFormat::Png).ok()?;
    Some(out.into_inner())
}

/// Writes the 240 px preview of `bytes` to `dest`.
pub fn write_thumb(bytes: &[u8], dest: &Path) -> bool {
    let Some(png) = decode_fit(bytes, THUMB_SIZE).and_then(|i| encode_png(&i)) else {
        return false;
    };
    std::fs::write(dest, png).is_ok()
}

/// The preview of a file of the user's (a copied or dropped picture file). Decodes the whole
/// file: not on the UI thread.
pub fn thumb_of_file(path: &Path) -> Option<RgbaImage> {
    decode_fit(&std::fs::read(path).ok()?, THUMB_SIZE)
}

/// Makes the previews that are missing; returns how many. Run it on a background thread.
pub fn backfill_thumbs(dir: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
    let mut made = 0;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.ends_with(".thumb.png") {
            continue;
        }
        let dest = thumb_path(dir, name.split('.').next().unwrap_or(&name));
        if dest.exists() {
            continue;
        }
        if let Ok(bytes) = std::fs::read(entry.path())
            && write_thumb(&bytes, &dest)
        {
            made += 1;
        }
    }
    made
}

/// Pixels → a 32 bit bottom-up BGRA DIB (`BITMAPINFOHEADER` + pixels) for `CF_DIB`.
pub fn dib_bytes(pixels: &RgbaImage) -> Vec<u8> {
    let (w, h) = (pixels.width(), pixels.height());
    let size = w as usize * h as usize * 4;
    let mut out = Vec::with_capacity(40 + size);
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(w as i32).to_le_bytes());
    out.extend_from_slice(&(h as i32).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(size as u32).to_le_bytes());
    out.extend_from_slice(&2835u32.to_le_bytes());
    out.extend_from_slice(&2835u32.to_le_bytes());
    out.extend_from_slice(&[0u8; 8]);
    let row = w as usize * 4;
    for y in (0..h as usize).rev() {
        for px in pixels.as_raw()[y * row..(y + 1) * row].chunks_exact(4) {
            out.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
        }
    }
    out
}

pub fn file_to_dib(path: &Path) -> Option<Vec<u8>> {
    let img = image::load_from_memory(&std::fs::read(path).ok()?).ok()?;
    Some(dib_bytes(&img.into_rgba8()))
}

fn u32_at(d: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(d.get(at..at + 4)?.try_into().ok()?))
}

/// `CF_DIB` / `CF_DIBV5` → pixels with straight alpha.
pub fn dib_to_image(dib: &[u8]) -> Option<RgbaImage> {
    if dib.len() < 40 {
        return None;
    }
    let header = u32_at(dib, 0)? as usize;
    let width = u32_at(dib, 4)? as i32;
    let height_raw = u32_at(dib, 8)? as i32;
    let bpp = u16::from_le_bytes([dib[14], dib[15]]);
    let compression = u32_at(dib, 16)?;
    if width <= 0 || height_raw == 0 || header < 40 || header > dib.len() {
        return None;
    }
    let (w, h) = (width as u32, height_raw.unsigned_abs());
    if w > MAX_SIDE || h > MAX_SIDE {
        return None;
    }
    let top_down = height_raw < 0;
    let mut masks = [0x00FF_0000u32, 0x0000_FF00, 0x0000_00FF, 0xFF00_0000];
    let mut offset = header;
    if compression == 3 {
        if header >= 108 {
            masks = [u32_at(dib, 40)?, u32_at(dib, 44)?, u32_at(dib, 48)?, u32_at(dib, 52)?];
        } else {
            masks = [u32_at(dib, header)?, u32_at(dib, header + 4)?, u32_at(dib, header + 8)?, 0];
            offset = header + 12;
        }
    } else if compression != 0 {
        // A JPEG or PNG inside the DIB.
        return image::load_from_memory(&dib[header..]).ok().map(image::DynamicImage::into_rgba8);
    }
    if bpp != 24 && bpp != 32 {
        // Paletted and other depths: put a BMP file header in front and let the codec do it.
        let palette = if bpp <= 8 {
            match u32_at(dib, 32)? {
                0 => 1u32 << bpp,
                n => n.min(256),
            }
        } else {
            0
        };
        let extra = if compression == 3 && header < 108 { 12 } else { 0 };
        let mut bmp = Vec::with_capacity(14 + dib.len());
        bmp.extend_from_slice(b"BM");
        bmp.extend_from_slice(&((14 + dib.len()) as u32).to_le_bytes());
        bmp.extend_from_slice(&[0; 4]);
        bmp.extend_from_slice(&((14 + header + palette as usize * 4 + extra) as u32).to_le_bytes());
        bmp.extend_from_slice(dib);
        return image::load_from_memory_with_format(&bmp, image::ImageFormat::Bmp)
            .ok()
            .map(image::DynamicImage::into_rgba8);
    }
    if bpp == 32 && compression == 0 && header < 108 {
        masks[3] = 0;
    }
    let (w_px, h_px) = (w as usize, h as usize);
    let stride = (w_px * usize::from(bpp)).div_ceil(32) * 4;
    if dib.len() < offset.checked_add(stride.checked_mul(h_px)?)? {
        return None;
    }
    let channel = |px: u32, mask: u32| -> u8 {
        if mask == 0 {
            return 0;
        }
        let shift = mask.trailing_zeros();
        let bits = (mask >> shift).count_ones();
        let v = (px & mask) >> shift;
        if bits >= 8 {
            (v >> (bits - 8)) as u8
        } else {
            (v * 255 / ((1 << bits) - 1)) as u8
        }
    };
    let mut out = Vec::with_capacity(w_px * h_px * 4);
    let mut any_alpha = false;
    for row in 0..h_px {
        let src = offset + if top_down { row } else { h_px - 1 - row } * stride;
        for x in 0..w_px {
            let rgba = if bpp == 24 {
                let p = src + x * 3;
                [dib[p + 2], dib[p + 1], dib[p], 255]
            } else {
                let px = u32_at(dib, src + x * 4)?;
                let alpha = if masks[3] == 0 { 255 } else { channel(px, masks[3]) };
                [channel(px, masks[0]), channel(px, masks[1]), channel(px, masks[2]), alpha]
            };
            any_alpha |= rgba[3] != 0;
            out.extend_from_slice(&rgba);
        }
    }
    // Some programs write 32 bit with an all-zero alpha channel meaning opaque.
    if !any_alpha {
        for px in out.chunks_exact_mut(4) {
            px[3] = 255;
        }
    }
    RgbaImage::from_raw(w, h, out)
}

/// A small least-recently-used cache, for decoded previews (`None` = known to be missing).
/// With a virtualized list only the visible ones matter.
pub struct Lru<V> {
    max: usize,
    /// Oldest first.
    entries: VecDeque<(String, Option<V>)>,
}

impl<V: Clone> Default for Lru<V> {
    fn default() -> Self {
        Self::new(THUMB_CACHE_MAX)
    }
}

impl<V: Clone> Lru<V> {
    pub fn new(max: usize) -> Self {
        Self { max: max.max(1), entries: VecDeque::new() }
    }

    pub fn get_or_load(&mut self, key: &str, load: impl FnOnce() -> Option<V>) -> Option<V> {
        let entry = match self.entries.iter().position(|(k, _)| k == key) {
            Some(i) => self.entries.remove(i)?,
            None => {
                if self.entries.len() >= self.max {
                    self.entries.pop_front();
                }
                (key.to_owned(), load())
            }
        };
        let value = entry.1.clone();
        self.entries.push_back(entry);
        value
    }

    /// Forgets every key starting with `prefix`.
    pub fn invalidate(&mut self, prefix: &str) {
        self.entries.retain(|(k, _)| !k.starts_with(prefix));
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(w: u32, h: u32) -> RgbaImage {
        RgbaImage::from_fn(w, h, |x, y| image::Rgba([(x * 37) as u8, (y * 91) as u8, 7, 255]))
    }

    #[test]
    fn dib_round_trip() {
        let src = picture(3, 2);
        let back = dib_to_image(&dib_bytes(&src)).unwrap();
        assert_eq!(back, src);
    }

    #[test]
    fn a_24_bit_dib_and_a_cut_off_one() {
        let mut dib = Vec::new();
        for v in [40u32, 1, 1] {
            dib.extend_from_slice(&v.to_le_bytes());
        }
        dib.extend_from_slice(&1u16.to_le_bytes());
        dib.extend_from_slice(&24u16.to_le_bytes());
        dib.extend_from_slice(&[0; 24]);
        dib.extend_from_slice(&[3, 2, 1, 0]);
        assert_eq!(dib_to_image(&dib).unwrap().get_pixel(0, 0).0, [1, 2, 3, 255]);
        assert!(dib_to_image(&dib[..41]).is_none());
        assert!(dib_to_image(b"short").is_none());
    }

    #[test]
    fn staging_makes_a_240_px_preview() {
        let dir = tempfile::tempdir().unwrap();
        let r = stage_pixels(dir.path(), &picture(960, 480)).unwrap();
        assert_eq!((r.width, r.height), (960, 480));
        let original = image_path(dir.path(), &r.image_id, "");
        assert_eq!(original, image_path(dir.path(), &r.image_id, "png"));
        let thumb = std::fs::read(thumb_path(dir.path(), &r.image_id)).unwrap();
        assert_eq!(dims(&thumb), Some((240, 120)));
        std::fs::remove_file(thumb_path(dir.path(), &r.image_id)).unwrap();
        assert_eq!(backfill_thumbs(dir.path()), 1);
        remove(dir.path(), &r.image_id);
        assert!(!original.exists());
    }

    #[test]
    fn svg_size_comes_from_its_attributes() {
        assert_eq!(dims(br#"<svg width="64px" height="32">"#), Some((64, 32)));
        assert_eq!(dims(b"<svg viewBox=\"0 0 1 1\">"), Some((300, 300)));
        assert_eq!(dims(b"nothing"), None);
    }

    #[test]
    fn the_cache_drops_the_oldest() {
        let mut c: Lru<u32> = Lru::new(2);
        c.get_or_load("a", || Some(1));
        c.get_or_load("b", || Some(2));
        assert_eq!(c.get_or_load("a", || Some(9)), Some(1));
        c.get_or_load("c", || None);
        assert_eq!(c.get_or_load("a", || Some(9)), Some(1));
        assert_eq!(c.get_or_load("b", || Some(3)), Some(3));
        c.invalidate("b");
        assert_eq!(c.len(), 1);
    }
}
