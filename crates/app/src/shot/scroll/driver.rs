//! Drives a scrolling capture: bring the window under the region to the front, go to the top
//! (optional), then scroll, wait until the page stops moving, grab, and hand the frame to the
//! stitcher (`stitch.rs`), until the page ends, the height limit is reached, or Esc.
//!
//! The way of doing it follows ShareX's scrolling capture (`ScrollingCaptureManager`,
//! <https://github.com/ShareX/ShareX>, GPL-3.0): scroll to the top with Home and `WM_VSCROLL`,
//! scroll with the wheel or Page Down, stop when a frame no longer changes.
//!
//! The caller closes (hides) the selection overlay and then calls [`start`]; the driver waits
//! until no window of Arke covers the middle of the region before it grabs anything. Everything
//! runs on its own thread, in physical pixels.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use image::RgbaImage;

use super::stitch::{self, Progress};
use crate::shot::Region;

/// What the stitcher did with a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pushed {
    /// New rows were added.
    Added(u32),
    /// The frame holds nothing new.
    Nothing,
    /// The frame does not overlap what is there: it cannot be placed.
    NoOverlap,
    /// The picture is as tall as it may be.
    Full,
}

/// Where the frames go: [`stitch::Stitcher`]. They come top to bottom, all the same size.
pub(crate) trait Sink {
    fn push(&mut self, frame: &RgbaImage) -> Pushed;
    /// Height of the picture so far, in pixels.
    fn height(&self) -> u32;
}

impl Sink for stitch::Stitcher {
    fn push(&mut self, frame: &RgbaImage) -> Pushed {
        match stitch::Stitcher::push(self, frame.clone()) {
            Progress::Added { rows, .. } => Pushed::Added(rows),
            Progress::Unchanged => Pushed::Nothing,
            Progress::NoOverlap => Pushed::NoOverlap,
            Progress::Full { .. } => Pushed::Full,
        }
    }

    fn height(&self) -> u32 {
        stitch::Stitcher::height(self)
    }
}

/// How the page is scrolled.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Method {
    /// Real wheel input with the pointer in the middle of the region.
    #[default]
    Wheel,
    /// `WM_MOUSEWHEEL` posted to the window in the middle of the region.
    WheelMessage,
    /// The Page Down key. Only for a region about as tall as the window's page.
    PageDown,
    /// The Down arrow key, several times a step.
    ArrowDown,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Options {
    pub(crate) method: Method,
    /// Wheel notches (or arrow presses) per step; `0` picks by the region's height.
    pub(crate) amount: u32,
    /// Go to the top of the page first.
    pub(crate) start_at_top: bool,
    /// Wait after a scroll before the first look at the screen.
    pub(crate) delay: Duration,
    /// Time between two looks; the page is still when both show the same.
    pub(crate) poll: Duration,
    /// A page that never stops moving is taken as it is after this long.
    pub(crate) settle_timeout: Duration,
    /// Stop once the picture is this tall.
    pub(crate) max_height: u32,
    /// Stop after this many scroll steps.
    pub(crate) max_steps: u32,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            method: Method::Wheel,
            amount: 0,
            start_at_top: true,
            delay: Duration::from_millis(200),
            poll: Duration::from_millis(80),
            settle_timeout: Duration::from_millis(2000),
            max_height: stitch::MAX_HEIGHT,
            max_steps: 200,
        }
    }
}

/// Why the capture ended. What was stitched until then is kept in every case.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stop {
    EndOfPage,
    MaxHeight,
    MaxSteps,
    /// Esc, or [`Handle::cancel`].
    Cancelled,
    /// A frame could not be placed (the page jumped further than the region is tall).
    NoOverlap,
    /// The window went away or another one came over the region.
    TargetLost,
    GrabFailed,
}

/// A capture that could not start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Error {
    /// No window of another program under the region.
    NoTarget,
    EmptyRegion,
}

/// A finished capture.
#[derive(Debug)]
pub(crate) struct Outcome<S> {
    pub(crate) stitcher: S,
    pub(crate) stop: Stop,
    /// Frames the stitcher added to.
    pub(crate) frames: u32,
}

