//! A history kept in memory, with made-up items: what the self-test draws (EdgeDrop's
//! `shots_test.go`) until the real store is wired in.

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use gpui::App;

use super::entry::{Backend, Content, Entry, FileRef, Part, Picture};

#[derive(Default)]
pub(super) struct Demo {
    items: RefCell<Vec<Entry>>,
}

/// A gradient saved as `name`, as a stand-in for a screenshot.
fn picture(dir: &Path, name: &str, w: u32, h: u32, seed: u8) -> Picture {
    let path = dir.join(name);
    let image = image::RgbaImage::from_fn(w, h, |x, y| {
        image::Rgba([
            (x * 255 / w) as u8,
            seed,
            255 - (y * 255 / h) as u8,
            255,
        ])
    });
    if let Err(err) = image.save(&path) {
        log::warn!("clip: sample picture: {err}");
    }
    Picture {
        id: name.to_owned(),
        preview: Some(path),
        width: w * 4,
        height: h * 4,
        bytes: u64::from(w * h) * 3,
    }
}

fn file(path: &str, bytes: u64) -> FileRef {
    FileRef {
        path: PathBuf::from(path),
        bytes: Some(bytes),
        preview: None,
    }
}

fn text(text: &str) -> Content {
    Content::Text {
        text: text.to_owned(),
        is_url: text.starts_with("http"),
    }
}

impl Demo {
    /// One of each kind, `now` being the time to count back from.
    pub(super) fn sample(dir: &Path, now: i64) -> Self {
        const MIN: i64 = 60_000;
        let contents = [
            (0, 1, false, text("Anh ơi, bản build mới nằm ở nhánh hd/clip-ui nhé.\nEm gửi ảnh kèm theo, anh xem giúp em khoảng cách giữa các thẻ đã ổn chưa.")),
            (3, 1, false, text("https://github.com/thienauris/Arke/actions")),
            (12, 1, false, Content::Image(picture(dir, "shot-1.png", 320, 150, 90))),
            (25, 3, false, text("#C2410C")),
            (50, 1, false, Content::Files(vec![file(r"D:\Báo cáo\Doanh thu quý 4.xlsx", 48_213)])),
            (120, 1, false, Content::Files(vec![
                file(r"D:\dev\arke\README.md", 12_400),
                file(r"D:\dev\arke\Cargo.toml", 6_100),
                file(r"D:\Ảnh\logo.zip", 2_400_000),
            ])),
            (180, 1, false, Content::Images(vec![
                picture(dir, "shot-2.png", 200, 150, 30),
                picture(dir, "shot-3.png", 200, 150, 160),
                picture(dir, "shot-4.png", 200, 150, 230),
            ])),
            (300, 5, true, text("cargo run --release -p arke-app")),
            (4000, 2, true, text("ten.ban@example.com")),
        ];
        let items = contents
            .into_iter()
            .enumerate()
            .map(|(n, (minutes, hits, pinned, content))| Entry {
                id: format!("demo-{n}"),
                created: now - minutes * MIN,
                hits,
                pinned,
                content,
            })
            .collect();
        Self {
            items: RefCell::new(items),
        }
    }
}

impl Backend for Demo {
    fn items(&self) -> Vec<Entry> {
        self.items.borrow().clone()
    }
    fn paste(&self, id: &str, _: Option<&Part>, _: &mut App) {
        log::info!("clip demo: paste {id}");
    }
    fn copy(&self, id: &str, _: Option<&Part>, _: &mut App) {
        log::info!("clip demo: copy {id}");
    }
    fn remove(&self, id: &str, _: &mut App) {
        self.items.borrow_mut().retain(|e| e.id != id);
    }
    fn set_pinned(&self, id: &str, pinned: bool, _: &mut App) {
        if let Some(e) = self.items.borrow_mut().iter_mut().find(|e| e.id == id) {
            e.pinned = pinned;
        }
    }
    fn clear_unpinned(&self, _: &mut App) {
        self.items.borrow_mut().retain(|e| e.pinned);
    }
    fn split(&self, id: &str, _: &Part, _: &mut App) {
        log::info!("clip demo: split {id}");
    }
    fn merge(&self, source: &str, target: &str, _: &mut App) -> Option<&'static str> {
        log::info!("clip demo: merge {source} into {target}");
        None
    }
    fn add_files(&self, paths: &[PathBuf], _: &mut App) {
        log::info!("clip demo: {} files dropped", paths.len());
    }
    fn begin_drag(&self, id: &str, _: Option<&Part>, _: &mut App) {
        log::info!("clip demo: drag {id}");
    }
    fn open_settings(&self, _: &mut App) {
        log::info!("clip demo: settings");
    }
}
