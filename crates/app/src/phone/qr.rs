//! The phone URL as a QR code, drawn crisp at any DPI.
//!
//! Ported from file-transfer-to-android (MIT, ctbot000), internal/qrcode/qrcode.go: level M,
//! the best of the eight masks (the `qrcode` crate scores them as the spec says), a four-module
//! quiet zone. Always dark modules on white, even in dark mode: phone scanners expect that.

use std::rc::Rc;

use gpui::{Bounds, IntoElement, Pixels, Styled, Window, canvas, fill, point, px, size};
use qrcode::{Color, EcLevel, QrCode};

/// The light margin a scanner needs around the symbol, in modules (the spec's minimum).
pub const QUIET_ZONE: usize = 4;

/// The QR symbol for `text` at level M, row by row, `true` = dark, without the quiet zone.
/// Empty when the text doesn't fit (a phone URL always does).
pub fn qr_matrix(text: &str) -> Vec<Vec<bool>> {
    let Ok(code) = QrCode::with_error_correction_level(text.as_bytes(), EcLevel::M) else {
        return Vec::new();
    };
    let w = code.width();
    code.to_colors()
        .chunks(w)
        .map(|row| row.iter().map(|c| *c == Color::Dark).collect())
        .collect()
}

/// Device pixels per module and the symbol's offset inside a square of `side_dev` device pixels,
/// for `n` modules plus the quiet zone. Whole device pixels per module, so no module edge blurs;
/// at least 1 even when the square is too small.
pub(crate) fn layout(n: usize, side_dev: f32) -> (f32, f32) {
    let total = (n + 2 * QUIET_ZONE) as f32;
    let module = (side_dev / total).floor().max(1.);
    let offset = ((side_dev - module * total) / 2.).floor().max(0.);
    (module, offset + module * QUIET_ZONE as f32)
}

/// A white square of `side` (logical pixels) with the QR code for `matrix` centred in it. The
/// module size is a whole number of device pixels at the window's scale (150% included) and every
/// edge lands on a device pixel. Wrap it in a rounded container if the page wants corners; the
/// quiet zone is already inside.
pub fn qr_element(matrix: Rc<Vec<Vec<bool>>>, side: Pixels) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds: Bounds<Pixels>, (), window: &mut Window, _| paint_qr(&matrix, bounds, window),
    )
    .size(side)
    .flex_none()
}

/// The QR code for `text`, `side` logical pixels square (see `qr_element`).
pub fn qr_for(text: &str, side: Pixels) -> impl IntoElement {
    qr_element(Rc::new(qr_matrix(text)), side)
}

fn paint_qr(matrix: &[Vec<bool>], bounds: Bounds<Pixels>, window: &mut Window) {
    let scale = window.scale_factor().max(0.5);
    let ox = f32::from(bounds.origin.x);
    let oy = f32::from(bounds.origin.y);
    let side_logical = f32::from(bounds.size.width).min(f32::from(bounds.size.height));
    // Snap the square to device pixels.
    let x0 = (ox * scale).round();
    let y0 = (oy * scale).round();
    let side_dev = (side_logical * scale).floor();
    let to_logical = |dev: f32| px(dev / scale);

    window.paint_quad(fill(
        Bounds::new(
            point(to_logical(x0), to_logical(y0)),
            size(to_logical(side_dev), to_logical(side_dev)),
        ),
        gpui::white(),
    ));
    let n = matrix.len();
    if n == 0 {
        return;
    }
    let (module, start) = layout(n, side_dev);
    let dark = gpui::black();
    for (r, row) in matrix.iter().enumerate() {
        let y = y0 + start + r as f32 * module;
        // One quad per run of dark modules in the row: fewer quads, no seams between them.
        let mut c = 0;
        while c < row.len() {
            if !row[c] {
                c += 1;
                continue;
            }
            let run_start = c;
            while c < row.len() && row[c] {
                c += 1;
            }
            let x = x0 + start + run_start as f32 * module;
            let w = (c - run_start) as f32 * module;
            window.paint_quad(fill(
                Bounds::new(
                    point(to_logical(x), to_logical(y)),
                    size(to_logical(w), to_logical(module)),
                ),
                dark,
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is_square(m: &[Vec<bool>]) -> bool {
        m.iter().all(|r| r.len() == m.len())
    }

    /// The 7x7 finder pattern at a corner: dark ring, light ring, dark 3x3 centre.
    fn finder_at(m: &[Vec<bool>], top: usize, left: usize) -> bool {
        (0..7).all(|r| {
            (0..7).all(|c| {
                let ring = r.min(c).min(6 - r).min(6 - c);
                m[top + r][left + c] == (ring != 1)
            })
        })
    }

    #[test]
    fn phone_url_matrix_is_sane() {
        let url = "http://192.168.100.200:8686/a1b2c3d4e5f6a7b8/";
        let m = qr_matrix(url);
        assert!(is_square(&m));
        // size = 17 + 4 * version; a URL this long needs version 3 or 4 at level M.
        let n = m.len();
        assert_eq!((n - 17) % 4, 0, "size {n}");
        let version = (n - 17) / 4;
        assert!((2..=5).contains(&version), "version {version}");
        assert!(finder_at(&m, 0, 0) && finder_at(&m, 0, n - 7) && finder_at(&m, n - 7, 0));
        // The timing pattern alternates along row 6 between the finders.
        assert!((8..n - 8).all(|c| m[6][c] == (c % 2 == 0)));
        // Some dark and some light: a real symbol, not a blank.
        let dark = m.iter().flatten().filter(|d| **d).count();
        assert!(
            dark > n * n / 4 && dark < n * n * 3 / 4,
            "dark {dark} of {}",
            n * n
        );
    }

    #[test]
    fn same_text_same_matrix_and_text_changes_it() {
        let a = qr_matrix("http://10.0.0.2:8686/0123456789abcde/");
        assert_eq!(a, qr_matrix("http://10.0.0.2:8686/0123456789abcde/"));
        assert_ne!(a, qr_matrix("http://10.0.0.2:8686/0123456789abcdf/"));
    }

    #[test]
    fn longer_text_grows_and_too_long_is_empty() {
        let short = qr_matrix("http://10.0.0.2:8686/x/").len();
        let long = qr_matrix(&format!("http://10.0.0.2:8686/{}/", "k".repeat(300))).len();
        assert!(long > short);
        assert!(qr_matrix(&"x".repeat(5000)).is_empty());
    }

    #[test]
    fn layout_whole_device_pixels() {
        // 29 modules + 8 quiet = 37; 180 logical px at 150% = 270 device px -> 7 px per module.
        let (module, start) = layout(29, 270.);
        assert_eq!(module, 7.);
        assert_eq!(module.fract(), 0.);
        // Centred: (270 - 259) / 2 = 5 (floored), then the quiet zone.
        assert_eq!(start, 5. + 28.);
        assert!(start + 29. * module + 4. * module <= 270.);
        // Too small still draws one device pixel per module.
        assert_eq!(layout(29, 10.).0, 1.);
    }
}
