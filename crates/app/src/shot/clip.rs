//! The image clipboard: a capture goes on it as `PNG` and `CF_DIB`. Call from a background thread.

use image::RgbaImage;

/// A `BITMAPINFOHEADER` and the pixels of `img`: 32 bits, bottom-up, opaque (a screenshot has no
/// transparency, and `BI_RGB` readers disagree about what its alpha byte means).
pub(crate) fn dib_bytes(img: &RgbaImage) -> Vec<u8> {
    let (w, h) = (img.width(), img.height());
    let size = w as usize * h as usize * 4;
    let mut out = Vec::with_capacity(40 + size);
    out.extend_from_slice(&40u32.to_le_bytes()); // biSize
    out.extend_from_slice(&(w as i32).to_le_bytes()); // biWidth
    out.extend_from_slice(&(h as i32).to_le_bytes()); // biHeight: positive = bottom-up
    out.extend_from_slice(&1u16.to_le_bytes()); // biPlanes
    out.extend_from_slice(&32u16.to_le_bytes()); // biBitCount
    out.extend_from_slice(&0u32.to_le_bytes()); // biCompression = BI_RGB
    out.extend_from_slice(&(size as u32).to_le_bytes()); // biSizeImage
    out.extend_from_slice(&[0u8; 16]); // resolution and palette fields
    let row = w as usize * 4;
    for y in (0..h as usize).rev() {
        let line = &img.as_raw()[y * row..(y + 1) * row];
        for px in line.chunks_exact(4) {
            out.extend_from_slice(&[px[2], px[1], px[0], 255]);
        }
    }
    out
}

/// Puts the picture on the clipboard. `png` is the image already encoded as PNG.
#[cfg(windows)]
pub(crate) fn set_image(img: &RgbaImage, png: &[u8]) -> Result<(), String> {
    let dib = dib_bytes(img);
    crate::platform::windows::fileops::set_clipboard_image(png, &dib).map_err(|e| e.to_string())
}

/// Puts text on the clipboard.
#[cfg(windows)]
pub(crate) fn set_text(text: &str) -> Result<(), String> {
    crate::platform::windows::fileops::set_clipboard_text(text).map_err(|e| e.to_string())
}

/// The picture on the clipboard, as (width, height) read from its DIB header; for the self-test.
#[cfg(windows)]
pub(crate) fn image_size() -> Option<(u32, u32)> {
    let data = crate::platform::windows::fileops::clipboard_data().ok()??;
    match data {
        crate::shell::ClipboardData::Dib(d) => {
            if d.len() < 12 {
                return None;
            }
            let w = i32::from_le_bytes(d[4..8].try_into().ok()?);
            let h = i32::from_le_bytes(d[8..12].try_into().ok()?);
            Some((w.unsigned_abs(), h.unsigned_abs()))
        }
        crate::shell::ClipboardData::Png(p) => {
            let img = image::load_from_memory_with_format(&p, image::ImageFormat::Png).ok()?;
            Some((img.width(), img.height()))
        }
        crate::shell::ClipboardData::Text(_) => None,
    }
}

/// Other platforms have no clipboard here.
#[cfg(not(windows))]
pub(crate) fn set_image(_img: &RgbaImage, _png: &[u8]) -> Result<(), String> {
    Err("no clipboard on this platform".into())
}

/// Other platforms have no clipboard here.
#[cfg(not(windows))]
pub(crate) fn set_text(_text: &str) -> Result<(), String> {
    Err("no clipboard on this platform".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dib_is_bottom_up_bgra() {
        let mut img = RgbaImage::new(2, 2);
        img.put_pixel(0, 0, image::Rgba([1, 2, 3, 4])); // top-left
        img.put_pixel(0, 1, image::Rgba([5, 6, 7, 8])); // bottom-left
        let dib = dib_bytes(&img);
        assert_eq!(dib.len(), 40 + 16);
        assert_eq!(i32::from_le_bytes(dib[8..12].try_into().unwrap()), 2);
        assert_eq!(&dib[40..44], &[7, 6, 5, 255]); // first stored row is the bottom one
        assert_eq!(&dib[48..52], &[3, 2, 1, 255]);
    }
}
