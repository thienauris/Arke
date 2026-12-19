//! The VI/EN icon in the notification area: shown while Vietnamese typing is on, it says which
//! language the keys type and a click switches. A thread of its own with a hidden window; it
//! follows the service by looking at it four times a second, so nothing waits on it.

/// The icon's pixels (BGRA, top-down, premultiplied): white letters, given as their coverage
/// per pixel, on a rounded square in the language's colour.
pub(crate) fn icon_pixels(size: usize, letters: &[u8], vietnamese: bool) -> Vec<u8> {
    // Vietnamese: the flag's red. English: slate.
    let [r, g, b]: [f32; 3] = if vietnamese { [218., 37., 29.] } else { [71., 85., 105.] };
    let radius = size as f32 * 0.22;
    let mut out = vec![0u8; size * size * 4];
    for y in 0..size {
        for x in 0..size {
            let ink = f32::from(letters.get(y * size + x).copied().unwrap_or(0)) / 255.;
            let a = corner_coverage(x, y, size, radius);
            let mix = |c: f32| ((c + (255. - c) * ink) * a) as u8;
            let at = (y * size + x) * 4;
            out[at] = mix(b);
            out[at + 1] = mix(g);
            out[at + 2] = mix(r);
            out[at + 3] = (a * 255.) as u8;
        }
    }
    out
}

/// How much of a pixel lies inside the rounded square (1 inside, 0 outside, between on the
/// corners' edge).
fn corner_coverage(x: usize, y: usize, size: usize, radius: f32) -> f32 {
    let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
    let far = size as f32 - radius;
    let cx = px.clamp(radius, far);
    let cy = py.clamp(radius, far);
    let d = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt();
    (radius - d + 0.5).clamp(0., 1.)
}

