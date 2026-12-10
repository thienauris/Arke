//! Shot: the screenshot tool (ported from FlameSharp, owner's own project, `capture.go`).
//!
//! This part is *capture*: grab the monitors (`grab.rs`, physical pixels, any DPI), pick what
//! to keep (the foreground window, or a region dragged on a full-screen overlay: `overlay.rs`,
//! with the selection maths in `sel.rs`), and hand a [`Capture`] to whoever edits/exports it.
//!
//! The editor (drawing tools, export, pin) is another part: it registers itself with
//! [`set_editor`], and [`open_editor`] is what the capture, the agent panel and the hotkeys
//! call. Until an editor is registered a capture is saved as a PNG in the pictures folder.

// The editor and the hotkeys that use these come in other parts.
#![allow(dead_code)]

pub(crate) mod annot;


pub(crate) mod cli;
mod daemon;
mod daemon_check;
mod provider;
mod wire;

pub(crate) mod config;
pub(crate) mod keys;
pub(crate) mod pin;
mod st_pin;
mod st_scroll;
pub(crate) mod buttons;
mod st_bar;
mod st_dpi;
pub(crate) mod clip;
pub(crate) mod export;
pub(crate) mod filename;
mod st_buttons;
mod st_e2e;
mod st_daemon;
mod grab;
pub(crate) mod overlay;
pub(crate) mod scroll_ui;
mod st_scroll_ui;
pub(crate) mod sel;
mod st_capture;
pub(crate) mod scroll;
pub(crate) mod selftest;

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use gpui::App;

pub(crate) use daemon::{init, observe_status, snipping_warning, status, turn_off_snipping};
pub(crate) use provider::ShotProvider;
pub(crate) use wire::install as wire_up;


static SERVICES: OnceLock<crate::explorer::Services> = OnceLock::new();

/// The file-system services of this Arke (once, at start): what showing a saved file in a folder
/// window needs.
pub(crate) fn set_services(services: crate::explorer::Services) {
    let _ = SERVICES.set(services);
}

pub(crate) fn services() -> Option<&'static crate::explorer::Services> {
    SERVICES.get()
}

/// Name shown to the user.
pub(crate) const NAME: &str = "Shot";

/// A rectangle in physical pixels (`x`,`y` of the top-left corner).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Region {
    pub(crate) x: i32,
    pub(crate) y: i32,
    pub(crate) w: i32,
    pub(crate) h: i32,
}

impl Region {
    pub(crate) fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }
    pub(crate) fn right(&self) -> i32 {
        self.x + self.w
    }
    pub(crate) fn bottom(&self) -> i32 {
        self.y + self.h
    }
    pub(crate) fn is_empty(&self) -> bool {
        self.w <= 0 || self.h <= 0
    }
    pub(crate) fn contains(&self, px: i32, py: i32) -> bool {
        px >= self.x && px < self.right() && py >= self.y && py < self.bottom()
    }
    /// The part shared with `other` (empty when they do not meet).
    pub(crate) fn intersect(&self, other: &Region) -> Region {
        let x0 = self.x.max(other.x);
        let y0 = self.y.max(other.y);
        let x1 = self.right().min(other.right());
        let y1 = self.bottom().min(other.bottom());
        Region::new(x0, y0, (x1 - x0).max(0), (y1 - y0).max(0))
    }
    pub(crate) fn translate(&self, dx: i32, dy: i32) -> Region {
        Region::new(self.x + dx, self.y + dy, self.w, self.h)
    }
}

/// One monitor on the virtual desktop.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MonitorInfo {
    /// Physical bounds on the virtual desktop.
    pub(crate) bounds: Region,
    /// Physical bounds minus the taskbar.
    pub(crate) work: Region,
    pub(crate) primary: bool,
    /// Effective DPI (96 = 100 %).
    pub(crate) dpi: u32,
}

impl MonitorInfo {
    /// Physical pixels per logical pixel.
    pub(crate) fn scale(&self) -> f32 {
        self.dpi as f32 / 96.0
    }
}

/// How a capture was started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Source {
    /// Print: the window in front.
    ActiveWindow,
    /// Ctrl+Print: a region dragged on the overlay.
    Region,
    /// The whole monitor under the cursor.
    Monitor,
}

