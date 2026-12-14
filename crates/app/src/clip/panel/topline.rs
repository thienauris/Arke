//! The panel against a white window, as the screen really shows it: nothing dark may be left
//! round the panel, at rest or in any frame of the slide in and out.
//!
//! The panel's window has no pixels of its own outside the shape it draws, so every screen
//! pixel outside that shape must show the white window behind it: the rows above and below the
//! panel, the columns on its free side, and the four corners outside their arcs. Anything
//! darker is a line of the window's frame (Windows 11 draws one along the top edge of a window
//! with a caption-less frame) or a frame that painted its background. The pictures are the real
//! screen, taken with `BitBlt`, so DWM's own drawing is in them.

use std::path::Path;
use std::time::{Duration, Instant};

use gpui::{
    App, AsyncApp, Bounds, Context, IntoElement, Render, Window, WindowBackgroundAppearance,
    WindowBounds, WindowHandle, WindowKind, WindowOptions, div, point, prelude::*, px, size,
};
use image::RgbaImage;

use super::Open;
use crate::settings::{SettingsStore, ThemeMode};
use crate::shot::Region;

/// A pixel counts as the white behind when every colour is at least this.
const WHITE: u8 = 240;
/// Pixels round an arc that anti-aliasing may touch.
const SOFT_EDGE: f32 = 1.5;
/// How far round the panel the pictures reach.
const MARGIN: i32 = 16;
/// How many times slower than usual the slide is made, so that a screen grab (a few ms) gets
/// many frames of it.
const SLOWER: u32 = 6;

struct White;

impl Render for White {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().bg(gpui::white())
    }
}

/// A white window over the whole primary screen, without a frame, behind the panel.
fn white_window(cx: &mut App) -> Option<WindowHandle<White>> {
    let monitor = crate::shot::monitors().into_iter().next()?;
    let scale = monitor.dpi.max(96) as f32 / 96.;
    let at = monitor.bounds;
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            point(px(at.x as f32 / scale), px(at.y as f32 / scale)),
            size(px(at.w as f32 / scale), px(at.h as f32 / scale)),
        ))),
        titlebar: None,
        focus: false,
        show: true,
        kind: WindowKind::PopUp,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Opaque,
        ..Default::default()
    };
    super::winpos::frameless_next();
    cx.open_window(options, |_, cx| cx.new(|_| White)).ok()
}

/// Where the panel is and which side it is on, as the checks need them.
#[derive(Clone, Copy)]
struct Panel {
    rect: (i32, i32, i32, i32),
    right: bool,
    /// The corner radius, in screen pixels.
    radius: f32,
}

/// What a run of pictures found.
#[derive(Default)]
struct Finding {
    frames: usize,
    dark: usize,
    first: Option<(usize, i32, i32, [u8; 4])>,
    /// The first picture with something dark in it.
    bad: Option<RgbaImage>,
}

impl Panel {
    /// The picture's region: the panel and a margin, inside the screen.
    fn region(&self, screen: Region) -> Region {
        let (x, y, w, h) = self.rect;
        let (x0, y0) = ((x - MARGIN).max(screen.x), (y - MARGIN).max(screen.y));
        let (x1, y1) = ((x + w + MARGIN).min(screen.right()), (y + h + MARGIN).min(screen.bottom()));
        Region::new(x0, y0, x1 - x0, y1 - y0)
    }

    /// Whether the screen pixel (`sx`, `sy`) must be the white behind.
    fn must_be_white(&self, sx: i32, sy: i32) -> bool {
        let (x, y, w, h) = self.rect;
        let inside = sx >= x && sx < x + w && sy >= y && sy < y + h;
        if !inside {
            return true;
        }
        // Inside the window, outside the arc of a free corner: the window has nothing there.
        let r = self.radius;
        let cy = [y as f32 + r, (y + h) as f32 - r];
        let cx = if self.right { x as f32 + r } else { (x + w) as f32 - r };
        let (px_, py_) = (sx as f32 + 0.5, sy as f32 + 0.5);
        let in_corner_x = if self.right { px_ < cx } else { px_ > cx };
        if !in_corner_x {
            return false;
        }
        let top = py_ < cy[0];
        let bottom = py_ > cy[1];
        if !top && !bottom {
            return false;
        }
        let centre_y = if top { cy[0] } else { cy[1] };
        let d = ((px_ - cx).powi(2) + (py_ - centre_y).powi(2)).sqrt();
        d > r + SOFT_EDGE
    }

    fn check(&self, picture: &RgbaImage, region: Region, index: usize, found: &mut Finding) {
        found.frames += 1;
        let mut dark_here = 0;
        for (ix, iy, pixel) in picture.enumerate_pixels() {
            let (sx, sy) = (region.x + ix as i32, region.y + iy as i32);
            if self.must_be_white(sx, sy) && pixel.0[..3].iter().any(|c| *c < WHITE) {
                dark_here += 1;
                if found.first.is_none() {
                    found.first = Some((index, sx, sy, pixel.0));
                }
            }
        }
        if dark_here > 0 {
            found.dark += dark_here;
            if found.bad.is_none() {
                found.bad = Some(picture.clone());
            }
        }
    }
}

/// Grabs the screen round the panel again and again for `for_`, checking each picture.
fn watch(panel: Panel, region: Region, for_: Duration) -> Finding {
    let mut found = Finding::default();
    let until = Instant::now() + for_;
    while Instant::now() < until {
        if let Some(picture) = crate::shot::grab_region(region) {
            let index = found.frames;
            panel.check(&picture, region, index, &mut found);
        }
    }
    found
}

