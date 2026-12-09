// Ported from Atlas File Manager (https://github.com/neondeex/atlas-filemanager),
// crates/atlas-core/src/convert/pages.rs and crates/atlas-win-space/src/pdf.rs at af38de5.
// AGPL-3.0; copyright the Atlas authors.
// Changed for Arke: one file for both; the `windows` 0.62 API.

//! PDF pages with Windows' own renderer and OCR: no PDF engine is bundled. Page export is
//! staged on the destination volume and published as one folder.

#[cfg(not(windows))]
use super::Tool;
use super::{Command, Plan};
#[cfg(not(windows))]
use anyhow::Context;
use anyhow::{Result, bail, ensure};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// The catalog hides routes of a module that is not ported.
pub(crate) const READY: bool = true;

pub(super) fn execute(
    command: &Command,
    plan: &Plan,
    parent: &Path,
    cancel: &AtomicBool,
) -> Result<PathBuf> {
    let stage = tempfile::Builder::new()
        .prefix(".arke-pages-")
        .tempdir_in(parent)?;
    ensure!(!cancel.load(Ordering::Relaxed), "Cancelled");
    render(&command.source, stage.path(), command, plan, cancel)?;
    let count = std::fs::read_dir(stage.path())?.count();
    ensure!(
        count > 0 && count <= 10_000,
        "No pages rendered or page count exceeded"
    );
    ensure!(!cancel.load(Ordering::Relaxed), "Cancelled");
    for index in 0..10_000 {
        let mut name = command
            .source
            .file_stem()
            .unwrap_or_default()
            .to_os_string();
        name.push(format!(" - {}", command.target.label));
        if index > 0 {
            name.push(format!(" ({index})"));
        }
        let destination = parent.join(name);
        // Never replace anything already there (`std::fs::rename` would replace a file).
        if destination.symlink_metadata().is_ok() {
            continue;
        }
        match rename_noclobber(stage.path(), &destination) {
            Ok(()) => return Ok(destination),
            // Claimed between the check and the move.
            Err(_) if destination.symlink_metadata().is_ok() => {}
            Err(error) => return Err(error.into()),
        }
    }
    bail!("Too many folders with the same output name")
}

#[cfg(windows)]
fn rename_noclobber(source: &Path, target: &Path) -> std::io::Result<()> {
    use windows::Win32::Storage::FileSystem::{MOVE_FILE_FLAGS, MoveFileExW};
    use windows::core::HSTRING;
    let source = HSTRING::from(source.as_os_str());
    let target = HSTRING::from(target.as_os_str());
    // SAFETY: both strings are NUL-terminated and outlive the call; no flags, so an
    // existing destination is an error.
    unsafe { MoveFileExW(&source, &target, MOVE_FILE_FLAGS(0)) }.map_err(std::io::Error::other)
}

#[cfg(not(windows))]
fn rename_noclobber(source: &Path, target: &Path) -> std::io::Result<()> {
    std::fs::rename(source, target)
}

#[cfg(windows)]
fn render(
    pdf: &Path,
    directory: &Path,
    command: &Command,
    plan: &Plan,
    cancel: &AtomicBool,
) -> Result<()> {
    let pages = winrt::render_pages(pdf, directory, plan.settings.max_edge, cancel)?;
    if command.target.extension == "jpg" {
        for page in pages {
            ensure!(!cancel.load(Ordering::Relaxed), "Cancelled");
            let source = page.path;
            let target = source.with_extension("jpg");
            let pixels = image::open(&source)?.to_rgb8();
            let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(
                std::fs::File::create(target)?,
                plan.settings.quality.clamp(1, 100),
            );
            encoder.set_pixel_density(image::codecs::jpeg::PixelDensity::dpi(page.dpi));
            encoder.encode_image(&image::DynamicImage::ImageRgb8(pixels))?;
            std::fs::remove_file(source)?;
        }
    }
    Ok(())
}

