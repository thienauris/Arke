//! Joins the frames of a scrolling capture into one tall picture.
//!
//! The approach follows ShareX's `ScrollingCaptureManager.CombineImages` (GPL-3.0, see
//! THIRD_PARTY_NOTICES.md): compare whole pixel rows, leave out the sides (scrollbars), detect
//! what stays put at the bottom, and find where the new frame overlaps the previous one. Here
//! rows are compared by hash, a fixed header is detected as well as a fixed footer, and every
//! possible shift is scored (so a few changed rows, like a blinking caret, do not break it).
//!
//!
//! A region may hold things that do not scroll with the page: a fixed sidebar, one scrolling on
//! its own, the taskbar. Only the columns that moved are joined (`columns.rs`); the ones left and
//! right of them are taken once, from the first frame (or cut off).
//!
//! Usage: [`Stitcher::push`] every frame (top to bottom, all the same width) and stop on
//! anything but [`Progress::Added`]; [`Stitcher::finish`] returns the picture.

use std::ops::Range;

use image::{Rgba, RgbaImage};

use super::columns::{self, Strips};

/// The tallest picture made unless asked otherwise: still under the 16384 px a GPU texture can
/// have.
pub(crate) const MAX_HEIGHT: u32 = 16_000;

/// What a frame did to the picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Progress {
    /// New content: the picture grew by `rows` to `height`.
    Added { rows: u32, height: u32 },
    /// The same as the previous frame: the page did not move (its end, or it has not repainted
    /// yet).
    Unchanged,
    /// No overlap with the previous frame was found (scrolled too far, scrolled up, or the
    /// content changed). The frame is ignored; a later one may still be pushed.
    NoOverlap,
    /// The picture reached its tallest allowed height; further frames are ignored.
    Full { height: u32 },
}

/// Fewest distinctive rows that must agree before a shift is believed.
const MIN_MATCH: u32 = 6;

pub(crate) struct Stitcher {
    max_height: u32,
    width: u32,
    /// The picture so far, `width * 4` bytes a row.
    canvas: Vec<u8>,
    /// The last frame taken into the picture; the picture ends with its bottom rows.
    prev: Option<RgbaImage>,
    last_shift: Option<usize>,
    /// The first frame: what stands beside the scrolling columns is taken from it.
    first: Option<RgbaImage>,
    /// For each pixel column: pairs of frames in which it scrolled, less those in which it did
    /// not. Empty until a pair told.
    columns: Vec<i32>,
    /// Rows at the bottom that no pair saw move: a fixed footer.
    footer: Option<usize>,
    cut_sides: bool,
}

impl Default for Stitcher {
    fn default() -> Self {
        Self::new()
    }
}

impl Stitcher {
    pub(crate) fn new() -> Self {
        Self::with_max_height(MAX_HEIGHT)
    }

    pub(crate) fn with_max_height(max_height: u32) -> Self {
        Self {
            max_height: max_height.max(1),
            width: 0,
            canvas: Vec::new(),
            prev: None,
            last_shift: None,
            first: None,
            columns: Vec::new(),
            footer: None,
            cut_sides: false,
        }
    }

    /// Leave out what is left and right of the scrolling columns, instead of keeping it once.
    pub(crate) fn cut_sides(mut self, cut: bool) -> Self {
        self.cut_sides = cut;
        self
    }

    /// The pixel columns that scroll: all of them until a pair of frames showed otherwise.
    pub(crate) fn scrolling_columns(&self) -> Range<usize> {
        let w = self.width as usize;
        let mut best = 0..0;
        let mut from = 0;
        for x in 0..=self.columns.len() {
            if self.columns.get(x).is_some_and(|v| *v > 0) {
                continue;
            }
            if x - from > best.len() {
                best = from..x;
            }
            from = x + 1;
        }
        if best.is_empty() { 0..w } else { best }
    }

    /// Height of the picture so far.
    pub(crate) fn height(&self) -> u32 {
        match self.width {
            0 => 0,
            w => (self.canvas.len() / (w as usize * 4)) as u32,
        }
    }