/// A finished capture, what the editor gets.
#[derive(Clone)]
pub(crate) struct Capture {
    /// The kept pixels (RGBA, opaque), exactly `region` of the desktop.
    pub(crate) image: Arc<image::RgbaImage>,
    /// Where they came from, in physical pixels on the virtual desktop.
    pub(crate) region: Region,
    /// Every monitor at the moment of capture, primary first.
    pub(crate) monitors: Vec<MonitorInfo>,
    pub(crate) source: Source,
}

impl Capture {
    /// The monitor holding most of the region (the editor opens there).
    pub(crate) fn monitor(&self) -> Option<&MonitorInfo> {
        self.monitors.iter().max_by_key(|m| {
            let i = m.bounds.intersect(&self.region);
            i64::from(i.w) * i64::from(i.h)
        })
    }
}

type Editor = Box<dyn Fn(Capture) + Send + Sync>;
static EDITOR: OnceLock<Editor> = OnceLock::new();

/// Registers the editor (once). It is called on whatever thread finished the capture, so it
/// must hop to the UI thread itself.
pub(crate) fn set_editor(f: impl Fn(Capture) + Send + Sync + 'static) {
    let _ = EDITOR.set(Box::new(f));
}

/// Hands a capture to the editor; with none registered, saves it as a PNG instead.
/// Returns the file written in that case.
pub(crate) fn open_editor(capture: Capture) -> Option<std::path::PathBuf> {
    if let Some(editor) = EDITOR.get() {
        editor(capture);
        return None;
    }
    save_fallback(&capture)
}

fn save_fallback(capture: &Capture) -> Option<std::path::PathBuf> {
    let dir = std::env::var_os("USERPROFILE")
        .map(|p| std::path::PathBuf::from(p).join("Pictures").join("Screenshots"))
        .unwrap_or_else(std::env::temp_dir);
    std::fs::create_dir_all(&dir).ok()?;
    let name = format!("Shot-{}.png", chrono_like_stamp());
    let path = dir.join(name);
    capture.image.save(&path).ok()?;
    Some(path)
}

fn chrono_like_stamp() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    secs.to_string()
}

/// Every monitor, primary first, then left to right (Flameshot's screen order).
pub(crate) fn monitors() -> Vec<MonitorInfo> {
    grab::monitors()
}

/// The screen's pixels in `region` (Clip's self-test pictures its panel with this).
pub(crate) fn grab_region(region: Region) -> Option<image::RgbaImage> {
    grab::grab(region)
}

/// The monitor holding the cursor.
pub(crate) fn monitor_at_cursor() -> Option<MonitorInfo> {
    grab::monitor_at_cursor()
}

/// The window Print captures, read now: call it when the key arrives, before Arke shows
/// anything. The foreground window, or the first one below it when that is Arke's own, the
/// desktop or the taskbar. `None` when there is nothing to capture.
pub(crate) fn foreground_target() -> Option<Target> {
    grab::foreground_target().map(Target)
}

/// A window's class and process, for the log.
pub(crate) fn describe_target(target: Target) -> String {
    grab::describe(target.0)
}

/// A window picked by [`foreground_target`] (its handle).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Target(pub(crate) isize);

/// Physical bounds of the window (no invisible resize border), `None` when it is gone or
/// minimised.
pub(crate) fn window_region(target: Target) -> Option<Region> {
    grab::window_region(target.0)
}

/// Copies `region` of the virtual desktop (physical pixels) into an image. Slow on big areas:
/// call it off the UI thread.
pub(crate) fn grab_region(region: Region) -> Option<image::RgbaImage> {
    grab::grab(region)
}

/// Print: captures `target`, the window that was in front when the key came. Nothing opens; the
/// result goes to the editor.
pub(crate) fn capture_window_of(target: Target) -> Option<Capture> {
    let region = window_region(target)?;
    let monitors = monitors();
    let image = grab::grab(region)?;
    Some(Capture { image: Arc::new(image), region, monitors, source: Source::ActiveWindow })
}

/// The whole monitor under the cursor.
pub(crate) fn capture_monitor() -> Option<Capture> {
    let monitors = monitors();
    let m = monitor_at_cursor()?;
    let image = grab::grab(m.bounds)?;
    Some(Capture { image: Arc::new(image), region: m.bounds, monitors, source: Source::Monitor })
}

/// Ctrl+Print: the selection overlay on the monitor under the cursor.
pub(crate) fn start_region(cx: &mut gpui::App) {
    overlay::start(None, cx);
}

