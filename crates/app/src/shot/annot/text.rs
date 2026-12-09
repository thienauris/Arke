//! Text for the exported picture: GDI draws it white on black into a memory bitmap and the
//! brightness becomes the coverage (the live view uses GPUI's own text; this is only for the
//! picture that is copied, saved or pinned).

pub struct TextBitmap {
    pub w: usize,
    pub h: usize,
    /// One byte per pixel, 0..=255.
    pub cov: Vec<u8>,
}

#[derive(Clone, Copy, Default)]
pub struct TextStyle {
    pub bold: bool,
    pub italic: bool,
    pub under: bool,
    pub strike: bool,
}

#[cfg(windows)]
pub fn render(text: &str, px: f32, style: TextStyle) -> Option<TextBitmap> {
    use windows::Win32::Foundation::{COLORREF, RECT};
    use windows::Win32::Graphics::Gdi::{
        ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CLIP_DEFAULT_PRECIS, CreateCompatibleDC,
        CreateDIBSection, CreateFontW, DEFAULT_CHARSET, DIB_RGB_COLORS, DT_CALCRECT, DT_LEFT, DT_NOPREFIX, DT_TOP,
        DeleteDC, DeleteObject, DrawTextW, FW_BOLD, FW_NORMAL, GdiFlush, HGDIOBJ, OUT_DEFAULT_PRECIS, SelectObject,
        SetBkMode, SetTextColor, TRANSPARENT,
    };
    use windows::core::w;

    if text.is_empty() || px < 1.0 {
        return None;
    }
    let mut wide: Vec<u16> = text.replace("\r\n", "\n").encode_utf16().collect();
    // SAFETY: no pointers; the DC is freed below.
    let dc = unsafe { CreateCompatibleDC(None) };
    if dc.is_invalid() {
        return None;
    }
    let weight = if style.bold { FW_BOLD.0 } else { FW_NORMAL.0 };
    // SAFETY: the face name is a static NUL-terminated string; the font is freed below.
    let font = unsafe {
        CreateFontW(
            -(px.round() as i32),
            0,
            0,
            0,
            weight.cast_signed(),
            u32::from(style.italic),
            u32::from(style.under),
            u32::from(style.strike),
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            ANTIALIASED_QUALITY,
            0,
            w!("Segoe UI"),
        )
    };
    // SAFETY: dc is the live memory DC; the old font is selected back before it is freed.
    let old_font = unsafe { SelectObject(dc, HGDIOBJ(font.0)) };
    let mut rect = RECT::default();
    // SAFETY: wide and rect outlive the call; DT_CALCRECT only measures.
    unsafe { DrawTextW(dc, &mut wide, &raw mut rect, DT_CALCRECT | DT_NOPREFIX | DT_LEFT | DT_TOP) };
    let (w_px, h_px) = ((rect.right - rect.left + 2).max(1), (rect.bottom - rect.top + 2).max(1));
    let mut result = None;
    if w_px <= 8192 && h_px <= 8192 {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w_px,
                biHeight: -h_px, // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        // SAFETY: info and bits outlive the call; bits then points to w*h*4 bytes valid until the bitmap is deleted.
        let bitmap = unsafe { CreateDIBSection(Some(dc), &raw const info, DIB_RGB_COLORS, &raw mut bits, None, 0) };
        if let Ok(bitmap) = bitmap {
            if !bits.is_null() {
                // SAFETY: dc and bitmap are live; the old bitmap is selected back before deleting.
                let old_bitmap = unsafe { SelectObject(dc, HGDIOBJ(bitmap.0)) };
                // SAFETY: dc is the live memory DC.
                unsafe { SetBkMode(dc, TRANSPARENT) };
                // SAFETY: dc is the live memory DC.
                unsafe { SetTextColor(dc, COLORREF(0x00FF_FFFF)) };
                let mut draw = RECT { left: 1, top: 1, right: w_px, bottom: h_px };
                // SAFETY: wide and draw outlive the call.
                unsafe { DrawTextW(dc, &mut wide, &raw mut draw, DT_NOPREFIX | DT_LEFT | DT_TOP) };
                // SAFETY: no arguments; GDI finishes drawing before the bits are read.
                let _ = unsafe { GdiFlush() };
                let len = (w_px * h_px * 4) as usize;
                // SAFETY: bits points to the DIB's w*h*4 bytes, alive until the bitmap is deleted below.
                let raw = unsafe { std::slice::from_raw_parts(bits.cast::<u8>(), len) };
                let cov = raw.chunks_exact(4).map(|p| p[0].max(p[1]).max(p[2])).collect::<Vec<u8>>();
                result = Some(TextBitmap { w: w_px as usize, h: h_px as usize, cov });
                // SAFETY: puts the DC's own bitmap back, so the DIB is no longer selected.
                unsafe { SelectObject(dc, old_bitmap) };
            }
            // SAFETY: the DIB is no longer selected and `cov` holds a copy of its bits.
            let _ = unsafe { DeleteObject(HGDIOBJ(bitmap.0)) };
        }
    }
    // SAFETY: puts the DC's own font back.
    unsafe { SelectObject(dc, old_font) };
    // SAFETY: the font was created above and is no longer selected.
    let _ = unsafe { DeleteObject(HGDIOBJ(font.0)) };
    // SAFETY: the DC was created above and nothing uses it after this.
    let _ = unsafe { DeleteDC(dc) };
    result
}

#[cfg(not(windows))]
pub fn render(_text: &str, _px: f32, _style: TextStyle) -> Option<TextBitmap> {
    None
}
