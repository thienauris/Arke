//! The window of a finished scrolling capture: an ordinary window (move, resize, maximise) with
//! the annotation editor in its long-picture form. Copy / Enter, Save and Pin end it like the
//! overlay's buttons do; Esc closes it.

use std::sync::Arc;

use gpui::AppContext as _;
use gpui::{AnyWindowHandle, App, AsyncApp, TitlebarOptions, WindowBounds, WindowHandle, WindowOptions, px, size};
use image::RgbaImage;

use crate::shot::annot::geom::Rc;
use crate::shot::annot::raster;
use crate::shot::annot::tool::Tool;
use crate::shot::annot::view::{AnnotEvent, AnnotView, Tile, tiles};
use crate::shot::annot::window::{self as annot_window, doc_from_config, place, save_prefs};
use crate::shot::{MonitorInfo, config, export, overlay, pin, wire};

/// How the window is put up.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Mode {
    Foreground,
    /// The self-test: no focus taken.
    Probe,
}

/// Cuts the picture into textures in the background, then opens the window.
pub(crate) fn open(image: Arc<RgbaImage>, monitor: MonitorInfo, cx: &mut App) {
    cx.spawn(async move |cx| {
        let source = Arc::clone(&image);
        let strips = cx.background_executor().spawn(async move { tiles(&source) }).await;
        cx.update(|cx| {
            let _ = open_ready(image, strips, &monitor, Mode::Foreground, cx);
        });
    })
    .detach();
}

/// The window's size, logical: the picture's width with some room (and never narrower than the
/// bar of tools), most of the screen's height. The picture's size is in the title.
pub(crate) fn window_size(image_width: u32, work: (i32, i32), scale: f32) -> (f32, f32) {
    let (ww, wh) = (work.0 as f32 / scale, work.1 as f32 / scale);
    let w = (image_width as f32 / scale + 60.0).max(920.0).min(ww * 0.9);
    let h = (wh * 0.85).max(400.0).min(wh);
    (w, h)
}

/// Opens the window for a picture already cut into `strips`.
pub(crate) fn open_ready(
    image: Arc<RgbaImage>,
    strips: Vec<Tile>,
    monitor: &MonitorInfo,
    mode: Mode,
    cx: &mut App,
) -> Option<WindowHandle<AnnotView>> {
    let scale = monitor.scale();
    let (w, h) = window_size(image.width(), (monitor.work.w, monitor.work.h), scale);
    let title = format!("Shot — scrolling capture {} × {}", image.width(), image.height());
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::centered(None, size(px(w), px(h)), cx)),
        titlebar: Some(TitlebarOptions { title: Some(title.into()), ..Default::default() }),
        focus: mode == Mode::Foreground,
        // The self-test shows it itself, at the screen's corner.
        show: mode == Mode::Foreground,
        ..Default::default()
    };
    let at = (monitor.work.x + 40, monitor.work.y + 40);
    let handle = cx
        .open_window(options, move |window, cx| {
            let any: AnyWindowHandle = window.window_handle();
            let (doc, buttons, palette, opts) = doc_from_config();
            let lookup: Box<dyn Fn(&str) -> String> = Box::new(|name| config::with(|c| c.shortcut(name)));
            cx.new(|cx| {
                let mut view = AnnotView::new_long(image, strips, scale, doc, buttons, lookup, cx);
                view.palette = palette;
                view.opts = opts;
                cx.subscribe_self(move |this: &mut AnnotView, ev: &AnnotEvent, cx| match ev {
                    AnnotEvent::PrefsChanged => save_prefs(this),
                    AnnotEvent::Leave(t) => {
                        if *t != Tool::Exit {
                            finish(*t, this, at, cx);
                        }
                        cx.defer(move |cx| {
                            let _ = any.update(cx, |_, window, _| window.remove_window());
                        });
                    }
                    AnnotEvent::Action(_) | AnnotEvent::Unhandled(_) => {}
                })
                .detach();
                view
            })
        })
        .inspect_err(|err| log::warn!("shot: cannot make the editor of the long picture: {err:#}"))
        .ok()?;
    let _ = handle.update(cx, |view, window, cx| {
        if mode == Mode::Probe {
            if let Some(target) = place::target(window) {
                target.show(cx, monitor.bounds, annot_window::Mode::Probe);
            }
        } else {
            window.focus(&gpui::Focusable::focus_handle(view, cx), cx);
            // After a global key or a scroll another program has the foreground.
            if let Some(owner) = crate::explorer::Explorer::owner_from(window) {
                cx.foreground_executor()
                    .spawn(async move { crate::platform::sys::bring_to_front(owner, None) })
                    .detach();
            }
        }
        cx.notify();
    });
    Some(handle)
}

/// Makes the picture with its drawings; run what it returns off the UI thread.
pub(crate) fn render(view: &AnnotView) -> impl FnOnce() -> Arc<RgbaImage> + Send + use<> {
    let shot = view.screenshot();
    let objs = view.doc.objs.clone();
    let opts = view.opts;
    let scale = view.scale();
    move || {
        if objs.is_empty() {
            return shot;
        }
        let crop = Rc { x: 0.0, y: 0.0, w: shot.width() as f32 / scale, h: shot.height() as f32 / scale };
        Arc::new(raster::render_crop(&shot, crop, scale, &objs, opts))
    }
}

/// Copy / Save / Pin: the picture is made and written off the UI thread.
fn finish(what: Tool, view: &AnnotView, at: (i32, i32), cx: &mut App) {
    let make = render(view);
    cx.spawn(async move |cx: &mut AsyncApp| {
        let image = cx.background_executor().spawn(async move { make() }).await;
        match what {
            Tool::Save => {
                if config::with(|c| c.flag("savePathFixed", false)) {
                    overlay::quick_save(image);
                } else {
                    overlay::save_with_dialog(image, cx).await;
                }
            }
            Tool::Pin => {
                let place = pin::Place::Over { x: at.0, y: at.1 };
                if cx.update(|cx| pin::open((*image).clone(), place, cx).is_err()) {
                    log::warn!("shot: the pin window could not be made");
                }
            }
            _ => {
                let req = export::Request { copy: true, save: export::SaveTo::Nothing };
                export::spawn(image, req, wire::export_settings(), |outcomes| {
                    for o in outcomes {
                        log::info!("shot: {}", o.message());
                    }
                });
            }
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_fits_the_screen() {
        assert_eq!(window_size(1200, (2880, 1740), 1.5).0, 920.0);
        assert_eq!(window_size(1500, (2880, 1740), 1.5).0, 1060.0);
        assert_eq!(window_size(4000, (2880, 1740), 1.5).0, 1728.0);
        let h = window_size(1200, (2880, 1740), 1.5).1;
        assert!((h - 986.0).abs() < 0.1, "{h}");
    }
}
