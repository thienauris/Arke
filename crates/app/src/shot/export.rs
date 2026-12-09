//! Exporting a capture: encode (PNG, JPEG, BMP), copy to the clipboard, save under a name from
//! the pattern, open in the default app. Port of FlameSharp's `images.go` encode/save and
//! `main.go` export/saveTo. All of it runs on a worker thread (`spawn`), never on the UI thread.

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use image::codecs::bmp::BmpEncoder;
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::PngEncoder;
use image::{ExtendedColorType, ImageEncoder, RgbaImage};

use super::filename::{DEFAULT_PATTERN, Stamp, proper_path, proper_path_with};

/// The settings export reads from `flameshot.ini`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ExportSettings {
    /// The folder for quick saves (`savePath`, or Pictures when unset or gone).
    pub(crate) save_path: PathBuf,
    /// `savePath` is set in the ini (needed for `save_after_copy`).
    pub(crate) save_path_set: bool,
    /// `saveAsFileExtension`: png, jpg, jpeg or bmp.
    pub(crate) ext: String,
    /// `filenamePattern`, strftime-like.
    pub(crate) pattern: String,
    /// `jpegQuality`, 0..=100.
    pub(crate) jpeg_quality: u8,
    /// `saveAfterCopy`: copying also saves.
    pub(crate) save_after_copy: bool,
    /// `copyPathAfterSave`: the saved file's path goes on the clipboard.
    pub(crate) copy_path_after_save: bool,
}

impl Default for ExportSettings {
    fn default() -> Self {
        Self::from_ini(|_| None)
    }
}

impl ExportSettings {
    /// Reads the settings through `get`, which returns a `[General]` value of `flameshot.ini`.
    pub(crate) fn from_ini(get: impl Fn(&str) -> Option<String>) -> Self {
        let flag = |k: &str| get(k).is_some_and(|v| v.trim().eq_ignore_ascii_case("true"));
        let configured = get("savePath").filter(|p| !p.is_empty()).map(PathBuf::from);
        let valid = configured.filter(|p| p.is_dir());
        let ext = match get("saveAsFileExtension")
            .unwrap_or_default()
            .trim_start_matches('.')
            .to_ascii_lowercase()
            .as_str()
        {
            e @ ("jpg" | "jpeg" | "png" | "bmp") => e.to_string(),
            _ => "png".to_string(),
        };
        Self {
            save_path_set: valid.is_some(),
            save_path: valid.unwrap_or_else(pictures_dir),
            ext,
            pattern: get("filenamePattern").unwrap_or_else(|| DEFAULT_PATTERN.to_string()),
            jpeg_quality: get("jpegQuality")
                .and_then(|v| v.trim().parse::<i32>().ok())
                .map_or(75, |q| q.clamp(0, 100) as u8),
            save_after_copy: flag("saveAfterCopy"),
            copy_path_after_save: flag("copyPathAfterSave"),
        }
    }
}

fn pictures_dir() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(|h| PathBuf::from(h).join("Pictures"))
        .unwrap_or_default()
}

/// Encodes `img` as `ext` (png, jpg/jpeg, bmp; anything else is PNG). JPEG has no alpha: the
/// pixels are written as RGB.
pub(crate) fn encode(img: &RgbaImage, ext: &str, quality: u8) -> Result<Vec<u8>, String> {
    let (w, h) = (img.width(), img.height());
    let mut buf = Cursor::new(Vec::new());
    let result = match ext.to_ascii_lowercase().as_str() {
        "jpg" | "jpeg" => {
            let rgb: Vec<u8> = img
                .as_raw()
                .chunks_exact(4)
                .flat_map(|p| [p[0], p[1], p[2]])
                .collect();
            JpegEncoder::new_with_quality(&mut buf, quality.clamp(1, 100))
                .write_image(&rgb, w, h, ExtendedColorType::Rgb8)
        }
        "bmp" => BmpEncoder::new(&mut buf).write_image(img.as_raw(), w, h, ExtendedColorType::Rgba8),
        _ => PngEncoder::new(&mut buf).write_image(img.as_raw(), w, h, ExtendedColorType::Rgba8),
    };
    result.map_err(|e| e.to_string())?;
    Ok(buf.into_inner())
}

