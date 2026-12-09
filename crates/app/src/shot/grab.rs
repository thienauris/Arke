//! Win32 side of the capture: monitors, DPI, the foreground window, the pixels.
//! (`winapi.go`: `monitors`, `monitorAt`, `grab`, `activeWindowRect`.)

use super::{MonitorInfo, Region};

#[cfg(windows)]
pub(super) use imp::{active_window_region, grab, monitor_at_cursor, monitors};

#[cfg(not(windows))]
pub(super) fn monitors() -> Vec<MonitorInfo> {
    Vec::new()
}
#[cfg(not(windows))]
pub(super) fn monitor_at_cursor() -> Option<MonitorInfo> {
    None
}
#[cfg(not(windows))]
pub(super) fn active_window_region() -> Option<Region> {
    None
}
#[cfg(not(windows))]
pub(super) fn grab(_: Region) -> Option<image::RgbaImage> {
    None
}

#[cfg(windows)]
mod imp {
    use std::ffi::c_void;

    use super::{MonitorInfo, Region};

    use windows::Win32::Foundation::{LPARAM, POINT, RECT};
    use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
    use windows::Win32::Graphics::Gdi::{
        BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BitBlt, CAPTUREBLT, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
        DeleteDC, DeleteObject, EnumDisplayMonitors, GetDC, GetMonitorInfoW, HDC, HGDIOBJ, HMONITOR,
        MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint, ReleaseDC, SRCCOPY, SelectObject,
    };
    use windows::Win32::System::Threading::GetCurrentProcessId;
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    use windows::Win32::UI::WindowsAndMessaging::{
        GA_ROOT, GetAncestor, GetClassNameW, GetCursorPos, GetForegroundWindow, GetShellWindow, GetWindowRect,
        GetWindowThreadProcessId, IsIconic, IsWindowVisible,
    };
    use windows::core::BOOL;

    fn region(r: RECT) -> Region {
        Region::new(r.left, r.top, r.right - r.left, r.bottom - r.top)
    }

    fn info(hmon: HMONITOR) -> Option<MonitorInfo> {
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        // SAFETY: `mi` is a live out-parameter with its size set.
        if !unsafe { GetMonitorInfoW(hmon, &mut mi) }.as_bool() {
            return None;
        }
        let (mut dx, mut dy) = (96u32, 96u32);
        // SAFETY: out-parameters on the stack; a failure leaves 96.
        let _ = unsafe { GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) };
        Some(MonitorInfo {
            bounds: region(mi.rcMonitor),
            work: region(mi.rcWork),
            primary: mi.dwFlags & 1 != 0,
            dpi: if dx == 0 { 96 } else { dx },
        })
    }

    unsafe extern "system" fn collect(hmon: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
        // SAFETY: `data` is the `&mut Vec` passed by `monitors`, alive for the whole call.
        let out = unsafe { &mut *(data.0 as *mut Vec<MonitorInfo>) };
        if let Some(m) = info(hmon) {
            out.push(m);
        }
        BOOL(1)
    }

    pub(in crate::shot) fn monitors() -> Vec<MonitorInfo> {
        let mut out: Vec<MonitorInfo> = Vec::new();
        // SAFETY: the callback only touches `out`, which outlives the call.
        let _ = unsafe { EnumDisplayMonitors(None, None, Some(collect), LPARAM(&mut out as *mut _ as isize)) };
        out.sort_by_key(|m| (!m.primary, m.bounds.x, m.bounds.y));
        out
    }

    pub(in crate::shot) fn monitor_at_cursor() -> Option<MonitorInfo> {
        let mut p = POINT::default();
        // SAFETY: plain calls with a stack out-parameter.
        unsafe {
            GetCursorPos(&mut p).ok()?;
            info(MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST))
        }
    }

    /// `activeWindowRect`: the visible frame of the window in front, or `None`.
    pub(in crate::shot) fn active_window_region() -> Option<Region> {
        // SAFETY: plain Win32 queries on a handle just read, out-parameters on the stack.
        unsafe {
            let mut hwnd = GetForegroundWindow();
            if hwnd.0.is_null() {
                return None;
            }
            let root = GetAncestor(hwnd, GA_ROOT);
            if !root.0.is_null() {
                hwnd = root;
            }
            if hwnd == GetShellWindow() || IsIconic(hwnd).as_bool() || !IsWindowVisible(hwnd).as_bool() {
                return None;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == GetCurrentProcessId() {
                return None;
            }
            let mut cls = [0u16; 64];
            let n = GetClassNameW(hwnd, &mut cls).max(0) as usize;
            let name = String::from_utf16_lossy(&cls[..n.min(64)]);
            if matches!(name.as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd") {
                return None;
            }
            let mut r = RECT::default();
            // Without the invisible resize border; the plain rect when DWM does not know.
            let framed = DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                &mut r as *mut RECT as *mut c_void,
                std::mem::size_of::<RECT>() as u32,
            )
            .is_ok();
            if !framed {
                GetWindowRect(hwnd, &mut r).ok()?;
            }
            let reg = region(r);
            (!reg.is_empty()).then_some(reg)
        }
    }

    /// `grab`: BitBlt of the desktop into a top-down 32-bit DIB, then BGRA to opaque RGBA.
    pub(in crate::shot) fn grab(r: Region) -> Option<image::RgbaImage> {
        let (w, h) = (r.w.max(1), r.h.max(1));
        // SAFETY: every handle made here is released before returning; `bits` points into the
        // DIB section, valid until `DeleteObject`, and is read only before that.
        unsafe {
            let screen = GetDC(None);
            let mem = CreateCompatibleDC(Some(screen));
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut c_void = std::ptr::null_mut();
            let dib = CreateDIBSection(Some(screen), &bmi, DIB_RGB_COLORS, &mut bits, None, 0);
            let result = match dib {
                Ok(dib) if !bits.is_null() => {
                    let old = SelectObject(mem, HGDIOBJ(dib.0));
                    let blit = BitBlt(mem, 0, 0, w, h, Some(screen), r.x, r.y, SRCCOPY | CAPTUREBLT);
                    SelectObject(mem, old);
                    let out = blit.ok().map(|()| {
                        let src = std::slice::from_raw_parts(bits as *const u8, (w as usize) * (h as usize) * 4);
                        let mut pix = Vec::with_capacity(src.len());
                        for px in src.chunks_exact(4) {
                            pix.extend_from_slice(&[px[2], px[1], px[0], 255]);
                        }
                        image::RgbaImage::from_raw(w as u32, h as u32, pix)
                    });
                    let _ = DeleteObject(HGDIOBJ(dib.0));
                    out.flatten()
                }
                _ => None,
            };
            let _ = DeleteDC(mem);
            ReleaseDC(None, screen);
            result
        }
    }
}
