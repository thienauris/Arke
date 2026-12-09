//! Shot: Arke's screenshot tool, ported from FlameSharp (owner's own project).
//!
//! This file is the front door other parts plug into:
//! - [`Request`] is what a capture is asked to do (the same options as `flameshot gui`).
//! - [`set_handlers`] is where the capture window (another part) registers what runs on a
//!   request. Until it does, a key press or menu item only logs.
//! - [`capture_region`], [`capture_window`] and [`run_args`] are what the tray, the command
//!   palette, the keys and the command line call.
//!
//! `daemon.rs` owns the global keys, `cli.rs` the command line (`arke.exe gui -c ...`),
//! `config.rs` is `flameshot.ini`, `keys.rs` pausing the keys while one is recorded,
//! `selftest.rs` + `daemon_check.rs` are `arke.exe --shot-selftest`.

pub(crate) mod cli;
pub(crate) mod config;
mod daemon;
mod daemon_check;
pub(crate) mod keys;
mod provider;
mod selftest;

pub(crate) use daemon::{init, observe_status, snipping_warning, status, turn_off_snipping};
pub(crate) use provider::ShotProvider;
pub(crate) use selftest::{ARG as SELFTEST_ARG, run as run_selftest};

use std::path::PathBuf;
use std::sync::OnceLock;

use gpui::App;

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
}

/// A region as the command line gives it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Region {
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
    pub(crate) region: Option<Region>,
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

/// Region capture (`Ctrl+Print`, tray, palette).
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
