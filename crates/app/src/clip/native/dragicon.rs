//! The picture under the pointer while a card is dragged: the image itself, the system's file
//! icon with a count, or a small card with the first lines of a text. ported from Tinycast
//! EdgeDrop (owner's own project): `dragicon.go`.

use arke_platform::types::DragImage;

use super::drag::DragContent;

/// The theme's colors (RGB), read on the UI thread.
#[derive(Clone, Copy, Debug)]
pub(super) struct Colors {
    pub(super) card: [u8; 3],
    pub(super) text: [u8; 3],
    pub(super) accent: [u8; 3],
}

impl Colors {
    pub(super) fn current() -> Self {
        let rgb = |c: gpui::Rgba| [c.r, c.g, c.b].map(|v| (v.clamp(0., 1.) * 255.).round() as u8);
        Self {
            card: rgb(crate::theme::overlay()),
            text: rgb(crate::theme::text()),
            accent: rgb(crate::theme::signal()),
        }
    }
}

const PICTURE_SIDE: f32 = 96.;
const CARD_W: f32 = 260.;
const CARD_H: f32 = 60.;
const RADIUS: f32 = 12.;

/// For staged content. Reads files: call it off the UI thread.
pub(super) fn compose(content: &DragContent, scale: f32, colors: Colors) -> Option<DragImage> {
    match content {
        DragContent::Text(text) => text_card(&first_words(text), scale, colors),
        DragContent::Files(paths) | DragContent::Images(paths) => {
            let first = paths.first()?;
            if paths.len() == 1
                && let Some(picture) = picture(first, (PICTURE_SIDE * scale) as u32)
            {
                return Some(picture);
            }
            icon(first, paths.len(), colors.accent)
        }
    }
}

#[cfg(windows)]
fn icon(path: &std::path::Path, count: usize, badge: [u8; 3]) -> Option<DragImage> {
    arke_platform::windows::dragimage::compose(None, path, path.is_dir(), false, count, badge)
}

#[cfg(not(windows))]
fn icon(_: &std::path::Path, _: usize, _: [u8; 3]) -> Option<DragImage> {
    None
}

/// The image file shrunk to `side`, as premultiplied BGRA; `None` when it is not an image.
fn picture(path: &std::path::Path, side: u32) -> Option<DragImage> {
    let small = image::open(path).ok()?.thumbnail(side, side).to_rgba8();
    let (width, height) = small.dimensions();
    let bgra = small
        .pixels()
        .flat_map(|p| {
            let [r, g, b, a] = p.0;
            let mul = |v: u8| ((u16::from(v) * u16::from(a)) / 255) as u8;
            [mul(b), mul(g), mul(r), a]
        })
        .collect();
    Some(DragImage { width, height, bgra })
}

/// The text on one run of spaces, cut to what two lines can show.
fn first_words(text: &str) -> String {
    let mut line = String::new();
    for word in text.split_whitespace() {
        if !line.is_empty() {
            line.push(' ');
        }
        line.extend(word.chars().take(120));
        if line.chars().count() >= 120 {
            break;
        }
    }
    line.chars().take(120).collect()
}

/// How much of the pixel at (`x`, `y`) is inside a `w`×`h` rectangle with corners of `r`.
fn coverage(x: u32, y: u32, w: u32, h: u32, r: f32) -> f32 {
    let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
    let dx = (r - px).max(px - (w as f32 - r)).max(0.);
    let dy = (r - py).max(py - (h as f32 - r)).max(0.);
    (r + 0.5 - dx.hypot(dy)).clamp(0., 1.)
}