/// The screen and the page, as the loop sees them.
pub(crate) trait Io {
    fn grab(&mut self) -> Option<RgbaImage>;
    /// One step down; `false` when the target is lost.
    fn scroll_down(&mut self) -> bool;
    /// A big step up, used to reach the top.
    fn scroll_up(&mut self) -> bool;
    /// Home and "scroll to the top".
    fn jump_to_top(&mut self);
    fn sleep(&mut self, time: Duration);
    fn cancelled(&mut self) -> bool;
}

/// Whether two frames show the same thing. A few pixels may differ (a blinking caret).
pub(crate) fn same(a: &RgbaImage, b: &RgbaImage) -> bool {
    if a.dimensions() != b.dimensions() {
        return false;
    }
    if a.as_raw() == b.as_raw() {
        return true;
    }
    let allowed = (a.width() as usize * a.height() as usize) / 2000;
    let differ = a
        .as_raw()
        .chunks_exact(4)
        .zip(b.as_raw().chunks_exact(4))
        .filter(|(p, q)| p.iter().zip(q.iter()).any(|(x, y)| x.abs_diff(*y) > 8))
        .take(allowed + 1)
        .count();
    differ <= allowed
}

/// Waits until two looks in a row show the same (or the time is up) and returns the frame.
fn settle(io: &mut dyn Io, opts: &Options) -> Result<RgbaImage, Stop> {
    io.sleep(opts.delay);
    if io.cancelled() {
        return Err(Stop::Cancelled);
    }
    let mut last = io.grab().ok_or(Stop::GrabFailed)?;
    let mut waited = Duration::ZERO;
    loop {
        io.sleep(opts.poll);
        if io.cancelled() {
            return Err(Stop::Cancelled);
        }
        let now = io.grab().ok_or(Stop::GrabFailed)?;
        waited += opts.poll.max(Duration::from_millis(1));
        if same(&last, &now) || waited >= opts.settle_timeout {
            return Ok(now);
        }
        last = now;
    }
}

/// Scrolls up until nothing moves any more.
fn to_top(io: &mut dyn Io, opts: &Options) -> Result<(), Stop> {
    io.jump_to_top();
    let mut last = settle(io, opts)?;
    for _ in 0..opts.max_steps {
        if !io.scroll_up() {
            return Err(Stop::TargetLost);
        }
        let now = settle(io, opts)?;
        if same(&last, &now) {
            break;
        }
        last = now;
    }
    Ok(())
}

/// The loop. Returns why it ended and how many frames were added.
pub(crate) fn run(io: &mut dyn Io, opts: &Options, stitcher: &mut dyn Sink) -> (Stop, u32) {
    let mut frames = 0;
    let stop = match capture(io, opts, stitcher, &mut frames) {
        Ok(stop) | Err(stop) => stop,
    };
    (stop, frames)
}

fn capture(io: &mut dyn Io, opts: &Options, stitcher: &mut dyn Sink, frames: &mut u32) -> Result<Stop, Stop> {
    if opts.start_at_top {
        to_top(io, opts)?;
    }
    let mut last = settle(io, opts)?;
    if matches!(stitcher.push(&last), Pushed::Added(_)) {
        *frames += 1;
    }
    for _ in 0..opts.max_steps {
        if stitcher.height() >= opts.max_height {
            return Ok(Stop::MaxHeight);
        }
        if io.cancelled() {
            return Ok(Stop::Cancelled);
        }
        if !io.scroll_down() {
            return Ok(Stop::TargetLost);
        }
        let mut now = settle(io, opts)?;
        let mut pushed = if same(&last, &now) { Pushed::Nothing } else { stitcher.push(&now) };
        if pushed == Pushed::Nothing {
            // The end of the page, or it has not repainted yet: wait and look once more.
            now = settle(io, opts)?;
            pushed = if same(&last, &now) { Pushed::Nothing } else { stitcher.push(&now) };
        }
        match pushed {
            Pushed::Added(_) => *frames += 1,
            Pushed::Nothing => return Ok(Stop::EndOfPage),
            Pushed::NoOverlap => return Ok(Stop::NoOverlap),
            Pushed::Full => return Ok(Stop::MaxHeight),
        }
        last = now;
    }
    Ok(if stitcher.height() >= opts.max_height { Stop::MaxHeight } else { Stop::MaxSteps })
}

