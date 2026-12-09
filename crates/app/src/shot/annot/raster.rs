//! The picture the objects make: they are drawn onto a copy of the screenshot on the CPU, for
//! Copy, Save, Pin and the self-test (the live view paints them with GPUI). Shapes are filled by
//! testing 3x3 samples per pixel, so edges are smooth without any drawing library.

use image::RgbaImage;

use super::geom::{pt, rect_of, seg_dist, Pt, Rc};
use super::object::{
    arrow_parts, rect_offset, Object, COUNTER_OFFSET, COUNTER_PADDING, TEXT_PAD,
};
use super::text::{self, TextStyle};
use super::tool::{is_dark, Rgb, Tool};

const SS: usize = 3;

/// Where a picture sits: `offset` is the top-left of the cropped area in DIPs, `scale` the
/// pixels per DIP (the screen's scale).
#[derive(Clone, Copy)]
pub struct View {
    pub offset: Pt,
    pub scale: f32,
}

#[derive(Clone, Copy)]
pub struct Options {
    pub reverse_arrow: bool,
    pub counter_outline: bool,
    pub insecure_pixelate: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options { reverse_arrow: false, counter_outline: true, insecure_pixelate: false }
    }
}

/// Coverage of one object, at SSxSS samples per pixel, over a box of the image.
struct Mask {
    x0: i32,
    y0: i32,
    w: usize,
    h: usize,
    bits: Vec<bool>,
}

impl Mask {
    /// A mask for the pixel box `r` (device pixels), cut to the image.
    fn new(r: Rc, iw: usize, ih: usize) -> Option<Mask> {
        let x0 = (r.x.floor() as i32).max(0);
        let y0 = (r.y.floor() as i32).max(0);
        let x1 = ((r.x + r.w).ceil() as i32).min(iw as i32);
        let y1 = ((r.y + r.h).ceil() as i32).min(ih as i32);
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        let (w, h) = ((x1 - x0) as usize, (y1 - y0) as usize);
        Some(Mask { x0, y0, w, h, bits: vec![false; w * h * SS * SS] })
    }

    /// Marks the samples of `area` (device pixels) where `inside` says so.
    fn stamp(&mut self, area: Rc, inside: &dyn Fn(f32, f32) -> bool) {
        let s = SS as f32;
        let sx0 = (((area.x - self.x0 as f32) * s).floor() as i64).max(0);
        let sy0 = (((area.y - self.y0 as f32) * s).floor() as i64).max(0);
        let sx1 = (((area.x + area.w - self.x0 as f32) * s).ceil() as i64).min((self.w * SS) as i64);
        let sy1 = (((area.y + area.h - self.y0 as f32) * s).ceil() as i64).min((self.h * SS) as i64);
        let row = self.w * SS;
        for sy in sy0..sy1 {
            let y = self.y0 as f32 + (sy as f32 + 0.5) / s;
            for sx in sx0..sx1 {
                let x = self.x0 as f32 + (sx as f32 + 0.5) / s;
                if inside(x, y) {
                    self.bits[sy as usize * row + sx as usize] = true;
                }
            }
        }
    }

    fn capsule(&mut self, a: Pt, b: Pt, w: f32) {
        let r = (w / 2.0).max(0.5);
        let area = Rc { x: a.x.min(b.x) - r, y: a.y.min(b.y) - r, w: (a.x - b.x).abs() + 2.0 * r, h: (a.y - b.y).abs() + 2.0 * r };
        self.stamp(area, &move |x, y| seg_dist(pt(x, y), a, b) <= r);
    }

    fn disc(&mut self, c: Pt, r: f32) {
        self.stamp(Rc { x: c.x - r, y: c.y - r, w: 2.0 * r, h: 2.0 * r }, &move |x, y| {
            let (dx, dy) = (x - c.x, y - c.y);
            dx * dx + dy * dy <= r * r
        });
    }

    fn polygon(&mut self, poly: &[Pt]) {
        if poly.len() < 3 {
            return;
        }
        let (mut x0, mut y0, mut x1, mut y1) = (poly[0].x, poly[0].y, poly[0].x, poly[0].y);
        for p in poly {
            x0 = x0.min(p.x);
            y0 = y0.min(p.y);
            x1 = x1.max(p.x);
            y1 = y1.max(p.y);
        }
        let poly = poly.to_vec();
        self.stamp(Rc { x: x0, y: y0, w: x1 - x0, h: y1 - y0 }, &move |x, y| {
            // even-odd
            let mut inside = false;
            let mut j = poly.len() - 1;
            for i in 0..poly.len() {
                let (pi, pj) = (poly[i], poly[j]);
                if (pi.y > y) != (pj.y > y) && x < (pj.x - pi.x) * (y - pi.y) / (pj.y - pi.y) + pi.x {
                    inside = !inside;
                }
                j = i;
            }
            inside
        });
    }

