//! Windows side of the apps provider (ported from Tinycast `native.go`; owner's own project):
//! `shell:AppsFolder` lists Win32 and Store (UWP) apps with their AppUserModelIDs, shell icons
//! come from `IShellItemImageFactory`. If the shell gives nothing, the Start Menu `.lnk` files
//! are walked instead.

use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{HWND, SIZE};
use windows::Win32::Graphics::Gdi::{
    BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits,
    GetObjectW, HGDIOBJ, ReleaseDC,
};
use windows::Win32::System::Com::{
    CoInitializeEx, CoTaskMemFree, COINIT_APARTMENTTHREADED, IBindCtx,
};
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::Shell::{
    BHID_EnumItems, IEnumShellItems, IShellItem, IShellItemImageFactory,
    SHCreateItemFromParsingName, SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING,
    SIIGBF_ICONONLY, ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{Interface, PCWSTR, w};

use super::AppEntry;
use super::IconImage;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// An id that is a file path (a `.lnk` from the fallback) rather than an AppUserModelID.
fn is_path(id: &str) -> bool {
    id.contains('\\') || id.contains('/')
}

/// What the shell parses for an app id.
fn parsing_name(id: &str) -> String {
    if is_path(id) { id.to_owned() } else { format!("shell:AppsFolder\\{id}") }
}

/// Icons are 32 DIPs: 32/40/48/64 px at 100/125/150/200 %, sizes `.ico` files have.
pub(super) fn icon_px() -> u32 {
    // SAFETY: no arguments, no pointers.
    let dpi = unsafe { GetDpiForSystem() };
    let dpi = if dpi == 0 { 96 } else { dpi };
    (32.0 * f64::from(dpi) / 96.0).round() as u32
}

fn init_com() {
    // SAFETY: plain COM init on this thread; a second call on the same thread just returns S_FALSE.
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
}

fn shell_item(parsing: &str) -> Option<IShellItem> {
    let w = wide(parsing);
    // SAFETY: `w` is NUL-terminated and outlives the call.
    unsafe { SHCreateItemFromParsingName(PCWSTR(w.as_ptr()), None::<&IBindCtx>).ok() }
}

fn display_name(item: &IShellItem, sigdn: windows::Win32::UI::Shell::SIGDN) -> String {
    // SAFETY: the returned string is CoTaskMem-allocated; read it, then free it.
    unsafe {
        match item.GetDisplayName(sigdn) {
            Ok(p) => {
                let s = p.to_string().unwrap_or_default();
                CoTaskMemFree(Some(p.0.cast_const().cast()));
                s
            }
            Err(_) => String::new(),
        }
    }
}

/// Apps of the machine. Blocking; call off the UI thread.
pub(super) fn scan() -> Vec<AppEntry> {
    init_com();
    let mut list = scan_apps_folder();
    if list.is_empty() {
        list = scan_start_menu();
    }
    list
}

fn scan_apps_folder() -> Vec<AppEntry> {
    let Some(folder) = shell_item("shell:AppsFolder") else { return Vec::new() };
    // SAFETY: COM calls on valid interface pointers.
    let enumerator: IEnumShellItems = match unsafe { folder.BindToHandler(None::<&IBindCtx>, &BHID_EnumItems) } {
        Ok(e) => e,
        Err(_) => return Vec::new(),
    };
    let mut out = Vec::new();
    loop {
        let mut items: [Option<IShellItem>; 1] = [None];
        let mut fetched = 0u32;
        // SAFETY: `items`/`fetched` live across the call.
        let r = unsafe { enumerator.Next(&mut items, Some(&mut fetched)) };
        if r.is_err() || fetched == 0 {
            break;
        }
        if let Some(item) = items[0].take() {
            let name = display_name(&item, SIGDN_NORMALDISPLAY);
            let id = display_name(&item, SIGDN_PARENTRELATIVEPARSING);
            if !name.is_empty() && !id.is_empty() {
                out.push(AppEntry { name, id });
            }
        }
    }
    out
}

/// Fallback: every `.lnk` under the user's and the common Start Menu "Programs" folders.
fn scan_start_menu() -> Vec<AppEntry> {
    let mut roots: Vec<PathBuf> = Vec::new();
    for var in ["APPDATA", "ProgramData"] {
        if let Some(base) = std::env::var_os(var) {
            roots.push(Path::new(&base).join(r"Microsoft\Windows\Start Menu\Programs"));
        }
    }
    let mut out = Vec::new();
    for root in roots {
        walk_lnk(&root, 0, &mut out);
    }
    out
}

fn walk_lnk(dir: &Path, depth: u32, out: &mut Vec<AppEntry>) {
    if depth > 6 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            walk_lnk(&p, depth + 1, out);
        } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk")) {
            if let (Some(stem), Some(full)) = (p.file_stem().and_then(|s| s.to_str()), p.to_str()) {
                out.push(AppEntry { name: stem.to_owned(), id: full.to_owned() });
            }
        }
    }
}

