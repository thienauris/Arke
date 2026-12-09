//! One drawn item (a layer) and what it covers. Ported from FlameSharp's objects.go, which follows
//! Flameshot's tools; the constants are theirs.

use super::geom::{inflate, pt, rect_of, seg_dist, union, Pt, Rc};
use super::tool::{Rgb, Tool};

pub const TEXT_PAD: f32 = 5.0;
pub const COUNTER_OFFSET: f32 = 15.0;
pub const COUNTER_PADDING: f32 = 2.0;
pub const MARKER_PADDING: i32 = 14;
pub const ARROW_WIDTH: f32 = 10.0;
pub const ARROW_HEIGHT: f32 = 18.0;

#[derive(Clone, Debug)]
pub struct Object {
    pub tool: Tool,
    /// Pencil: the path. Other tools: start and end.
    pub pts: Vec<Pt>,
    pub color: Rgb,
    pub size: i32,
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub under: bool,
    pub strike: bool,
    pub count: i32,
    pub arrow_curved: bool,
    /// Measured by the view; 0 until then (see `text_size`).
    pub text_w: f32,
    pub text_h: f32,
}

impl Object {
    pub fn new(tool: Tool, p: Pt, color: Rgb, size: i32) -> Object {
        Object {
            tool,
            pts: if tool == Tool::Pencil { vec![p] } else { vec![p, p] },
            color,
            size,
            text: String::new(),
            bold: false,
            italic: false,
            under: false,
            strike: false,
            count: 0,
            arrow_curved: false,
            text_w: 0.0,
            text_h: 0.0,
        }
    }

    pub fn a(&self) -> Pt {
        self.pts[0]
    }

    pub fn b(&self) -> Pt {
        self.pts[self.pts.len() - 1]
    }

    /// Text size in pixels (Flameshot's point size at 96 dpi).
    pub fn font_px(&self) -> f32 {
        (self.size + 8) as f32 * 96.0 / 72.0
    }

    /// Whether the object belongs in the undo history.
    pub fn valid(&self) -> bool {
        match self.tool {
            Tool::Pencil => self.pts.len() > 1,
            Tool::Text => !self.text.is_empty(),
            Tool::Counter => true,
            _ => self.a() != self.b(),
        }
    }

    /// The text's size: what the view measured, or an estimate before it has.
    pub fn text_size(&self) -> (f32, f32) {
        if self.text_w > 0.0 && self.text_h > 0.0 {
            return (self.text_w, self.text_h);
        }
        let px = self.font_px();
        let lines = self.text.split('\n').collect::<Vec<_>>();
        let widest = lines.iter().map(|l| l.chars().count()).max().unwrap_or(0) as f32;
        (widest * px * 0.55, lines.len().max(1) as f32 * px * 1.25)
    }

    /// The area the object covers, for hit testing and the selection frame.
    pub fn bounds(&self) -> Rc {
        let s = self.size as f32;
        match self.tool {
            Tool::Pencil => {
                let (mut x0, mut y0, mut x1, mut y1) = (self.pts[0].x, self.pts[0].y, self.pts[0].x, self.pts[0].y);
                for p in &self.pts {
                    x0 = x0.min(p.x);
                    y0 = y0.min(p.y);
                    x1 = x1.max(p.x);
                    y1 = y1.max(p.y);
                }
                inflate(Rc { x: x0, y: y0, w: x1 - x0, h: y1 - y0 }, s / 2.0 + 1.0)
            }
            Tool::Text => {
                let (w, h) = self.text_size();
                Rc { x: self.a().x, y: self.a().y, w: w + 2.0 * TEXT_PAD, h: h + 2.0 * TEXT_PAD }
            }
            Tool::Counter => {
                let r = s + COUNTER_OFFSET + COUNTER_PADDING;
                let c = Rc { x: self.a().x - r, y: self.a().y - r, w: 2.0 * r, h: 2.0 * r };
                union(c, rect_of(self.b(), self.b()))
            }
            Tool::Pixelate | Tool::Invert => rect_of(self.a(), self.b()),
            Tool::Arrow => inflate(rect_of(self.a(), self.b()), (ARROW_WIDTH + s * 2.0) / 2.0 + 2.0),
            _ => inflate(rect_of(self.a(), self.b()), s / 2.0 + 1.0),
        }
    }

    /// Whether `p` touches the object (Flameshot searches 3-5 px around the click).
    pub fn hit(&self, p: Pt) -> bool {
        let near = self.size as f32 / 2.0 + 5.0;
        match self.tool {
            Tool::Pencil => {
                if self.pts.len() == 1 {
                    return seg_dist(p, self.pts[0], self.pts[0]) <= near;
                }
                self.pts.windows(2).any(|w| seg_dist(p, w[0], w[1]) <= near)
            }
            Tool::Line | Tool::Arrow | Tool::Marker => seg_dist(p, self.a(), self.b()) <= near + 4.0,
            _ => inflate(self.bounds(), 3.0).contains(p),
        }
    }