    /// Takes the next frame. CPU work (a few milliseconds): call it off the UI thread.
    pub(crate) fn push(&mut self, frame: RgbaImage) -> Progress {
        let (w, h) = frame.dimensions();
        let Some(prev) = &self.prev else {
            if w == 0 || h == 0 {
                return Progress::NoOverlap;
            }
            self.width = w;
            self.canvas = frame.as_raw().clone();
            self.first = Some(frame.clone());
            self.prev = Some(frame);
            return self.grown(0);
        };
        if self.height() >= self.max_height {
            return Progress::Full { height: self.height() };
        }
        if w != self.width || h == 0 {
            return Progress::NoOverlap;
        }
        let found = match align(prev, &frame, self.last_shift) {
            Align::Same => return Progress::Unchanged,
            Align::None => return Progress::NoOverlap,
            Align::Shift(found) => found,
        };
        let ph = prev.height() as usize;
        // Cut the seam some way above the bottom edge (ShareX does the same): a footer that
        // changes a little, or content still fading in there, is then taken from the new frame.
        let extra = (ph / 10).min(found.overlap / 2);
        let cut = found.bottom + extra;
        let stride = w as usize * 4;
        let before = self.height();
        self.canvas.truncate(self.canvas.len() - cut * stride);
        let start = ph - cut - found.shift;
        self.canvas.extend_from_slice(&frame.as_raw()[start * stride..]);
        self.last_shift = Some(found.shift);
        self.footer = Some(self.footer.map_or(found.bottom, |f| f.min(found.bottom)));
        if let Some(span) = found.columns {
            self.columns.resize(w as usize, 0);
            for (x, v) in self.columns.iter_mut().enumerate() {
                *v += if span.contains(&x) { 1 } else { -1 };
            }
        }
        self.prev = Some(frame);
        self.grown(before)
    }

    /// Applies the height limit and reports the growth from `before` rows.
    fn grown(&mut self, before: u32) -> Progress {
        if self.height() > self.max_height {
            self.canvas.truncate(self.max_height as usize * self.width as usize * 4);
            return Progress::Full { height: self.max_height };
        }
        let height = self.height();
        Progress::Added { rows: height.saturating_sub(before), height }
    }

    /// The finished picture (0×0 when no frame was pushed).
    pub(crate) fn finish(mut self) -> RgbaImage {
        let h = self.height();
        let span = self.scrolling_columns();
        let whole = span == (0..self.width as usize);
        if !whole && !self.cut_sides {
            self.still_sides(&span);
        }
        let out = RgbaImage::from_raw(self.width, h, self.canvas).unwrap_or_else(|| RgbaImage::new(0, 0));
        if whole || !self.cut_sides {
            return out;
        }
        image::imageops::crop_imm(&out, span.start as u32, 0, span.len() as u32, h).to_image()
    }

    /// Redraws the columns beside `span` so that what stands there appears once: the first
    /// frame's rows at the top, its footer rows at the bottom, plain background between.
    fn still_sides(&mut self, span: &Range<usize>) {
        let Some(first) = &self.first else { return };
        let (w, h) = (self.width as usize, self.height() as usize);
        let fh = first.height() as usize;
        if h <= fh {
            return;
        }
        // A "footer" taller than this is blank space that happened to look alike.
        let footer = self.footer.filter(|f| *f <= fh / 4).unwrap_or(0);
        let top = fh - footer;
        for side in [0..span.start, span.end..w] {
            if side.is_empty() {
                continue;
            }
            let background = commonest(first, &side, top);
            for y in 0..h {
                let from = if y < top {
                    Some(y)
                } else if y >= h - footer {
                    Some(y + fh - h)
                } else {
                    None
                };
                let to = &mut self.canvas[(y * w + side.start) * 4..(y * w + side.end) * 4];
                match from {
                    Some(f) => to.copy_from_slice(&first.as_raw()[(f * w + side.start) * 4..(f * w + side.end) * 4]),
                    None => to.chunks_exact_mut(4).for_each(|p| p.copy_from_slice(&background.0)),
                }
            }
        }
    }
}

struct Found {
    /// How far the content moved up, in rows.
    shift: usize,
    /// Rows at the bottom that are the same in both frames.
    bottom: usize,
    /// Rows both frames show, between the fixed top and bottom.
    overlap: usize,
    /// The columns that moved, when they could be told apart.
    columns: Option<Range<usize>>,
}

/// The colour most of the columns `side` have in the first `rows` rows.
fn commonest(img: &RgbaImage, side: &Range<usize>, rows: usize) -> Rgba<u8> {
    let mut seen = std::collections::HashMap::<[u8; 4], u32>::new();
    for y in 0..rows {
        for x in side.clone() {
            *seen.entry(img.get_pixel(x as u32, y as u32).0).or_default() += 1;
        }
    }
    let best = seen.into_iter().max_by_key(|(colour, n)| (*n, *colour));
    Rgba(best.map_or([255; 4], |b| b.0))
}