/// Encodes and writes `img` to exactly `path` (its extension picks the format), making the
/// folder if needed.
pub(crate) fn save_image(img: &RgbaImage, path: &Path, quality: u8) -> Result<(), String> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("png");
    let data = encode(img, ext, quality)?;
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::write(path, data).map_err(|e| e.to_string())
}

/// Saves into a folder (named by the pattern) or as the file `path` names: Flameshot's
/// `saveTo`. Returns the file written.
pub(crate) fn save_to(img: &RgbaImage, path: &Path, s: &ExportSettings) -> Result<PathBuf, String> {
    save_to_at(img, path, s, Stamp::now())
}

fn save_to_at(img: &RgbaImage, path: &Path, s: &ExportSettings, t: Stamp) -> Result<PathBuf, String> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .filter(|_| !path.is_dir())
        .map_or_else(|| s.ext.clone(), str::to_string);
    let full = proper_path_with(path, &s.pattern, &ext, t, Path::exists);
    save_image(img, &full, s.jpeg_quality)?;
    Ok(full)
}

/// The path the save dialog starts from: the quick-save folder, a free name from the pattern.
pub(crate) fn dialog_default_path(s: &ExportSettings) -> PathBuf {
    proper_path(&s.save_path, &s.pattern, &s.ext)
}

/// What to do with the finished capture.
#[derive(Clone, Debug, Default)]
pub(crate) struct Request {
    /// Put the image on the clipboard.
    pub(crate) copy: bool,
    /// Save it.
    pub(crate) save: SaveTo,
}

/// Where a save goes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum SaveTo {
    /// No save.
    #[default]
    Nothing,
    /// The quick-save folder, named by the pattern.
    Folder,
    /// A folder or file the user chose (a path from the save dialog).
    Path(PathBuf),
}

/// What an export did, for the notification and for the overlay to react to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// On the clipboard.
    Copied,
    /// Written to this file.
    Saved(PathBuf),
    /// The clipboard refused.
    CopyFailed(String),
    /// The file could not be written.
    SaveFailed { path: PathBuf, error: String },
}

impl Outcome {
    /// The notification text (Flameshot's wording).
    pub(crate) fn message(&self) -> String {
        match self {
            Self::Copied => "Capture saved to clipboard.".into(),
            Self::Saved(p) => format!("Capture saved as {}", p.display()),
            Self::CopyFailed(_) => "Error while saving to clipboard".into(),
            Self::SaveFailed { path, error } => {
                format!("Error trying to save as {}: {error}", path.display())
            }
        }
    }

    /// The saved file, if this is a save that worked.
    pub(crate) fn saved_file(&self) -> Option<&Path> {
        match self {
            Self::Saved(p) => Some(p),
            _ => None,
        }
    }
}

/// Does the request, in order: save, then copy (Flameshot's `exportCapture`). Blocking; use
/// [`spawn`] from the UI.
pub(crate) fn run(img: &RgbaImage, req: &Request, s: &ExportSettings) -> Vec<Outcome> {
    let mut out = Vec::new();
    let saved = |out: &mut Vec<Outcome>, target: &Path| match save_to(img, target, s) {
        Ok(p) => {
            out.push(Outcome::Saved(p.clone()));
            if s.copy_path_after_save {
                let _ = super::clip::set_text(&p.to_string_lossy());
            }
        }
        Err(error) => out.push(Outcome::SaveFailed { path: target.to_path_buf(), error }),
    };
    match &req.save {
        SaveTo::Nothing => {}
        SaveTo::Folder => saved(&mut out, &s.save_path),
        SaveTo::Path(p) => saved(&mut out, p),
    }
    if req.copy {
        match encode(img, "png", 100).and_then(|png| super::clip::set_image(img, &png)) {
            Ok(()) => {
                out.push(Outcome::Copied);
                if s.save_after_copy && s.save_path_set && req.save == SaveTo::Nothing {
                    saved(&mut out, &s.save_path);
                }
            }
            Err(e) => out.push(Outcome::CopyFailed(e)),
        }
    }
    out
}

/// [`run`] on its own thread; `done` gets the outcomes there, so hand them to the UI through a
/// channel or `AsyncApp`, never touch a window from it.
pub(crate) fn spawn(
    img: Arc<RgbaImage>,
    req: Request,
    s: ExportSettings,
    done: impl FnOnce(Vec<Outcome>) + Send + 'static,
) {
    let spawned = std::thread::Builder::new().name("shot-export".into()).spawn(move || {
        done(run(&img, &req, &s));
    });
    if let Err(e) = spawned {
        log::warn!("shot: the export thread did not start: {e}");
    }
}

