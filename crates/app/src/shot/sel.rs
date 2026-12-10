//! The selection maths of the overlay, in logical (f32) coordinates: which side of the
//! selection the pointer is on, resizing, moving, nudging (`capture.go`: `mouseSide`,
//! `resizeSel`, `nudge`, `intersectLoose`). No GPUI here, so it is tested on its own.

/// A rectangle in logical pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Rect {
    pub(crate) x: f32,
    pub(crate) y: f32,
    pub(crate) w: f32,
    pub(crate) h: f32,
}

impl Rect {
    pub(crate) fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }
    pub(crate) fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px <= self.x + self.w && py >= self.y && py <= self.y + self.h
    }
}

/// Which side of the selection is under the pointer (a bit set, Flameshot's `SideType`).
pub(crate) const SIDE_NONE: u8 = 0;
pub(crate) const SIDE_TOP: u8 = 1;
pub(crate) const SIDE_BOTTOM: u8 = 2;
pub(crate) const SIDE_RIGHT: u8 = 4;
pub(crate) const SIDE_LEFT: u8 = 8;
pub(crate) const SIDE_CENTER: u8 = 16;

/// Size of a toolbar button; the grab handles scale from it like in FlameSharp.
pub(crate) const BUTTON: f32 = 40.0;

/// Keeps `r` inside `bounds`, but lets it be empty (while it is being dragged out).
pub(crate) fn intersect_loose(r: Rect, bounds: Rect) -> Rect {
    let x0 = r.x.max(bounds.x);
    let y0 = r.y.max(bounds.y);
    let x1 = (r.x + r.w).min(bounds.x + bounds.w);
    let y1 = (r.y + r.h).min(bounds.y + bounds.h);
    Rect::new(x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0))
}

pub(crate) fn mouse_side(sel: Rect, has_sel: bool, px: f32, py: f32) -> u8 {
    if !has_sel {
        return SIDE_NONE;
    }
    let area = BUTTON * 0.6;
    let near = |v: f32, edge: f32| (v - edge).abs() <= area / 2.0;
    let in_x = px >= sel.x - area / 2.0 && px <= sel.x + sel.w + area / 2.0;
    let in_y = py >= sel.y - area / 2.0 && py <= sel.y + sel.h + area / 2.0;
    if !in_x || !in_y {
        return SIDE_NONE;
    }
    let mut side = 0;
    if near(px, sel.x) {
        side |= SIDE_LEFT;
    } else if near(px, sel.x + sel.w) {
        side |= SIDE_RIGHT;
    }
    if near(py, sel.y) {
        side |= SIDE_TOP;
    } else if near(py, sel.y + sel.h) {
        side |= SIDE_BOTTOM;
    }
    if side == 0 && sel.contains(px, py) {
        return SIDE_CENTER;
    }
    side
}

/// Moves the edges named by `side` of `start` by the pointer's travel from `from` to `p`
/// (`symmetric`, Shift: the opposite edge moves the other way).
pub(crate) fn resize(start: Rect, side: u8, from: (f32, f32), p: (f32, f32), symmetric: bool, bounds: Rect) -> Rect {
    let (mut x0, mut y0, mut x1, mut y1) = (start.x, start.y, start.x + start.w, start.y + start.h);
    let (dx, dy) = (p.0 - from.0, p.1 - from.1);
    if side & SIDE_LEFT != 0 {
        x0 += dx;
        if symmetric {
            x1 -= dx;
        }
    }
    if side & SIDE_RIGHT != 0 {
        x1 += dx;
        if symmetric {
            x0 -= dx;
        }
    }
    if side & SIDE_TOP != 0 {
        y0 += dy;
        if symmetric {
            y1 -= dy;
        }
    }
    if side & SIDE_BOTTOM != 0 {
        y1 += dy;
        if symmetric {
            y0 -= dy;
        }
    }
    intersect_loose(Rect::new(x0.min(x1), y0.min(y1), (x1 - x0).abs(), (y1 - y0).abs()), bounds)
}

/// Moves the whole selection by the pointer's travel, keeping it on the screen.
pub(crate) fn translate(start: Rect, d: (f32, f32), bounds: Rect) -> Rect {
    let x = (start.x + d.0).clamp(bounds.x, (bounds.x + bounds.w - start.w).max(bounds.x));
    let y = (start.y + d.1).clamp(bounds.y, (bounds.y + bounds.h - start.h).max(bounds.y));
    Rect::new(x, y, start.w, start.h)
}

/// Arrow keys: grows/shrinks (`r`, `b`) or moves (`l`, `t` together with `r`, `b`).
pub(crate) fn nudge(sel: Rect, l: f32, t: f32, r: f32, b: f32, bounds: Rect) -> Rect {
    intersect_loose(Rect::new(sel.x + l, sel.y + t, (sel.w + r - l).max(1.0), (sel.h + b - t).max(1.0)), bounds)
}