#[cfg(windows)]
mod imp {
    use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};

    use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CLIP_DEFAULT_PRECIS,
        CreateBitmap, CreateCompatibleDC, CreateDIBSection, CreateFontW, DEFAULT_CHARSET,
        DIB_RGB_COLORS, DT_CENTER, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject,
        DrawTextW, FW_BOLD, GdiFlush, HGDIOBJ, OUT_DEFAULT_PRECIS, SelectObject, SetBkMode,
        SetTextColor, TRANSPARENT,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Shell::{
        NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
        Shell_NotifyIconW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateIconIndirect, CreateWindowExW, DefWindowProcW, DestroyIcon, DispatchMessageW,
        GetMessageW, GetSystemMetrics, HICON, ICONINFO, MSG, RegisterClassW,
        RegisterWindowMessageW, SM_CXSMICON, SetTimer, WM_APP, WM_LBUTTONUP, WM_TIMER, WNDCLASSW,
        WS_EX_TOOLWINDOW, WS_POPUP,
    };
    use windows::core::w;

    use super::icon_pixels;
    use crate::ime::ImeService;

    const WM_TRAY: u32 = WM_APP + 7;
    const ICON_ID: u32 = 0x494D;

    static STARTED: AtomicBool = AtomicBool::new(false);
    /// The hidden window, for removing the icon from another thread at quit.
    static WINDOW: AtomicIsize = AtomicIsize::new(0);
    /// The shell's "TaskbarCreated" message: Explorer restarted and lost every icon.
    static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);
    static LOST: AtomicBool = AtomicBool::new(false);
    static QUIT: AtomicBool = AtomicBool::new(false);

    pub(crate) fn start() {
        if STARTED.swap(true, Ordering::Relaxed) {
            return;
        }
        std::thread::Builder::new().name("ime-indicator".into()).spawn(run).ok();
    }

    pub(crate) fn remove() {
        QUIT.store(true, Ordering::Relaxed);
        let raw = WINDOW.swap(0, Ordering::Relaxed);
        if raw != 0 {
            let data = icon_data(HWND(raw as *mut _));
            // SAFETY: data names the icon this module added; the shell ignores one it lacks.
            let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &raw const data) };
        }
    }

    fn icon_data(hwnd: HWND) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: ICON_ID,
            ..Default::default()
        }
    }

    fn run() {
        // SAFETY: the module handle of this exe; nothing is passed.
        let Ok(module) = (unsafe { GetModuleHandleW(None) }) else {
            return;
        };
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: module.into(),
            lpszClassName: w!("ArkeTypingIndicator"),
            ..Default::default()
        };
        // SAFETY: the class struct is fully initialized, its procedure a 'static fn; a hidden
        // popup of that class, never shown, owned by this thread.
        let created = unsafe {
            RegisterClassW(&raw const class);
            TASKBAR_CREATED
                .store(RegisterWindowMessageW(w!("TaskbarCreated")), Ordering::Relaxed);
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                w!("ArkeTypingIndicator"),
                w!("Arke Typing"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(module.into()),
                None,
            )
        };
        let Ok(hwnd) = created else {
            return;
        };
        WINDOW.store(hwnd.0 as isize, Ordering::Relaxed);
        // What the icon shows now: nothing, or the language.
        let mut shown: Option<bool> = None;
        // SAFETY: a thread timer; its WM_TIMER arrives in this thread's queue with no window.
        unsafe { SetTimer(None, 0, 250, None) };
        let mut msg = MSG::default();
        loop {
            // SAFETY: msg is a valid MSG for this thread's queue.
            let r = unsafe { GetMessageW(&raw mut msg, None, 0, 0) };
            if r.0 <= 0 || QUIT.load(Ordering::Relaxed) {
                break;
            }
            if msg.hwnd.0.is_null() && msg.message == WM_TIMER {
                if LOST.swap(false, Ordering::Relaxed) {
                    shown = None;
                }
                let service = ImeService::global();
                let wanted = service.is_running().then(|| service.is_vietnamese());
                if wanted != shown && show(hwnd, shown.is_some(), wanted) {
                    shown = wanted;
                }
                continue;
            }
            // SAFETY: a message GetMessageW just filled in.
            unsafe { DispatchMessageW(&raw const msg) };
        }
    }

    /// Adds, changes or removes the icon; false when the shell refused (tried again next tick).
    fn show(hwnd: HWND, has_icon: bool, wanted: Option<bool>) -> bool {
        let mut data = icon_data(hwnd);
        let Some(vietnamese) = wanted else {
            // SAFETY: data names the icon this module added.
            let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &raw const data) };
            return true;
        };
        let Some(icon) = make_icon(vietnamese) else {
            return false;
        };
        data.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
        data.uCallbackMessage = WM_TRAY;
        data.hIcon = icon;
        let tip = if vietnamese {
            "Arke Typing: Vietnamese (click for English)"
        } else {
            "Arke Typing: English (click for Vietnamese)"
        };
        for (slot, unit) in data.szTip.iter_mut().zip(tip.encode_utf16()) {
            *slot = unit;
        }
        // SAFETY: data's fields are valid for the calls; the shell copies the icon, so ours is
        // destroyed once they return.
        unsafe {
            let mut ok = has_icon && Shell_NotifyIconW(NIM_MODIFY, &raw const data).as_bool();
            if !ok {
                ok = Shell_NotifyIconW(NIM_ADD, &raw const data).as_bool();
            }
            let _ = DestroyIcon(icon);
            ok
        }
    }

    /// "VI" or "EN" as an icon of the notification area's size.
    fn make_icon(vietnamese: bool) -> Option<HICON> {
        // SAFETY: no pointers; it only reads a system metric.
        let size = unsafe { GetSystemMetrics(SM_CXSMICON) }.clamp(16, 64);
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size,
                biHeight: -size, // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut units: Vec<u16> = (if vietnamese { "VI" } else { "EN" }).encode_utf16().collect();
        let count = (size * size) as usize;
        // SAFETY: a memory DC, DIB, font and mask made here, used here and freed here, each
        // selected out before it is deleted. `bits` points to size*size*4 bytes while the
        // bitmap lives; the icon keeps its own copies of both bitmaps.
        unsafe {
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                return None;
            }
            let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
            let Ok(bitmap) =
                CreateDIBSection(Some(dc), &raw const info, DIB_RGB_COLORS, &raw mut bits, None, 0)
            else {
                let _ = DeleteDC(dc);
                return None;
            };
            let old_bitmap = SelectObject(dc, HGDIOBJ(bitmap.0));
            let font = CreateFontW(
                -(size * 5 / 8),
                0,
                0,
                0,
                FW_BOLD.0.cast_signed(),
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
            // White on the DIB's black: a channel is the letters' coverage.
            SetTextColor(dc, COLORREF(0x00FF_FFFF));
            let mut area = RECT { left: 0, top: 0, right: size, bottom: size };
            DrawTextW(
                dc,
                &mut units,
                &raw mut area,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
            let _ = GdiFlush();
            let pixels = std::slice::from_raw_parts_mut(bits.cast::<u8>(), count * 4);
            let letters: Vec<u8> = pixels.chunks_exact(4).map(|p| p[1]).collect();
            pixels.copy_from_slice(&icon_pixels(size as usize, &letters, vietnamese));
            SelectObject(dc, old_font);
            SelectObject(dc, old_bitmap);
            // The mask is not used beside a 32-bit colour bitmap with alpha, but it must exist.
            let mask_bits = vec![0u8; (((size + 15) / 16) * 2 * size) as usize];
            let mask = CreateBitmap(size, size, 1, 1, Some(mask_bits.as_ptr().cast()));
            let icon_info = ICONINFO {
                fIcon: true.into(),
                xHotspot: 0,
                yHotspot: 0,
                hbmMask: mask,
                hbmColor: bitmap,
            };
            let icon = CreateIconIndirect(&raw const icon_info).ok();
            let _ = DeleteObject(HGDIOBJ(font.0));
            let _ = DeleteObject(HGDIOBJ(mask.0));
            let _ = DeleteObject(HGDIOBJ(bitmap.0));
            let _ = DeleteDC(dc);
            icon
        }
    }

    unsafe extern "system" fn window_proc(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if message == WM_TRAY {
            if (lparam.0 as u32) & 0xFFFF == WM_LBUTTONUP {
                let service = ImeService::global();
                if service.is_running() {
                    service.toggle();
                }
            }
            return LRESULT(0);
        }
        let taskbar_created = TASKBAR_CREATED.load(Ordering::Relaxed);
        if taskbar_created != 0 && message == taskbar_created {
            LOST.store(true, Ordering::Relaxed);
            return LRESULT(0);
        }
        // SAFETY: the arguments are the ones this procedure was called with.
        unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
    }
}