    pub fn translate(&mut self, d: Pt) {
        for p in &mut self.pts {
            p.x += d.x;
            p.y += d.y;
        }
    }

    /// Layer list label: "Arrow", "Circle Counter - 3", "Text - hello".
    pub fn layer_info(&self) -> String {
        let name = self.tool.info().name;
        match self.tool {
            Tool::Counter => format!("{name} - {}", self.count),
            Tool::Text => {
                let first = self.text.split('\n').next().unwrap_or("").trim().to_string();
                let s = format!("{name} - {first}");
                if s.chars().count() > 24 {
                    format!("{}…", s.chars().take(24).collect::<String>())
                } else {
                    s
                }
            }
            _ => name.to_string(),
        }
    }
}

/// Snaps the second point (Ctrl held): 45° steps for lines, squares for shapes.
pub fn adjust(tool: Tool, a: Pt, b: Pt) -> Pt {
    let (mut vx, mut vy) = (b.x - a.x, b.y - a.y);
    let diag_only = matches!(tool, Tool::Rectangle | Tool::Circle | Tool::Selection);
    if !diag_only && !matches!(tool, Tool::Line | Tool::Arrow | Tool::Marker) {
        return b;
    }
    let ang = (-vy as f64).atan2(vx as f64);
    let pi = std::f64::consts::PI;
    if !diag_only {
        let dir = ((ang / (pi / 4.0)).round() as i32 + 4).rem_euclid(4);
        match dir {
            0 => vy = 0.0,
            2 => vx = 0.0,
            1 => {
                let n = (vx - vy) / 2.0;
                vx = n;
                vy = -n;
            }
            _ => {
                let n = (vx + vy) / 2.0;
                vx = n;
                vy = n;
            }
        }
    } else {
        let dir = (((ang - pi / 4.0) / (pi / 2.0)).round() as i32 + 2).rem_euclid(2);
        if dir == 0 {
            let n = (vx - vy) / 2.0;
            vx = n;
            vy = -n;
        } else {
            let n = (vx + vy) / 2.0;
            vx = n;
            vy = n;
        }
    }
    pt(a.x + vx, a.y + vy)
}

/// Where the shaft of an arrow from `head` to `tail` ends and the three (or four, curved) corners
/// of its head: Flameshot's ArrowTool.
pub fn arrow_parts(head: Pt, tail: Pt, size: i32, curved: bool) -> (Pt, Vec<Pt>) {
    let l = seg_dist(tail, head, head) as f64;
    let t = size as f64;
    let val = ARROW_HEIGHT as f64 + t * 4.0;
    let mut short = l + t * 2.0 - val;
    if l < val - t * 2.0 {
        short = t / 4.0;
    }
    let at = |d: f64| -> Pt {
        if l == 0.0 {
            return head;
        }
        pt(head.x + ((tail.x - head.x) as f64 * d / l) as f32, head.y + ((tail.y - head.y) as f64 * d / l) as f32)
    };
    let base = at(short);
    if l == 0.0 {
        return (base, Vec::new());
    }
    let (dx, dy) = ((tail.x - head.x) as f64 / l, (tail.y - head.y) as f64 / l);
    let (nx, ny) = (-dy, dx);
    let half = (ARROW_WIDTH as f64 + t * 2.0) / 2.0;
    let off = |p: Pt, x: f64, y: f64| pt(p.x + x as f32, p.y + y as f32);
    let left = off(base, nx * half, ny * half);
    let right = off(base, -nx * half, -ny * half);
    if !curved {
        return (base, vec![tail, left, right]);
    }
    // Curved head: the base is a notch, approximated with a few points of two quadratic curves.
    let notch = (seg_dist(base, tail, tail) as f64 * 0.45).min(half);
    let n = off(base, dx * notch, dy * notch);
    let lc = off(base, nx * half * 0.25, ny * half * 0.25);
    let rc = off(base, -nx * half * 0.25, -ny * half * 0.25);
    let mut poly = vec![tail, left];
    let quad = |a: Pt, c: Pt, b: Pt, out: &mut Vec<Pt>| {
        for i in 1..=8 {
            let u = i as f32 / 8.0;
            let v = 1.0 - u;
            out.push(pt(v * v * a.x + 2.0 * v * u * c.x + u * u * b.x, v * v * a.y + 2.0 * v * u * c.y + u * u * b.y));
        }
    };
    quad(left, lc, n, &mut poly);
    quad(n, rc, right, &mut poly);
    (off(base, dx * (notch + 1.0), dy * (notch + 1.0)), poly)
}

/// Offset of the rectangle tool's fill outside its corners.
pub fn rect_offset(size: i32) -> f32 {
    if size > 1 {
        (size as f64 / 2.0 + 0.5).round() as f32
    } else {
        1.0
    }
}