    fn ellipse_ring(&mut self, r: Rc, w: f32) {
        let (cx, cy) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
        let (rx, ry) = (r.w / 2.0, r.h / 2.0);
        let (ox, oy) = (rx + w / 2.0, ry + w / 2.0);
        let (ix, iy) = (rx - w / 2.0, ry - w / 2.0);
        self.stamp(Rc { x: cx - ox, y: cy - oy, w: 2.0 * ox, h: 2.0 * oy }, &move |x, y| {
            let (dx, dy) = (x - cx, y - cy);
            let out = (dx / ox).powi(2) + (dy / oy).powi(2) <= 1.0;
            let inner = ix > 0.0 && iy > 0.0 && (dx / ix).powi(2) + (dy / iy).powi(2) < 1.0;
            out && !inner
        });
    }

    fn rect_ring(&mut self, r: Rc, w: f32) {
        let h = w / 2.0;
        let outer = Rc { x: r.x - h, y: r.y - h, w: r.w + w, h: r.h + w };
        let inner = Rc { x: r.x + h, y: r.y + h, w: r.w - w, h: r.h - w };
        self.stamp(outer, &move |x, y| {
            let in_inner = inner.w > 0.0 && inner.h > 0.0 && x > inner.x && x < inner.x + inner.w && y > inner.y && y < inner.y + inner.h;
            !in_inner
        });
    }

    fn round_rect(&mut self, r: Rc, rad: f32) {
        let rad = rad.min(r.w / 2.0).min(r.h / 2.0).max(0.0);
        self.stamp(r, &move |x, y| {
            let cx = x.clamp(r.x + rad, r.x + r.w - rad);
            let cy = y.clamp(r.y + rad, r.y + r.h - rad);
            let (dx, dy) = (x - cx, y - cy);
            dx * dx + dy * dy <= rad * rad
        });
    }

    /// Blends `color` at `alpha` over the image, by the mask's coverage.
    fn blend(&self, img: &mut RgbaImage, color: Rgb, alpha: f32) {
        let samples = (SS * SS) as f32;
        let row = self.w * SS;
        for py in 0..self.h {
            for px in 0..self.w {
                let mut n = 0u32;
                for sy in 0..SS {
                    for sx in 0..SS {
                        if self.bits[(py * SS + sy) * row + px * SS + sx] {
                            n += 1;
                        }
                    }
                }
                if n == 0 {
                    continue;
                }
                let a = (n as f32 / samples) * alpha;
                let p = img.get_pixel_mut((self.x0 as usize + px) as u32, (self.y0 as usize + py) as u32);
                p.0[0] = mix(p.0[0], color.0, a);
                p.0[1] = mix(p.0[1], color.1, a);
                p.0[2] = mix(p.0[2], color.2, a);
                p.0[3] = 255;
            }
        }
    }
}

fn mix(dst: u8, src: u8, a: f32) -> u8 {
    (dst as f32 * (1.0 - a) + src as f32 * a).round().clamp(0.0, 255.0) as u8
}

/// Draws `bitmap` (coverage) in `color` at pixel (x, y).
fn blit_text(img: &mut RgbaImage, bm: &text::TextBitmap, x: i32, y: i32, color: Rgb, alpha: f32) {
    for by in 0..bm.h {
        let iy = y + by as i32;
        if iy < 0 || iy >= img.height() as i32 {
            continue;
        }
        for bx in 0..bm.w {
            let ix = x + bx as i32;
            if ix < 0 || ix >= img.width() as i32 {
                continue;
            }
            let c = bm.cov[by * bm.w + bx];
            if c == 0 {
                continue;
            }
            let a = c as f32 / 255.0 * alpha;
            let p = img.get_pixel_mut(ix as u32, iy as u32);
            p.0[0] = mix(p.0[0], color.0, a);
            p.0[1] = mix(p.0[1], color.1, a);
            p.0[2] = mix(p.0[2], color.2, a);
            p.0[3] = 255;
        }
    }
}

/// Draws all the objects onto `img`, which shows `view` of the screenshot `orig` (the whole
/// monitor in pixels, which pixelate and invert read).
pub fn paint_objects(img: &mut RgbaImage, orig: &RgbaImage, objs: &[Object], view: View, opts: Options) {
    for o in objs {
        paint_object(img, orig, o, view, opts);
    }
}

