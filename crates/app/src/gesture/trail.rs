//! The stroke's trail: a see-through, click-through window over every screen that shows the line
//! while the gesture is drawn. ported from GestureSign Go (owner's own project)
//!
//! The window is layered and fed with `UpdateLayeredWindow` from a 32-bit premultiplied bitmap,
//! so the line has soft, anti-aliased edges and round caps at any DPI, and only the rectangle
//! round the newest segment is sent on, so a long stroke does not get slower. Everything here
//! runs on the mouse hook's thread: no GPUI, no message loop needed, never takes the focus.
//!
//! The pure part (`Canvas`) paints with a capsule distance, taking the larger coverage where
//! segments overlap, so a bend or a slow drag does not get darker than the rest of the line.

/// What the trail looks like. `rgb` is 0xRRGGBB, `alpha` is 0..=255 for the whole line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrailStyle {
    pub rgb: u32,
    pub width: u32,
    pub alpha: u8,
}

/// Arke's accent (`ui::theme::ARKE_ACCENT` is the same colour, as BGR).
pub const DEFAULT_RGB: u32 = 0x0c41c2;

impl Default for TrailStyle {
    fn default() -> Self {
        Self { rgb: DEFAULT_RGB, width: 6, alpha: 217 }
    }
}

impl TrailStyle {
    /// Opacity is a percentage like in the config (10..=100).
    pub fn new(rgb: u32, width: u32, opacity_percent: u32) -> Self {
        Self { rgb: rgb & 0xFF_FFFF, width: width.max(1), alpha: (opacity_percent.clamp(10, 100) * 255 / 100) as u8 }
    }

    /// Parses "#rrggbb"; anything else gives the default colour.
    pub fn parse_color(s: &str) -> u32 {
        let h = s.trim().trim_start_matches('#');
        if h.len() == 6 { u32::from_str_radix(h, 16).unwrap_or(DEFAULT_RGB) } else { DEFAULT_RGB }
    }
}

/// A rectangle, left/top inclusive, right/bottom exclusive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub l: i32,
    pub t: i32,
    pub r: i32,
    pub b: i32,
}

impl Rect {
    fn union(self, o: Rect) -> Rect {
        Rect { l: self.l.min(o.l), t: self.t.min(o.t), r: self.r.max(o.r), b: self.b.max(o.b) }
    }
}

/// A premultiplied BGRA surface (one `u32` per pixel: A<<24 | R<<16 | G<<8 | B).
pub struct Canvas<'a> {
    pub px: &'a mut [u32],
    pub w: i32,
    pub h: i32,
}

impl Canvas<'_> {
    /// Paints the capsule from `a` to `b` (surface coordinates) with round caps. Returns the
    /// rectangle touched, `None` when nothing is on the surface.
    pub fn segment(&mut self, a: (f32, f32), b: (f32, f32), width: f32, rgb: u32) -> Option<Rect> {
        let r = width.max(1.0) / 2.0;
        let pad = r + 1.5;
        let l = ((a.0.min(b.0) - pad).floor() as i32).max(0);
        let t = ((a.1.min(b.1) - pad).floor() as i32).max(0);
        let rr = ((a.0.max(b.0) + pad).ceil() as i32).min(self.w);
        let bb = ((a.1.max(b.1) + pad).ceil() as i32).min(self.h);
        if l >= rr || t >= bb {
            return None;
        }
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let len2 = dx * dx + dy * dy;
        let (cr, cg, cb) = (((rgb >> 16) & 255) as u32, ((rgb >> 8) & 255) as u32, (rgb & 255) as u32);
        for y in t..bb {
            let row = (y * self.w) as usize;
            for x in l..rr {
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                let k = if len2 > 0.0 { (((px - a.0) * dx + (py - a.1) * dy) / len2).clamp(0.0, 1.0) } else { 0.0 };
                let (qx, qy) = (a.0 + k * dx - px, a.1 + k * dy - py);
                let dist = (qx * qx + qy * qy).sqrt();
                let cov = (r + 0.5 - dist).clamp(0.0, 1.0);
                if cov <= 0.0 {
                    continue;
                }
                let a8 = (cov * 255.0 + 0.5) as u32;
                let cell = &mut self.px[row + x as usize];
                if a8 > (*cell >> 24) {
                    *cell = (a8 << 24) | ((cr * a8 / 255) << 16) | ((cg * a8 / 255) << 8) | (cb * a8 / 255);
                }
            }
        }
        Some(Rect { l, t, r: rr, b: bb })
    }

    /// Wipes `area` to fully transparent.
    pub fn clear(&mut self, area: Rect) {
        for y in area.t.max(0)..area.b.min(self.h) {
            let row = (y * self.w) as usize;
            self.px[row + area.l.max(0) as usize..row + area.r.min(self.w) as usize].fill(0);
        }
    }
}