/// Writes the capture to a temporary file and opens it in the default app ("open with"), on a
/// worker thread. `done` gets the file, or the error.
pub(crate) fn spawn_open_in_app(
    img: Arc<RgbaImage>,
    s: ExportSettings,
    done: impl FnOnce(Result<PathBuf, String>) + Send + 'static,
) {
    let spawned = std::thread::Builder::new().name("shot-open".into()).spawn(move || {
        let dir = std::env::temp_dir().join("Shot");
        let _ = std::fs::create_dir_all(&dir);
        let result = save_to(&img, &dir, &ExportSettings { ext: "png".into(), ..s }).and_then(|p| {
            open_file(&p)?;
            Ok(p)
        });
        done(result);
    });
    if let Err(e) = spawned {
        log::warn!("shot: the open thread did not start: {e}");
    }
}

/// Opens a file in the app Windows associates with it.
pub(crate) fn open_file(path: &Path) -> Result<(), String> {
    std::process::Command::new("explorer.exe")
        .arg(path)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Shows the saved file selected in a folder window of Arke itself (a new one, or the open one
/// that shows its folder). UI thread.
pub(crate) fn reveal_in_arke(
    cx: &mut gpui::App,
    services: &crate::explorer::Services,
    file: &Path,
) -> bool {
    let (Some(dir), Some(name)) = (file.parent(), file.file_name()) else {
        return false;
    };
    crate::open_request::open_target(
        cx,
        services,
        arke_core::takeover::Target::Folder(dir.to_path_buf()),
        &[name.to_string_lossy().into_owned()],
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> RgbaImage {
        RgbaImage::from_fn(16, 8, |x, y| image::Rgba([(x * 15) as u8, (y * 30) as u8, 90, 255]))
    }

    #[test]
    fn png_round_trips() {
        let img = sample();
        let bytes = encode(&img, "png", 100).unwrap();
        let back = image::load_from_memory(&bytes).unwrap().to_rgba8();
        assert_eq!(back, img);
    }

    #[test]
    fn jpeg_and_bmp_have_the_right_size() {
        let img = sample();
        for ext in ["jpg", "JPEG", "bmp"] {
            let bytes = encode(&img, ext, 80).unwrap();
            let back = image::load_from_memory(&bytes).unwrap();
            assert_eq!((back.width(), back.height()), (16, 8), "{ext}");
        }
    }

    #[test]
    fn settings_follow_the_ini() {
        let s = ExportSettings::from_ini(|k| match k {
            "saveAsFileExtension" => Some(".JPG".into()),
            "jpegQuality" => Some("250".into()),
            "saveAfterCopy" => Some("true".into()),
            _ => None,
        });
        assert_eq!(s.ext, "jpg");
        assert_eq!(s.jpeg_quality, 100);
        assert!(s.save_after_copy && !s.save_path_set);
        assert_eq!(s.pattern, DEFAULT_PATTERN);
        assert_eq!(ExportSettings::default().ext, "png");
    }

    #[test]
    fn saving_twice_numbers_the_second_file() {
        let dir = tempfile::tempdir().unwrap();
        let s = ExportSettings { save_path: dir.path().to_path_buf(), ..ExportSettings::default() };
        let t = Stamp { year: 2026, month: 1, day: 2, hour: 3, minute: 4, second: 5, weekday: 5 };
        let a = save_to_at(&sample(), dir.path(), &s, t).unwrap();
        let b = save_to_at(&sample(), dir.path(), &s, t).unwrap();
        assert_eq!(a.file_name().unwrap(), "2026-01-02_03-04.png");
        assert_eq!(b.file_name().unwrap(), "2026-01-02_03-04_1.png");
        assert!(a.is_file() && b.is_file());
    }

    #[test]
    fn a_file_path_keeps_its_name_and_format() {
        let dir = tempfile::tempdir().unwrap();
        let s = ExportSettings::default();
        let want = dir.path().join("shot.jpg");
        let got = save_to(&sample(), &want, &s).unwrap();
        assert_eq!(got, want);
        let bytes = std::fs::read(&got).unwrap();
        assert_eq!(&bytes[..2], &[0xFF, 0xD8]);
    }
}