fn to_dev(p: Pt, v: View) -> Pt {
    pt((p.x - v.offset.x) * v.scale, (p.y - v.offset.y) * v.scale)
}

fn bbox_dev(pts: &[Pt], pad: f32) -> Rc {
    let (mut x0, mut y0, mut x1, mut y1) = (pts[0].x, pts[0].y, pts[0].x, pts[0].y);
    for p in pts {
        x0 = x0.min(p.x);
        y0 = y0.min(p.y);
        x1 = x1.max(p.x);
        y1 = y1.max(p.y);
    }
    Rc { x: x0 - pad, y: y0 - pad, w: x1 - x0 + 2.0 * pad, h: y1 - y0 + 2.0 * pad }
}

pub fn paint_object(img: &mut RgbaImage, orig: &RgbaImage, o: &Object, v: View, opts: Options) {
    let (iw, ih) = (img.width() as usize, img.height() as usize);
    let s = v.scale;
    let w = o.size as f32 * s;
    let pts: Vec<Pt> = o.pts.iter().map(|p| to_dev(*p, v)).collect();
    if pts.is_empty() {
        return;
    }
    let (a, b) = (pts[0], pts[pts.len() - 1]);
    match o.tool {
        Tool::Pencil => {
            let Some(mut m) = Mask::new(bbox_dev(&pts, w / 2.0 + 1.0), iw, ih) else { return };
            if pts.len() == 1 {
                m.disc(a, w / 2.0);
            } else {
                for seg in pts.windows(2) {
                    m.capsule(seg[0], seg[1], w);
                }
            }
            m.blend(img, o.color, 1.0);
        }
        Tool::Line | Tool::Marker => {
            let Some(mut m) = Mask::new(bbox_dev(&pts, w / 2.0 + 1.0), iw, ih) else { return };
            m.capsule(a, b, w);
            m.blend(img, o.color, if o.tool == Tool::Marker { 0.35 } else { 1.0 });
        }
        Tool::Arrow => {
            let (head, tail) = if opts.reverse_arrow { (b, a) } else { (a, b) };
            // the head's geometry is in DIPs, so work there and scale the corners
            let (dh, dt) = (pt(head.x / s, head.y / s), pt(tail.x / s, tail.y / s));
            let (end, poly) = arrow_parts(dh, dt, o.size, o.arrow_curved);
            let poly: Vec<Pt> = poly.iter().map(|p| pt(p.x * s, p.y * s)).collect();
            let end = pt(end.x * s, end.y * s);
            let Some(mut m) = Mask::new(bbox_dev(&pts, (super::object::ARROW_WIDTH + o.size as f32 * 2.0) * s), iw, ih) else {
                return;
            };
            m.capsule(head, end, w);
            m.polygon(&poly);
            m.blend(img, o.color, 1.0);
        }
        Tool::Selection => {
            let r = rect_of(a, b);
            let Some(mut m) = Mask::new(bbox_dev(&[a, b], w / 2.0 + 1.0), iw, ih) else { return };
            m.rect_ring(r, w);
            m.blend(img, o.color, 1.0);
        }
        Tool::Rectangle => {
            let off = rect_offset(o.size) * s;
            let r = rect_of(a, b);
            let r = Rc { x: r.x - off, y: r.y - off, w: r.w + 2.0 * off, h: r.h + 2.0 * off };
            let Some(mut m) = Mask::new(r, iw, ih) else { return };
            m.round_rect(r, w);
            m.blend(img, o.color, 1.0);
        }
        Tool::Circle => {
            let Some(mut m) = Mask::new(bbox_dev(&[a, b], w / 2.0 + 1.0), iw, ih) else { return };
            m.ellipse_ring(rect_of(a, b), w);
            m.blend(img, o.color, 1.0);
        }
        Tool::Text => {
            if o.text.is_empty() {
                return;
            }
            let style = TextStyle { bold: o.bold, italic: o.italic, under: o.under, strike: o.strike };
            if let Some(bm) = text::render(&o.text, o.font_px() * s, style) {
                let at = to_dev(pt(o.a().x + TEXT_PAD, o.a().y + TEXT_PAD), v);
                blit_text(img, &bm, at.x.round() as i32, at.y.round() as i32, o.color, 1.0);
            }
        }
        Tool::Counter => paint_counter(img, o, a, b, v, opts),
        Tool::Pixelate | Tool::Invert => {
            let r = rect_of(a, b);
            effect(img, orig, o, r, v, opts);
        }
        _ => {}
    }
}

