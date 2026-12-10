//! Which columns of a region really scroll. A region often holds more than the page: a sidebar
//! that stays put or scrolls on its own, the Windows taskbar at the screen's edge, a scrollbar.
//! Comparing whole rows then finds a shift (the page is the biggest part) but the picture gets one
//! more copy of everything else with every frame. So the frames are cut into narrow strips, and
//! only the widest run of strips whose content moved up by the same distance is the page.

use std::ops::Range;

use image::RgbaImage;

/// Width of a strip, in pixels.
const STRIP: usize = 8;
/// How many shifts [`shifts`] returns at most.
const CANDIDATES: usize = 4;

/// A frame as one hash per strip and row.
pub(super) struct Strips {
    n: usize,
    h: usize,
    /// `ids[s * h + y]`
    ids: Vec<u64>,
}

impl Strips {
    pub(super) fn new(img: &RgbaImage) -> Self {
        let (w, h) = (img.width() as usize, img.height() as usize);
        let n = w.div_ceil(STRIP);
        let mut ids = vec![0u64; n * h];
        for (y, row) in img.as_raw().chunks_exact(w * 4).enumerate() {
            for (s, cells) in row.chunks(STRIP * 4).enumerate() {
                ids[s * h + y] = cells.chunks(4).fold(0xcbf2_9ce4_8422_2325_u64, |a, p| {
                    let v = p.iter().fold(0u64, |v, &b| v << 8 | u64::from(b));
                    (a.rotate_left(5) ^ v).wrapping_mul(0x517c_c1b7_2722_0a95)
                });
            }
        }
        Self { n, h, ids }
    }

    fn strip(&self, s: usize) -> &[u64] {
        &self.ids[s * self.h..(s + 1) * self.h]
    }

    /// The commonest value of each strip: its background. A background row that "moved" says
    /// nothing, as it is everywhere.
    fn backgrounds(&self) -> Vec<u64> {
        (0..self.n)
            .map(|s| {
                let mut v = self.strip(s).to_vec();
                v.sort_unstable();
                v.chunk_by(|a, b| a == b)
                    .max_by_key(|run| run.len())
                    .map_or(0, |run| run[0])
            })
            .collect()
    }
}

/// The distances the content may have moved up between `a` and `b`, the likeliest first: those
/// by which the most strips moved as a whole.
///
/// Counting rows would not do: in a list of like rows every shift by a row's height fits all the
/// parts the rows share, and a short shift has more rows to fit. Only the right one also fits the
/// parts that differ, so it explains nearly every strip that changed.
pub(super) fn shifts(a: &Strips, b: &Strips) -> Vec<usize> {
    if a.n != b.n {
        return Vec::new();
    }
    let background = b.backgrounds();
    let strip_step = (a.n / 96).max(1);
    let row_step = (b.h / 400).max(1);
    // Rows at the bottom of each strip that are the same in both: a fixed footer, which the
    // content scrolls under.
    let still: Vec<usize> = (0..a.n)
        .map(|s| {
            let pairs = a.strip(s).iter().rev().zip(b.strip(s).iter().rev());
            pairs.take_while(|(x, y)| x == y).count()
        })
        .collect();
    let mut scored: Vec<(f32, usize)> = Vec::new();
    for d in 1..a.h {
        // The new frame must reach below the previous one.
        if b.h + d <= a.h {
            continue;
        }
        // Strips that changed, those the shift explains, and how well it explains them (a
        // shift one row off still explains most of a solid block, but never all of it).
        let (mut changed, mut explained, mut worth) = (0u32, 0u32, 0.0f32);
        for (s, &footer) in still.iter().enumerate().step_by(strip_step) {
            let (pa, pb) = (a.strip(s), b.strip(s));
            let (mut fit, mut miss) = (0u32, 0u32);
            for y in (0..b.h.min((a.h - footer).saturating_sub(d))).step_by(row_step) {
                let now = pb[y];
                let moved = pa[y + d];
                if (y < a.h && now == pa[y]) || (now == background[s] && moved == background[s]) {
                    continue;
                }
                if now == moved {
                    fit += 1;
                } else {
                    miss += 1;
                }
            }
            if fit + miss < 3 {
                continue;
            }
            changed += 1;
            if fit >= 3 && fit >= (fit + miss) * 3 / 4 {
                explained += 1;
                worth += (fit as f32 / (fit + miss) as f32).powi(3);
            }
        }
        if explained > 0 {
            scored.push((worth * worth / changed as f32, d));
        }
    }
    scored.sort_by(|x, y| y.0.total_cmp(&x.0).then(x.1.cmp(&y.1)));
    scored.into_iter().take(CANDIDATES).map(|s| s.1).collect()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    /// Its content moved up by the shift.
    Scrolls,
    /// Looks the same moved or not (blank space, a straight border): goes with either side.
    Blank,
    /// Stayed where it was: a fixed sidebar, the taskbar.
    Fixed,
    /// Changed some other way: a sidebar scrolling on its own, a scrollbar, a video.
    Other,
}

