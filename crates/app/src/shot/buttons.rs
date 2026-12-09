//! The button bar around the selection: which buttons exist (Flameshot's tool numbers, so
//! `flameshot.ini` stays compatible) and where each goes (FlameSharp's `placeButtons`, which is
//! Flameshot's `ButtonHandler::updatePosition`). Pure geometry: the overlay draws the result.

pub(crate) const BUTTON_SIZE: f32 = 35.0;
/// Whole pixels, as in the Go constants (35 / 4 is 8 there).
pub(crate) const BUTTON_SEP: f32 = 8.0;
pub(crate) const BUTTON_EXT: f32 = BUTTON_SIZE + BUTTON_SEP;

/// A rectangle in screen pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Rect {
    pub(crate) x: f32,
    pub(crate) y: f32,
    pub(crate) w: f32,
    pub(crate) h: f32,
}

impl Rect {
    pub(crate) const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub(crate) fn right(&self) -> f32 {
        self.x + self.w
    }

    pub(crate) fn bottom(&self) -> f32 {
        self.y + self.h
    }

    pub(crate) fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px < self.right() && py >= self.y && py < self.bottom()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.w <= 0.0 || self.h <= 0.0
    }

    pub(crate) fn intersect(&self, o: &Self) -> Self {
        let (x0, y0) = (self.x.max(o.x), self.y.max(o.y));
        let (x1, y1) = (self.right().min(o.right()), self.bottom().min(o.bottom()));
        if x1 <= x0 || y1 <= y0 {
            return Self::default();
        }
        Self::new(x0, y0, x1 - x0, y1 - y0)
    }

    fn inflate(&self, d: f32) -> Self {
        Self::new(self.x - d, self.y - d, self.w + 2.0 * d, self.h + 2.0 * d)
    }
}

/// The buttons, with Flameshot's tool numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(i32)]
pub(crate) enum Tool {
    Pencil = 0,
    Line = 1,
    Arrow = 2,
    Selection = 3,
    Rectangle = 4,
    Circle = 5,
    Marker = 6,
    Move = 8,
    Undo = 9,
    Copy = 10,
    Save = 11,
    Exit = 12,
    Pixelate = 15,
    Redo = 16,
    Pin = 17,
    Text = 18,
    Counter = 19,
    SizeUp = 20,
    SizeDown = 21,
    Invert = 22,
    Accept = 23,
}

/// What a tool is called, what it does, its icon, its `[Shortcuts]` key and default shortcut.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ToolInfo {
    pub(crate) tool: Tool,
    pub(crate) key: &'static str,
    pub(crate) name: &'static str,
    pub(crate) desc: &'static str,
    pub(crate) icon: &'static str,
    pub(crate) shortcut: &'static str,
    /// Stays selected after a click (a drawing tool); the others act at once.
    pub(crate) drawing: bool,
}

const fn t(
    tool: Tool,
    key: &'static str,
    name: &'static str,
    desc: &'static str,
    icon: &'static str,
    shortcut: &'static str,
    drawing: bool,
) -> ToolInfo {
    ToolInfo { tool, key, name, desc, icon, shortcut, drawing }
}

