//! Dragging a card out to another program with Windows' own drag loop (`SHDoDragDrop`):
//! files as `CF_HDROP`, text as `CF_UNICODETEXT`. ported from Tinycast EdgeDrop (owner's own
//! project): `core.go` (`stageDrag`).
//!
//! Not `arke_platform`'s `drag_out`: that one cancels as soon as the pointer returns to the
//! window it started in, and here dropping back on the panel is how cards are merged.

use std::path::{Path, PathBuf};

use arke_platform::types::DragImage;

/// What is being dragged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum DragContent {
    Text(String),
    /// The user's own files.
    Files(Vec<PathBuf>),
    /// Pictures from Clip's store: copies are dragged, so no program can move the originals.
    Images(Vec<PathBuf>),
}

fn staging_dir() -> PathBuf {
    std::env::temp_dir().join("arke-clip-drag")
}

/// Removes the copies left from earlier drags.
pub(super) fn clean_staging() {
    let _ = std::fs::remove_dir_all(staging_dir());
}

/// Makes the content real files or text, ready to drag; `None` when nothing is left of it.
/// Reads and writes files: call it off the UI thread.
pub(super) fn stage(content: DragContent) -> Option<DragContent> {
    match content {
        DragContent::Text(text) => (!text.is_empty()).then_some(DragContent::Text(text)),
        DragContent::Files(paths) => {
            let there: Vec<PathBuf> = paths.into_iter().filter(|p| p.exists()).collect();
            (!there.is_empty()).then_some(DragContent::Files(there))
        }
        DragContent::Images(paths) => {
            let dir = staging_dir();
            std::fs::create_dir_all(&dir).ok()?;
            let copies: Vec<PathBuf> = paths.iter().filter_map(|p| copy_into(p, &dir)).collect();
            (!copies.is_empty()).then_some(DragContent::Files(copies))
        }
    }
}

fn copy_into(source: &Path, dir: &Path) -> Option<PathBuf> {
    let to = dir.join(source.file_name()?);
    if !to.is_file() {
        std::fs::copy(source, &to).ok()?;
    }
    Some(to)
}

/// The `CF_HDROP` block: a `DROPFILES` header, then each path in UTF-16 with its NUL, then one
/// more NUL.
fn hdrop_bytes(paths: &[PathBuf]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&20_u32.to_le_bytes()); // pFiles: where the names start
    out.extend_from_slice(&[0; 12]); // pt, fNC
    out.extend_from_slice(&1_u32.to_le_bytes()); // fWide
    for path in paths {
        for unit in path.to_string_lossy().encode_utf16().chain([0]) {
            out.extend_from_slice(&unit.to_le_bytes());
        }
    }
    out.extend_from_slice(&[0, 0]);
    out
}

fn text_bytes(text: &str) -> Vec<u8> {
    text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
}

/// Runs the drag until the button is let go; whether something took it. `content` must be
/// staged. UI thread, and *not* while GPUI holds the app borrowed: the loop dispatches
/// messages.
#[cfg(windows)]
pub(super) fn run(content: &DragContent, image: Option<&DragImage>) -> bool {
    use std::mem::ManuallyDrop;

    use windows::Win32::System::Com::{
        DVASPECT_CONTENT, FORMATETC, IDataObject, STGMEDIUM, STGMEDIUM_0, TYMED_HGLOBAL,
    };
    use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
    use windows::Win32::System::Ole::{
        CF_HDROP, CF_UNICODETEXT, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_NONE,
        IDropSource,
    };
    use windows::Win32::UI::Shell::{SHCreateDataObject, SHDoDragDrop};

    let (format, bytes, effects) = match content {
        DragContent::Text(text) => (CF_UNICODETEXT.0, text_bytes(text), DROPEFFECT_COPY),
        // Never a move: dropping must not take the user's file away.
        DragContent::Files(paths) | DragContent::Images(paths) => (
            CF_HDROP.0,
            hdrop_bytes(paths),
            DROPEFFECT(DROPEFFECT_COPY.0 | DROPEFFECT_LINK.0),
        ),
    };
    let dragged = (|| -> windows::core::Result<DROPEFFECT> {
        // SAFETY: an empty data object of the shell's own.
        let data: IDataObject =
            unsafe { SHCreateDataObject::<_, IDataObject>(None, None, None::<&IDataObject>) }?;
        // SAFETY: plain allocation.
        let memory = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes.len()) }?;
        // SAFETY: memory is the block just allocated.
        let to = unsafe { GlobalLock(memory) };
        if to.is_null() {
            return Err(windows::core::Error::from_thread());
        }
        // SAFETY: the block holds bytes.len() bytes.
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), to.cast::<u8>(), bytes.len()) };
        // Ignored: "error" is how it says the lock count reached zero.
        // SAFETY: locked above.
        let _ = unsafe { GlobalUnlock(memory) };
        let wanted = FORMATETC {
            cfFormat: format,
            ptd: std::ptr::null_mut(),
            dwAspect: DVASPECT_CONTENT.0,
            lindex: -1,
            tymed: TYMED_HGLOBAL.0.cast_unsigned(),
        };
        let medium = STGMEDIUM {
            tymed: TYMED_HGLOBAL.0.cast_unsigned(),
            u: STGMEDIUM_0 { hGlobal: memory },
            pUnkForRelease: ManuallyDrop::new(None),
        };
        // SAFETY: the data object owns the block once this succeeds (fRelease = true).
        unsafe { data.SetData(&raw const wanted, &raw const medium, true) }?;
        if let Some(image) = image {
            arke_platform::windows::dragimage::attach(&data, image);
        }
        let _modal = gpui_windows::begin_modal_drag();
        // SAFETY: on the UI thread, which GPUI has initialized for OLE. No drop source of our
        // own: the shell's shows the drag image and ends on release or Esc.
        unsafe { SHDoDragDrop(None, &data, None::<&IDropSource>, effects) }
    })();
    match dragged {
        Ok(effect) => effect != DROPEFFECT_NONE,
        Err(err) => {
            log::warn!("clip: drag failed: {err}");
            false
        }
    }
}

#[cfg(not(windows))]
pub(super) fn run(content: &DragContent, _: Option<&DragImage>) -> bool {
    let _ = (hdrop_bytes, text_bytes, content);
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hdrop_lists_every_path_and_ends_twice() {
        let bytes = hdrop_bytes(&[PathBuf::from("a"), PathBuf::from("bc")]);
        assert_eq!(bytes[0], 20);
        assert_eq!(bytes[16], 1, "wide characters");
        assert_eq!(&bytes[20..], &[b'a', 0, 0, 0, b'b', 0, b'c', 0, 0, 0, 0, 0]);
    }

    #[test]
    fn pictures_are_dragged_as_copies_and_missing_files_are_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join(format!("clip-stage-{}.png", std::process::id()));
        std::fs::write(&original, b"png").unwrap();
        let Some(DragContent::Files(staged)) = stage(DragContent::Images(vec![original.clone()]))
        else {
            panic!("a picture stages as a file");
        };
        assert_ne!(staged[0], original);
        assert_eq!(std::fs::read(&staged[0]).unwrap(), b"png");
        let _ = std::fs::remove_file(&staged[0]);
        assert_eq!(stage(DragContent::Files(vec![dir.path().join("gone")])), None);
        assert_eq!(stage(DragContent::Text(String::new())), None);
    }
}