#[cfg(not(windows))]
fn render(
    pdf: &Path,
    directory: &Path,
    command: &Command,
    plan: &Plan,
    cancel: &AtomicBool,
) -> Result<()> {
    let mut render = std::process::Command::new(
        plan.tools
            .get(Tool::Magick)
            .context("ImageMagick is unavailable")?,
    );
    render
        .args([
            "-limit", "memory", "256MiB", "-limit", "map", "512MiB", "-density", "300",
        ])
        .arg(pdf);
    if let Some(edge) = plan.settings.max_edge {
        render.args(["-resize", &format!("{edge}x{edge}>")]);
    }
    if command.target.extension == "jpg" {
        render.args(["-background", "white", "-alpha", "remove", "-alpha", "off"]);
    }
    render
        .args([
            "-scene",
            "1",
            "-quality",
            &plan.settings.quality.clamp(1, 100).to_string(),
        ])
        .arg(directory.join(format!("page-%04d.{}", command.target.extension)));
    super::process::run(render, cancel)
}

/// Whether Windows has an OCR language to read PDF pages with.
pub(crate) fn ocr_available() -> bool {
    #[cfg(windows)]
    {
        winrt::ocr_available()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// The text of a PDF, read from its rendered pages; pages are separated by form feeds.
pub(super) fn recognize(source: &Path, parent: &Path, cancel: &AtomicBool) -> Result<String> {
    #[cfg(windows)]
    {
        let stage = tempfile::Builder::new()
            .prefix(".arke-ocr-")
            .tempdir_in(parent)?;
        winrt::recognize_pages(source, stage.path(), cancel)
    }
    #[cfg(not(windows))]
    {
        let _ = (source, parent, cancel);
        bail!("Windows OCR is unavailable on this platform")
    }
}

#[cfg(windows)]
mod winrt {
    use anyhow::{Context, Result, ensure};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, Ordering};
    use windows::Data::Pdf::{PdfDocument, PdfPageRenderOptions};
    use windows::Graphics::Imaging::{BitmapAlphaMode, BitmapDecoder, BitmapPixelFormat};
    use windows::Media::Ocr::OcrEngine;
    use windows::Storage::StorageFile;
    use windows::Storage::Streams::{DataReader, InMemoryRandomAccessStream};
    use windows::core::HSTRING;

    pub(super) struct RenderedPage {
        pub(super) path: PathBuf,
        pub(super) dpi: u16,
    }

    pub(super) fn ocr_available() -> bool {
        OcrEngine::TryCreateFromUserProfileLanguages().is_ok()
    }

    /// Windows OCR is an optional OS capability; it never downloads a language pack.
    pub(super) fn recognize_pages(
        source: &Path,
        directory: &Path,
        cancel: &AtomicBool,
    ) -> Result<String> {
        let engine = OcrEngine::TryCreateFromUserProfileLanguages()
            .context("Windows OCR needs a recognition language installed in Windows Settings")?;
        let maximum = OcrEngine::MaxImageDimension()?;
        let pages = render_pages(source, directory, Some(maximum), cancel)?;
        let mut text = String::new();
        for (index, page) in pages.iter().enumerate() {
            ensure!(!cancel.load(Ordering::Relaxed), "Cancelled");
            let file =
                StorageFile::GetFileFromPathAsync(&HSTRING::from(page.path.as_os_str()))?.join()?;
            let decoder = BitmapDecoder::CreateAsync(&file.OpenReadAsync()?.join()?)?.join()?;
            let bitmap = decoder
                .GetSoftwareBitmapConvertedAsync(
                    BitmapPixelFormat::Bgra8,
                    BitmapAlphaMode::Premultiplied,
                )?
                .join()?;
            let result = engine.RecognizeAsync(&bitmap)?.join()?;
            bitmap.Close()?;
            if index > 0 {
                text.push('\u{c}');
            }
            for line in result.Lines()? {
                text.push_str(&line.Text()?.to_string_lossy());
                text.push('\n');
            }
            std::fs::remove_file(&page.path)?;
            ensure!(
                text.len() <= 64 * 1024 * 1024,
                "Recognized PDF text exceeds 64 MiB"
            );
        }
        ensure!(
            !text
                .trim_matches(|c: char| c.is_whitespace() || c == '\u{c}')
                .is_empty(),
            "Windows OCR did not recognize text in this PDF"
        );
        Ok(text)
    }

    /// Every page as a PNG at 300 dpi, in a folder the caller owns.
    pub(super) fn render_pages(
        source: &Path,
        directory: &Path,
        max_edge: Option<u32>,
        cancel: &AtomicBool,
    ) -> Result<Vec<RenderedPage>> {
        ensure!(!cancel.load(Ordering::Relaxed), "Cancelled");
        let path = std::path::absolute(source)?;
        let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(path.as_os_str()))?.join()?;
        let document = PdfDocument::LoadFromFileAsync(&file)?
            .join()
            .context("Could not read this PDF")?;
        let count = document.PageCount()?;
        ensure!(
            count > 0 && count <= 10_000,
            "PDF must contain 1–10000 pages"
        );
        let mut pages = Vec::new();
        for index in 0..count {
            ensure!(!cancel.load(Ordering::Relaxed), "Cancelled");
            let page = document.GetPage(index)?;
            // PdfPage is IClosable; close even on rendering/read/write errors.
            let result = (|| -> Result<RenderedPage> {
                let size = page.Size()?;
                let mut width = (f64::from(size.Width) * 300.0 / 96.0).ceil();
                let mut height = (f64::from(size.Height) * 300.0 / 96.0).ceil();
                if let Some(edge) = max_edge {
                    ensure!(edge > 0, "Page size must be greater than zero");
                    let scale = (f64::from(edge) / width.max(height)).min(1.0);
                    width = (width * scale).round().max(1.0);
                    height = (height * scale).round().max(1.0);
                }
                ensure!(
                    width.is_finite()
                        && height.is_finite()
                        && (1.0..=32768.0).contains(&width)
                        && (1.0..=32768.0).contains(&height)
                        && width * height <= 64_000_000.0,
                    "PDF page exceeds the rasterization limit; choose a smaller size"
                );
                let options = PdfPageRenderOptions::new()?;
                options.SetDestinationWidth(width as u32)?;
                options.SetDestinationHeight(height as u32)?;
                let stream = InMemoryRandomAccessStream::new()?;
                page.RenderWithOptionsToStreamAsync(&stream, &options)?
                    .join()?;
                ensure!(!cancel.load(Ordering::Relaxed), "Cancelled");
                let length = stream.Size()?;
                ensure!(
                    length > 0 && length <= 256 * 1024 * 1024,
                    "Rendered page is too large or empty"
                );
                let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
                let loaded = reader.LoadAsync(length as u32)?.join()?;
                ensure!(u64::from(loaded) == length, "Incomplete rendered page");
                let mut bytes = vec![0; length as usize];
                reader.ReadBytes(&mut bytes)?;
                let dpi = (width * 96.0 / f64::from(size.Width))
                    .round()
                    .clamp(1.0, 65535.0) as u16;
                png_density(&mut bytes, dpi)?;
                let path = directory.join(format!("page-{:04}.png", index + 1));
                std::fs::write(&path, bytes)?;
                Ok(RenderedPage { path, dpi })
            })();
            let closed = page.Close();
            pages.push(result?);
            closed?;
        }
        ensure!(!cancel.load(Ordering::Relaxed), "Cancelled");
        Ok(pages)
    }

    /// Set PNG physical resolution as well as raster dimensions, without re-encoding.
    fn png_density(bytes: &mut Vec<u8>, dpi: u16) -> Result<()> {
        ensure!(
            bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
            "Windows returned a non-PNG page"
        );
        let ppm = (f64::from(dpi) / 0.0254).round() as u32;
        let mut chunk = Vec::from(9_u32.to_be_bytes());
        chunk.extend_from_slice(b"pHYs");
        chunk.extend_from_slice(&ppm.to_be_bytes());
        chunk.extend_from_slice(&ppm.to_be_bytes());
        chunk.push(1);
        let mut crc = !0_u32;
        for byte in &chunk[4..] {
            crc ^= u32::from(*byte);
            for _ in 0..8 {
                crc = (crc >> 1) ^ (0xedb8_8320 & (0_u32.wrapping_sub(crc & 1)));
            }
        }
        chunk.extend_from_slice(&(!crc).to_be_bytes());
        let mut offset = 8_usize;
        while offset.checked_add(12).is_some_and(|end| end <= bytes.len()) {
            let length = u32::from_be_bytes(bytes[offset..offset + 4].try_into()?) as usize;
            let end = offset
                .checked_add(12)
                .and_then(|n| n.checked_add(length))
                .context("PNG chunk overflow")?;
            ensure!(end <= bytes.len(), "Truncated PNG page");
            match &bytes[offset + 4..offset + 8] {
                b"pHYs" => {
                    bytes.splice(offset..end, chunk);
                    return Ok(());
                }
                b"IDAT" => {
                    bytes.splice(offset..offset, chunk);
                    return Ok(());
                }
                _ => {}
            }
            offset = end;
        }
        anyhow::bail!("Rendered PNG has no image data")
    }
}