/// Opens an app like Explorer would (Win32 and Store apps alike).
pub(super) fn open(id: &str) {
    let target = wide(&parsing_name(id));
    // SAFETY: NUL-terminated strings that outlive the call.
    unsafe {
        ShellExecuteW(
            Some(HWND::default()),
            w!("open"),
            PCWSTR(target.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

/// The shell icon of an app, RGBA with straight alpha.
pub(super) fn load_icon(id: &str, px: u32) -> Option<IconImage> {
    init_com();
    let item = shell_item(&parsing_name(id))?;
    let factory: IShellItemImageFactory = item.cast().ok()?;
    let size = i32::try_from(px).ok()?;
    // SAFETY: GDI calls on the bitmap the shell just gave us; it is deleted before returning.
    unsafe {
        let hbm = factory.GetImage(SIZE { cx: size, cy: size }, SIIGBF_ICONONLY).ok()?;
        let gdi = HGDIOBJ(hbm.0);
        // The shell may return another size than asked: read the REAL size.
        let mut bm = BITMAP::default();
        let n = GetObjectW(
            gdi,
            i32::try_from(std::mem::size_of::<BITMAP>()).ok()?,
            Some((&raw mut bm).cast()),
        );
        let (w, h) = (bm.bmWidth, bm.bmHeight.abs());
        let result = if n == 0 || w <= 0 || h <= 0 {
            None
        } else {
            let mut bi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: u32::try_from(std::mem::size_of::<BITMAPINFOHEADER>()).ok()?,
                    biWidth: w,
                    biHeight: -h, // top-down
                    biPlanes: 1,
                    biBitCount: 32,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut px = vec![0u8; (w as usize) * (h as usize) * 4];
            let dc = GetDC(None);
            let lines = GetDIBits(dc, hbm, 0, h as u32, Some(px.as_mut_ptr().cast()), &raw mut bi, DIB_RGB_COLORS);
            ReleaseDC(None, dc);
            (lines != 0).then(|| bgra_to_rgba(&px, w as u32, h as u32))
        };
        let _ = DeleteObject(gdi);
        result
    }
}

/// BGRA → RGBA with straight alpha. Premultiplied colors never exceed alpha; any pixel that does
/// means the data is already straight (Tinycast measured an icon whose edge pixels all were), so
/// premultiplying those made jaggies.
pub(crate) fn bgra_to_rgba(bgra: &[u8], width: u32, height: u32) -> IconImage {
    let straight = bgra
        .chunks_exact(4)
        .any(|p| p[3] < 255 && (p[0] > p[3] || p[1] > p[3] || p[2] > p[3]));
    let mut rgba = Vec::with_capacity(bgra.len());
    for p in bgra.chunks_exact(4) {
        let (b, g, r, a) = (p[0], p[1], p[2], p[3]);
        if straight || a == 255 || a == 0 {
            rgba.extend_from_slice(&[r, g, b, a]);
        } else {
            let un = |c: u8| u8::try_from((u32::from(c) * 255 + u32::from(a) / 2) / u32::from(a)).unwrap_or(255);
            rgba.extend_from_slice(&[un(r), un(g), un(b), a]);
        }
    }
    IconImage { width, height, rgba }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn premultiplied_becomes_straight() {
        // half-transparent white, premultiplied: 128,128,128,128 → 255,255,255,128
        let img = bgra_to_rgba(&[128, 128, 128, 128], 1, 1);
        assert_eq!(img.rgba, [255, 255, 255, 128]);
    }

    #[test]
    fn straight_stays() {
        // color above alpha → already straight
        let img = bgra_to_rgba(&[200, 100, 50, 128, 1, 1, 1, 255], 2, 1);
        assert_eq!(img.rgba, [50, 100, 200, 128, 1, 1, 1, 255]);
    }

    #[test]
    fn id_kinds() {
        assert_eq!(parsing_name("Microsoft.Edge"), r"shell:AppsFolder\Microsoft.Edge");
        assert_eq!(parsing_name(r"C:\x\a.lnk"), r"C:\x\a.lnk");
    }
}
