//! `arke.exe --shot-selftest [report-file]`: checks the annotation editor without opening a
//! window (nothing takes the focus, nothing of the user's is touched): the tool table, the
//! shortcuts, the drawing state machine with undo/redo, and the picture the objects make on a
//! synthetic screenshot. Prints PASS/FAIL, writes the report file when one is named, writes the
//! pictures it made to a temp folder, and exits 0 (pass) or 1 (fail). `cargo test` runs the same checks.

use std::process::ExitCode;
use std::time::Instant;

use image::{Rgba, RgbaImage};

use super::doc::Doc;
use super::geom::{pt, Rc};
use super::object::{adjust, arrow_parts, Object};
use super::raster::{self, Options, View};
use super::tool::{self, Rgb, Shortcut, Tool};

pub(crate) fn run(report: Option<String>) -> ExitCode {
    let dir = std::env::temp_dir().join(format!("arke-shot-selftest-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let started = Instant::now();
    let lines = checks(Some(&dir));
    let ok = lines.iter().all(|l| l.starts_with("ok"));
    let mut text = format!("shot annotation selftest: {}\n{}\ntotal {:?}\npictures: {}\n", if ok { "PASS" } else { "FAIL" }, lines.join("\n"), started.elapsed(), dir.display());
    if let Some(path) = report {
        let _ = std::fs::write(&path, &text);
    }
    text.push('\n');
    print!("{text}");
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn check(out: &mut Vec<String>, name: &str, ok: bool, detail: impl FnOnce() -> String) {
    out.push(if ok { format!("ok   {name}") } else { format!("FAIL {name}: {}", detail()) });
}

/// A screenshot stand-in: a diagonal gradient, so every pixel differs from its neighbours.
fn synthetic(w: u32, h: u32) -> RgbaImage {
    RgbaImage::from_fn(w, h, |x, y| Rgba([(x * 255 / w) as u8, (y * 255 / h) as u8, 160, 255]))
}

fn px(img: &RgbaImage, x: u32, y: u32) -> [u8; 3] {
    let p = img.get_pixel(x, y).0;
    [p[0], p[1], p[2]]
}

fn obj(tool: Tool, a: (f32, f32), b: (f32, f32), color: Rgb, size: i32) -> Object {
    let mut o = Object::new(tool, pt(a.0, a.1), color, size);
    if tool != Tool::Pencil {
        o.pts[1] = pt(b.0, b.1);
    } else {
        o.pts.push(pt(b.0, b.1));
    }
    o
}

pub(crate) fn checks(save_to: Option<&std::path::Path>) -> Vec<String> {
    let mut r = Vec::new();
    tools_and_shortcuts(&mut r);
    state_machine(&mut r);
    pictures(&mut r, save_to);
    r
}

fn tools_and_shortcuts(r: &mut Vec<String>) {
    // Flameshot's numbers, in FlameSharp's button order.
    let codes: Vec<i32> = tool::TOOLS.iter().map(|t| t.tool.code()).collect();
    check(r, "tool numbers", codes == [0, 1, 2, 3, 4, 5, 6, 18, 15, 22, 19, 8, 9, 16, 10, 11, 23, 12, 17, 20, 21], || format!("{codes:?}"));
    check(r, "tool numbers round-trip", tool::TOOLS.iter().all(|t| Tool::from_code(t.tool.code()) == Some(t.tool)), String::new);
    let def = tool::default_buttons();
    check(r, "default buttons are every tool but the size buttons", def.len() == 19 && !def.contains(&Tool::SizeUp), || format!("{}", def.len()));
    let b = tool::parse_buttons("2, 0, 18, 9");
    check(r, "buttons= keeps toolbar order", b == vec![Tool::Pencil, Tool::Arrow, Tool::Text, Tool::Undo], || format!("{b:?}"));
    check(r, "buttons= round-trips", tool::format_buttons(&b) == "0, 2, 18, 9", || tool::format_buttons(&b));

    let ps = Shortcut::parse("Ctrl+Shift+Z");
    check(r, "parse Ctrl+Shift+Z", ps == Some(Shortcut { ctrl: true, shift: true, alt: false, meta: false, key: "z".into() }), || format!("{ps:?}"));
    check(r, "parse Return / Del / Print / F5", Shortcut::parse("Return").map(|s| s.key) == Some("enter".into()) && Shortcut::parse("Del").map(|s| s.key) == Some("delete".into()) && Shortcut::parse("Print").is_some() && Shortcut::parse("F5").map(|s| s.key) == Some("f5".into()), String::new);
    check(r, "parse rejects nonsense", Shortcut::parse("Hyper+Q").is_none() && Shortcut::parse("").is_none() && Shortcut::parse("Ctrl+").is_none(), String::new);
    let lookup = |name: &str| tool::default_shortcut(name).to_string();
    let buttons = tool::default_buttons();
    check(r, "P is the pencil", tool::find_tool_shortcut(&buttons, &lookup, "p", false, false, false, false) == Some(Tool::Pencil), String::new);
    check(r, "Ctrl+Z is undo, Ctrl+Shift+Z is redo", tool::find_tool_shortcut(&buttons, &lookup, "z", true, false, false, false) == Some(Tool::Undo) && tool::find_tool_shortcut(&buttons, &lookup, "z", true, true, false, false) == Some(Tool::Redo), String::new);
    check(r, "a plain Z is nothing", tool::find_tool_shortcut(&buttons, &lookup, "z", false, false, false, false).is_none(), String::new);
    // a hidden drawing tool keeps its key
    let few = vec![Tool::Undo];
    check(r, "hidden drawing tools keep their shortcut", tool::find_tool_shortcut(&few, &lookup, "r", false, false, false, false) == Some(Tool::Rectangle), String::new);
    check(r, "hidden non-drawing tools do not", tool::find_tool_shortcut(&few, &lookup, "s", true, false, false, false).is_none(), String::new);
    check(r, "Space toggles the panel, Del deletes", tool::find_extra_shortcut(&lookup, "space", false, false, false, false) == Some("TYPE_TOGGLE_PANEL") && tool::find_extra_shortcut(&lookup, "delete", false, false, false, false) == Some("TYPE_DELETE_CURRENT_TOOL"), String::new);
    let user = |name: &str| if name == "TYPE_PENCIL" { "Ctrl+P".to_string() } else { tool::default_shortcut(name).to_string() };
    check(r, "a user shortcut replaces the default", tool::find_tool_shortcut(&buttons, &user, "p", true, false, false, false) == Some(Tool::Pencil) && tool::find_tool_shortcut(&buttons, &user, "p", false, false, false, false).is_none(), String::new);

    check(r, "colors", tool::parse_color("#ff8000") == Some(Rgb(255, 128, 0)) && tool::parse_color("#f80") == Some(Rgb(255, 136, 0)) && tool::parse_color("#11223344") == Some(Rgb(0x11, 0x22, 0x33)) && tool::parse_color("red") == Some(Rgb(255, 0, 0)) && tool::parse_color("nope").is_none(), String::new);
    check(r, "color text", tool::color_hex(Rgb(1, 171, 255)) == "#01abff", String::new);
    check(r, "dark / light", tool::is_dark(Rgb(0, 0, 0)) && !tool::is_dark(Rgb(255, 255, 0)), String::new);
    check(r, "default sizes", tool::size_key(Tool::Text).1 == 8 && tool::size_key(Tool::Marker).1 == 5 && tool::size_key(Tool::Pencil).1 == 3, String::new);
}

fn state_machine(r: &mut Vec<String>) {
    let mut d = Doc::new(Rgb(255, 0, 0));
    d.press(Tool::Line);
    check(r, "pressing a tool selects it, again drops it", d.tool == Tool::Line && {
        d.press(Tool::Line);
        d.tool == Tool::None
    }, String::new);
    d.press(Tool::Line);
    // a drag draws a line and one undo step
    d.pointer_down(pt(10.0, 10.0));
    d.pointer_move(pt(50.0, 10.0), false);
    d.pointer_up();
    check(r, "a drag draws a line", d.objs.len() == 1 && d.objs[0].tool == Tool::Line && d.can_undo(), || format!("{}", d.objs.len()));
    // a click without moving draws nothing (an empty line)
    d.pointer_down(pt(70.0, 70.0));
    d.pointer_up();
    check(r, "a click draws no line", d.objs.len() == 1, || format!("{}", d.objs.len()));
    d.do_undo();
    check(r, "undo removes it", d.objs.is_empty() && d.can_redo(), String::new);
    d.do_redo();
    check(r, "redo brings it back", d.objs.len() == 1, String::new);
    // drawing after an undo drops the redo history
    d.do_undo();
    d.pointer_down(pt(0.0, 0.0));
    d.pointer_move(pt(5.0, 5.0), false);
    d.pointer_up();
    check(r, "a new object clears redo", !d.can_redo(), String::new);

    // pencil collects points
    let mut d = Doc::new(Rgb(0, 0, 255));
    d.press(Tool::Pencil);
    d.pointer_down(pt(1.0, 1.0));
    for i in 2..10 {
        d.pointer_move(pt(i as f32, i as f32 * 2.0), false);
    }
    d.pointer_up();
    check(r, "pencil keeps its path", d.objs.len() == 1 && d.objs[0].pts.len() == 9, || format!("{:?}", d.objs.first().map(|o| o.pts.len())));

    // counters number themselves, deleting one renumbers the others and the next
    let mut d = Doc::new(Rgb(255, 0, 0));
    d.press(Tool::Counter);
    for i in 0..3 {
        d.pointer_down(pt(20.0 + 100.0 * i as f32, 20.0));
        d.pointer_up();
    }
    let nums: Vec<i32> = d.objs.iter().map(|o| o.count).collect();
    check(r, "counters count 1, 2, 3", nums == [1, 2, 3] && d.counter == 4, || format!("{nums:?} next {}", d.counter));
    d.delete_object(0);
    let nums: Vec<i32> = d.objs.iter().map(|o| o.count).collect();
    check(r, "deleting a counter renumbers", nums == [1, 2] && d.counter == 3, || format!("{nums:?} next {}", d.counter));
    d.do_undo();
    let nums: Vec<i32> = d.objs.iter().map(|o| o.count).collect();
    check(r, "undoing the delete restores numbers", nums == [1, 2, 3] && d.counter == 4, || format!("{nums:?} next {}", d.counter));

    // with no tool, a press on an object selects it and a drag moves it (one undo step)
    let mut d = Doc::new(Rgb(255, 0, 0));
    d.press(Tool::Rectangle);
    d.pointer_down(pt(100.0, 100.0));
    d.pointer_move(pt(200.0, 160.0), false);
    d.pointer_up();
    d.press(Tool::Rectangle); // tool off
    let took = d.pointer_down(pt(150.0, 130.0));
    d.pointer_move(pt(160.0, 140.0), false);
    d.pointer_move(pt(170.0, 150.0), false);
    d.pointer_up();
    let o = &d.objs[0];
    check(r, "a layer can be grabbed and moved", took && d.selected == Some(0) && (o.a().x - 120.0).abs() < 0.01 && (o.b().y - 180.0).abs() < 0.01, || format!("{:?} {:?}", o.a(), o.b()));
    d.do_undo();
    check(r, "the whole move is one undo step", (d.objs[0].a().x - 100.0).abs() < 0.01, || format!("{:?}", d.objs[0].a()));
    let took = d.pointer_down(pt(900.0, 900.0));
    check(r, "a press on nothing is left to the selection", !took && d.selected.is_none(), String::new);
    d.pointer_up();

    // size and color apply to the selected layer, one undo step each
    let mut d = Doc::new(Rgb(255, 0, 0));
    d.press(Tool::Circle);
    d.pointer_down(pt(50.0, 50.0));
    d.pointer_move(pt(120.0, 100.0), false);
    d.pointer_up();
    d.press(Tool::Circle);
    d.pointer_down(pt(85.0, 50.0));
    d.pointer_up();
    d.tool_size_changed(9);
    d.set_color(Rgb(0, 128, 0));
    check(r, "size and color change the selected layer", d.objs[0].size == 9 && d.objs[0].color == Rgb(0, 128, 0), || format!("{} {:?}", d.objs[0].size, d.objs[0].color));
    d.do_undo();
    d.do_undo();
    check(r, "each change is undoable", d.objs[0].size == 3 && d.objs[0].color == Rgb(255, 0, 0), || format!("{} {:?}", d.objs[0].size, d.objs[0].color));
    d.tool_size_changed(5000);
    check(r, "size is kept in 1..=999", d.size == 999, || format!("{}", d.size));
    d.tool_size_changed(-4);
    check(r, "size never drops under 1", d.size == 1, String::new);

    // each tool remembers its own size, the marker gets its padding
    let mut d = Doc::new(Rgb(255, 255, 0));
    d.press(Tool::Marker);
    check(r, "the marker starts at 5", d.size == 5, || format!("{}", d.size));
    d.pointer_down(pt(0.0, 0.0));
    d.pointer_move(pt(40.0, 0.0), false);
    d.pointer_up();
    check(r, "the marker is padded wider than its size", d.objs[0].size == 5 + 14, || format!("{}", d.objs[0].size));
    d.tool_size_changed(8);
    d.press(Tool::Marker);
    d.press(Tool::Pencil);
    check(r, "the pencil keeps the common size", d.size == 3, || format!("{}", d.size));
    d.press(Tool::Pencil);
    d.press(Tool::Marker);
    check(r, "the marker remembers 8", d.size == 8, || format!("{}", d.size));

    // text: typed, committed, edited with a double click, removed when emptied
    let mut d = Doc::new(Rgb(255, 0, 0));
    d.press(Tool::Text);
    d.pointer_down(pt(30.0, 30.0));
    check(r, "the text tool opens an editor", d.editing.is_some() && d.drag == super::doc::Drag::None, String::new);
    if let Some(e) = d.editing.as_mut() {
        e.text = "Hello there".into();
    }
    d.commit_text();
    check(r, "committed text becomes a layer", d.objs.len() == 1 && d.objs[0].text == "Hello there", String::new);
    d.press(Tool::Text);
    let hit = d.double_click(pt(32.0, 32.0));
    check(r, "a double click edits the text", hit && d.editing.is_some(), String::new);
    if let Some(e) = d.editing.as_mut() {
        e.text.clear();
    }
    d.commit_text();
    check(r, "emptied text removes the layer", d.objs.is_empty(), String::new);
    d.do_undo();
    check(r, "and it can be undone", d.objs.len() == 1 && d.objs[0].text == "Hello there", String::new);

    // layers
    let mut d = Doc::new(Rgb(255, 0, 0));
    for t in [Tool::Line, Tool::Rectangle, Tool::Circle] {
        d.press(t);
        d.pointer_down(pt(10.0, 10.0));
        d.pointer_move(pt(90.0, 70.0), false);
        d.pointer_up();
        d.press(t);
    }
    d.move_layer(0, 1);
    let order: Vec<&str> = d.objs.iter().map(|o| o.tool.info().name).collect();
    check(r, "layers move", order == ["Rectangle", "Line", "Circle"] && d.selected == Some(1), || format!("{order:?}"));
    check(r, "layer labels", d.objs[0].layer_info() == "Rectangle", String::new);
    d.delete_selected();
    check(r, "delete removes the selected layer", d.objs.len() == 2 && d.selected.is_none(), String::new);

    // escape closes the innermost thing first
    let mut d = Doc::new(Rgb(255, 0, 0));
    d.press(Tool::Arrow);
    let first = d.escape();
    let second = d.escape();
    check(r, "escape drops the tool, then lets the capture close", first && d.tool == Tool::None && !second, String::new);

    // wheel
    let mut d = Doc::new(Rgb(255, 0, 0));
    d.press(Tool::Counter);
    d.scroll(true, true);
    d.scroll(true, false);
    check(r, "the wheel sizes the tool, Ctrl+wheel the counter", d.counter == 2 && d.size == 2, || format!("{} {}", d.counter, d.size));

    // geometry
    let a = pt(0.0, 0.0);
    let snapped = adjust(Tool::Line, a, pt(100.0, 7.0));
    check(r, "Ctrl snaps a line to 45° steps", snapped.y == 0.0 && snapped.x == 100.0, || format!("{snapped:?}"));
    let snapped = adjust(Tool::Line, a, pt(60.0, -50.0));
    check(r, "a diagonal stays diagonal", (snapped.x.abs() - snapped.y.abs()).abs() < 0.01, || format!("{snapped:?}"));
    let sq = adjust(Tool::Rectangle, a, pt(80.0, 30.0));
    check(r, "Ctrl makes a rectangle square", (sq.x.abs() - sq.y.abs()).abs() < 0.01, || format!("{sq:?}"));
    check(r, "pixelate is never snapped", adjust(Tool::Pixelate, a, pt(80.0, 30.0)) == pt(80.0, 30.0), String::new);
    let (end, poly) = arrow_parts(pt(0.0, 0.0), pt(100.0, 0.0), 3, false);
    check(r, "an arrow head is a triangle at the tail", poly.len() == 3 && poly[0] == pt(100.0, 0.0) && end.x > 0.0 && end.x < 100.0, || format!("{end:?} {poly:?}"));
    let (_, curved) = arrow_parts(pt(0.0, 0.0), pt(100.0, 0.0), 3, true);
    check(r, "a curved head has more corners", curved.len() > 3, String::new);
    let o = obj(Tool::Line, (0.0, 0.0), (100.0, 0.0), Rgb(0, 0, 0), 4);
    check(r, "hit test: on, near and far from a line", o.hit(pt(50.0, 1.0)) && o.hit(pt(50.0, 8.0)) && !o.hit(pt(50.0, 30.0)), String::new);
    let o = obj(Tool::Pencil, (0.0, 0.0), (10.0, 0.0), Rgb(0, 0, 0), 4);
    check(r, "a one-point pencil is not valid", !Object::new(Tool::Pencil, pt(1.0, 1.0), Rgb(0, 0, 0), 3).valid() && o.valid(), String::new);
}

fn pictures(r: &mut Vec<String>, save_to: Option<&std::path::Path>) {
    let shot = synthetic(400, 300);
    let opts = Options::default();
    let full = Rc { x: 0.0, y: 0.0, w: 400.0, h: 300.0 };
    let red = Rgb(255, 0, 0);

    // line: the middle is the color, far away is the screenshot
    let img = raster::render_crop(&shot, full, 1.0, &[obj(Tool::Line, (20.0, 50.0), (180.0, 50.0), red, 6)], opts);
    check(r, "line: color on the line, screenshot elsewhere", px(&img, 100, 50) == [255, 0, 0] && px(&img, 100, 80) == px(&shot, 100, 80) && px(&img, 100, 44) == px(&shot, 100, 44), || format!("{:?}", px(&img, 100, 50)));
    check(r, "line: width is 6 (3 px each side of the middle)", px(&img, 100, 52) == [255, 0, 0] && px(&img, 100, 47) == [255, 0, 0] && px(&img, 100, 53) == px(&shot, 100, 53) && px(&img, 100, 46) == px(&shot, 100, 46), || format!("{:?} {:?}", px(&img, 100, 52), px(&img, 100, 53)));

    let img = raster::render_crop(&shot, full, 1.0, &[obj(Tool::Marker, (20.0, 100.0), (180.0, 100.0), Rgb(255, 255, 0), 19)], opts);
    let (m, s) = (px(&img, 100, 100), px(&shot, 100, 100));
    check(r, "marker: see-through (35%)", m != s && m[2] < s[2] && m[0] >= s[0], || format!("{m:?} over {s:?}"));

    let img = raster::render_crop(&shot, full, 1.0, &[obj(Tool::Rectangle, (50.0, 50.0), (150.0, 120.0), Rgb(0, 0, 255), 1)], opts);
    check(r, "rectangle: filled", px(&img, 100, 85) == [0, 0, 255] && px(&img, 100, 160) == px(&shot, 100, 160), || format!("{:?}", px(&img, 100, 85)));

    let img = raster::render_crop(&shot, full, 1.0, &[obj(Tool::Circle, (100.0, 100.0), (220.0, 180.0), red, 4)], opts);
    check(r, "circle: a ring, empty inside", px(&img, 160, 100) == [255, 0, 0] && px(&img, 160, 140) == px(&shot, 160, 140), || format!("{:?} {:?}", px(&img, 160, 100), px(&img, 160, 140)));

    let img = raster::render_crop(&shot, full, 1.0, &[obj(Tool::Selection, (100.0, 100.0), (200.0, 180.0), red, 3)], opts);
    check(r, "selection: a frame, empty inside", px(&img, 150, 100) == [255, 0, 0] && px(&img, 150, 140) == px(&shot, 150, 140), || format!("{:?}", px(&img, 150, 100)));

    let img = raster::render_crop(&shot, full, 1.0, &[obj(Tool::Arrow, (50.0, 220.0), (250.0, 220.0), red, 3)], opts);
    check(r, "arrow: shaft and head", px(&img, 120, 220) == [255, 0, 0] && px(&img, 240, 220) == [255, 0, 0] && px(&img, 120, 240) == px(&shot, 120, 240), || format!("{:?} {:?}", px(&img, 120, 220), px(&img, 240, 220)));
    let rev = raster::render_crop(&shot, full, 1.0, &[obj(Tool::Arrow, (50.0, 220.0), (250.0, 220.0), red, 3)], Options { reverse_arrow: true, ..opts });
    check(r, "arrow: reverseArrow flips the head", px(&rev, 70, 214) == [255, 0, 0] && px(&img, 70, 214) == px(&shot, 70, 214), || format!("{:?}", px(&rev, 70, 214)));

    let img = raster::render_crop(&shot, full, 1.0, &[obj(Tool::Pencil, (10.0, 10.0), (60.0, 40.0), red, 4)], opts);
    check(r, "pencil: follows its path", px(&img, 35, 25) == [255, 0, 0], || format!("{:?}", px(&img, 35, 25)));

    let img = raster::render_crop(&shot, full, 1.0, &[obj(Tool::Invert, (200.0, 20.0), (300.0, 80.0), red, 3)], opts);
    let s = px(&shot, 250, 50);
    check(r, "invert: exactly inverted inside, untouched outside", px(&img, 250, 50) == [255 - s[0], 255 - s[1], 255 - s[2]] && px(&img, 250, 90) == px(&shot, 250, 90), || format!("{:?}", px(&img, 250, 50)));

    // pixelate: the area changes, and it comes from the colors around it, never from inside
    let busy = RgbaImage::from_fn(400, 300, |x, y| if (x / 3 + y / 3) % 2 == 0 { Rgba([255, 255, 255, 255]) } else { Rgba([0, 0, 0, 255]) });
    let mut inner = busy.clone();
    for y in 100..180 {
        for x in 100..220 {
            inner.put_pixel(x, y, Rgba([0, 255, 0, 255])); // a secret: pure green inside the area
        }
    }
    let mut p = obj(Tool::Pixelate, (100.0, 100.0), (220.0, 180.0), red, 2);
    p.size = 2;
    let img = raster::render_crop(&inner, Rc { x: 0.0, y: 0.0, w: 400.0, h: 300.0 }, 1.0, &[p], opts);
    let hidden = (100..180).all(|y| (100..220).all(|x| px(&img, x, y) != [0, 255, 0]));
    check(r, "pixelate: the hidden content cannot be recovered", hidden, || "green showed through".into());
    check(r, "pixelate: outside is untouched", px(&img, 90, 140) == px(&inner, 90, 140) && px(&img, 230, 140) == px(&inner, 230, 140), String::new);

    // scale 1.5: a 100 DIP line is 150 px, offset crop
    let shot15 = synthetic(600, 450);
    let crop = Rc { x: 20.0, y: 10.0, w: 200.0, h: 100.0 };
    let img = raster::render_crop(&shot15, crop, 1.5, &[obj(Tool::Line, (30.0, 40.0), (130.0, 40.0), red, 4)], opts);
    // object (80, 40) is at ((80-20)*1.5, (40-10)*1.5) = (90, 45) in the crop
    check(r, "scale 1.5 and a crop: the object lands where it should", img.width() == 300 && img.height() == 150 && px(&img, 90, 45) == [255, 0, 0] && px(&img, 90, 70) == px(&crop_of(&shot15, 30, 15, 300, 150), 90, 70), || format!("{}x{} {:?}", img.width(), img.height(), px(&img, 90, 45)));

    // text and counters need GDI
    let mut t = Object::new(Tool::Text, pt(20.0, 250.0), Rgb(0, 0, 0), 8);
    t.text = "Hello".into();
    let img = raster::render_crop(&shot, full, 1.0, &[t], opts);
    let changed = (250..290).any(|y| (20..90).any(|x| px(&img, x, y) != px(&shot, x, y)));
    check(r, "text: drawn", changed || !cfg!(windows), || "no pixel changed".into());
    let mut c = Object::new(Tool::Counter, pt(300.0, 220.0), red, 1);
    c.count = 7;
    let img = raster::render_crop(&shot, full, 1.0, &[c], opts);
    let ring = (15.0 + 1.0) as u32; // the bubble
    check(r, "counter: a disc in the color, tail-less", px(&img, 300 + ring - 3, 220) == [255, 0, 0] && px(&img, 300, 260) == px(&shot, 300, 260), || format!("{:?}", px(&img, 300 + ring - 3, 220)));

    // everything at once, at a size like a real screen, timed
    let big = synthetic(1920, 1080);
    let all = vec![
        obj(Tool::Pencil, (100.0, 100.0), (400.0, 300.0), red, 5),
        obj(Tool::Line, (100.0, 400.0), (900.0, 450.0), red, 4),
        obj(Tool::Arrow, (200.0, 600.0), (800.0, 700.0), red, 4),
        obj(Tool::Rectangle, (1000.0, 100.0), (1500.0, 300.0), Rgb(0, 0, 255), 2),
        obj(Tool::Circle, (1000.0, 400.0), (1500.0, 700.0), Rgb(0, 160, 0), 5),
        obj(Tool::Marker, (100.0, 800.0), (900.0, 800.0), Rgb(255, 255, 0), 19),
        obj(Tool::Pixelate, (1100.0, 800.0), (1500.0, 1000.0), red, 3),
        obj(Tool::Invert, (1600.0, 800.0), (1800.0, 1000.0), red, 3),
    ];
    let started = Instant::now();
    let img = raster::render_crop(&big, Rc { x: 0.0, y: 0.0, w: 1920.0, h: 1080.0 }, 1.0, &all, opts);
    let took = started.elapsed();
    check(r, "a full screen with 8 objects renders in under 4 s", took.as_secs_f32() < 4.0, || format!("{took:?}"));
    r.push(format!("ok   (1920x1080 with 8 objects took {took:?})"));
    if let Some(dir) = save_to {
        let saved = img.save(dir.join("annot-1080p.png")).is_ok();
        let small = raster::render_crop(&shot, full, 1.0, &[obj(Tool::Arrow, (50.0, 220.0), (250.0, 220.0), red, 3), obj(Tool::Circle, (100.0, 100.0), (220.0, 180.0), red, 4)], opts);
        let saved2 = small.save(dir.join("annot-small.png")).is_ok();
        check(r, "pictures saved as PNG", saved && saved2, || "could not write".into());
    }
}

fn crop_of(img: &RgbaImage, x: u32, y: u32, w: u32, h: u32) -> RgbaImage {
    image::imageops::crop_imm(img, x, y, w, h).to_image()
}

#[cfg(test)]
mod tests {
    #[test]
    fn annotation_editor_selftest() {
        let lines = super::checks(None);
        let failed: Vec<&String> = lines.iter().filter(|l| l.starts_with("FAIL")).collect();
        assert!(failed.is_empty(), "{}", failed.iter().map(|s| s.as_str()).collect::<Vec<_>>().join("\n"));
    }
}

// ------------------------------------------------------------ the editor in a window

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gpui::App;
use gpui_platform::application;

use super::window::{self, Mode};
use crate::shot::{Capture, Region, Source};

static EXPORTED: Mutex<Option<(Tool, RgbaImage)>> = Mutex::new(None);
static WINDOW_PASSED: AtomicBool = AtomicBool::new(false);

/// `arke.exe --shot-editor-selftest [report-file]`: opens the editor on a made-up capture as a
/// sliver in the screen's corner (no focus taken), draws with every drawing tool through the
/// view, picks a color on the wheel, presses Accept, and checks what was painted, what was
/// exported, what was written to flameshot.ini and that the log has no "already borrowed".
/// Run it with its own `LOCALAPPDATA` and `APPDATA` (the config path must say `arke-shot-editor-selftest`).
pub(crate) fn run_window(report: Option<String>) -> ExitCode {
    let started = Instant::now();
    let path = crate::shot::config::with(|c| c.path().to_path_buf());
    if !path.to_string_lossy().contains("arke-shot-editor-selftest") {
        let msg = format!("FAIL: refusing to run on the real flameshot.ini ({}); put APPDATA in a folder named arke-shot-editor-selftest", path.display());
        println!("{msg}");
        if let Some(r) = report {
            let _ = std::fs::write(r, msg);
        }
        return ExitCode::FAILURE;
    }
    crate::crashlog::init();
    window::set_exporter(|t, image, _| {
        if let Ok(mut slot) = EXPORTED.lock() {
            *slot = Some((t, image));
        }
    });
    application().with_assets(crate::assets::Assets).with_quit_mode(gpui::QuitMode::Explicit).run(move |cx: &mut App| {
        cx.spawn(async move |cx| {
            let mut lines: Vec<String> = Vec::new();
            let mut ok = true;
            let monitors = crate::shot::monitors();
            let Some(m) = monitors.first().cloned() else {
                lines.push("FAIL: no monitor".into());
                cx.update(|cx| end_window(cx, report, lines, false, started));
                return;
            };
            let (w, h) = (640u32, 400u32);
            let capture = Capture {
                image: std::sync::Arc::new(synthetic(w, h)),
                region: Region::new(m.bounds.x, m.bounds.y, w as i32, h as i32),
                monitors,
                source: Source::Region,
            };
            let base = capture.image.clone();
            let scale = m.scale();
            let handle = cx.update(|cx| window::open(capture, Mode::Probe, cx));
            let Some(handle) = handle else {
                lines.push("FAIL: the editor window could not be made".into());
                cx.update(|cx| end_window(cx, report, lines, false, started));
                return;
            };
            cx.background_executor().timer(Duration::from_millis(800)).await;
            let d = handle.update(cx, |v, _, _| v.diagnostics()).ok();
            let (lw, lh) = (w as f32 / scale, h as f32 / scale);
            match d {
                Some((vw, vh, renders, _, painted)) => {
                    let sized = (vw - lw).abs() <= 2.0 && (vh - lh).abs() <= 2.0 && renders > 0 && painted > 0;
                    lines.push(format!("window: viewport {vw:.1}x{vh:.1} logical (wanted {lw:.1}x{lh:.1}), {renders} renders, {painted} paints: {}", if sized { "ok" } else { "FAIL (took no size or never painted)" }));
                    ok &= sized;
                }
                None => {
                    lines.push("FAIL: window gone".into());
                    ok = false;
                }
            }
            let painted_before = handle.update(cx, |v, _, _| v.diagnostics().4).unwrap_or(0);
            // draw with every drawing tool, through the view's own state machine
            let red = Tool::Pencil;
            let plan: [(Tool, (f32, f32), (f32, f32)); 8] = [
                (red, (20.0, 20.0), (120.0, 60.0)),
                (Tool::Line, (20.0, 80.0), (150.0, 80.0)),
                (Tool::Arrow, (20.0, 100.0), (150.0, 140.0)),
                (Tool::Rectangle, (180.0, 20.0), (260.0, 70.0)),
                (Tool::Circle, (180.0, 90.0), (260.0, 150.0)),
                (Tool::Marker, (20.0, 160.0), (150.0, 160.0)),
                (Tool::Counter, (300.0, 40.0), (300.0, 40.0)),
                (Tool::Pixelate, (320.0, 100.0), (420.0, 160.0)),
            ];
            let _ = handle.update(cx, |v, _, cx| {
                for (t, a, b) in plan {
                    v.sim_draw(t, pt(a.0, a.1), pt(b.0, b.1), cx);
                }
            });
            cx.background_executor().timer(Duration::from_millis(400)).await;
            let d = handle.update(cx, |v, _, _| v.diagnostics()).ok();
            match d {
                Some((_, _, _, objs, painted)) => {
                    let good = objs == 8 && painted > painted_before;
                    lines.push(format!("draw: {objs} objects, painted {} more times: {}", painted - painted_before.min(painted), if good { "ok" } else { "FAIL" }));
                    ok &= good;
                }
                None => {
                    lines.push("FAIL: window gone after drawing".into());
                    ok = false;
                }
            }
            // undo / redo through the buttons
            let _ = handle.update(cx, |v, _, cx| v.sim_press(Tool::Undo, cx));
            let n = handle.update(cx, |v, _, _| v.doc.objs.len()).unwrap_or(0);
            let _ = handle.update(cx, |v, _, cx| v.sim_press(Tool::Redo, cx));
            let n2 = handle.update(cx, |v, _, _| v.doc.objs.len()).unwrap_or(0);
            lines.push(format!("undo {n}, redo {n2}: {}", if n == 7 && n2 == 8 { "ok" } else { "FAIL" }));
            ok &= n == 7 && n2 == 8;
            // the color wheel: slot 3 of the default palette is yellow
            let _ = handle.update(cx, |v, _, cx| {
                v.sim_wheel(pt(300.0, 250.0), 3, cx);
                v.sim_wheel_release(cx);
            });
            let color = handle.update(cx, |v, _, _| v.doc.color).ok();
            let stored = crate::shot::config::with(|c| c.color("drawColor", "none"));
            let good = color == Some(Rgb(255, 255, 0)) && stored == "#ffff00";
            lines.push(format!("wheel: color {color:?}, flameshot.ini drawColor {stored}: {}", if good { "ok" } else { "FAIL" }));
            ok &= good;
            // a size, as the scroll wheel sets it
            let _ = handle.update(cx, |v, _, cx| {
                v.doc.press(Tool::Line);
                v.doc.scroll(true, false);
                v.doc.scroll(true, false);
                cx.emit(super::view::AnnotEvent::PrefsChanged);
            });
            let stored = crate::shot::config::with(|c| c.int("drawThickness", 0, 1, 999));
            lines.push(format!("size: drawThickness {stored}: {}", if stored == 5 { "ok" } else { "FAIL (wanted 5)" }));
            ok &= stored == 5;
            // Accept: the editor hands over the picture and closes
            let _ = handle.update(cx, |v, _, cx| v.sim_press(Tool::Accept, cx));
            let t = Instant::now();
            let mut got = None;
            while t.elapsed() < Duration::from_secs(5) {
                cx.background_executor().timer(Duration::from_millis(50)).await;
                if let Some(x) = EXPORTED.lock().ok().and_then(|mut g| g.take()) {
                    got = Some(x);
                    break;
                }
            }
            match got {
                Some((kind, img)) => {
                    let same = img.width() == (lw * scale).round() as u32 || img.width() == w;
                    let drawn = (0..img.height().min(base.height())).any(|y| (0..img.width().min(base.width())).any(|x| img.get_pixel(x, y) != base.get_pixel(x, y)));
                    lines.push(format!("accept: {kind:?} gave {}x{} (capture {w}x{h}), layers drawn into it: {}", img.width(), img.height(), if same && drawn { "ok" } else { "FAIL" }));
                    ok &= same && drawn && kind == Tool::Accept;
                }
                None => {
                    lines.push("FAIL: accept: no picture exported".into());
                    ok = false;
                }
            }
            cx.background_executor().timer(Duration::from_millis(400)).await;
            let gone = handle.update(cx, |_, _, _| ()).is_err();
            lines.push(format!("window closed after accept: {}", if gone { "ok" } else { "FAIL" }));
            ok &= gone;
            crate::crashlog::flush(Duration::from_millis(500));
            let log = crate::paths::log_file().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
            let borrowed = log.lines().filter(|l| l.contains("already borrowed")).count();
            lines.push(format!("log: {borrowed} lines with \"already borrowed\""));
            ok &= borrowed == 0;
            cx.update(|cx| end_window(cx, report, lines, ok, started));
        })
        .detach();
    });
    if WINDOW_PASSED.load(Ordering::Relaxed) { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

fn end_window(cx: &mut App, report: Option<String>, mut lines: Vec<String>, ok: bool, started: Instant) {
    lines.push(format!("total {:?}", started.elapsed()));
    let text = format!("shot editor selftest: {}\n{}\n", if ok { "PASS" } else { "FAIL" }, lines.join("\n"));
    println!("{text}");
    if let Some(path) = report {
        let _ = std::fs::write(path, &text);
    }
    WINDOW_PASSED.store(ok, Ordering::Relaxed);
    cx.quit();
}