/// The tools in Flameshot's button order.
pub(crate) const TOOLS: [ToolInfo; 21] = [
    t(Tool::Pencil, "TYPE_PENCIL", "Pencil", "Set the Pencil as the paint tool", "pencil-simple", "P", true),
    t(Tool::Line, "TYPE_DRAWER", "Line", "Set the Line as the paint tool", "line-segment", "D", true),
    t(Tool::Arrow, "TYPE_ARROW", "Arrow", "Set the Arrow as the paint tool", "arrow-down-left", "A", true),
    t(Tool::Selection, "TYPE_SELECTION", "Rectangular Selection", "Set Selection as the paint tool", "selection", "S", true),
    t(Tool::Rectangle, "TYPE_RECTANGLE", "Rectangle", "Set the Rectangle as the paint tool", "square", "R", true),
    t(Tool::Circle, "TYPE_CIRCLE", "Circle", "Set the Circle as the paint tool", "circle", "C", true),
    t(Tool::Marker, "TYPE_MARKER", "Marker", "Set the Marker as the paint tool", "highlighter", "M", true),
    t(Tool::Text, "TYPE_TEXT", "Text", "Add text to your capture", "text-t", "T", true),
    t(Tool::Pixelate, "TYPE_PIXELATE", "Pixelate", "Set Pixelate as the paint tool.", "checkerboard", "B", true),
    t(Tool::Invert, "TYPE_INVERT", "Invert", "Set Inverter as the paint tool", "circle-half", "I", true),
    t(Tool::Counter, "TYPE_CIRCLECOUNT", "Circle Counter", "Add an autoincrementing counter bubble", "number-circle-one", "", true),
    t(Tool::Move, "TYPE_MOVESELECTION", "Move", "Move the selection area", "arrows-out-cardinal", "Ctrl+M", true),
    t(Tool::Undo, "TYPE_UNDO", "Undo", "Undo the last modification", "arrow-counter-clockwise", "Ctrl+Z", false),
    t(Tool::Redo, "TYPE_REDO", "Redo", "Redo the next modification", "arrow-clockwise", "Ctrl+Shift+Z", false),
    t(Tool::Copy, "TYPE_COPY", "Copy", "Copy selection to clipboard", "copy", "Ctrl+C", false),
    t(Tool::Save, "TYPE_SAVE", "Save", "Save screenshot to a file", "floppy-disk", "Ctrl+S", false),
    t(Tool::Accept, "TYPE_ACCEPT", "Accept", "Accept the capture", "check", "Return", false),
    t(Tool::Exit, "TYPE_EXIT", "Exit", "Leave the capture screen", "x", "Ctrl+Q", false),
    t(Tool::Pin, "TYPE_PIN", "Pin Tool", "Pin image on the desktop", "push-pin", "", false),
    t(Tool::SizeUp, "TYPE_SIZEINCREASE", "Increase Tool Size", "Increase the size of the other tools", "plus", "", false),
    t(Tool::SizeDown, "TYPE_SIZEDECREASE", "Decrease Tool Size", "Decrease the size of the other tools", "minus", "", false),
];

impl Tool {
    /// Flameshot's number for the tool, as `flameshot.ini` stores it.
    pub(crate) fn number(self) -> i32 {
        self as i32
    }

    pub(crate) fn from_number(n: i32) -> Option<Self> {
        TOOLS.iter().map(|i| i.tool).find(|t| t.number() == n)
    }

    pub(crate) fn info(self) -> &'static ToolInfo {
        TOOLS
            .iter()
            .find(|i| i.tool == self)
            .unwrap_or(&TOOLS[0])
    }
}

/// The visible buttons in toolbar order, from the `buttons=` value of `flameshot.ini` (a list of
/// tool numbers); `None` or an empty value gives the default set (all but the size buttons).
pub(crate) fn visible_buttons(ini_value: Option<&str>) -> Vec<Tool> {
    let listed: Option<Vec<Tool>> = ini_value
        .filter(|v| !v.trim().is_empty())
        .map(|v| {
            v.split(',')
                .filter_map(|s| s.trim().parse::<i32>().ok())
                .filter_map(Tool::from_number)
                .collect()
        });
    TOOLS
        .iter()
        .map(|i| i.tool)
        .filter(|t| match &listed {
            Some(list) => list.contains(t),
            None => !matches!(t, Tool::SizeUp | Tool::SizeDown),
        })
        .collect()
}

