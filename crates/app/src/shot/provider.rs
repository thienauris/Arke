//! Shot in the command palette: "Capture region", "Capture window", "Scrolling capture",
//! "Scrolling window capture",
//! and, while Windows keeps Print Screen for the Snipping Tool, the row that turns that off.

use std::sync::atomic::{AtomicBool, Ordering};

use gpui::App;
use parking_lot::Mutex;

use crate::launcher::fold::fold;
use crate::launcher::{Icon, Item, Outcome, Provider, chips};

static SNIPPING: AtomicBool = AtomicBool::new(false);
/// The keys as the user set them (window, region, scrolling), for the chips.
static KEYS: Mutex<[String; 3]> = Mutex::new([String::new(), String::new(), String::new()]);

/// Called by the daemon when it reads the keys.
pub(super) fn publish(snipping: bool, keys: [String; 3]) {
    SNIPPING.store(snipping, Ordering::Relaxed);
    *KEYS.lock() = keys;
}

/// The palette source.
pub(crate) struct ShotProvider;

const REGION: &str = "region";
const WINDOW: &str = "window";
const SCROLL: &str = "scroll";
const SCROLL_WINDOW: &str = "scroll-window";
const SNIP: &str = "snipping";

fn rows() -> Vec<(&'static str, &'static str, String, &'static str)> {
    let [window, region, scroll] = KEYS.lock().clone();
    let mut rows = vec![
        (REGION, "Capture region", region, "chup vung region screenshot capture shot man hinh"),
        (WINDOW, "Capture window", window, "chup cua so window screenshot capture shot man hinh"),
        (SCROLL, "Scrolling capture", scroll, "chup cuon trang dai scroll scrolling long page screenshot capture shot"),
        (SCROLL_WINDOW, "Scrolling window capture", String::new(), "chup cuon cua so trang scroll scrolling window faststone screenshot capture shot"),
    ];
    if SNIPPING.load(Ordering::Relaxed) {
        rows.push((
            SNIP,
            "Turn off Snipping Tool on Print Screen",
            String::new(),
            "snipping tool print screen prtsc shot tat",
        ));
    }
    rows
}

impl Provider for ShotProvider {
    fn name(&self) -> &'static str {
        "Shot"
    }

    fn search(&self, query: &str) -> Vec<Item> {
        let q = fold(query.trim());
        if q.is_empty() {
            return Vec::new();
        }
        rows()
            .into_iter()
            .filter(|(_, title, _, kw)| fold(title).contains(&q) || kw.contains(&q))
            .map(|(id, title, key, _)| Item {
                id: id.to_owned(),
                title: title.to_owned(),
                subtitle: "Shot".to_owned(),
                icon: Icon::Glyph("\u{E722}".to_owned()),
                keys: chips(&key),
                action: if id == SNIP { "Turn off" } else { "Capture" }.to_owned(),
                score: 90,
                ..Item::default()
            })
            .collect()
    }

    fn run(&self, item: &Item, cx: &mut App) -> Outcome {
        // The palette closes first (`Outcome::Close`); the capture then starts on a later turn
        // of the foreground executor, so the palette is gone from the picture.
        let id = item.id.clone();
        cx.spawn(async move |cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(250))
                .await;
            cx.update(|cx| match id.as_str() {
                REGION => super::capture_region(cx),
                WINDOW => super::capture_window(cx),
                SCROLL => super::capture_scroll(cx),
                SCROLL_WINDOW => super::capture_scroll_window(cx),
                SNIP => super::turn_off_snipping(cx),
                _ => {}
            });
        })
        .detach();
        Outcome::Close
    }
}