fn paint_counter(img: &mut RgbaImage, o: &Object, a: Pt, b: Pt, v: View, opts: Options) {
    let s = v.scale;
    let bubble = (o.size as f32 + COUNTER_OFFSET) * s;
    let pad = COUNTER_PADDING * s;
    let (iw, ih) = (img.width() as usize, img.height() as usize);
    let far = bubble + pad + 2.0;
    let area = bbox_dev(&[a, b], far);
    let l = seg_dist(b, a, a);
    if l > bubble {
        if let Some(mut m) = Mask::new(area, iw, ih) {
            let (nx, ny) = ((b.y - a.y) / l * bubble, -(b.x - a.x) / l * bubble);
            m.polygon(&[a, pt(a.x + nx, a.y + ny), b, pt(a.x - nx, a.y - ny)]);
            m.blend(img, o.color, 1.0);
        }
    }
    let (mut contrast, mut anti) = (Rgb(0, 0, 0), Rgb(255, 255, 255));
    if is_dark(o.color) {
        std::mem::swap(&mut contrast, &mut anti);
    }
    if opts.counter_outline {
        if let Some(mut m) = Mask::new(area, iw, ih) {
            m.disc(a, bubble + pad);
            m.blend(img, anti, 1.0);
        }
        if let Some(mut m) = Mask::new(area, iw, ih) {
            m.ellipse_ring(Rc { x: a.x - (bubble + pad), y: a.y - (bubble + pad), w: 2.0 * (bubble + pad), h: 2.0 * (bubble + pad) }, 1.0 * s);
            m.blend(img, contrast, 1.0);
        }
    }
    if let Some(mut m) = Mask::new(area, iw, ih) {
        m.disc(a, bubble);
        m.blend(img, o.color, 1.0);
    }
    // the number, as large as fits the bubble
    let label = o.count.to_string();
    let mut size = bubble;
    while size > 2.0 {
        if let Some(bm) = text::render(&label, size, TextStyle { bold: true, ..Default::default() }) {
            if bm.w as f32 <= bubble * 1.6 || size <= 3.0 {
                blit_text(img, &bm, (a.x - bm.w as f32 / 2.0).round() as i32, (a.y - bm.h as f32 / 2.0).round() as i32, contrast, 1.0);
            } else {
                size -= 1.0;
                continue;
            }
        }
        break;
    }
}

/// Pixelate and invert: read the screenshot, write inside `r` (device pixels of `img`).
fn effect(img: &mut RgbaImage, orig: &RgbaImage, o: &Object, r: Rc, v: View, opts: Options) {
    let (ow, oh) = (orig.width() as i32, orig.height() as i32);
    // the same area in the screenshot's pixels
    let off_x = (v.offset.x * v.scale).round() as i32;
    let off_y = (v.offset.y * v.scale).round() as i32;
    let x0 = (r.x.round() as i32).max(0);
    let y0 = (r.y.round() as i32).max(0);
    let x1 = ((r.x + r.w).round() as i32).min(img.width() as i32);
    let y1 = ((r.y + r.h).round() as i32).min(img.height() as i32);
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    if o.tool == Tool::Invert {
        for y in y0..y1 {
            for x in x0..x1 {
                let (sx, sy) = (x + off_x, y + off_y);
                if sx < 0 || sy < 0 || sx >= ow || sy >= oh {
                    continue;
                }
                let s = orig.get_pixel(sx as u32, sy as u32).0;
                img.put_pixel(x as u32, y as u32, image::Rgba([255 - s[0], 255 - s[1], 255 - s[2], 255]));
            }
        }
        return;
    }
    // sel: the area in the screenshot
    let (sx0, sy0, sx1, sy1) = ((x0 + off_x).max(0), (y0 + off_y).max(0), (x1 + off_x).min(ow), (y1 + off_y).min(oh));
    if sx1 <= sx0 || sy1 <= sy0 {
        return;
    }
    let dip_w = r.w / v.scale;
    let dip_h = r.h / v.scale;
    let small = pixelate(orig, (sx0, sy0, sx1, sy1), dip_w, dip_h, o.size, opts.insecure_pixelate);
    let (sw, sh) = (small.width() as i32, small.height() as i32);
    let (rw, rh) = ((x1 - x0).max(1), (y1 - y0).max(1));
    for y in y0..y1 {
        for x in x0..x1 {
            let u = ((x - x0) * sw / rw).clamp(0, sw - 1);
            let t = ((y - y0) * sh / rh).clamp(0, sh - 1);
            img.put_pixel(x as u32, y as u32, *small.get_pixel(u as u32, t as u32));
        }
    }
}