enum Align {
    Same,
    None,
    Shift(Found),
}

/// One hash per pixel row, over the columns `x0..x1`.
fn row_hashes(img: &RgbaImage, x0: usize, x1: usize) -> Vec<u64> {
    let stride = img.width() as usize * 4;
    img.as_raw()
        .chunks_exact(stride)
        .map(|row| {
            let span = &row[x0 * 4..x1 * 4];
            let mut chunks = span.chunks_exact(8);
            let mut h = 0xcbf2_9ce4_8422_2325_u64;
            let mut mix = |v: u64| h = (h.rotate_left(5) ^ v).wrapping_mul(0x517c_c1b7_2722_0a95);
            for c in &mut chunks {
                mix(u64::from_le_bytes(c.try_into().expect("8 bytes")));
            }
            for &b in chunks.remainder() {
                mix(b as u64);
            }
            h
        })
        .collect()
}

/// Rows that differ from the row above. Only these say anything about where content went: blank
/// space and vertical borders look the same at every shift.
fn distinctive(rows: &[u64]) -> Vec<bool> {
    (0..rows.len()).map(|y| y == 0 || rows[y] != rows[y - 1]).collect()
}

/// Where `cur` continues `prev`.
fn align(prev: &RgbaImage, cur: &RgbaImage, hint: Option<usize>) -> Align {
    let w = cur.width() as usize;
    // The sides hold scrollbars and other things that move on their own.
    let side = (w / 20).max(50).min(w / 4);
    if prev.height() == cur.height() {
        let a = row_hashes(prev, side, w - side);
        let b = row_hashes(cur, side, w - side);
        let changed = a.iter().zip(&b).filter(|(a, b)| a != b).count();
        // A caret or a small spinner is not a scroll.
        if changed <= a.len() / 50 {
            return Align::Same;
        }
    }
    // Find what moved and by how much, then place the frame by those columns alone.
    let (a, b) = (Strips::new(prev), Strips::new(cur));
    for d in columns::shifts(&a, &b) {
        let Some(span) = columns::scrolling(prev, cur, &a, &b, d) else {
            continue;
        };
        if span.len() < (w / 10).min(64) {
            continue;
        }
        // The sides of a wide span still hold scrollbars and the like.
        let inset = (span.len() / 40).min(side);
        let (x0, x1) = (span.start + inset, span.end - inset);
        if let Some(mut found) = best_shift(&row_hashes(prev, x0, x1), &row_hashes(cur, x0, x1), hint) {
            // The rows may say another distance than the one the columns were told apart
            // with: tell them apart again with that one.
            found.columns = match found.shift == d {
                true => Some(span),
                false => columns::scrolling(prev, cur, &a, &b, found.shift).or(Some(span)),
            };
            return Align::Shift(found);
        }
    }
    // The columns could not be told apart (very little on the page): the middle as a whole.
    match best_shift(&row_hashes(prev, side, w - side), &row_hashes(cur, side, w - side), hint) {
        Some(found) => Align::Shift(found),
        None => Align::None,
    }
}