/// Cancels a running capture.
#[derive(Clone, Debug, Default)]
pub(crate) struct Handle(Arc<AtomicBool>);

impl Handle {
    pub(crate) fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Captures `region` on a thread of its own and calls `done` there with the result. `window` is
/// the window to scroll, `None` for the one in the middle of the region. The overlay must have
/// been closed (or be closing).
pub(crate) fn start<S: Sink + Send + 'static>(
    region: Region,
    window: Option<isize>,
    options: Options,
    stitcher: S,
    done: impl FnOnce(Result<Outcome<S>, Error>) + Send + 'static,
) -> Handle {
    let handle = Handle::default();
    let cancel = handle.clone();
    let spawned = std::thread::Builder::new()
        .name("shot-scroll".into())
        .spawn(move || done(run_on_screen(region, window, &options, stitcher, &cancel)));
    if let Err(err) = spawned {
        log::warn!("shot: cannot start the scrolling capture thread: {err}");
    }
    handle
}

/// [`start`] on the calling thread, which must not be the UI thread.
pub(crate) fn run_on_screen<S: Sink>(
    region: Region,
    window: Option<isize>,
    options: &Options,
    mut stitcher: S,
    cancel: &Handle,
) -> Result<Outcome<S>, Error> {
    if region.is_empty() {
        return Err(Error::EmptyRegion);
    }
    let mut io = screen::Screen::new(region, window, options, cancel.clone())?;
    let (stop, frames) = run(&mut io, options, &mut stitcher);
    log::info!("shot: scrolling capture ended: {stop:?}, {frames} frames, {} px tall", stitcher.height());
    Ok(Outcome { stitcher, stop, frames })
}

/// Scrolls what is under `region` (physical pixels on the desktop) from its top to its end and
/// returns the stitched picture (what was captured so far when Esc stops it). Blocks: not for the
/// UI thread.
pub(crate) fn scroll_capture(region: Region) -> Result<RgbaImage, String> {
    let out = run_on_screen(region, None, &Options::default(), stitch::Stitcher::new(), &Handle::default())
        .map_err(|err| format!("the scrolling capture could not start: {err:?}"))?;
    if out.frames == 0 {
        return Err(format!("the scrolling capture got no picture: {:?}", out.stop));
    }
    Ok(out.stitcher.finish())
}

#[cfg(windows)]
mod screen {
    use std::time::{Duration, Instant};