/// A tiny deterministic generator (the same blur every time, as Flameshot's fixed seed).
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }

    fn normal(&mut self) -> f64 {
        let (u1, u2) = (self.next().max(1e-12), self.next());
        (-2.0 * u1.ln()).sqrt() * (2.0 * std::f64::consts::PI * u2).cos()
    }
}

/// Flameshot's pseudo-pixelation: only the colors around the area are sampled, so the hidden
/// content cannot be recovered. `sel` is (x0, y0, x1, y1) in the screenshot's pixels.
pub fn pixelate(orig: &RgbaImage, sel: (i32, i32, i32, i32), dip_w: f32, dip_h: f32, size: i32, insecure: bool) -> RgbaImage {
    let (sx0, sy0, sx1, sy1) = sel;
    let (sel_w, sel_h) = (sx1 - sx0, sy1 - sy0);
    let k = 0.5 / (size + 1).max(1) as f64;
    let w = ((dip_w as f64 * k) as i32).max(1);
    let h = ((dip_h as f64 * k) as i32).max(1);
    let mut out = RgbaImage::new(w as u32, h as u32);
    let (ow, oh) = (orig.width() as i32, orig.height() as i32);
    if insecure {
        for y in 0..h {
            for x in 0..w {
                let sx = (sx0 + (x * sel_w + sel_w / 2) / w).clamp(0, ow - 1);
                let sy = (sy0 + (y * sel_h + sel_h / 2) / h).clamp(0, oh - 1);
                let p = orig.get_pixel(sx as u32, sy as u32).0;
                out.put_pixel(x as u32, y as u32, image::Rgba([p[0], p[1], p[2], 255]));
            }
        }
        return out;
    }
    let cy = |y: i32| y.clamp(0, oh - 1);
    let cx = |x: i32| x.clamp(0, ow - 1);
    // the four strips just outside the area: (x0, y0, length, horizontal)
    let fringe: [(i32, i32, i32, bool); 4] = [
        (sx0, cy(sy0 - 1), sel_w, true),
        (sx0, cy(sy1), sel_w, true),
        (cx(sx0 - 1), sy0, sel_h, false),
        (cx(sx1), sy0, sel_h, false),
    ];
    let mut rng = Rng(0x2545_F491_4F6C_DD1D);
    let sigma = (5 * size + 1) as f64;
    for x in 0..w {
        for y in 0..h {
            let n = rng.normal() * 0.1;
            let (hz, vt) = (x as f64 / w as f64, y as f64 / h as f64);
            let mut samples = [[0f64; 3]; 4];
            for (i, f) in fringe.iter().enumerate() {
                let pos = if f.3 { hz } else { vt };
                let len = f.2.max(1);
                let idx = ((pos * len as f64 + rng.normal() * sigma) as i32).clamp(0, len - 1);
                let (px, py) = if f.3 { (f.0 + idx, f.1) } else { (f.0, f.1 + idx) };
                let p = orig.get_pixel(cx(px) as u32, cy(py) as u32).0;
                samples[i] = [p[0] as f64 / 255.0, p[1] as f64 / 255.0, p[2] as f64 / 255.0];
            }
            // Flameshot's weights come out as one half each (an integer division in its source)
            let (wh, wv) = (0.5, 0.5);
            let mut px = [0u8; 4];
            for c in 0..3 {
                let v = wh * ((1.0 - hz) * samples[2][c] + hz * samples[3][c]) + wv * ((1.0 - vt) * samples[0][c] + vt * samples[1][c]) + n;
                px[c] = (255.0 * v).clamp(0.0, 255.0) as u8;
            }
            px[3] = 255;
            out.put_pixel(x as u32, y as u32, image::Rgba(px));
        }
    }
    out
}

/// Renders a crop of `shot` (DIP rectangle `crop`, `scale` pixels per DIP) with `objs` on top.
pub fn render_crop(shot: &RgbaImage, crop: Rc, scale: f32, objs: &[Object], opts: Options) -> RgbaImage {
    let x0 = ((crop.x * scale).round() as i64).clamp(0, shot.width() as i64 - 1) as u32;
    let y0 = ((crop.y * scale).round() as i64).clamp(0, shot.height() as i64 - 1) as u32;
    let w = ((crop.w * scale).round() as u32).min(shot.width() - x0).max(1);
    let h = ((crop.h * scale).round() as u32).min(shot.height() - y0).max(1);
    let mut img = image::imageops::crop_imm(shot, x0, y0, w, h).to_image();
    // objects' coordinates are DIPs of the whole screen: the view starts at the crop's pixel corner
    let view = View { offset: pt(x0 as f32 / scale, y0 as f32 / scale), scale };
    paint_objects(&mut img, shot, objs, view, opts);
    img
}