fn best_shift(a: &[u64], b: &[u64], hint: Option<usize>) -> Option<Found> {
    let (ah, bh) = (a.len(), b.len());
    let shorter = ah.min(bh);
    let top = (0..shorter).take_while(|&i| a[i] == b[i]).count();
    let bottom = (0..shorter - top)
        .take_while(|&i| a[ah - 1 - i] == b[bh - 1 - i])
        .count();
    let (da, db) = (distinctive(a), distinctive(b));
    // (agreeing, disagreeing) distinctive rows when the content moved up by `shift`.
    let score = |shift: usize| {
        let end = (bh - bottom).min((ah - bottom).saturating_sub(shift));
        let (mut same, mut other) = (0u32, 0u32);
        for y in top..end {
            if db[y] || da[y + shift] {
                if a[y + shift] == b[y] {
                    same += 1;
                } else {
                    other += 1;
                }
            }
        }
        (same, other, end.saturating_sub(top))
    };
    let ratio = |same: u32, other: u32| same as f32 / (same + other).max(1) as f32;

    // (shift, agreeing rows, share of agreeing rows, overlap)
    let mut found: Vec<(usize, u32, f32, usize)> = Vec::new();
    for shift in 1..(ah - bottom).saturating_sub(top) {
        // The new frame must reach below the previous one.
        if bh + shift <= ah {
            continue;
        }
        let (same, other, overlap) = score(shift);
        let r = ratio(same, other);
        if same >= MIN_MATCH && r >= 0.6 {
            found.push((shift, same, r, overlap));
        }
    }
    let best_ratio = found.iter().map(|f| f.2).fold(0.0, f32::max);
    found.retain(|f| f.2 >= best_ratio - 0.02);
    let most = found.iter().map(|f| f.1).max()?;
    found.retain(|f| f.1 * 3 >= most);
    // Repeating content (a table of identical rows) fits at several shifts: take the one nearest
    // the previous step, or else the one that explains the most rows.
    let pick = match hint {
        Some(hint) => found.iter().min_by_key(|f| (f.0.abs_diff(hint), u32::MAX - f.1)),
        None => found.iter().max_by_key(|f| (f.1, usize::MAX - f.0)),
    }?;
    // Not moving at all explains the frame at least as well.
    let (same, other, _) = score(0);
    if ratio(same, other) >= pick.2 {
        return None;
    }
    Some(Found { shift: pick.0, bottom, overlap: pick.3, columns: None })
}

#[cfg(test)]
mod tests {
    use super::super::stitch_selftest::{assert_same, Page};
    use super::*;

    fn run(page: &Page, offsets: &[usize]) -> RgbaImage {
        let mut s = Stitcher::new();
        for (i, &at) in offsets.iter().enumerate() {
            let p = s.push(page.frame(at));
            assert!(matches!(p, Progress::Added { .. }), "frame {i} at {at}: {p:?}");
        }
        s.finish()
    }

    #[test]
    fn plain_page_with_different_steps() {
        let page = Page::new(500, 600, 3000, 0, 0);
        let out = run(&page, &[0, 300, 350, 700, 1100, 1101, 1500, 1900, 2300, 2400]);
        assert_same(&out, &page.expected(2400)).unwrap();
    }

    #[test]
    fn sticky_header_and_footer_appear_once() {
        let page = Page::new(500, 600, 3000, 70, 40);
        let end = page.last_offset();
        let out = run(&page, &[0, 120, 400, 640, 1000, 1330, 1700, 2000, 2300, end]);
        assert_same(&out, &page.expected(end)).unwrap();
    }

    #[test]
    fn short_last_step_then_end_of_page() {
        let page = Page::new(500, 600, 1500, 50, 0);
        let end = page.last_offset();
        let mut s = Stitcher::new();
        s.push(page.frame(0));
        s.push(page.frame(400));
        s.push(page.frame(800));
        let before = s.height();
        assert_eq!(
            s.push(page.frame(end)),
            Progress::Added { rows: (end - 800) as u32, height: before + (end - 800) as u32 }
        );
        assert_eq!(s.push(page.frame(end)), Progress::Unchanged);
        assert_same(&s.finish(), &page.expected(end)).unwrap();
    }

    #[test]
    fn shorter_last_frame() {
        let page = Page::new(500, 600, 2000, 0, 0);
        let mut s = Stitcher::new();
        s.push(page.frame(0));
        s.push(page.frame(300));
        let short = image::imageops::crop_imm(&page.frame(700), 0, 0, 500, 450).to_image();
        assert!(matches!(s.push(short), Progress::Added { rows: 250, .. }));
        assert_same(&s.finish(), &page.view(0, 1150)).unwrap();
    }

    #[test]
    fn moving_scrollbar_and_caret_are_ignored() {
        let page = Page::new(500, 600, 2000, 0, 0);
        let mut s = Stitcher::new();
        s.push(page.frame(0));
        let mut blink = page.frame(0);
        for y in 100..108 {
            for x in 200..202 {
                blink.put_pixel(x, y, image::Rgba([255, 0, 0, 255]));
            }
        }
        assert_eq!(s.push(blink), Progress::Unchanged);
        let mut bar = page.frame(350);
        for y in 200..300 {
            for x in 485..500 {
                bar.put_pixel(x, y, image::Rgba([90, 90, 90, 255]));
            }
        }
        assert!(matches!(s.push(bar), Progress::Added { rows: 350, .. }));
    }