/// The pixel columns whose content moved up by `d` from `prev` to `cur`; `None` when none did.
pub(super) fn scrolling(prev: &RgbaImage, cur: &RgbaImage, a: &Strips, b: &Strips, d: usize) -> Option<Range<usize>> {
    if a.n != b.n || d >= a.h {
        return None;
    }
    let background = b.backgrounds();
    let both = a.h.min(b.h);
    // (moved, changed) rows of strip `s` among `rows`, the background aside.
    let count = |s: usize, rows: Range<usize>| {
        let (pa, pb) = (a.strip(s), b.strip(s));
        let (mut moved, mut changed) = (0u32, 0u32);
        for y in rows {
            let (now, from) = (pb[y], pa[y + d]);
            if now == pa[y] || (now == background[s] && from == background[s]) {
                continue;
            }
            changed += 1;
            moved += u32::from(now == from);
        }
        (moved, changed)
    };
    let mostly = |moved: u32, changed: u32| moved >= 3 && moved * 5 >= changed * 3;
    let reach = b.h.min(a.h - d);

    // The strips that clearly moved, to find the fixed header and footer with: those rows stand
    // still everywhere and must not make a strip look fixed.
    let sure: Vec<usize> = (0..a.n)
        .filter(|&s| {
            let still = (0..both)
                .take_while(|&i| a.strip(s)[a.h - 1 - i] == b.strip(s)[b.h - 1 - i])
                .count();
            let (moved, changed) = count(s, 0..reach.min((a.h - still).saturating_sub(d)));
            mostly(moved, changed)
        })
        .collect();
    if sure.is_empty() {
        return None;
    }
    let top = (0..both)
        .take_while(|&y| sure.iter().all(|&s| a.strip(s)[y] == b.strip(s)[y]))
        .count();
    let bottom = (0..both - top)
        .take_while(|&i| sure.iter().all(|&s| a.strip(s)[a.h - 1 - i] == b.strip(s)[b.h - 1 - i]))
        .count();
    let rows = top..(a.h - bottom).saturating_sub(d).min(b.h - bottom);
    if rows.is_empty() {
        return None;
    }
    let len = rows.len() as u32;

    let strips: Vec<(Kind, u32)> = (0..a.n)
        .map(|s| {
            let (moved, changed) = count(s, rows.clone());
            let unfit = rows.clone().filter(|&y| b.strip(s)[y] != a.strip(s)[y + d]).count() as u32;
            let kind = if changed >= (len / 50).max(4) {
                if mostly(moved, changed) { Kind::Scrolls } else { Kind::Other }
            } else if unfit >= (len * 3 / 100).max(4) {
                Kind::Fixed
            } else if mostly(moved, changed) {
                Kind::Scrolls
            } else {
                Kind::Blank
            };
            (kind, if kind == Kind::Scrolls { moved } else { 0 })
        })
        .collect();

    let span = widest(&strips)?;
    let w = cur.width() as usize;
    let px = span.start * STRIP..(span.end * STRIP).min(w);
    Some(refine(prev, cur, px, d, rows))
}

/// The run of strips that scroll together with the most moved rows. Something changing by itself
/// in the middle of the page (a video) does not split it.
fn widest(strips: &[(Kind, u32)]) -> Option<Range<usize>> {
    let fits = |k: Kind| matches!(k, Kind::Scrolls | Kind::Blank);
    let mut runs: Vec<(Range<usize>, u32)> = Vec::new();
    let mut s = 0;
    while s < strips.len() {
        if !fits(strips[s].0) {
            s += 1;
            continue;
        }
        let end = s + strips[s..].iter().take_while(|x| fits(x.0)).count();
        let weight = strips[s..end].iter().map(|x| x.1).sum();
        runs.push((s..end, weight));
        s = end;
    }
    let main = (0..runs.len()).max_by_key(|&i| runs[i].1).filter(|&i| runs[i].1 > 0)?;
    let (mut span, weight) = runs[main].clone();
    let joins = |gap: Range<usize>, other: u32, span: &Range<usize>| {
        other >= weight / 4 && gap.len() <= span.len() && strips[gap].iter().all(|x| x.0 == Kind::Other)
    };
    for (run, other) in &runs[main + 1..] {
        if !joins(span.end..run.start, *other, &span) {
            break;
        }
        span.end = run.end;
    }
    for (run, other) in runs[..main].iter().rev() {
        if !joins(run.end..span.start, *other, &span) {
            break;
        }
        span.start = run.start;
    }
    Some(span)
}

/// Moves the edges out pixel by pixel while the next column also moved: a strip that is half
/// page and half sidebar was left out as a whole.
fn refine(prev: &RgbaImage, cur: &RgbaImage, px: Range<usize>, d: usize, rows: Range<usize>) -> Range<usize> {
    let w = cur.width() as usize;
    let moved = |x: usize| {
        rows.clone()
            .all(|y| cur.get_pixel(x as u32, y as u32) == prev.get_pixel(x as u32, (y + d) as u32))
    };
    let (mut x0, mut x1) = (px.start, px.end);
    while x0 > 0 && px.start - x0 < STRIP && moved(x0 - 1) {
        x0 -= 1;
    }
    while x1 < w && x1 - px.end < STRIP && moved(x1) {
        x1 += 1;
    }
    x0..x1
}
