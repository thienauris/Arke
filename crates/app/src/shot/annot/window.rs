//! The editor's window: [`install`] registers it with `shot::set_editor`, so a capture (the
//! overlay's Enter, Print on the window in front) opens straight in the editor. The window shows
//! the captured picture 1:1 where it was taken. The window is made once GPUI hands it over, and
//! put up with Win32 only after GPUI has released its borrow (like `launcher/winpos.rs`); its
//! size is GPUI's own `Window::resize`.
//!
//! Colors, sizes, the arrow style, the buttons and the shortcuts come from flameshot.ini
//! (`shot/config.rs`); a changed color or size is written back.

use std::sync::{Arc, OnceLock};

use gpui::AppContext as _;
use gpui::{AnyWindowHandle, App, Bounds, WindowHandle, WindowKind, WindowOptions, point, px, size};

use super::doc::Doc;
use super::geom::Rc;
use super::tool::{self, Tool, color_hex, parse_color};
use super::view::{AnnotEvent, AnnotView};
use crate::shot::{Capture, config};

/// How the editor is put up.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Mode {
    /// On top, where the capture was taken, takes the focus.
    Foreground,
    /// The self-test: a sliver at the monitor's corner, no focus taken.
    Probe,
}

/// What a finished editing session does with the picture. Copy, Save, Accept and Pin come from
/// the buttons or shortcuts; the export part registers its own handler with [`set_exporter`].
type Exporter = Box<dyn Fn(Tool, image::RgbaImage, &Capture) + Send + Sync>;
static EXPORTER: OnceLock<Exporter> = OnceLock::new();

pub(crate) fn set_exporter(f: impl Fn(Tool, image::RgbaImage, &Capture) + Send + Sync + 'static) {
    let _ = EXPORTER.set(Box::new(f));
}

fn export(kind: Tool, image: image::RgbaImage, capture: &Capture) {
    if let Some(f) = EXPORTER.get() {
        f(kind, image, capture);
        return;
    }
    // No exporter registered: keep the picture as a PNG.
    let dir = std::env::var_os("USERPROFILE")
        .map(|p| std::path::PathBuf::from(p).join("Pictures").join("Screenshots"))
        .unwrap_or_else(std::env::temp_dir);
    let _ = std::fs::create_dir_all(&dir);
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let path = dir.join(format!("Shot-{secs}.png"));
    match image.save(&path) {
        Ok(()) => log::info!("shot: {:?} saved to {}", kind, path.display()),
        Err(err) => log::warn!("shot: could not save {}: {err}", path.display()),
    }
}

/// Makes the editor the one that opens captures. Call once at start-up.
pub(crate) fn install(cx: &mut App) {
    let (tx, rx) = flume::unbounded::<Capture>();
    crate::shot::set_editor(move |capture| {
        let _ = tx.send(capture);
    });
    cx.spawn(async move |cx| {
        while let Ok(capture) = rx.recv_async().await {
            cx.update(|cx| {
                let _ = open(capture, Mode::Foreground, cx);
            });
        }
    })
    .detach();
}

/// The drawing state flameshot.ini asks for.
pub(crate) fn doc_from_config() -> (Doc, Vec<Tool>, Vec<String>, super::raster::Options) {
    config::with(|c| {
        let color = parse_color(&c.color("drawColor", "#ff0000")).unwrap_or(tool::Rgb(255, 0, 0));
        let mut doc = Doc::new(color);
        for t in [Tool::Pencil, Tool::Rectangle, Tool::Marker, Tool::Pixelate, Tool::Counter, Tool::Text] {
            let (key, def) = tool::size_key(t);
            doc.set_remembered_size(t, c.int(key, def, 1, 999));
        }
        doc.size = doc.remembered_size(Tool::None);
        doc.arrow_curved = c.int("arrowStyle", 0, 0, 1) == 1;
        doc.undo_limit = c.int("undoLimit", 100, 0, 999) as usize;
        let buttons: Vec<Tool> = c.buttons().into_iter().filter_map(Tool::from_code).collect();
        let opts = super::raster::Options {
            reverse_arrow: c.flag("reverseArrow", false),
            counter_outline: c.flag("drawCircleCounterOutline", true),
            insecure_pixelate: c.flag("insecurePixelate", false),
        };
        (doc, buttons, c.user_colors(), opts)
    })
}

/// Writes the color and the sizes the user changed back to flameshot.ini.
pub(crate) fn save_prefs(view: &AnnotView) {
    config::with(|c| {
        c.set("drawColor", &color_hex(view.doc.color));
        for (key, n) in view.doc.remembered_sizes() {
            c.set_int(key, n);
        }
        c.set_int("arrowStyle", i32::from(view.doc.arrow_curved));
    });
}