/// "WxH+X+Y" in physical pixels, what the overlay shows beside the selection.
pub(crate) fn geometry_text(sel: Rect, scale: f32) -> String {
    format!(
        "{}x{}+{}+{}",
        (sel.w * scale) as i32,
        (sel.h * scale) as i32,
        (sel.x * scale) as i32,
        (sel.y * scale) as i32
    )
}

/// Top-left of the size badge (`w` x `h`) for FlameSharp's `showSelectionGeometry`:
/// 1 top-left, 2 bottom-left, 3 top-right, 4 bottom-right (default), 5 centre; 0 shows none.
pub(crate) fn badge_origin(mode: i32, s: Rect, w: f32, h: f32) -> Option<(f32, f32)> {
    Some(match mode {
        0 => return None,
        1 => (s.x, s.y),
        2 => (s.x, s.y + s.h - h),
        3 => (s.x + s.w - w, s.y),
        4 => (s.x + s.w - w, s.y + s.h - h),
        _ => (s.x + (s.w - w) / 2.0, s.y + (s.h - h) / 2.0),
    })
}

/// The selection in physical pixels (rounded outwards so no edge pixel is lost).
pub(crate) fn to_physical(sel: Rect, scale: f32) -> super::Region {
    // A hundredth of a pixel of slack: a whole pixel divided by the scale and multiplied back
    // may land a hair beside it, and must not grow the selection.
    const SLACK: f32 = 0.01;
    let x0 = (sel.x * scale + SLACK).floor() as i32;
    let y0 = (sel.y * scale + SLACK).floor() as i32;
    let x1 = ((sel.x + sel.w) * scale - SLACK).ceil() as i32;
    let y1 = ((sel.y + sel.h) * scale - SLACK).ceil() as i32;
    super::Region::new(x0, y0, x1 - x0, y1 - y0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Rect = Rect { x: 0.0, y: 0.0, w: 1000.0, h: 600.0 };

    #[test]
    fn sides() {
        let s = Rect::new(100.0, 100.0, 200.0, 150.0);
        assert_eq!(mouse_side(s, true, 200.0, 175.0), SIDE_CENTER);
        assert_eq!(mouse_side(s, true, 100.0, 100.0), SIDE_LEFT | SIDE_TOP);
        assert_eq!(mouse_side(s, true, 300.0, 175.0), SIDE_RIGHT);
        assert_eq!(mouse_side(s, true, 500.0, 500.0), SIDE_NONE);
        assert_eq!(mouse_side(s, false, 200.0, 175.0), SIDE_NONE);
    }

    #[test]
    fn resize_right_bottom_and_symmetric() {
        let s = Rect::new(100.0, 100.0, 200.0, 100.0);
        let r = resize(s, SIDE_RIGHT | SIDE_BOTTOM, (300.0, 200.0), (350.0, 230.0), false, SCREEN);
        assert_eq!(r, Rect::new(100.0, 100.0, 250.0, 130.0));
        let r = resize(s, SIDE_RIGHT, (300.0, 150.0), (320.0, 150.0), true, SCREEN);
        assert_eq!(r, Rect::new(80.0, 100.0, 240.0, 100.0));
    }

    #[test]
    fn dragging_past_the_other_edge_flips() {
        let s = Rect::new(100.0, 100.0, 50.0, 50.0);
        let r = resize(s, SIDE_RIGHT, (150.0, 120.0), (60.0, 120.0), false, SCREEN);
        assert_eq!(r, Rect::new(60.0, 100.0, 40.0, 50.0));
    }

    #[test]
    fn stays_on_screen() {
        let s = Rect::new(900.0, 500.0, 80.0, 80.0);
        assert_eq!(translate(s, (500.0, 500.0), SCREEN), Rect::new(920.0, 520.0, 80.0, 80.0));
        let r = resize(s, SIDE_RIGHT | SIDE_BOTTOM, (980.0, 580.0), (1500.0, 900.0), false, SCREEN);
        assert_eq!(r, Rect::new(900.0, 500.0, 100.0, 100.0));
    }

    #[test]
    fn badge_places() {
        let s = Rect::new(10.0, 20.0, 100.0, 50.0);
        assert_eq!(badge_origin(0, s, 40.0, 20.0), None);
        assert_eq!(badge_origin(1, s, 40.0, 20.0), Some((10.0, 20.0)));
        assert_eq!(badge_origin(4, s, 40.0, 20.0), Some((70.0, 50.0)));
        assert_eq!(badge_origin(5, s, 40.0, 20.0), Some((40.0, 35.0)));
    }

    #[test]
    fn physical_rounds_outwards() {
        let r = to_physical(Rect::new(10.2, 5.5, 10.0, 10.0), 1.5);
        assert_eq!(r, super::super::Region::new(15, 8, 16, 16));
        assert_eq!(geometry_text(Rect::new(10.0, 20.0, 100.0, 50.0), 2.0), "200x100+20+40");
    }
}