#[cfg(windows)]
pub(crate) use imp::{remove, start};

#[cfg(not(windows))]
pub(crate) fn start() {}

#[cfg(not(windows))]
pub(crate) fn remove() {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_icon_is_a_rounded_square_with_white_letters() {
        let size = 24;
        let mut letters = vec![0u8; size * size];
        letters[12 * size + 12] = 255;
        let vi = icon_pixels(size, &letters, true);
        let px = |buf: &[u8], x: usize, y: usize| {
            let at = (y * size + x) * 4;
            [buf[at], buf[at + 1], buf[at + 2], buf[at + 3]]
        };
        // The corner is clear, the middle of an edge is not.
        assert_eq!(px(&vi, 0, 0)[3], 0);
        assert_eq!(px(&vi, 12, 0)[3], 255);
        // Red for Vietnamese (BGRA), white where the letters are.
        assert_eq!(px(&vi, 5, 12), [29, 37, 218, 255]);
        assert_eq!(px(&vi, 12, 12), [255, 255, 255, 255]);
        let en = icon_pixels(size, &letters, false);
        assert_eq!(px(&en, 5, 12), [105, 85, 71, 255]);
        // A short coverage buffer draws no letters instead of panicking.
        assert_eq!(icon_pixels(size, &[], true).len(), size * size * 4);
    }
}
