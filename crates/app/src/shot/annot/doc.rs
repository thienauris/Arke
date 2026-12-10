//! What is drawn on a capture and the state of drawing it: the active tool, color and size,
//! the objects with their undo/redo history, the layer that is selected. No window code: the
//! view feeds it pointer and key events (ported from FlameSharp's capture.go).

use super::geom::{pt, Pt};
use super::object::{adjust, Object, MARKER_PADDING};
use super::tool::{size_key, Rgb, Tool};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Drag {
    None,
    Draw,
    Object,
}

pub struct Doc {
    pub objs: Vec<Object>,
    undo: Vec<Vec<Object>>,
    redo: Vec<Vec<Object>>,
    /// Index in `objs`, or `None`.
    pub selected: Option<usize>,
    pub tool: Tool,
    pub color: Rgb,
    pub size: i32,
    pub counter: i32,
    pub arrow_curved: bool,
    pub bold: bool,
    pub italic: bool,
    pub under: bool,
    pub strike: bool,
    pub undo_limit: usize,
    /// The text being typed (a new object, or a layer being edited).
    pub editing: Option<Object>,
    editing_index: Option<usize>,
    pub drag: Drag,
    pub cur: Option<Object>,
    drag_from: Pt,
    moved: bool,
    snapshotted: bool,
    /// Sizes remembered per kind of tool, as Flameshot does (keyed by `size_key`).
    sizes: Vec<(&'static str, i32)>,
}

impl Default for Doc {
    fn default() -> Self {
        Doc::new(Rgb(255, 0, 0))
    }
}

impl Doc {
    pub fn new(color: Rgb) -> Doc {
        Doc {
            objs: Vec::new(),
            undo: Vec::new(),
            redo: Vec::new(),
            selected: None,
            tool: Tool::None,
            color,
            size: size_key(Tool::None).1,
            counter: 1,
            arrow_curved: false,
            bold: false,
            italic: false,
            under: false,
            strike: false,
            undo_limit: 100,
            editing: None,
            editing_index: None,
            drag: Drag::None,
            cur: None,
            drag_from: pt(0.0, 0.0),
            moved: false,
            snapshotted: false,
            sizes: Vec::new(),
        }
    }

    // --------------------------------------------------------------- history