#[cfg(windows)]
fn text_card(text: &str, scale: f32, colors: Colors) -> Option<DragImage> {
    use windows::Win32::Foundation::{COLORREF, RECT};
    use windows::Win32::Graphics::Gdi::{
        ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CLIP_DEFAULT_PRECIS,
        CreateCompatibleDC, CreateDIBSection, CreateFontW, CreateSolidBrush, DEFAULT_CHARSET,
        DIB_RGB_COLORS, DT_EDITCONTROL, DT_END_ELLIPSIS, DT_NOPREFIX, DT_WORDBREAK, DeleteDC,
        DeleteObject, DrawTextW, FW_NORMAL, FillRect, GdiFlush, HGDIOBJ, OUT_DEFAULT_PRECIS,
        SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
    };
    use windows::core::w;

    let width = (CARD_W * scale).round() as u32;
    let height = (CARD_H * scale).round() as u32;
    let colorref = |[r, g, b]: [u8; 3]| {
        COLORREF(u32::from(r) | (u32::from(g) << 8) | (u32::from(b) << 16))
    };
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width.cast_signed(),
            biHeight: -height.cast_signed(), // top-down
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut units: Vec<u16> = text.encode_utf16().collect();
    if units.is_empty() {
        return None;
    }
    // SAFETY: a memory DC, DIB, font and brush made here, used here and freed here, each
    // selected out before it is deleted. `bits` points to width*height*4 bytes while the
    // bitmap lives.
    let mut bgra = unsafe {
        let dc = CreateCompatibleDC(None);
        if dc.is_invalid() {
            return None;
        }
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let Ok(bitmap) = CreateDIBSection(Some(dc), &raw const info, DIB_RGB_COLORS, &raw mut bits, None, 0)
        else {
            let _ = DeleteDC(dc);
            return None;
        };
        let old_bitmap = SelectObject(dc, HGDIOBJ(bitmap.0));
        let brush = CreateSolidBrush(colorref(colors.card));
        let whole = RECT {
            left: 0,
            top: 0,
            right: width.cast_signed(),
            bottom: height.cast_signed(),
        };
        FillRect(dc, &raw const whole, brush);
        let font = CreateFontW(
            -((13. * scale).round() as i32),
            0,
            0,
            0,
            FW_NORMAL.0.cast_signed(),
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            ANTIALIASED_QUALITY,
            0,
            w!("Segoe UI"),
        );
        let old_font = SelectObject(dc, HGDIOBJ(font.0));
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, colorref(colors.text));
        let (side, top) = ((14. * scale) as i32, (12. * scale) as i32);
        let mut area = RECT {
            left: side,
            top,
            right: width.cast_signed() - side,
            bottom: height.cast_signed() - top / 2,
        };
        DrawTextW(
            dc,
            &mut units,
            &raw mut area,
            DT_WORDBREAK | DT_EDITCONTROL | DT_END_ELLIPSIS | DT_NOPREFIX,
        );
        let _ = GdiFlush();
        let pixels = std::slice::from_raw_parts(bits.cast::<u8>(), (width * height * 4) as usize).to_vec();
        SelectObject(dc, old_font);
        SelectObject(dc, old_bitmap);
        let _ = DeleteObject(HGDIOBJ(font.0));
        let _ = DeleteObject(HGDIOBJ(brush.0));
        let _ = DeleteObject(HGDIOBJ(bitmap.0));
        let _ = DeleteDC(dc);
        pixels
    };
    // GDI leaves alpha at zero: set it from the card's shape, premultiplied.
    for (i, pixel) in bgra.chunks_exact_mut(4).enumerate() {
        let (x, y) = (i as u32 % width, i as u32 / width);
        let a = coverage(x, y, width, height, RADIUS * scale);
        for channel in &mut pixel[..3] {
            *channel = (f32::from(*channel) * a) as u8;
        }
        pixel[3] = (a * 255.) as u8;
    }
    Some(DragImage { width, height, bgra })
}

#[cfg(not(windows))]
fn text_card(_: &str, _: f32, _: Colors) -> Option<DragImage> {
    let _ = (coverage, CARD_W, CARD_H, RADIUS);
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_one_short_run() {
        assert_eq!(first_words("  a\r\n\r\nb\t c "), "a b c");
        assert_eq!(first_words(&"x".repeat(500)).len(), 120);
    }

    #[test]
    fn corners_are_cut_and_the_middle_is_whole() {
        assert_eq!(coverage(0, 0, 100, 60, 12.), 0.);
        assert_eq!(coverage(50, 30, 100, 60, 12.), 1.);
        assert_eq!(coverage(50, 0, 100, 60, 12.), 1.);
    }

    #[cfg(windows)]
    #[test]
    fn a_text_card_is_drawn() {
        let colors = Colors { card: [30, 30, 30], text: [240, 240, 240], accent: [255, 120, 0] };
        let image = compose(&DragContent::Text("Xin chào".into()), 1.5, colors).unwrap();
        assert_eq!((image.width, image.height), (390, 90));
        assert_eq!(image.bgra.len(), 390 * 90 * 4);
        assert!(image.bgra.chunks_exact(4).any(|p| p[0] > 150), "some text was painted");
    }
}