    use image::RgbaImage;
    use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
    use windows::Win32::System::Threading::GetCurrentProcessId;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP,
        MOUSEEVENTF_WHEEL, MOUSEINPUT, SendInput, VIRTUAL_KEY, VK_DOWN, VK_ESCAPE, VK_HOME, VK_NEXT, VK_PRIOR,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GA_ROOT, GetAncestor, GetCursorPos, GetWindowThreadProcessId, PostMessageW, SB_TOP, SetCursorPos, WM_MOUSEWHEEL,
        WM_VSCROLL, WindowFromPoint,
    };

    use super::{Error, Handle, Io, Method, Options};
    use crate::shot::Region;

    const NOTCH: i32 = 120;
    /// Notches of one step on the way to the top.
    const UP_NOTCHES: i32 = 10;
    /// Time for the wheel to arrive before the pointer leaves again.
    const WHEEL_TAKEN: Duration = Duration::from_millis(40);

    pub(super) struct Screen {
        region: Region,
        middle: POINT,
        target: isize,
        method: Method,
        amount: u32,
        cancel: Handle,
        /// Where the pointer was, to put it back.
        pointer: Option<POINT>,
    }

    /// The window at `p`, and its top-level window.
    fn at(p: POINT) -> (HWND, HWND) {
        // SAFETY: plain Win32 queries.
        unsafe {
            let child = WindowFromPoint(p);
            let root = GetAncestor(child, GA_ROOT);
            (child, if root.0.is_null() { child } else { root })
        }
    }

    fn own(hwnd: HWND) -> bool {
        if crate::shot::grab::ALLOW_OWN.load(std::sync::atomic::Ordering::Relaxed) {
            return false;
        }
        let mut pid = 0u32;
        // SAFETY: a stack out-parameter; no arguments.
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            pid == GetCurrentProcessId()
        }
    }

    fn escape_pressed() -> bool {
        // SAFETY: no pointers. High bit: down now; low bit: pressed since the last call.
        let state = unsafe { GetAsyncKeyState(i32::from(VK_ESCAPE.0)) };
        state as u16 & 0x8001 != 0
    }

    fn send(inputs: &[INPUT]) -> bool {
        // SAFETY: a slice of fully initialised INPUT structs and their size.
        let sent = unsafe { SendInput(inputs, std::mem::size_of::<INPUT>() as i32) };
        sent as usize == inputs.len()
    }

    fn key(vk: VIRTUAL_KEY) {
        let input = |up: bool| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    dwFlags: if up { KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP } else { KEYEVENTF_EXTENDEDKEY },
                    ..Default::default()
                },
            },
        };
        send(&[input(false), input(true)]);
    }

    impl Screen {
        pub(super) fn new(region: Region, window: Option<isize>, options: &Options, cancel: Handle) -> Result<Self, Error> {
            // Forget an Esc pressed before (the one that may have closed something else).
            let _ = escape_pressed();
            let middle = POINT { x: region.x + region.w / 2, y: region.y + region.h / 2 };
            // The overlay is hidden a moment after it is told to close.
            let started = Instant::now();
            let mut root = at(middle).1;
            while (root.0.is_null() || own(root)) && started.elapsed() < Duration::from_secs(2) {
                std::thread::sleep(Duration::from_millis(30));
                root = at(middle).1;
            }
            let target = match window {
                Some(w) => w,
                None if root.0.is_null() || own(root) => return Err(Error::NoTarget),
                None => root.0 as isize,
            };
            if !crate::platform::windows::raise_window(target) {
                log::warn!("shot: the window to scroll did not come to the front");
            }
            let mut pointer = POINT::default();
            // SAFETY: a stack out-parameter.
            let pointer = unsafe { GetCursorPos(&mut pointer) }.is_ok().then_some(pointer);
            // An amount that leaves a good overlap: a notch is about 100 pixels at 100 %.
            let amount = match options.amount {
                0 if region.h < 500 => 1,
                0 => 2,
                n => n,
            };
            let screen = Self { region, middle, target, method: options.method, amount, cancel, pointer };
            screen.point();
            if at(middle).1.0 as isize != target {
                return Err(Error::NoTarget);
            }
            screen.park();
            Ok(screen)
        }

        fn point(&self) {
            // SAFETY: no pointers.
            let _ = unsafe { SetCursorPos(self.middle.x, self.middle.y) };
        }

        /// Takes the pointer to the region's right edge (a scrollbar or a margin). Left in the
        /// middle it highlights whatever row is under it, another one in every frame, and then
        /// no two frames agree.
        fn park(&self) {
            // SAFETY: no pointers.
            let _ = unsafe { SetCursorPos(self.region.right() - 4, self.middle.y) };
        }

        /// The target is still what is in the middle of the region.
        fn there(&self) -> bool {
            at(self.middle).1.0 as isize == self.target
        }

        /// Positive notches go up, negative down.
        fn wheel(&self, notches: i32) {
            let delta = notches * NOTCH;
            if self.method == Method::WheelMessage {
                let child = at(self.middle).0;
                let wparam = WPARAM(((delta as i16 as u16) as usize) << 16);
                let lparam = LPARAM(((self.middle.y as u16 as u32) << 16 | self.middle.x as u16 as u32) as isize);
                // SAFETY: a posted message with no pointers in it.
                let _ = unsafe { PostMessageW(Some(child), WM_MOUSEWHEEL, wparam, lparam) };
                return;
            }
            self.point();
            send(&[INPUT {
                r#type: INPUT_MOUSE,
                Anonymous: INPUT_0 {
                    mi: MOUSEINPUT { dx: 0, dy: 0, mouseData: delta as u32, dwFlags: MOUSEEVENTF_WHEEL, time: 0, dwExtraInfo: 0 },
                },
            }]);
            std::thread::sleep(WHEEL_TAKEN);
            self.park();
        }
    }

    impl Io for Screen {
        fn grab(&mut self) -> Option<RgbaImage> {
            crate::shot::grab_region(self.region)
        }

        fn scroll_down(&mut self) -> bool {
            if !self.there() {
                return false;
            }
            match self.method {
                Method::Wheel | Method::WheelMessage => self.wheel(-(self.amount as i32)),
                Method::PageDown => key(VK_NEXT),
                Method::ArrowDown => (0..self.amount * 3).for_each(|_| key(VK_DOWN)),
            }
            true
        }

        fn scroll_up(&mut self) -> bool {
            if !self.there() {
                return false;
            }
            match self.method {
                Method::Wheel | Method::WheelMessage => self.wheel(UP_NOTCHES),
                Method::PageDown | Method::ArrowDown => key(VK_PRIOR),
            }
            true
        }

        fn jump_to_top(&mut self) {
            if !self.there() {
                return;
            }
            key(VK_HOME);
            let child = at(self.middle).0;
            // SAFETY: a posted message with no pointers in it.
            let _ = unsafe { PostMessageW(Some(child), WM_VSCROLL, WPARAM(SB_TOP.0 as usize), LPARAM(0)) };
        }

        /// Sleeps in small steps so a short press of Esc is not missed.
        fn sleep(&mut self, time: Duration) {
            let started = Instant::now();
            loop {
                if escape_pressed() {
                    self.cancel.cancel();
                }
                let left = time.saturating_sub(started.elapsed());
                if left.is_zero() || self.cancel.0.load(std::sync::atomic::Ordering::Relaxed) {
                    return;
                }
                std::thread::sleep(left.min(Duration::from_millis(15)));
            }
        }

        fn cancelled(&mut self) -> bool {
            if escape_pressed() {
                self.cancel.cancel();
            }
            self.cancel.0.load(std::sync::atomic::Ordering::Relaxed)
        }
    }

    impl Drop for Screen {
        fn drop(&mut self) {
            if let Some(p) = self.pointer {
                // SAFETY: no pointers.
                let _ = unsafe { SetCursorPos(p.x, p.y) };
            }
        }
    }
}

