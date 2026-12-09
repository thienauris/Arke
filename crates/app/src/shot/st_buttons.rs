//! `arke.exe --shot-selftest [report-file] [--with-clipboard]`: checks the button layout, the
//! file names and the export (PNG, JPEG, BMP written from a worker thread into a temporary
//! folder, read back and compared). It opens no window and takes no focus. The image clipboard
//! is only touched with `--with-clipboard`, because it replaces what the user has copied.
//! Prints the result, writes it to the report file when one is named, exits 0 (pass) or 1.

use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use image::RgbaImage;

use super::annot::tool::{self, Tool};
use super::buttons::{Rect, layout};
use super::export::{self, ExportSettings, Outcome, Request, SaveTo};
use super::filename::{Stamp, strftime};

pub(crate) const ARG: &str = "--shot-selftest-buttons";

struct Report {
    lines: Vec<String>,
    ok: bool,
}

impl Report {
    fn check(&mut self, what: &str, passed: bool, detail: impl std::fmt::Display) {
        if !passed {
            self.ok = false;
        }
        self.lines
            .push(format!("{} {what}: {detail}", if passed { "ok  " } else { "FAIL" }));
    }
}

pub(crate) fn run(args: Vec<String>) -> ExitCode {
    let with_clipboard = args.iter().any(|a| a == "--with-clipboard");
    let report_path = args.into_iter().find(|a| !a.starts_with("--"));
    let started = Instant::now();
    let mut r = Report { lines: Vec::new(), ok: true };
    layout_checks(&mut r);
    name_checks(&mut r);
    let dir = std::env::temp_dir().join(format!("shot-selftest-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    export_checks(&mut r, &dir, with_clipboard);
    let _ = std::fs::remove_dir_all(&dir);
    r.lines.push(format!("total {:?}", started.elapsed()));
    let text = format!(
        "shot selftest: {}\n{}\n",
        if r.ok { "PASS" } else { "FAIL" },
        r.lines.join("\n")
    );
    println!("{text}");
    if let Some(path) = report_path {
        let _ = std::fs::write(path, &text);
    }
    if r.ok { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

fn layout_checks(r: &mut Report) {
    let screen = Rect::new(0.0, 0.0, 1920.0, 1080.0);
    let tools = tool::default_buttons();
    let cases = [
        ("middle", Rect::new(600.0, 300.0, 400.0, 300.0), false),
        ("corner", Rect::new(0.0, 0.0, 120.0, 80.0), false),
        ("full screen", screen, true),
    ];
    for (name, sel, expect_inside) in cases {
        let (placed, inside) = layout(sel, screen, &tools);
        let on_screen = placed.iter().all(|p| screen.contains(p.rect.x, p.rect.y));
        let distinct = placed.iter().enumerate().all(|(i, a)| {
            placed[i + 1..].iter().all(|b| a.rect.intersect(&b.rect).is_empty())
        });
        r.check(
            &format!("buttons, {name} selection"),
            placed.len() == tools.len() && on_screen && distinct && inside == expect_inside,
            format!("{} placed, inside={inside}, on screen={on_screen}, apart={distinct}", placed.len()),
        );
    }
    let ini = tool::parse_buttons("10, 11, 17, 12");
    r.check(
        "buttons from flameshot.ini",
        ini == vec![Tool::Copy, Tool::Save, Tool::Exit, Tool::Pin],
        format!("{ini:?}"),
    );
}

fn name_checks(r: &mut Report) {
    let t = Stamp { year: 2026, month: 12, day: 9, hour: 15, minute: 4, second: 7, weekday: 3 };
    let got = strftime("%F_%H-%M", t);
    r.check("file name pattern", got == "2026-12-09_15-04", got);
}

fn picture(w: u32, h: u32) -> RgbaImage {
    RgbaImage::from_fn(w, h, |x, y| image::Rgba([(x % 256) as u8, (y % 256) as u8, ((x ^ y) % 256) as u8, 255]))
}

fn export_checks(r: &mut Report, dir: &Path, with_clipboard: bool) {
    let img = Arc::new(picture(1920, 1080));
    for ext in ["png", "jpg", "bmp"] {
        let s = ExportSettings {
            save_path: dir.to_path_buf(),
            save_path_set: true,
            ext: ext.into(),
            pattern: format!("t-{ext}-%S"),
            ..ExportSettings::default()
        };
        let (tx, rx) = mpsc::channel();
        let began = Instant::now();
        export::spawn(Arc::clone(&img), Request { copy: false, save: SaveTo::Folder }, s, move |o| {
            let _ = tx.send(o);
        });
        let returned = began.elapsed();
        let outcomes = rx.recv_timeout(Duration::from_secs(20)).unwrap_or_default();
        let took = began.elapsed();
        let file = outcomes.iter().find_map(|o| o.saved_file().map(Path::to_path_buf));
        let size = file
            .as_deref()
            .and_then(|f| image::image_dimensions(f).ok())
            .unwrap_or_default();
        let bytes = file.as_deref().and_then(|f| std::fs::metadata(f).ok()).map_or(0, |m| m.len());
        r.check(
            &format!("save {ext}"),
            size == (1920, 1080) && returned < Duration::from_millis(50),
            format!("{size:?}, {bytes} bytes, spawn returned in {returned:?}, written in {took:?}"),
        );
    }
    // The same name twice: the second gets a number.
    let s = ExportSettings {
        save_path: dir.to_path_buf(),
        save_path_set: true,
        pattern: "same".into(),
        ..ExportSettings::default()
    };
    let small = picture(32, 32);
    let a = export::run(&small, &Request { copy: false, save: SaveTo::Folder }, &s);
    let b = export::run(&small, &Request { copy: false, save: SaveTo::Folder }, &s);
    let names: Vec<String> = [a, b]
        .iter()
        .flatten()
        .filter_map(|o| o.saved_file().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()))
        .collect();
    r.check("duplicate names", names == ["same.png", "same_1.png"], format!("{names:?}"));
    if with_clipboard {
        let outcomes = export::run(&picture(64, 48), &Request { copy: true, save: SaveTo::Nothing }, &s);
        let copied = outcomes.contains(&Outcome::Copied);
        let size = super::clip::image_size();
        r.check("clipboard image", copied && size == Some((64, 48)), format!("{outcomes:?}, read back {size:?}"));
    } else {
        r.lines.push("skip clipboard image (pass --with-clipboard; it replaces what is copied)".into());
    }
}