/// What a capture starts from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Mode {
    /// Pick a region with the mouse, then edit (`gui`).
    #[default]
    Region,
    /// The window in front is pre-selected (the Print key).
    ActiveWindow,
    /// One monitor, no editor (`screen`); `None` is the one under the cursor.
    Screen(Option<usize>),
    /// All monitors at once, no editor (`full`).
    Full,
    /// Pick a region, then scroll it into one tall picture (`scroll`).
    Scroll,
    /// Click the window or box to scroll; nothing to drag (`scroll --window`).
    ScrollWindow,
}

/// A region as the command line gives it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CliRegion {
    /// `WxH+X+Y`
    Rect { x: i32, y: i32, w: i32, h: i32 },
    /// `all`
    All,
    /// `screenN`
    Screen(usize),
}

/// What to do with the finished image; flags like Flameshot's tasks.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[expect(clippy::struct_excessive_bools, reason = "one flag per command line option")]
pub(crate) struct Request {
    pub(crate) mode: Mode,
    /// Save (to `path`, or by the configured path/dialog).
    pub(crate) save: bool,
    pub(crate) path: Option<PathBuf>,
    pub(crate) clipboard: bool,
    /// Write the PNG to stdout (only meaningful when run from a command line).
    pub(crate) raw: bool,
    /// Print `WxH+X+Y` (same).
    pub(crate) geometry: bool,
    pub(crate) pin: bool,
    pub(crate) accept_on_select: bool,
    pub(crate) last_region: bool,
    pub(crate) region: Option<CliRegion>,
    /// Milliseconds to wait before capturing.
    pub(crate) delay_ms: u64,
}

/// What the capture and settings parts register.
#[derive(Clone, Copy)]
pub(crate) struct Handlers {
    /// Starts a capture; runs on the UI thread. Never block in it: grab and encode in the
    /// background.
    pub(crate) capture: fn(Request, &mut App),
    /// Opens the Configuration window.
    pub(crate) open_settings: fn(&mut App),
}

static HANDLERS: OnceLock<Handlers> = OnceLock::new();

/// Registers the capture and settings parts (once, at startup).
pub(crate) fn set_handlers(handlers: Handlers) {
    let _ = HANDLERS.set(handlers);
}

/// CliRegion capture (`Ctrl+Print`, tray, palette).
pub(crate) fn capture_region(cx: &mut App) {
    start(Request::default(), cx);
}

/// Capture with the window in front selected (`Print`, tray, palette).
pub(crate) fn capture_window(cx: &mut App) {
    start(
        Request {
            mode: Mode::ActiveWindow,
            ..Request::default()
        },
        cx,
    );
}

/// Scrolling capture: choose a region, then Arke scrolls it (key, tray, palette).
pub(crate) fn capture_scroll(cx: &mut App) {
    start(
        Request {
            mode: Mode::Scroll,
            ..Request::default()
        },
        cx,
    );
}

/// Scrolling capture of whatever the user clicks (tray, palette).
pub(crate) fn capture_scroll_window(cx: &mut App) {
    start(
        Request {
            mode: Mode::ScrollWindow,
            ..Request::default()
        },
        cx,
    );
}

/// Hands a request to the capture part.
pub(crate) fn start(request: Request, cx: &mut App) {
    match HANDLERS.get() {
        Some(h) => (h.capture)(request, cx),
        None => log::warn!("shot: no capture handler registered yet ({:?})", request.mode),
    }
}

/// The command line a `shot` API call carries (`gui -c`, `screen -n 1`, `config`).
pub(crate) fn run_args(cx: &mut App, args: &[String]) {
    match cli::parse(args) {
        Ok(cli::Command::Capture(request)) => start(request, cx),
        Ok(cli::Command::Config(_)) => match HANDLERS.get() {
            Some(h) => (h.open_settings)(cx),
            None => log::warn!("shot: no settings handler registered yet"),
        },
        Ok(_) => {}
        Err(err) => log::warn!("shot: bad command line {args:?}: {err}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn region_intersect() {
        let a = Region::new(0, 0, 100, 100);
        assert_eq!(a.intersect(&Region::new(50, 60, 100, 100)), Region::new(50, 60, 50, 40));
        assert!(a.intersect(&Region::new(200, 0, 10, 10)).is_empty());
    }
}