/// Makes the editor window for `capture` and puts it up.
pub(crate) fn open(capture: Capture, mode: Mode, cx: &mut App) -> Option<WindowHandle<AnnotView>> {
    let scale = capture.monitor().map_or(1.0, |m| m.scale());
    let r = capture.region;
    let (lw, lh) = (r.w as f32 / scale, r.h as f32 / scale);
    let options = WindowOptions {
        window_bounds: Some(gpui::WindowBounds::Windowed(Bounds::new(
            point(px(r.x as f32 / scale), px(r.y as f32 / scale)),
            size(px(lw), px(lh)),
        ))),
        titlebar: None,
        focus: false,
        show: false,
        kind: WindowKind::PopUp,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        ..Default::default()
    };
    let capture_monitor = capture.monitor().map(|m| m.bounds);
    let shot = capture.image.clone();
    let for_events = Arc::new(capture.clone());
    let handle = cx
        .open_window(options, move |window, cx| {
            let any: AnyWindowHandle = window.window_handle();
            let (doc, buttons, palette, opts) = doc_from_config();
            let lookup: Box<dyn Fn(&str) -> String> = Box::new(|name| config::with(|c| c.shortcut(name)));
            cx.new(|cx| {
                let mut view = AnnotView::new(shot, scale, doc, buttons, lookup, cx);
                view.palette = palette;
                view.opts = opts;
                let capture = for_events;
                cx.subscribe_self(move |this: &mut AnnotView, ev: &AnnotEvent, cx| match ev {
                    AnnotEvent::PrefsChanged => save_prefs(this),
                    AnnotEvent::Leave(t) => {
                        if *t != Tool::Exit {
                            let crop = Rc { x: 0.0, y: 0.0, w: capture.region.w as f32 / scale, h: capture.region.h as f32 / scale };
                            export(*t, this.export(crop), &capture);
                        }
                        cx.defer(move |cx| {
                            let _ = any.update(cx, |_, window, _| window.remove_window());
                        });
                    }
                    AnnotEvent::Action(name) => log::info!("shot: shortcut {name} is not the editor's"),
                    AnnotEvent::Unhandled(_) => {}
                })
                .detach();
                view
            })
        })
        .inspect_err(|err| log::warn!("shot: cannot make the editor window: {err:#}"))
        .ok()?;
    let _ = handle.update(cx, |view, window, cx| {
        window.resize(size(px(lw), px(lh)));
        if let Some(target) = place::target(window) {
            let anchor = match (mode, capture_monitor) {
                (Mode::Probe, Some(m)) => m,
                _ => r,
            };
            target.show(cx, anchor, mode);
        }
        if mode == Mode::Foreground {
            window.focus(&gpui::Focusable::focus_handle(view, cx), cx);
        }
        cx.notify();
    });
    Some(handle)
}

pub(crate) mod place {
    //! Win32 placement, deferred past GPUI's borrow (see `launcher/winpos.rs`).
    use gpui::{App, Window};

    use super::Mode;
    use crate::shot::Region;

    #[derive(Clone, Copy)]
    pub(crate) struct Target {
        #[cfg_attr(not(windows), allow(dead_code))]
        hwnd: isize,
    }

    pub(crate) fn target(window: &Window) -> Option<Target> {
        #[cfg(windows)]
        {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            match HasWindowHandle::window_handle(window).ok()?.as_raw() {
                RawWindowHandle::Win32(h) => Some(Target { hwnd: h.hwnd.get() }),
                _ => None,
            }
        }
        #[cfg(not(windows))]
        {
            let _ = window;
            None
        }
    }

    impl Target {
        /// Puts the window at `region` (a sliver at the corner of the screen it is on in the
        /// self-test), on top. Its size is GPUI's.
        pub(crate) fn show(self, cx: &App, region: Region, mode: Mode) {
            cx.foreground_executor()
                .spawn(async move { imp::show(self.hwnd, region, mode) })
                .detach();
        }
    }

    #[cfg(windows)]
    mod imp {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{
            HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOSIZE, SWP_SHOWWINDOW, SetForegroundWindow, SetWindowPos,
        };

        use super::{Mode, Region};

        pub(super) fn show(hwnd: isize, region: Region, mode: Mode) {
            let hwnd = HWND(hwnd as *mut _);
            // SAFETY: plain Win32 calls on Arke's own window.
            unsafe {
                if mode == Mode::Probe {
                    // Nearly all of it off the corner of the screen: a window wholly off screen is
                    // treated as hidden and never drawn, a sliver is enough.
                    let _ = SetWindowPos(
                        hwnd,
                        Some(HWND_TOPMOST),
                        region.x + region.w - 24,
                        region.y + region.h - 24,
                        0,
                        0,
                        SWP_SHOWWINDOW | SWP_NOACTIVATE | SWP_NOSIZE,
                    );
                    return;
                }
                let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), region.x, region.y, 0, 0, SWP_SHOWWINDOW | SWP_NOSIZE);
                let _ = SetForegroundWindow(hwnd);
            }
        }
    }

    #[cfg(not(windows))]
    mod imp {
        use super::{Mode, Region};
        pub(super) fn show(_: isize, _: Region, _: Mode) {}
    }
}
