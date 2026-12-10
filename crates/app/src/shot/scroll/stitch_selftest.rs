//! `--shot-selftest-stitch [report]`: stitches a synthetic page at screen size, checks it pixel
//! for pixel and times it. With `ARKE_STITCH_FRAMES=<folder>` it stitches that folder's PNG
//! frames (in name order) instead and writes `stitched.png` next to them.

use std::path::Path;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use image::{Rgba, RgbaImage};

use super::stitch::{Progress, Stitcher};

/// A made-up web page: a tall body of "text lines" and blank gaps, seen through a window with a
/// fixed header and footer.
pub(super) struct Page {
    body: RgbaImage,
    header: RgbaImage,
    footer: RgbaImage,
    frame_h: u32,
}

/// Lines of random blocks with blank space between them, like text.
fn text(w: u32, h: u32, seed: u64) -> RgbaImage {
    let mut state = seed | 1;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let mut img = RgbaImage::from_pixel(w, h, Rgba([255, 255, 255, 255]));
    let mut y = 0;
    while y < h {
        let line = 8 + (next() % 12) as u32;
        for row in y..(y + line).min(h) {
            for x in (w / 20..w - w / 20).step_by(6) {
                let v = next();
                if v % 3 == 0 {
                    for dx in 0..4.min(w - x) {
                        let c = (v >> 8) as u8;
                        img.put_pixel(x + dx, row, Rgba([c, c / 2, (v >> 16) as u8, 255]));
                    }
                }
            }
        }
        y += line + 4 + (next() % 20) as u32;
    }
    img
}

impl Page {
    /// Frames are `w`×`frame_h`; the scrolling body is `body_h` tall.
    pub(super) fn new(w: u32, frame_h: u32, body_h: u32, header: u32, footer: u32) -> Self {
        Self {
            body: text(w, body_h, 0x9E37_79B9),
            header: text(w, header.max(1), 12345).view_rows(0, header),
            footer: text(w, footer.max(1), 987_654).view_rows(0, footer),
            frame_h,
        }
    }

    fn window(&self) -> u32 {
        self.frame_h - self.header.height() - self.footer.height()
    }

    pub(super) fn last_offset(&self) -> usize {
        (self.body.height() - self.window()) as usize
    }

    fn assemble(&self, from: u32, rows: u32) -> RgbaImage {
        let w = self.body.width();
        let (hh, fh) = (self.header.height(), self.footer.height());
        let mut out = RgbaImage::new(w, hh + rows + fh);
        image::imageops::replace(&mut out, &self.header, 0, 0);
        image::imageops::replace(&mut out, &self.body.view_rows(from, rows), 0, hh as i64);
        image::imageops::replace(&mut out, &self.footer, 0, (hh + rows) as i64);
        out
    }

    /// What the screen shows when scrolled to `offset`.
    pub(super) fn frame(&self, offset: usize) -> RgbaImage {
        self.assemble(offset as u32, self.window())
    }

    /// The right picture after scrolling from the top to `offset`.
    pub(super) fn expected(&self, offset: usize) -> RgbaImage {
        self.assemble(0, offset as u32 + self.window())
    }

    /// Rows of the body alone.
    pub(super) fn view(&self, from: u32, rows: u32) -> RgbaImage {
        self.body.view_rows(from, rows)
    }
}

trait Rows {
    fn view_rows(&self, from: u32, rows: u32) -> RgbaImage;
}

impl Rows for RgbaImage {
    fn view_rows(&self, from: u32, rows: u32) -> RgbaImage {
        image::imageops::crop_imm(self, 0, from, self.width(), rows).to_image()
    }
}

pub(super) fn assert_same(got: &RgbaImage, want: &RgbaImage) -> Result<(), String> {
    if got.dimensions() != want.dimensions() {
        return Err(format!("size {:?}, want {:?}", got.dimensions(), want.dimensions()));
    }
    match got.enumerate_pixels().find(|(x, y, p)| want.get_pixel(*x, *y) != *p) {
        Some((x, y, _)) => Err(format!("first wrong pixel at {x},{y}")),
        None => Ok(()),
    }
}

pub(crate) fn run(report: Option<String>) -> ExitCode {
    let result = match std::env::var_os("ARKE_STITCH_FRAMES") {
        Some(dir) => folder(Path::new(&dir)),
        None => synthetic(),
    };
    let (ok, text) = match result {
        Ok(text) => (true, text),
        Err(text) => (false, format!("FAIL: {text}\n")),
    };
    print!("{text}");
    if let Some(path) = report {
        let _ = std::fs::write(path, &text);
    }
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn synthetic() -> Result<String, String> {
    let page = Page::new(1920, 1300, 12_000, 120, 60);
    let end = page.last_offset();
    let mut offsets: Vec<usize> = (0..end).step_by(530).collect();
    offsets.push(end);
    let mut s = Stitcher::new();
    let mut slowest = Duration::ZERO;
    for &at in &offsets {
        let frame = page.frame(at);
        let start = Instant::now();
        let p = s.push(frame);
        slowest = slowest.max(start.elapsed());
        if !matches!(p, Progress::Added { .. }) {
            return Err(format!("frame at {at}: {p:?}"));
        }
    }
    let p = s.push(page.frame(end));
    if p != Progress::Unchanged {
        return Err(format!("end of page: {p:?}"));
    }
    let out = s.finish();
    assert_same(&out, &page.expected(end))?;
    Ok(format!(
        "ok: {} frames 1920x1300 -> {}x{}, pixel exact, slowest push {} ms\n",
        offsets.len(),
        out.width(),
        out.height(),
        slowest.as_millis()
    ))
}

fn folder(dir: &Path) -> Result<String, String> {
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .filter_map(|e| Some(e.ok()?.path()))
        .filter(|p| {
            p.extension().is_some_and(|e| e.eq_ignore_ascii_case("png"))
                && p.file_name().is_some_and(|n| n != "stitched.png")
        })
        .collect();
    files.sort();
    let mut s = Stitcher::new();
    let mut text = String::new();
    for file in &files {
        let frame = image::open(file)
            .map_err(|e| format!("{}: {e}", file.display()))?
            .into_rgba8();
        let start = Instant::now();
        let p = s.push(frame);
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        text.push_str(&format!("{name}: {p:?} ({} ms)\n", start.elapsed().as_millis()));
    }
    let out = s.finish();
    if out.height() == 0 {
        return Err("no frames".into());
    }
    let to = dir.join("stitched.png");
    out.save(&to).map_err(|e| format!("{}: {e}", to.display()))?;
    text.push_str(&format!("ok: {}x{} -> {}\n", out.width(), out.height(), to.display()));
    Ok(text)
}