    /// Saves the current objects before a change (Flameshot's undo stack).
    pub fn snapshot(&mut self) {
        self.undo.push(self.objs.clone());
        if self.undo_limit > 0 && self.undo.len() > self.undo_limit {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn do_undo(&mut self) {
        self.commit_text();
        let Some(prev) = self.undo.pop() else { return };
        let now = std::mem::replace(&mut self.objs, prev);
        self.redo.push(now);
        self.selected = None;
        self.restore_counter();
    }

    pub fn do_redo(&mut self) {
        let Some(next) = self.redo.pop() else { return };
        let now = std::mem::replace(&mut self.objs, next);
        self.undo.push(now);
        self.selected = None;
        self.restore_counter();
    }

    fn restore_counter(&mut self) {
        let n = self.objs.iter().filter(|o| o.tool == Tool::Counter).map(|o| o.count).max().unwrap_or(0);
        self.counter = n + 1;
    }

    pub fn delete_object(&mut self, i: usize) {
        if i >= self.objs.len() {
            return;
        }
        self.snapshot();
        let removed = self.objs.remove(i);
        if removed.tool == Tool::Counter {
            for o in &mut self.objs {
                if o.tool == Tool::Counter && o.count >= removed.count {
                    o.count -= 1;
                }
            }
            self.counter -= 1;
        }
        self.selected = None;
    }

    pub fn delete_selected(&mut self) {
        if let Some(i) = self.selected {
            self.delete_object(i);
        }
    }

    /// Moves layer `i` by `d` places in the list (up the list is -1).
    pub fn move_layer(&mut self, i: usize, d: i32) {
        let j = i as i64 + d as i64;
        if j < 0 || j as usize >= self.objs.len() || i >= self.objs.len() {
            return;
        }
        let j = j as usize;
        self.snapshot();
        self.objs.swap(i, j);
        self.selected = Some(j);
    }

    // ----------------------------------------------------------------- tools

    /// The size `t` starts with, remembered from the last time it was changed.
    pub fn remembered_size(&self, t: Tool) -> i32 {
        let (key, def) = size_key(t);
        self.sizes.iter().find(|(k, _)| *k == key).map(|(_, v)| *v).unwrap_or(def)
    }

    /// Sets the size remembered for `t` (what flameshot.ini's `drawThickness` etc. hold at start).
    pub fn set_remembered_size(&mut self, t: Tool, n: i32) {
        let (key, _) = size_key(t);
        match self.sizes.iter_mut().find(|(k, _)| *k == key) {
            Some(e) => e.1 = n,
            None => self.sizes.push((key, n)),
        }
    }

    /// Sizes to write back to flameshot.ini: (key, value).
    pub fn remembered_sizes(&self) -> Vec<(&'static str, i32)> {
        self.sizes.clone()
    }

    pub fn tool_size_changed(&mut self, n: i32) {
        self.size = n.clamp(1, 999);
        let size = self.size;
        if let Some(i) = self.selected.filter(|i| *i < self.objs.len()) {
            self.snapshot();
            let o = &mut self.objs[i];
            o.size = if o.tool == Tool::Marker { size + MARKER_PADDING } else { size };
        }
        if let Some(e) = self.editing.as_mut() {
            e.size = size;
        }
        let t = self.tool;
        if t != Tool::None {
            self.set_remembered_size(t, size);
        }
    }

    pub fn set_color(&mut self, c: Rgb) {
        self.color = c;
        if let Some(i) = self.selected.filter(|i| *i < self.objs.len()) {
            self.snapshot();
            self.objs[i].color = c;
        }
        if let Some(e) = self.editing.as_mut() {
            e.color = c;
        }
    }

    /// A toolbar button or its shortcut for the tools that change the drawing state.
    /// Returns false for the buttons that leave the editor (copy, save, pin, accept, exit):
    /// the caller handles those.
    pub fn press(&mut self, t: Tool) -> bool {
        self.commit_text();
        match t {
            Tool::Undo => self.do_undo(),
            Tool::Redo => self.do_redo(),
            Tool::SizeUp => self.tool_size_changed(self.size + 1),
            Tool::SizeDown => self.tool_size_changed(self.size - 1),
            Tool::Copy | Tool::Save | Tool::Pin | Tool::Accept | Tool::Exit | Tool::Scroll => return false,
            _ => {
                if self.tool == t {
                    self.tool = Tool::None;
                } else {
                    self.tool = t;
                    self.selected = None;
                    self.size = self.remembered_size(t);
                }
            }
        }
        true
    }

    /// Scroll wheel: tool size, or the counter's next number with Ctrl on the counter tool.
    pub fn scroll(&mut self, up: bool, ctrl: bool) {
        let d = if up { 1 } else { -1 };
        if self.tool == Tool::Counter && ctrl {
            self.counter = (self.counter + d).clamp(1, 999);
            return;
        }
        self.tool_size_changed(self.size + d);
    }

    // ---------------------------------------------------------------- drawing

    /// Starts drawing with the active tool at `p`. Text opens the text editor instead.
    fn start_draw(&mut self, p: Pt) {
        let mut o = Object::new(self.tool, p, self.color, self.size);
        o.arrow_curved = self.arrow_curved;
        match self.tool {
            Tool::Marker => o.size = self.size + MARKER_PADDING,
            Tool::Counter => {
                o.count = self.counter;
                self.counter = (self.counter + 1).min(999);
            }
            Tool::Text => {
                o.bold = self.bold;
                o.italic = self.italic;
                o.under = self.under;
                o.strike = self.strike;
                self.editing = Some(o);
                self.editing_index = None;
                return;
            }
            _ => {}
        }
        self.cur = Some(o);
        self.drag = Drag::Draw;
    }

    /// Ends the text being edited, adding it as a layer when it has text.
    pub fn commit_text(&mut self) {
        let Some(o) = self.editing.take() else { return };
        let idx = self.editing_index.take();
        match idx {
            Some(i) if i < self.objs.len() => {
                if o.text.is_empty() {
                    self.snapshot();
                    self.objs.remove(i);
                } else if o.text != self.objs[i].text || o.color != self.objs[i].color || o.size != self.objs[i].size {
                    self.snapshot();
                    self.objs[i] = o;
                }
            }
            _ => {
                if !o.text.is_empty() {
                    self.snapshot();
                    self.objs.push(o);
                }
            }
        }
    }

    /// Opens the text of layer `i` for editing (double click).
    pub fn edit_text(&mut self, i: usize) {
        self.commit_text();
        if i < self.objs.len() && self.objs[i].tool == Tool::Text {
            self.selected = None;
            self.editing = Some(self.objs[i].clone());
            self.editing_index = Some(i);
        }
    }

    pub fn object_at(&self, p: Pt) -> Option<usize> {
        (0..self.objs.len()).rev().find(|i| self.objs[*i].hit(p))
    }

    /// Whether a double click at `p` opens a text layer for editing.
    pub fn double_click(&mut self, p: Pt) -> bool {
        match self.object_at(p) {
            Some(i) if self.objs[i].tool == Tool::Text && self.tool == Tool::None => {
                self.edit_text(i);
                true
            }
            _ => false,
        }
    }

    /// Pointer pressed at `p`. Returns whether the editor took it (a tool draws, or a layer is
    /// grabbed); when false the capture window treats it as selection handling.
    pub fn pointer_down(&mut self, p: Pt) -> bool {
        self.drag_from = p;
        self.moved = false;
        self.snapshotted = false;
        self.commit_text();
        if self.tool != Tool::None && self.tool != Tool::Move {
            self.start_draw(p);
            return true;
        }
        if self.tool == Tool::None {
            if let Some(i) = self.object_at(p) {
                self.selected = Some(i);
                self.drag = Drag::Object;
                return true;
            }
        }
        self.selected = None;
        false
    }

    pub fn pointer_move(&mut self, p: Pt, ctrl: bool) {
        let d = pt(p.x - self.drag_from.x, p.y - self.drag_from.y);
        if !self.moved && d.x.abs() + d.y.abs() > 3.0 {
            self.moved = true;
        }
        match self.drag {
            Drag::Draw => {
                if let Some(o) = self.cur.as_mut() {
                    if o.tool == Tool::Pencil {
                        o.pts.push(p);
                    } else if ctrl {
                        let a = o.a();
                        o.pts[1] = adjust(o.tool, a, p);
                    } else {
                        o.pts[1] = p;
                    }
                }
            }
            Drag::Object => {
                if !self.moved {
                    return;
                }
                if !self.snapshotted {
                    // the first move: one undo step for the whole drag
                    self.snapshot();
                    self.snapshotted = true;
                }
                if let Some(i) = self.selected.filter(|i| *i < self.objs.len()) {
                    self.objs[i].translate(d);
                }
                self.drag_from = p;
            }
            Drag::None => {}
        }
    }

    pub fn pointer_up(&mut self) {
        if self.drag == Drag::Draw {
            if let Some(o) = self.cur.take() {
                if o.valid() {
                    self.snapshot();
                    self.objs.push(o);
                }
            }
        }
        self.cur = None;
        self.drag = Drag::None;
    }

    /// Escape closes what is open, innermost first. Returns false when nothing was open
    /// (the capture closes then).
    pub fn escape(&mut self) -> bool {
        if self.editing.is_some() {
            self.commit_text();
        } else if self.tool != Tool::None {
            self.tool = Tool::None;
        } else if self.selected.is_some() {
            self.selected = None;
        } else {
            return false;
        }
        true
    }
}