fn report(what: &str, found: &Finding, want_frames: usize, dir: &Path) -> (String, bool) {
    let enough = found.frames >= want_frames;
    let clean = found.dark == 0;
    if let Some(bad) = &found.bad {
        let _ = bad.save(dir.join(format!("topline-dark-{}.png", what.replace(' ', "-"))));
    }
    let detail = found.first.map_or(String::new(), |(i, x, y, c)| {
        format!(", first dark pixel in picture {i} at ({x}, {y}) = {c:?}")
    });
    (
        format!(
            "topline {what}: {} pictures{}, {} dark pixels outside the panel{detail}: {}",
            found.frames,
            if enough { "" } else { " (too few)" },
            found.dark,
            if enough && clean { "ok" } else { "FAIL" }
        ),
        enough && clean,
    )
}

/// The top-left (or top-right) corner, blown up so the eye can see single pixels.
fn zoom(picture: &RgbaImage, panel: Panel, region: Region, dir: &Path, name: &str) {
    let (x, y, w, _) = panel.rect;
    let corner_x = if panel.right { x } else { x + w };
    let (cx, cy) = (corner_x - region.x, y - region.y);
    let half = 24;
    let (x0, y0) = ((cx - half).max(0), (cy - half).max(0));
    let width = (2 * half).min(picture.width() as i32 - x0).max(1);
    let height = (2 * half).min(picture.height() as i32 - y0).max(1);
    let crop = image::imageops::crop_imm(picture, x0 as u32, y0 as u32, width as u32, height as u32)
        .to_image();
    let big = image::imageops::resize(
        &crop,
        crop.width() * 12,
        crop.height() * 12,
        image::imageops::FilterType::Nearest,
    );
    if let Err(err) = big.save(dir.join(format!("zoom-{name}.png"))) {
        log::warn!("clip selftest: zoom picture: {err}");
    }
}

async fn pause(ms: u64, cx: &mut AsyncApp) {
    cx.background_executor().timer(Duration::from_millis(ms)).await;
}

/// One side, one theme: warm up to learn where the panel goes, then the slide in, the panel at
/// rest, and the slide out. Returns the lines for the report and whether all passed.
async fn pass(right: bool, dark: bool, dir: &Path, cx: &mut AsyncApp) -> (Vec<String>, bool) {
    let name = format!("{}-{}", if right { "right" } else { "left" }, if dark { "dark" } else { "light" });
    cx.update(|cx| {
        SettingsStore::global(cx).update(cx, |store, cx| {
            store.update(
                |s| s.theme = if dark { ThemeMode::Dark } else { ThemeMode::Light },
                cx,
            );
        });
        super::prefs::update(cx, |s| {
            s.stick_position = if right { "right" } else { "left" }.to_owned();
            s.panel_height = 0.8;
            s.vertical_offset = 0.5;
            s.tutorial_completed = true;
        });
    });
    // Where it goes.
    cx.update(|cx| super::open(Open::Probe, cx));
    pause(1500, cx).await;
    let Some(rect) = cx.update(super::screen_rect) else {
        return (vec![format!("topline {name}: FAIL: the panel is not open")], false);
    };
    cx.update(super::close);
    pause(1500, cx).await;
    let Some(monitor) = crate::shot::monitors().into_iter().next() else {
        return (vec![format!("topline {name}: FAIL: no screen")], false);
    };
    let scale = monitor.dpi.max(96) as f32 / 96.;
    let panel = Panel {
        rect,
        right,
        radius: f32::from(crate::theme::r_12()) * scale,
    };
    let region = panel.region(monitor.bounds);
    let mut lines = Vec::new();
    let mut ok = true;

    // Sliding in: the grabs start a moment before the panel is asked for.
    let watcher = cx
        .background_executor()
        .spawn(async move { watch(panel, region, Duration::from_millis(2600)) });
    pause(150, cx).await;
    cx.update(|cx| super::open(Open::Probe, cx));
    let found = watcher.await;
    let (line, good) = report(&format!("{name} slide in"), &found, 20, dir);
    lines.push(line);
    ok &= good;

    // At rest.
    pause(600, cx).await;
    let rest = crate::shot::grab_region(region);
    match &rest {
        Some(picture) => {
            let mut found = Finding::default();
            panel.check(picture, region, 0, &mut found);
            let (line, good) = report(&format!("{name} at rest"), &found, 1, dir);
            lines.push(line);
            ok &= good;
            if let Err(err) = picture.save(dir.join(format!("topline-{name}.png"))) {
                log::warn!("clip selftest: {err}");
            }
            zoom(picture, panel, region, dir, &name);
        }
        None => {
            lines.push(format!("topline {name} at rest: FAIL: the screen could not be grabbed"));
            ok = false;
        }
    }

    // Sliding out.
    let watcher = cx
        .background_executor()
        .spawn(async move { watch(panel, region, Duration::from_millis(2600)) });
    pause(150, cx).await;
    cx.update(super::close);
    let found = watcher.await;
    let (line, good) = report(&format!("{name} slide out"), &found, 20, dir);
    lines.push(line);
    ok &= good;
    pause(300, cx).await;
    (lines, ok)
}

/// The whole check; the lines are for the report.
pub(super) async fn run(dir: &Path, cx: &mut AsyncApp) -> (Vec<String>, bool) {
    super::slide::slow_down(SLOWER);
    let Some(white) = cx.update(white_window) else {
        return (vec!["topline: FAIL: no white window".to_owned()], false);
    };
    pause(800, cx).await;
    let mut lines = Vec::new();
    let mut ok = true;
    for (right, dark) in [(true, true), (false, true), (true, false)] {
        let (more, good) = pass(right, dark, dir, cx).await;
        lines.extend(more);
        ok &= good;
    }
    cx.update(|cx| {
        let _ = white.update(cx, |_, window, _| window.remove_window());
    });
    super::slide::slow_down(1);
    (lines, ok)
}
