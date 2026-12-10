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

/// A screen as a user's region often is: the taskbar at its left edge, a sidebar of the site
/// that stays put (or scrolls at its own speed), a scrollbar-like gap, and the page.
#[cfg(test)]
pub(super) struct Desk {
    pub(super) page: Page,
    taskbar: RgbaImage,
    fixed: RgbaImage,
    /// A tall sidebar that moves a third as far as the page.
    own: Option<RgbaImage>,
}

#[cfg(test)]
impl Desk {
    const H: u32 = 600;
    const TASKBAR_W: u32 = 44;
    const SIDE_W: u32 = 150;
    pub(super) const PAGE_W: u32 = 600;
    /// Where the page starts: not a multiple of a strip's width.
    const PAGE_X: u32 = Self::TASKBAR_W + Self::SIDE_W + 3;

    pub(super) fn new(own_sidebar: bool) -> Self {
        let dark = |mut img: RgbaImage| {
            for p in img.pixels_mut() {
                if p.0 == [255, 255, 255, 255] {
                    *p = Rgba([30, 30, 30, 255]);
                }
            }
            img
        };
        let mut taskbar = RgbaImage::from_pixel(Self::TASKBAR_W, Self::H, Rgba([20, 20, 40, 255]));
        for i in 0..8u32 {
            let icon = text(32, 32, 77 + u64::from(i));
            image::imageops::replace(&mut taskbar, &icon, 6, i64::from(20 + i * 70));
        }
        Self {
            page: Page::new(Self::PAGE_W, Self::H, 2400, 70, 40),
            taskbar,
            fixed: dark(text(Self::SIDE_W, Self::H, 4242)),
            own: own_sidebar.then(|| dark(text(Self::SIDE_W, 2400, 5151))),
        }
    }

    fn width() -> u32 {
        Self::PAGE_X + Self::PAGE_W
    }

    pub(super) fn frame(&self, offset: usize) -> RgbaImage {
        let mut out = RgbaImage::from_pixel(Self::width(), Self::H, Rgba([30, 30, 30, 255]));
        image::imageops::replace(&mut out, &self.taskbar, 0, 0);
        let side = match &self.own {
            Some(own) => own.view_rows(offset as u32 / 3, Self::H),
            None => self.fixed.clone(),
        };
        image::imageops::replace(&mut out, &side, i64::from(Self::TASKBAR_W), 0);
        image::imageops::replace(&mut out, &self.page.frame(offset), i64::from(Self::PAGE_X), 0);
        out
    }

    /// The page is whole; left of it the first frame is there once, and below it nothing but one
    /// flat colour (the footer's rows at the very bottom aside).
    pub(super) fn check(&self, out: &RgbaImage, end: usize, columns: &std::ops::Range<usize>) -> Result<(), String> {
        let want = self.page.expected(end);
        if out.dimensions() != (Self::width(), want.height()) {
            return Err(format!("size {:?}, want {}x{}", out.dimensions(), Self::width(), want.height()));
        }
        let page = image::imageops::crop_imm(out, Self::PAGE_X, 0, Self::PAGE_W, want.height()).to_image();
        assert_same(&page, &want).map_err(|e| format!("the page: {e}"))?;
        let left = Self::TASKBAR_W + Self::SIDE_W;
        if columns.start < left as usize - 8 {
            return Err(format!("a sidebar was taken as scrolling: {columns:?}"));
        }
        let first = self.frame(0);
        // The footer is 40 rows; blank rows above it may count with it.
        let top = Self::H - 80;
        for y in 0..top {
            for x in 0..left {
                if out.get_pixel(x, y) != first.get_pixel(x, y) {
                    return Err(format!("the sides at the top differ from the first frame at {x},{y}"));
                }
            }
        }
        for x in 0..left.min(columns.start as u32) {
            let flat = out.get_pixel(x, Self::H);
            if let Some(y) = (Self::H..out.height() - 80).find(|&y| out.get_pixel(x, y) != flat) {
                return Err(format!("something repeats beside the page at {x},{y}"));
            }
        }
        Ok(())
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
