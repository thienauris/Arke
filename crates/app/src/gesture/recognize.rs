//! Shape matching in the spirit of the $1 recognizer, but without rotating: a stroke left and a
//! stroke right stay different gestures.
//! ported from GestureSign Go (owner's own project): `recognize.go`

use super::model::Gesture;

/// Points a stroke is resampled to.
pub const SAMPLES: usize = 32;

/// Pixels of path below which a stroke is a click, not a gesture.
pub const MIN_LENGTH: f32 = 30.0;

/// The largest mean point distance (in the unit box) still counted as a match.
pub const MAX_DISTANCE: f32 = 0.18;

fn dist(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// Length of the polyline.
pub fn path_length(pts: &[[f32; 2]]) -> f32 {
    pts.windows(2).map(|w| dist(w[0], w[1])).sum()
}

fn round3(v: f32) -> f32 {
    (f64::from(v) * 1000.0).round() as f32 / 1000.0
}

/// Resamples a stroke to evenly spaced points, centers it on its centroid and scales it
/// uniformly into a unit box, so size and position stop mattering but proportions do.
/// `None` for a stroke too short to be a gesture.
pub fn normalize(pts: &[[f32; 2]]) -> Option<Vec<[f32; 2]>> {
    if pts.is_empty() {
        return None;
    }
    let total = path_length(pts);
    if total < MIN_LENGTH {
        return None;
    }
    let step = total / (SAMPLES - 1) as f32;
    let mut out = vec![pts[0]];
    let mut acc = 0.0f32;
    let mut prev = pts[0];
    let mut i = 1;
    while i < pts.len() && out.len() < SAMPLES {
        let d = dist(prev, pts[i]);
        if d > 0.0 && acc + d >= step {
            let t = (step - acc) / d;
            let q = [prev[0] + t * (pts[i][0] - prev[0]), prev[1] + t * (pts[i][1] - prev[1])];
            out.push(q);
            prev = q;
            acc = 0.0;
            continue;
        }
        acc += d;
        prev = pts[i];
        i += 1;
    }
    let last = pts[pts.len() - 1];
    while out.len() < SAMPLES {
        // rounding can leave the last one short
        out.push(last);
    }
    let (mut cx, mut cy) = (0.0f32, 0.0f32);
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (out[0][0], out[0][1], out[0][0], out[0][1]);
    for p in &out {
        cx += p[0];
        cy += p[1];
        min_x = min_x.min(p[0]);
        min_y = min_y.min(p[1]);
        max_x = max_x.max(p[0]);
        max_y = max_y.max(p[1]);
    }
    cx /= SAMPLES as f32;
    cy /= SAMPLES as f32;
    let size = (max_x - min_x).max(max_y - min_y);
    if size <= 0.0 {
        return None;
    }
    // rounded so the config file stays small
    Some(out.iter().map(|p| [round3((p[0] - cx) / size), round3((p[1] - cy) / size)]).collect())
}

/// Mean distance between two normalized shapes; `f32::MAX` when they can't be compared.
pub fn shape_distance(a: &[[f32; 2]], b: &[[f32; 2]]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return f32::MAX;
    }
    let d: f32 = a.iter().zip(b).map(|(p, q)| dist(*p, *q)).sum();
    d / a.len() as f32
}

/// The gesture closest to the stroke (its index) and a 0..1 match score, or `None` when
/// nothing is close enough.
pub fn recognize(gs: &[Gesture], stroke: &[[f32; 2]]) -> Option<(usize, f32)> {
    let s = normalize(stroke)?;
    let mut best: Option<usize> = None;
    let mut best_d = MAX_DISTANCE;
    for (i, g) in gs.iter().enumerate() {
        let d = shape_distance(&s, &g.points);
        if d < best_d {
            best = Some(i);
            best_d = d;
        }
    }
    best.map(|i| (i, 1.0 - best_d / MAX_DISTANCE * 0.5))
}

/// Draws a direction string ("DR") as a polyline of 100 px segments, for default templates.
pub fn dirs_path(dirs: &str) -> Vec<[f32; 2]> {
    let mut pts = vec![[0.0, 0.0]];
    for d in dirs.chars() {
        let mut p = pts[pts.len() - 1];
        match d {
            'U' => p[1] -= 100.0,
            'D' => p[1] += 100.0,
            'L' => p[0] -= 100.0,
            'R' => p[0] += 100.0,
            _ => {}
        }
        pts.push(p);
    }
    pts
}

/// A circle, clockwise on screen, starting at the top.
pub fn circle_path() -> Vec<[f32; 2]> {
    (0..=64)
        .map(|i| {
            let a = f64::from(i) / 64.0 * std::f64::consts::TAU - std::f64::consts::FRAC_PI_2;
            [(100.0 * a.cos()) as f32, (100.0 * a.sin()) as f32]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::model::{Config, DEFAULT_SHAPES};
    use super::*;

    /// Scales a template path, moves it, adds points along each segment and wobbles them, like a
    /// hand would.
    fn hand_drawn(pts: &[[f32; 2]], scale: f32, wobble: f32) -> Vec<[f32; 2]> {
        let mut out = Vec::new();
        let mut n = 0.0f32;
        for w in pts.windows(2) {
            let (a, b) = (w[0], w[1]);
            for k in 0..12 {
                let t = k as f32 / 12.0;
                n += 1.0;
                let wob = wobble * f64::from(n * 1.7).sin() as f32;
                out.push([
                    500.0 + (a[0] + (b[0] - a[0]) * t) * scale + wob,
                    300.0 + (a[1] + (b[1] - a[1]) * t) * scale - wob,
                ]);
            }
        }
        let last = pts[pts.len() - 1];
        out.push([500.0 + last[0] * scale, 300.0 + last[1] * scale]);
        out
    }

    #[test]
    fn recognizes_defaults_at_any_size() {
        let c = Config::default_config();
        for (id, _, dirs) in DEFAULT_SHAPES {
            for scale in [0.6f32, 1.5, 3.0] {
                let r = recognize(&c.gestures, &hand_drawn(&dirs_path(dirs), scale, 6.0 * scale));
                assert_eq!(r.map(|(i, _)| c.gestures[i].id.as_str()), Some(id), "{id} at {scale}");
            }
        }
        let r = recognize(&c.gestures, &hand_drawn(&circle_path(), 1.2, 5.0));
        assert_eq!(r.map(|(i, _)| c.gestures[i].id.as_str()), Some("circle"));
    }

    #[test]
    fn rejects_diagonal_and_clicks() {
        let c = Config::default_config();
        let diag = hand_drawn(&[[0.0, 0.0], [100.0, 100.0]], 2.0, 0.0);
        assert!(recognize(&c.gestures, &diag).is_none());
        assert!(recognize(&c.gestures, &[[10.0, 10.0], [20.0, 12.0]]).is_none());
        assert!(normalize(&[]).is_none());
        assert!(normalize(&[[5.0, 5.0]; 10]).is_none());
    }

    #[test]
    fn normalize_gives_unit_box() {
        let p = normalize(&dirs_path("R")).unwrap();
        assert_eq!(p.len(), SAMPLES);
        assert!((p[0][0] + 0.5).abs() < 1e-3 && (p[SAMPLES - 1][0] - 0.5).abs() < 1e-3);
    }
}