#[cfg(not(windows))]
mod screen {
    use std::time::Duration;

    use image::RgbaImage;

    use super::{Error, Handle, Io, Options};
    use crate::shot::Region;

    pub(super) struct Screen;

    impl Screen {
        pub(super) fn new(_: Region, _: Option<isize>, _: &Options, _: Handle) -> Result<Self, Error> {
            Err(Error::NoTarget)
        }
    }

    impl Io for Screen {
        fn grab(&mut self) -> Option<RgbaImage> {
            None
        }
        fn scroll_down(&mut self) -> bool {
            false
        }
        fn scroll_up(&mut self) -> bool {
            false
        }
        fn jump_to_top(&mut self) {}
        fn sleep(&mut self, _: Duration) {}
        fn cancelled(&mut self) -> bool {
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A page of `page` rows seen through a frame of `view` rows; row `n` has the value `n`.
    struct Fake {
        page: u32,
        view: u32,
        at: u32,
        step: u32,
        /// Looks left that show the page still moving after a scroll.
        moving: u32,
        shake: u8,
        /// Cancel after this many scrolls down.
        cancel_after: u32,
        downs: u32,
    }

    impl Fake {
        fn new(page: u32, at: u32) -> Self {
            Self { page, view: 100, at, step: 60, moving: 0, shake: 0, cancel_after: u32::MAX, downs: 0 }
        }
    }

    impl Io for Fake {
        fn grab(&mut self) -> Option<RgbaImage> {
            if self.moving > 0 {
                self.moving -= 1;
                self.shake = self.shake.wrapping_add(50);
            } else {
                self.shake = 0;
            }
            let (at, shake) = (self.at, self.shake);
            Some(RgbaImage::from_fn(20, self.view, |_, y| {
                let n = at + y;
                image::Rgba([(n % 256) as u8, (n / 256) as u8, shake, 255])
            }))
        }
        fn scroll_down(&mut self) -> bool {
            self.downs += 1;
            self.moving = 3;
            self.at = (self.at + self.step).min(self.page - self.view);
            true
        }
        fn scroll_up(&mut self) -> bool {
            self.at = self.at.saturating_sub(300);
            true
        }
        fn jump_to_top(&mut self) {}
        fn sleep(&mut self, _: Duration) {}
        fn cancelled(&mut self) -> bool {
            self.downs >= self.cancel_after
        }
    }

    /// Reads the row numbers from the frames.
    #[derive(Default)]
    struct Rows(Vec<u32>);

    impl Sink for Rows {
        fn push(&mut self, frame: &RgbaImage) -> Pushed {
            let row = |y: u32| {
                let p = frame.get_pixel(0, y).0;
                u32::from(p[0]) + 256 * u32::from(p[1])
            };
            if self.0.last().is_some_and(|last| row(0) > last + 1) {
                return Pushed::NoOverlap;
            }
            let before = self.0.len();
            for y in 0..frame.height() {
                if self.0.last().is_none_or(|last| row(y) > *last) {
                    self.0.push(row(y));
                }
            }
            match self.0.len() - before {
                0 => Pushed::Nothing,
                n => Pushed::Added(n as u32),
            }
        }
        fn height(&self) -> u32 {
            self.0.len() as u32
        }
    }

    #[test]
    fn whole_page_from_the_top() {
        let mut io = Fake::new(1000, 500);
        let mut rows = Rows::default();
        let (stop, _) = run(&mut io, &Options::default(), &mut rows);
        assert_eq!(stop, Stop::EndOfPage);
        assert_eq!(rows.0, (0..1000).collect::<Vec<_>>());
    }

    #[test]
    fn from_where_it_is() {
        let mut io = Fake::new(1000, 500);
        let mut rows = Rows::default();
        let opts = Options { start_at_top: false, ..Options::default() };
        assert_eq!(run(&mut io, &opts, &mut rows).0, Stop::EndOfPage);
        assert_eq!(rows.0, (500..1000).collect::<Vec<_>>());
    }

    #[test]
    fn stops_at_the_height_limit() {
        let mut rows = Rows::default();
        let opts = Options { max_height: 300, ..Options::default() };
        assert_eq!(run(&mut Fake::new(5000, 0), &opts, &mut rows).0, Stop::MaxHeight);
        assert!((300..400).contains(&rows.height()), "{}", rows.height());
    }

    #[test]
    fn cancel_keeps_what_there_is() {
        let mut io = Fake { cancel_after: 3, ..Fake::new(5000, 0) };
        let mut rows = Rows::default();
        assert_eq!(run(&mut io, &Options::default(), &mut rows).0, Stop::Cancelled);
        assert!(rows.height() >= 100);
    }

    #[test]
    fn a_jump_further_than_the_frame() {
        let mut io = Fake { step: 250, ..Fake::new(5000, 0) };
        let mut rows = Rows::default();
        assert_eq!(run(&mut io, &Options::default(), &mut rows).0, Stop::NoOverlap);
        assert_eq!(rows.height(), 100);
    }

    #[test]
    fn a_few_pixels_may_differ() {
        let a = RgbaImage::new(100, 100);
        let mut b = a.clone();
        for y in 0..5 {
            b.put_pixel(3, y, image::Rgba([255, 255, 255, 255]));
        }
        assert!(same(&a, &b));
        for x in 0..100 {
            b.put_pixel(x, 50, image::Rgba([255, 255, 255, 255]));
        }
        assert!(!same(&a, &b));
    }
}