/// The `buttons=` value for these buttons.
pub(crate) fn buttons_value(buttons: &[Tool]) -> String {
    buttons
        .iter()
        .map(|t| t.number().to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

/// A button at its place.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Placed {
    pub(crate) tool: Tool,
    pub(crate) rect: Rect,
}

/// Where the buttons go: around `selection`, inside `screen` (the capture window's area).
/// Returns each button's rectangle in order, and whether they ended up inside the selection
/// because the screen edges left no room around it.
pub(crate) fn layout(selection: Rect, screen: Rect, tools: &[Tool]) -> (Vec<Placed>, bool) {
    let (pos, inside) = place_buttons(selection, screen, tools.len());
    let placed = tools
        .iter()
        .zip(pos)
        .map(|(&tool, (x, y))| Placed { tool, rect: Rect::new(x, y, BUTTON_SIZE, BUTTON_SIZE) })
        .collect();
    (placed, inside)
}

/// The button under the point, if any.
pub(crate) fn hit(placed: &[Placed], x: f32, y: f32) -> Option<Tool> {
    placed.iter().find(|p| p.rect.contains(x, y)).map(|p| p.tool)
}

/// Which sides of the selection are blocked by the screen edges.
#[derive(Default, Clone, Copy)]
struct Blocked {
    right: bool,
    left: bool,
    bottom: bool,
    top: bool,
    one_h: bool,
    both_h: bool,
    all: bool,
}

fn blocked(sel: Rect, screen: Rect) -> Blocked {
    const EXT: f32 = BUTTON_SEP * 2.0 + BUTTON_SIZE;
    let inn = |x: f32, y: f32| screen.contains(x, y);
    let (r, b) = (sel.x + sel.w - 1.0, sel.y + sel.h - 1.0);
    let right = !(inn(r + EXT, b) && inn(r + EXT, sel.y));
    let left = !(inn(sel.x - EXT, b) && inn(sel.x - EXT, sel.y));
    let bottom = !(inn(sel.x, b + EXT) && inn(r, b + EXT));
    let top = !(inn(sel.x, sel.y - EXT) && inn(r, sel.y - EXT));
    let both_h = right && left;
    Blocked { right, left, bottom, top, one_h: right != left, both_h, all: bottom && both_h && top }
}

fn shift(k: usize, reverse: bool) -> f32 {
    let mut s = if k % 2 == 0 {
        BUTTON_EXT * (k / 2) as f32 - 4.0
    } else {
        BUTTON_EXT * ((k - 1) / 2) as f32 + 17.0
    };
    if !reverse {
        s -= BUTTON_SIZE;
    }
    s
}

fn horizontal(pos: &mut Vec<(f32, f32)>, cx: f32, cy: f32, k: usize, ltr: bool) {
    let s = shift(k, ltr);
    let mut x = if ltr { cx - s } else { cx + s };
    for _ in 0..k {
        pos.push((x, cy));
        x += if ltr { BUTTON_EXT } else { -BUTTON_EXT };
    }
}

fn vertical(pos: &mut Vec<(f32, f32)>, cx: f32, cy: f32, k: usize, down: bool) {
    let s = shift(k, down);
    let mut y = if down { cy - s } else { cy + s };
    for _ in 0..k {
        pos.push((cx, y));
        y += if down { BUTTON_EXT } else { -BUTTON_EXT };
    }
}

fn center_x(r: Rect) -> f32 {
    (r.x + (r.w - 1.0) / 2.0).trunc()
}

fn center_y(r: Rect) -> f32 {
    (r.y + (r.h - 1.0) / 2.0).trunc()
}

/// Flameshot's `ButtonHandler::updatePosition`: n buttons go around the selection (bottom, right,
/// top, left), growing a virtual selection ring by ring, and inside it when the screen edges block
/// every side. Returns the top-left corner of each button.
fn place_buttons(selection: Rect, screen: Rect, n: usize) -> (Vec<(f32, f32)>, bool) {
    if n == 0 {
        return (Vec::new(), false);
    }
    let mut pos: Vec<(f32, f32)> = Vec::with_capacity(n);
    let mut sel = selection.intersect(&screen);
    let mut b = blocked(sel, screen);
    // ensureSelectionMinimumSize
    if sel.w < BUTTON_SIZE {
        if !b.left {
            sel.x -= (BUTTON_SIZE - sel.w) / 2.0;
        }
        sel.w = BUTTON_SIZE;
    }
    if sel.h < BUTTON_SIZE {
        if !b.top {
            sel.y -= (BUTTON_SIZE - sel.h) / 2.0;
        }
        sel.h = BUTTON_SIZE;
    }
    let adjust_center = |b: &Blocked, x: f32| {
        if b.left {
            x + 21.0
        } else if b.right {
            x - 21.0
        } else {
            x
        }
    };
    let mut guard = 0;
    while pos.len() < n && guard < 100 {
        guard += 1;
        if b.all {
            // positionButtonsInside: rows from the bottom of the real selection.
            let main = selection.intersect(&screen);
            let per_row = (main.w / BUTTON_EXT) as usize;
            if per_row == 0 {
                break;
            }
            let mut cy = main.y + main.h - 1.0 - BUTTON_EXT;
            while pos.len() < n {
                let k = per_row.min(n - pos.len());
                horizontal(&mut pos, center_x(main), cy, k, true);
                cy -= BUTTON_EXT;
            }
            return (pos, true);
        }
        let per_row = ((sel.w + BUTTON_SEP) / BUTTON_EXT) as usize;
        let per_col = ((sel.h + BUTTON_SEP) / BUTTON_EXT) as usize;
        let extra = (n - pos.len()) as i64 - ((per_row + per_col) * 2) as i64;
        let mut corners = extra.min(4);
        let max_extra: i64 = if b.one_h {
            1
        } else if b.both_h {
            0
        } else {
            2
        };
        let c_top = corners.min(max_extra).max(0) as usize;
        corners -= c_top as i64;
        let c_bottom = corners.min(max_extra).max(0) as usize;
        if !b.bottom {
            let k = (per_row + c_bottom).min(n - pos.len());
            let mut cx = center_x(sel);
            if k > per_row {
                cx = adjust_center(&b, cx);
            }
            horizontal(&mut pos, cx, sel.y + sel.h - 1.0 + BUTTON_SEP, k, true);
        }
        if !b.right && pos.len() < n {
            let k = per_col.min(n - pos.len());
            vertical(&mut pos, sel.x + sel.w - 1.0 + BUTTON_SEP, center_y(sel), k, false);
        }
        if !b.top && pos.len() < n {
            let k = (per_row + c_top).min(n - pos.len());
            let mut cx = center_x(sel);
            if k == 1 + per_row {
                cx = adjust_center(&b, cx);
            }
            horizontal(&mut pos, cx, sel.y - BUTTON_EXT, k, false);
        }
        if !b.left && pos.len() < n {
            let k = per_col.min(n - pos.len());
            vertical(&mut pos, sel.x - BUTTON_EXT, center_y(sel), k, true);
        }
        if pos.len() < n {
            sel = sel.inflate(BUTTON_EXT).intersect(&screen);
        }
        b = blocked(sel, screen);
    }
    while pos.len() < n {
        // Should not happen; keeps every button somewhere.
        pos.push((selection.x, selection.y));
    }
    (pos, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Rect = Rect::new(0.0, 0.0, 1920.0, 1080.0);

    fn overlaps(a: &Rect, b: &Rect) -> bool {
        !a.intersect(b).is_empty()
    }

    #[test]
    fn default_buttons_leave_out_the_size_buttons() {
        let v = visible_buttons(None);
        assert_eq!(v.len(), 19);
        assert!(!v.contains(&Tool::SizeUp));
        assert_eq!(v[0], Tool::Pencil);
    }

    #[test]
    fn ini_value_round_trips_in_toolbar_order() {
        let v = visible_buttons(Some("11, 10, 0, 99"));
        assert_eq!(v, vec![Tool::Pencil, Tool::Copy, Tool::Save]);
        assert_eq!(buttons_value(&v), "0, 10, 11");
    }

    #[test]
    fn buttons_surround_a_selection_without_overlap() {
        let sel = Rect::new(600.0, 300.0, 400.0, 300.0);
        let tools = visible_buttons(None);
        let (placed, inside) = layout(sel, SCREEN, &tools);
        assert!(!inside);
        assert_eq!(placed.len(), tools.len());
        for (i, a) in placed.iter().enumerate() {
            assert!(SCREEN.intersect(&a.rect).w > 0.0);
            assert!(!overlaps(&a.rect, &sel), "{:?} sits on the selection", a.tool);
            for b in &placed[i + 1..] {
                assert!(!overlaps(&a.rect, &b.rect), "{:?} and {:?} overlap", a.tool, b.tool);
            }
        }
    }

    #[test]
    fn full_screen_selection_puts_the_buttons_inside() {
        let tools = visible_buttons(None);
        let (placed, inside) = layout(SCREEN, SCREEN, &tools);
        assert!(inside);
        assert_eq!(placed.len(), tools.len());
        assert!(placed.iter().all(|p| SCREEN.contains(p.rect.x, p.rect.y)));
    }

    #[test]
    fn tiny_selection_in_a_corner_still_places_every_button() {
        let tools = visible_buttons(None);
        let (placed, _) = layout(Rect::new(0.0, 0.0, 10.0, 10.0), SCREEN, &tools);
        assert_eq!(placed.len(), tools.len());
    }

    #[test]
    fn hit_finds_the_button_under_the_point() {
        let (placed, _) = layout(Rect::new(600.0, 300.0, 400.0, 300.0), SCREEN, &[Tool::Copy, Tool::Save]);
        let first = placed[0].rect;
        assert_eq!(hit(&placed, first.x + 1.0, first.y + 1.0), Some(Tool::Copy));
        assert_eq!(hit(&placed, -5.0, -5.0), None);
    }
}