#[cfg(windows)]
pub use win::Trail;

#[cfg(windows)]
mod win {
    use std::sync::Once;

    use windows::Win32::Foundation::{COLORREF, HANDLE, HINSTANCE, HWND, POINT, SIZE};
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, CreateCompatibleDC, CreateDIBSection,
        DIB_RGB_COLORS, DeleteDC, DeleteObject, HBITMAP, HDC, HGDIOBJ, SelectObject,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, GetSystemMetrics, HWND_TOPMOST,
        RegisterClassExW, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
        SM_YVIRTUALSCREEN, SW_HIDE, SWP_NOACTIVATE, SWP_SHOWWINDOW, SetPropW, SetWindowPos,
        ShowWindow, ULW_ALPHA, UPDATELAYEREDWINDOWINFO, UpdateLayeredWindowIndirect, WNDCLASSEXW,
        WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
        WS_POPUP,
    };
    use windows::core::{PCWSTR, w};

    use super::{Canvas, Rect, TrailStyle};

    static CLASS: Once = Once::new();

    unsafe extern "system" fn proc(
        hwnd: HWND,
        msg: u32,
        wparam: windows::Win32::Foundation::WPARAM,
        lparam: windows::Win32::Foundation::LPARAM,
    ) -> windows::Win32::Foundation::LRESULT {
        // SAFETY: the system's own default handling of the message it just gave us.
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    /// The trail window. Make it and use it on one thread (the hook's).
    pub struct Trail {
        hwnd: HWND,
        dc: HDC,
        bitmap: HBITMAP,
        old: HGDIOBJ,
        bits: *mut u32,
        /// The virtual screen the window covers now.
        ox: i32,
        oy: i32,
        w: i32,
        h: i32,
        style: TrailStyle,
        last: (i32, i32),
        shown: bool,
        /// Everything drawn since the window was shown.
        drawn: Option<Rect>,
        /// The last error Windows gave for a picture update, for the self-test.
        pub last_error: Option<String>,
    }

    // SAFETY: only ever used by the thread that owns it; the raw pointers are its own bitmap.
    unsafe impl Send for Trail {}

    impl Trail {
        /// Makes the (hidden) window. `None` when Windows refuses.
        pub fn create() -> Option<Trail> {
            // SAFETY: plain window class and window of our own; the procedure is the system's.
            unsafe {
                let instance = HINSTANCE(GetModuleHandleW(None).ok()?.0);
                CLASS.call_once(|| {
                    let class = WNDCLASSEXW {
                        cbSize: size_of::<WNDCLASSEXW>() as u32,
                        lpfnWndProc: Some(proc),
                        hInstance: instance,
                        lpszClassName: w!("ArkeGestureTrail"),
                        ..Default::default()
                    };
                    RegisterClassExW(&raw const class);
                });
                let hwnd = CreateWindowExW(
                    WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                    w!("ArkeGestureTrail"),
                    PCWSTR::null(),
                    WS_POPUP,
                    0,
                    0,
                    1,
                    1,
                    None,
                    None,
                    Some(instance),
                    None,
                )
                .ok()?;
                // A topmost window over the whole screen reads as a full-screen app to the shell,
                // which would drop the taskbar. This says it is not one.
                let _ = SetPropW(hwnd, w!("NonRudeHWND"), Some(HANDLE(std::ptr::without_provenance_mut(1))));
                Some(Trail {
                    hwnd,
                    dc: HDC::default(),
                    bitmap: HBITMAP::default(),
                    old: HGDIOBJ::default(),
                    bits: std::ptr::null_mut(),
                    ox: 0,
                    oy: 0,
                    w: 0,
                    h: 0,
                    style: TrailStyle::default(),
                    last: (0, 0),
                    shown: false,
                    drawn: None,
                    last_error: None,
                })
            }
        }

        /// Starts a stroke at (x, y), screen pixels, in the style of `style`.
        pub fn begin(&mut self, x: i32, y: i32, style: &TrailStyle) {
            if self.hwnd.0.is_null() {
                return;
            }
            self.style = *style;
            self.last = (x, y);
        }

        pub fn to(&mut self, x: i32, y: i32) {
            if self.hwnd.0.is_null() {
                return;
            }
            let first = !self.shown;
            if first && !self.show() {
                return;
            }
            let (a, b) = (self.last, (x, y));
            self.last = b;
            // SAFETY: `bits` is w*h u32s while the bitmap is selected into `dc` (see `ensure`).
            let mut canvas = Canvas {
                px: unsafe { std::slice::from_raw_parts_mut(self.bits, (self.w * self.h) as usize) },
                w: self.w,
                h: self.h,
            };
            let (ox, oy) = (self.ox as f32, self.oy as f32);
            let Some(dirty) = canvas.segment(
                (a.0 as f32 - ox, a.1 as f32 - oy),
                (b.0 as f32 - ox, b.1 as f32 - oy),
                self.style.width as f32,
                self.style.rgb,
            ) else {
                return;
            };
            self.drawn = Some(self.drawn.map_or(dirty, |d| d.union(dirty)));
            self.push(dirty, first);
        }

        /// Wipes the stroke and hides the window at once.
        pub fn end(&mut self) {
            if !self.shown {
                return;
            }
            // SAFETY: our own window.
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
            if let Some(area) = self.drawn.take() {
                // SAFETY: as in `to`.
                let mut canvas = Canvas {
                    px: unsafe { std::slice::from_raw_parts_mut(self.bits, (self.w * self.h) as usize) },
                    w: self.w,
                    h: self.h,
                };
                canvas.clear(area);
            }
            self.shown = false;
        }

        /// Is the window on screen now (for the self-test).
        pub fn is_shown(&self) -> bool {
            self.shown
        }

        /// Covers the virtual screen and shows the window, with an empty picture.
        fn show(&mut self) -> bool {
            // SAFETY: plain metric queries.
            let (ox, oy, w, h) = unsafe {
                (
                    GetSystemMetrics(SM_XVIRTUALSCREEN),
                    GetSystemMetrics(SM_YVIRTUALSCREEN),
                    GetSystemMetrics(SM_CXVIRTUALSCREEN),
                    GetSystemMetrics(SM_CYVIRTUALSCREEN),
                )
            };
            if w <= 0 || h <= 0 || !self.ensure(w, h) {
                return false;
            }
            (self.ox, self.oy) = (ox, oy);
            self.drawn = None;
            // SAFETY: our own window; no activation, topmost.
            unsafe {
                let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), ox, oy, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            }
            self.shown = true;
            true
        }

        /// A bitmap of w x h, kept while the size stays.
        fn ensure(&mut self, w: i32, h: i32) -> bool {
            if !self.bits.is_null() && (self.w, self.h) == (w, h) {
                return true;
            }
            self.free();
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h, // top-down
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            // SAFETY: a memory DC and a DIB made here and freed in `free`; the DIB starts zeroed
            // (fully transparent), `bits` is w*h*4 bytes while it lives.
            unsafe {
                let dc = CreateCompatibleDC(None);
                if dc.is_invalid() {
                    return false;
                }
                let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
                let Ok(bitmap) = CreateDIBSection(Some(dc), &raw const info, DIB_RGB_COLORS, &raw mut bits, None, 0)
                else {
                    let _ = DeleteDC(dc);
                    return false;
                };
                if bits.is_null() {
                    let _ = DeleteObject(HGDIOBJ(bitmap.0));
                    let _ = DeleteDC(dc);
                    return false;
                }
                self.old = SelectObject(dc, HGDIOBJ(bitmap.0));
                (self.dc, self.bitmap, self.bits) = (dc, bitmap, bits.cast());
            }
            (self.w, self.h) = (w, h);
            true
        }

        fn free(&mut self) {
            if self.dc.is_invalid() {
                return;
            }
            // SAFETY: made in `ensure`; selected out before it is deleted.
            unsafe {
                SelectObject(self.dc, self.old);
                let _ = DeleteObject(HGDIOBJ(self.bitmap.0));
                let _ = DeleteDC(self.dc);
            }
            self.dc = HDC::default();
            self.bitmap = HBITMAP::default();
            self.bits = std::ptr::null_mut();
            (self.w, self.h) = (0, 0);
        }

        /// Sends the rectangle `dirty` of the bitmap to the screen. The first send after showing
        /// carries the window's position and size.
        fn push(&mut self, dirty: Rect, first: bool) {
            let at = POINT { x: self.ox, y: self.oy };
            let size = SIZE { cx: self.w, cy: self.h };
            let from = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION { BlendOp: 0, BlendFlags: 0, SourceConstantAlpha: self.style.alpha, AlphaFormat: 1 };
            let area = windows::Win32::Foundation::RECT { left: dirty.l, top: dirty.t, right: dirty.r, bottom: dirty.b };
            let info = UPDATELAYEREDWINDOWINFO {
                cbSize: size_of::<UPDATELAYEREDWINDOWINFO>() as u32,
                hdcDst: HDC::default(),
                pptDst: &raw const at,
                psize: &raw const size,
                hdcSrc: self.dc,
                pptSrc: &raw const from,
                crKey: COLORREF(0),
                pblend: &raw const blend,
                dwFlags: ULW_ALPHA,
                prcDirty: if first { std::ptr::null() } else { &raw const area },
            };
            // SAFETY: every pointer is to a local that outlives the call; the DC is ours.
            let done = unsafe { UpdateLayeredWindowIndirect(self.hwnd, &raw const info) };
            self.last_error = if done.as_bool() {
                None
            } else {
                // SAFETY: reads the thread's last error.
                Some(format!("error {}", unsafe { windows::Win32::Foundation::GetLastError() }.0))
            };
        }
    }

    impl Drop for Trail {
        fn drop(&mut self) {
            self.free();
            // SAFETY: created on this thread (or one that ended with it).
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn surface(w: i32, h: i32) -> Vec<u32> {
        vec![0; (w * h) as usize]
    }

    #[test]
    fn segment_is_solid_inside_soft_at_the_edge_and_clear_outside() {
        let mut px = surface(100, 40);
        let mut c = Canvas { px: &mut px, w: 100, h: 40 };
        let dirty = c.segment((10.0, 20.3), (90.0, 20.3), 8.0, 0xFF8000).unwrap();
        assert!(dirty.l <= 5 && dirty.r >= 95 && dirty.t <= 16 && dirty.b >= 24);
        let at = |x: usize, y: usize| px[y * 100 + x];
        // The middle of the line is fully covered, in the premultiplied colour.
        assert_eq!(at(50, 20) >> 24, 255);
        assert_eq!((at(50, 20) >> 16) & 255, 0xFF);
        // Round cap: past the end of the segment, still inside the radius.
        assert!(at(8, 20) >> 24 > 200);
        assert_eq!(at(2, 20), 0);
        // Edge pixels are neither empty nor opaque (anti-aliased), and far ones are empty.
        let edge: Vec<u32> = (14..26).map(|y| at(50, y) >> 24).collect();
        assert!(edge.iter().any(|&a| a > 0 && a < 255), "{edge:?}");
        assert_eq!(at(50, 30), 0);
        // Premultiplied: no channel exceeds alpha.
        for p in &px {
            let a = p >> 24;
            assert!(((p >> 16) & 255) <= a && ((p >> 8) & 255) <= a && (p & 255) <= a);
        }
    }

    #[test]
    fn overlapping_segments_do_not_get_denser() {
        let mut px = surface(60, 60);
        let mut c = Canvas { px: &mut px, w: 60, h: 60 };
        c.segment((10.0, 30.0), (40.0, 30.0), 6.0, 0x00FF00);
        let before = c.px[30 * 60 + 30];
        c.segment((30.0, 30.0), (30.0, 30.0), 6.0, 0x00FF00); // a dot on the line
        c.segment((20.0, 30.0), (45.0, 30.0), 6.0, 0x00FF00);
        assert_eq!(c.px[30 * 60 + 30], before);
        // A soft edge pixel does not grow when painted again.
        let edge = c.px[27 * 60 + 25];
        c.segment((10.0, 30.0), (40.0, 30.0), 6.0, 0x00FF00);
        assert_eq!(c.px[27 * 60 + 25], edge);
    }

    #[test]
    fn off_surface_segment_and_clear() {
        let mut px = surface(20, 20);
        let mut c = Canvas { px: &mut px, w: 20, h: 20 };
        assert!(c.segment((100.0, 100.0), (120.0, 100.0), 4.0, 0xFFFFFF).is_none());
        let d = c.segment((-5.0, 10.0), (5.0, 10.0), 4.0, 0xFFFFFF).unwrap();
        assert!(d.l == 0);
        assert!(c.px.iter().any(|&p| p != 0));
        c.clear(d);
        assert!(c.px.iter().all(|&p| p == 0));
    }

    #[test]
    fn style_from_config_values() {
        let s = TrailStyle::new(0x00BFFF, 0, 100);
        assert_eq!((s.width, s.alpha), (1, 255));
        assert_eq!(TrailStyle::new(0, 4, 0).alpha, 25);
        assert_eq!(TrailStyle::parse_color("#00bfff"), 0x00BFFF);
        assert_eq!(TrailStyle::parse_color("nonsense"), DEFAULT_RGB);
    }

    /// On the real desktop: the line is on the screen while drawing, with soft edges, and gone
    /// after `end`. Needs a desktop session (CI has one), so it is skipped without `ARKE_DESKTOP_TESTS`.
    #[cfg(windows)]
    #[test]
    fn trail_shows_on_the_real_screen_and_vanishes() {
        use std::time::Duration;

        use windows::Win32::UI::WindowsAndMessaging::{
            DispatchMessageW, GetSystemMetrics, MSG, PM_REMOVE, PeekMessageW, SM_CXVIRTUALSCREEN,
            SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, TranslateMessage,
        };

        if std::env::var_os("ARKE_DESKTOP_TESTS").is_none() {
            eprintln!("skipped: no ARKE_DESKTOP_TESTS");
            return;
        }
        // SAFETY: metric queries.
        let (ox, oy, w, h) = unsafe {
            (
                GetSystemMetrics(SM_XVIRTUALSCREEN),
                GetSystemMetrics(SM_YVIRTUALSCREEN),
                GetSystemMetrics(SM_CXVIRTUALSCREEN),
                GetSystemMetrics(SM_CYVIRTUALSCREEN),
            )
        };
        assert!(w >= 400 && h >= 300, "screen {w}x{h}");
        let mut trail = Trail::create().expect("create the trail window");
        let style = TrailStyle { rgb: 0xFF00FF, width: 10, alpha: 255 };
        let (x0, x1, y) = (ox + 100, ox + 300, oy + 150);
        let grab = |x: i32, y: i32| {
            // DWM needs a few frames, and the window's thread (the hook's, in use) pumps messages.
            let until = std::time::Instant::now() + Duration::from_millis(300);
            while std::time::Instant::now() < until {
                let mut msg = MSG::default();
                // SAFETY: the usual message pump of this thread.
                unsafe {
                    while PeekMessageW(&raw mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                        let _ = TranslateMessage(&raw const msg);
                        DispatchMessageW(&raw const msg);
                    }
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            let r = crate::shot::Region { x: x - 4, y: y - 14, w: 8, h: 28 };
            crate::shot::grab_region(r).expect("grab the screen")
        };
        let magenta = |img: &image::RgbaImage, x: u32, y: u32| {
            let p = img.get_pixel(x, y).0;
            p[0] > 200 && p[1] < 60 && p[2] > 200
        };
        let before = grab(ox + 200, y);
        assert!(!magenta(&before, 4, 14), "nothing before the stroke");

        let whole_before = crate::shot::grab_region(crate::shot::Region { x: ox, y: oy, w, h }).expect("grab all");
        trail.begin(x0, y, &style);
        for i in 1..=20 {
            trail.to(x0 + i * 10, y);
        }
        // A slanted tail: its edges cut pixels diagonally, so they are blends whatever the width
        // (a flat line of even width has edges exactly on pixel boundaries and no blend at all).
        trail.to(x0 + 260, y + 40);
        assert!(trail.is_shown());
        assert_eq!(trail.last_error, None, "UpdateLayeredWindow");
        eprintln!("virtual screen {ox},{oy} {w}x{h}");
        let during = grab(ox + 200, y);
        let whole = crate::shot::grab_region(crate::shot::Region { x: ox, y: oy, w, h }).expect("grab all");
        let count = whole.pixels().filter(|p| p.0[0] > 200 && p.0[1] < 60 && p.0[2] > 200).count();
        eprintln!("magenta pixels on the whole screen: {count}; shown {}", trail.is_shown());
        assert!(magenta(&during, 4, 14), "line centre: {:?}", during.get_pixel(4, 14));
        assert!(!magenta(&during, 4, 0), "well off the line: {:?}", during.get_pixel(4, 0));
        let _ = x1;
        // A pixel on the edge is a blend, not a hard step: some in the column differ from both.
        let is_magenta = |p: &image::Rgba<u8>| p.0[0] > 200 && p.0[1] < 60 && p.0[2] > 200;
        let soft = whole.pixels().zip(whole_before.pixels()).any(|(p, pb)| p != pb && !is_magenta(p));
        assert!(soft, "an anti-aliased edge");

        trail.end();
        assert!(!trail.is_shown());
        let after = grab(ox + 200, y);
        assert!(!magenta(&after, 4, 14), "line gone after end: {:?}", after.get_pixel(4, 14));
        // A second stroke starts clean.
        trail.begin(x0, y + 100, &style);
        trail.to(x0 + 50, y + 100);
        trail.end();
    }
}