    #[test]
    fn footer_with_a_changing_clock() {
        let page = Page::new(500, 600, 2000, 0, 60);
        let mut s = Stitcher::new();
        for (i, at) in [0usize, 300, 600, 900].into_iter().enumerate() {
            let mut f = page.frame(at);
            // Changes near the top of the footer, in the compared columns.
            for x in 220..260 {
                f.put_pixel(x, 545, image::Rgba([i as u8 * 50, 1, 2, 255]));
            }
            assert!(matches!(s.push(f), Progress::Added { .. }), "frame {i}");
        }
        let out = s.finish();
        let want = page.expected(900);
        assert_eq!(out.dimensions(), want.dimensions());
        // Everything above the footer is exact: no copy of it is left in the middle.
        let above = want.height() - 60;
        assert_same(
            &image::imageops::crop_imm(&out, 0, 0, 500, above).to_image(),
            &image::imageops::crop_imm(&want, 0, 0, 500, above).to_image(),
        )
        .unwrap();
    }

    #[test]
    fn static_sidebar() {
        let page = Page::new(600, 600, 2000, 0, 0);
        let side = Page::new(150, 600, 600, 0, 0).frame(0);
        let mut s = Stitcher::new();
        for at in [0usize, 250, 600] {
            let mut f = page.frame(at);
            image::imageops::replace(&mut f, &side, 0, 0);
            assert!(matches!(s.push(f), Progress::Added { .. }), "at {at}");
        }
        assert_eq!(s.height(), 1200);
    }

    use super::super::stitch_selftest::Desk;

    /// Scrolls a desk (taskbar, sidebars, page with a header and a footer) and checks that the
    /// page is whole and everything beside it appears once.
    fn desk(own_sidebar: bool, step: usize) {
        let desk = Desk::new(own_sidebar);
        let end = desk.page.last_offset();
        let mut s = Stitcher::new();
        let mut at = 0;
        loop {
            let p = s.push(desk.frame(at));
            assert!(matches!(p, Progress::Added { .. }), "step {step} at {at}: {p:?}");
            if at == end {
                break;
            }
            at = (at + step).min(end);
        }
        assert_eq!(s.push(desk.frame(end)), Progress::Unchanged);
        let columns = s.scrolling_columns();
        let out = s.finish();
        desk.check(&out, end, &columns).unwrap_or_else(|e| panic!("step {step}, columns {columns:?}: {e}"));
    }

    #[test]
    fn taskbar_and_fixed_sidebar_appear_once() {
        for step in [90, 200, 310] {
            desk(false, step);
        }
    }

    #[test]
    fn a_sidebar_scrolling_at_its_own_speed_appears_once() {
        for step in [90, 200, 310] {
            desk(true, step);
        }
    }

    #[test]
    fn the_sides_can_be_cut_off() {
        let desk = Desk::new(true);
        let mut s = Stitcher::new().cut_sides(true);
        for at in [0usize, 200, 400] {
            assert!(matches!(s.push(desk.frame(at)), Progress::Added { .. }), "at {at}");
        }
        let columns = s.scrolling_columns();
        let out = s.finish();
        assert_eq!(out.width() as usize, columns.len());
        assert!((columns.len() as u32).abs_diff(Desk::PAGE_W) <= 40, "{columns:?}");
        assert_eq!(out.height(), desk.page.expected(400).height());
    }

    #[test]
    fn jump_past_the_frame_is_no_overlap() {
        let page = Page::new(500, 600, 3000, 0, 0);
        let mut s = Stitcher::new();
        s.push(page.frame(0));
        assert_eq!(s.push(page.frame(1500)), Progress::NoOverlap);
        assert_eq!(s.height(), 600);
        // Scrolling up is not an overlap either.
        s.push(page.frame(300));
        assert_eq!(s.push(page.frame(100)), Progress::NoOverlap);
        assert_eq!(s.height(), 900);
    }

    #[test]
    fn stops_at_the_height_limit() {
        let page = Page::new(500, 600, 3000, 0, 0);
        let mut s = Stitcher::with_max_height(1000);
        s.push(page.frame(0));
        assert!(matches!(s.push(page.frame(300)), Progress::Added { .. }));
        assert_eq!(s.push(page.frame(600)), Progress::Full { height: 1000 });
        assert_eq!(s.push(page.frame(900)), Progress::Full { height: 1000 });
        assert_same(&s.finish(), &page.view(0, 1000)).unwrap();
    }

    #[test]
    fn nothing_pushed() {
        assert_eq!(Stitcher::new().finish().dimensions(), (0, 0));
    }
}
