//! `arke.exe --shot-selftest-scroll-real <report>`: the scrolling capture of a real program, for
//! trying a page by hand. `ARKE_SCROLL_REAL` says what: `x,y,w,h` (a region, physical pixels) or
//! `pick:x,y` (what "Scrolling window capture" would take at that point). The picture is saved as
//! `<report>.png`; with `ARKE_SCROLL_FRAMES=<folder>` every frame is saved there too, for the
//! stitcher self-test. Moves the real mouse: run it when nobody is using the machine.

use std::path::PathBuf;
use std::process::ExitCode;

use image::RgbaImage;

use super::driver::{self, Handle, Options, Pushed, Sink};
use super::pick;
use super::stitch::Stitcher;
use crate::shot::Region;

struct Kept {
    inner: Stitcher,
    folder: Option<PathBuf>,
    frames: u32,
}

impl Sink for Kept {
    fn push(&mut self, frame: &RgbaImage) -> Pushed {
        if let Some(folder) = &self.folder {
            let _ = frame.save(folder.join(format!("{:03}.png", self.frames)));
        }
        self.frames += 1;
        Sink::push(&mut self.inner, frame)
    }

    fn height(&self) -> u32 {
        self.inner.height()
    }
}

pub(crate) fn run(report: Option<String>) -> ExitCode {
    let Some(report) = report else {
        eprintln!("a report file is needed");
        return ExitCode::FAILURE;
    };
    let (ok, text) = match capture(&report) {
        Ok(text) => (true, text),
        Err(text) => (false, format!("FAIL: {text}")),
    };
    println!("{text}");
    let _ = std::fs::write(report, format!("{text}\n"));
    if ok { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

fn capture(report: &str) -> Result<String, String> {
    let what = std::env::var("ARKE_SCROLL_REAL").map_err(|_| "ARKE_SCROLL_REAL is not set".to_owned())?;
    let numbers = |text: &str| -> Vec<i32> { text.split(',').filter_map(|n| n.trim().parse().ok()).collect() };
    let mut said = String::new();
    let region = if let Some(point) = what.strip_prefix("pick:") {
        let [x, y] = numbers(point)[..] else { return Err(format!("bad point {point:?}")) };
        let found = pick::at(x, y).ok_or("nothing to scroll there")?;
        said = format!("picked at {x},{y}: {:?} ({})\n", found.region, found.how);
        found.region
    } else {
        let [x, y, w, h] = numbers(&what)[..] else { return Err(format!("bad region {what:?}")) };
        Region::new(x, y, w, h)
    };
    let folder = std::env::var_os("ARKE_SCROLL_FRAMES").map(PathBuf::from);
    if let Some(folder) = &folder {
        std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    }
    let sink = Kept { inner: Stitcher::new(), folder, frames: 0 };
    let out = driver::run_on_screen(region, None, &Options::default(), sink, &Handle::default())
        .map_err(|e| format!("{said}the capture could not start: {e:?}"))?;
    let columns = out.stitcher.inner.scrolling_columns();
    let picture = out.stitcher.inner.finish();
    let png = format!("{report}.png");
    picture.save(&png).map_err(|e| e.to_string())?;
    Ok(format!(
        "{said}region {region:?}: {:?}, {} frames, scrolling columns {columns:?}, picture {}x{} -> {png}",
        out.stop,
        out.frames,
        picture.width(),
        picture.height()
    ))
}
