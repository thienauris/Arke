//! How a picture taller than its window is looked at: zoom and scroll. Pure maths; the view
//! paints with [`Viewport::offset`] and turns the pointer back with [`Viewport::to_doc`].
//!
//! Two spaces: *doc* is the picture in the units the drawing layers are kept in (DIPs at 100 %
//! zoom), *screen* is the window's DIPs. `screen = offset + doc * zoom`.

use super::geom::{pt, Pt};

pub(crate) const MIN_ZOOM: f32 = 0.05;
pub(crate) const MAX_ZOOM: f32 = 8.0;
/// One notch of Ctrl+wheel, or one press of a zoom button.
pub(crate) const ZOOM_STEP: f32 = 1.2;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Viewport {
    /// The picture's size, doc units.
    pub(crate) content: (f32, f32),
    /// The window's size, screen units.
    pub(crate) view: (f32, f32),
    /// Rows at the top of the window kept for the bar.
    pub(crate) top: f32,
    pub(crate) zoom: f32,
    /// How far the picture is scrolled, screen units.
    pub(crate) scroll: (f32, f32),
    /// The window's size is not known yet: the first [`Viewport::resize`] fits the width.
    fresh: bool,
}

impl Viewport {
    pub(crate) fn new(content: (f32, f32), top: f32) -> Self {
        Self { content, view: (0.0, 0.0), top, zoom: 1.0, scroll: (0.0, 0.0), fresh: true }
    }

    /// The area the picture is shown in.
    fn area(&self) -> (f32, f32) {
        (self.view.0.max(1.0), (self.view.1 - self.top).max(1.0))
    }

    /// The furthest the picture can be scrolled.
    pub(crate) fn max_scroll(&self) -> (f32, f32) {
        let (w, h) = self.area();
        ((self.content.0 * self.zoom - w).max(0.0), (self.content.1 * self.zoom - h).max(0.0))
    }

    fn clamp(&mut self) {
        let max = self.max_scroll();
        self.scroll = (self.scroll.0.clamp(0.0, max.0), self.scroll.1.clamp(0.0, max.1));
    }

    /// The window has this size now.
    pub(crate) fn resize(&mut self, w: f32, h: f32) {
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        self.view = (w, h);
        if self.fresh {
            self.fresh = false;
            self.fit_width();
        }
        self.clamp();
    }

    /// Where the picture's top-left corner is on the screen: centred sideways when narrower than
    /// the window, at the top when shorter.
    pub(crate) fn offset(&self) -> Pt {
        let (w, _) = self.area();
        let shown = self.content.0 * self.zoom;
        let x = if shown < w { ((w - shown) / 2.0).floor() } else { -self.scroll.0 };
        pt(x, self.top - self.scroll.1)
    }

    pub(crate) fn to_doc(&self, screen: Pt) -> Pt {
        let o = self.offset();
        pt((screen.x - o.x) / self.zoom, (screen.y - o.y) / self.zoom)
    }

    pub(crate) fn scroll_by(&mut self, dx: f32, dy: f32) {
        self.scroll = (self.scroll.0 + dx, self.scroll.1 + dy);
        self.clamp();
    }

    /// Scrolls so the row `fraction` (0..=1) of the way down the whole range is at the top.
    pub(crate) fn scroll_to_fraction(&mut self, fraction: f32) {
        self.scroll.1 = self.max_scroll().1 * fraction.clamp(0.0, 1.0);
    }

    /// Zooms keeping what is under `anchor` (a screen point) where it is.
    pub(crate) fn zoom_at(&mut self, zoom: f32, anchor: Pt) {
        let doc = self.to_doc(anchor);
        self.zoom = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        self.scroll = (doc.x * self.zoom - anchor.x, doc.y * self.zoom + self.top - anchor.y);
        self.clamp();
    }

    /// Zooms around the middle of the window.
    pub(crate) fn zoom_to(&mut self, zoom: f32) {
        let (w, h) = self.area();
        self.zoom_at(zoom, pt(w / 2.0, self.top + h / 2.0));
    }

    /// The whole width visible, never magnified.
    pub(crate) fn fit_width(&mut self) {
        let (w, _) = self.area();
        self.zoom = (w / self.content.0.max(1.0)).min(1.0).clamp(MIN_ZOOM, MAX_ZOOM);
        self.scroll.0 = 0.0;
        self.clamp();
    }

    /// The scroll bar: (top, height) of its thumb within the area, `None` when everything fits.
    pub(crate) fn thumb(&self) -> Option<(f32, f32)> {
        let (_, h) = self.area();
        let max = self.max_scroll().1;
        if max <= 0.0 {
            return None;
        }
        let len = (h * h / (self.content.1 * self.zoom)).max(30.0).min(h);
        Some(((h - len) * self.scroll.1 / max, len))
    }

    /// The scroll fraction that puts the middle of the thumb at `y` (screen units).
    pub(crate) fn fraction_at(&self, y: f32) -> f32 {
        let (_, h) = self.area();
        let len = self.thumb().map_or(h, |t| t.1);
        if h - len <= 0.0 {
            return 0.0;
        }
        ((y - self.top - len / 2.0) / (h - len)).clamp(0.0, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tall() -> Viewport {
        let mut v = Viewport::new((800.0, 20_000.0), 40.0);
        v.resize(1000.0, 840.0);
        v
    }

    #[test]
    fn narrow_picture_is_centred_at_full_size() {
        let v = tall();
        assert_eq!(v.zoom, 1.0);
        assert_eq!(v.offset(), pt(100.0, 40.0));
    }

    #[test]
    fn wide_picture_is_fitted() {
        let mut v = Viewport::new((2000.0, 4000.0), 40.0);
        v.resize(1000.0, 840.0);
        assert_eq!(v.zoom, 0.5);
        assert_eq!(v.offset(), pt(0.0, 40.0));
    }

    #[test]
    fn scrolling_stops_at_both_ends() {
        let mut v = tall();
        v.scroll_by(0.0, -50.0);
        assert_eq!(v.scroll.1, 0.0);
        v.scroll_by(0.0, 1.0e9);
        assert_eq!(v.scroll.1, 19_200.0);
        // The last row of the picture is at the bottom of the window.
        assert_eq!(v.offset().y + 20_000.0, 840.0);
    }

    #[test]
    fn zoom_keeps_the_point_under_the_pointer() {
        let mut v = tall();
        v.scroll_by(0.0, 5000.0);
        let anchor = pt(500.0, 400.0);
        let before = v.to_doc(anchor);
        v.zoom_at(2.0, anchor);
        let after = v.to_doc(anchor);
        assert!((before.x - after.x).abs() < 0.01 && (before.y - after.y).abs() < 0.01, "{before:?} {after:?}");
    }

    #[test]
    fn thumb_goes_from_top_to_bottom() {
        let mut v = tall();
        let (top, len) = v.thumb().unwrap_or_default();
        assert_eq!(top, 0.0);
        v.scroll_to_fraction(1.0);
        let (top, _) = v.thumb().unwrap_or_default();
        assert!((top + len - 800.0).abs() < 0.01);
        assert_eq!(v.fraction_at(840.0), 1.0);
        assert_eq!(v.fraction_at(0.0), 0.0);
    }

    #[test]
    fn short_picture_has_no_scroll_bar() {
        let mut v = Viewport::new((300.0, 200.0), 40.0);
        v.resize(1000.0, 840.0);
        assert_eq!(v.thumb(), None);
    }
}
