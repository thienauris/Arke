//! `arke.exe --phone-shots <folder>`: the Phone page (stopped and empty, sharing with items and
//! transfers, the "Not loading on the phone?" help) and Settings > Phone, each dark and light, in
//! a window of its own, saved as pictures so the look can be judged from CI. Never starts the
//! server: the page is in its preview state. Touches none of the user's data: settings go under
//! `<folder>\appdata`.
//! ported from file-transfer-to-android (MIT, ctbot000)

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gpui::{
    AnyView, App, AsyncApp, Bounds, Context, IntoElement, Render, Window,
    WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions, div, point, prelude::*,
    px, size,
};
use gpui_platform::application;

use super::page::PhoneView;
use super::settings::PhoneSettingsView;
use crate::assets::Assets;
use crate::settings::{SettingsStore, ThemeMode};
use crate::theme::{self, UiFont as _};

pub(crate) const ARG: &str = "--phone-shots";

/// The window as the owner's screen shows it (1080p at 150%), as `--gesture-shots` does.
const WIDTH: i32 = 1232;
const HEIGHT: i32 = 720;

static PASSED: AtomicBool = AtomicBool::new(false);

struct Shell {
    view: Option<AnyView>,
}

impl Render for Shell {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .relative()
            .overflow_hidden()
            .bg(theme::paper())
            .ui_font()
            .text_size(theme::fs_14())
            .text_color(theme::text())
            .flex()
            .flex_col()
            .children(self.view.clone())
    }
}

#[derive(Clone, Copy)]
enum Scene {
    Page { sharing: bool, help: bool },
    Settings,
}

const SCENES: [(&str, Scene); 4] = [
    ("page-empty", Scene::Page { sharing: false, help: false }),
    ("page-sharing", Scene::Page { sharing: true, help: false }),
    ("page-help", Scene::Page { sharing: true, help: true }),
    ("settings-phone", Scene::Settings),
];

pub(crate) fn run(out: Option<String>) -> ExitCode {
    crate::crashlog::init();
    crate::platform::sys::refresh_ui_settings();
    rust_i18n::set_locale("en");
    let dir = out.map_or_else(|| std::env::temp_dir().join("phone-shots"), PathBuf::from);
    if let Err(err) = std::fs::create_dir_all(&dir) {
        eprintln!("phone shots: {err}");
        return ExitCode::FAILURE;
    }
    // Settings go beside the pictures, never into the user's.
    // SAFETY: set before any other thread exists.
    unsafe { std::env::set_var("APPDATA", dir.join("appdata")) };
    application()
        .with_assets(Assets)
        .with_quit_mode(gpui::QuitMode::Explicit)
        .run(move |cx: &mut App| {
            crate::platform::sys::sync_ui_settings(cx);
            let store = SettingsStore::init(None, cx);
            crate::commands::init(&store, cx);
            crate::text_input::bind_keys(cx);
            let Some(monitor) = crate::shot::monitors().into_iter().next() else {
                finish(cx, &dir, vec!["FAIL: no monitor".into()], false);
                return;
            };
            let scale = monitor.dpi.max(96) as f32 / 96.;
            let at = monitor.bounds;
            let pct = ((at.w * 100 / WIDTH).min(at.h * 100 / HEIGHT)).clamp(80, 100) as u32;
            let (width, height) = (
                (WIDTH * pct as i32 / 100).min(at.w),
                (HEIGHT * pct as i32 / 100).min(at.h),
            );
            SettingsStore::global(cx).update(cx, |store, cx| store.update(|s| s.ui_scale = pct, cx));
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    point(px(at.x as f32 / scale), px(at.y as f32 / scale)),
                    size(px(width as f32 / scale), px(height as f32 / scale)),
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
            #[cfg(windows)]
            gpui_windows::frameless_next_window();
            let opened = cx.open_window(options, |_, cx| cx.new(|_| Shell { view: None }));
            let Ok(handle) = opened else {
                finish(cx, &dir, vec!["FAIL: the window could not be made".into()], false);
                return;
            };
            let origin = (at.x, at.y, width, height);
            cx.spawn(async move |cx| {
                let mut lines = Vec::new();
                let mut ok = true;
                pause(600, cx).await;
                for dark in [true, false] {
                    cx.update(|cx| {
                        SettingsStore::global(cx).update(cx, |store, cx| {
                            store.update(
                                |s| s.theme = if dark { ThemeMode::Dark } else { ThemeMode::Light },
                                cx,
                            );
                        });
                        let _ = handle.update(cx, |_, window, cx| {
                            crate::workspace::apply_theme(window, cx);
                        });
                    });
                    let mode = if dark { "dark" } else { "light" };
                    for (name, scene) in SCENES {
                        let shown = cx.update(|cx| {
                            handle
                                .update(cx, |shell, window, cx| {
                                    let view: AnyView = match scene {
                                        Scene::Page { sharing, help } => cx
                                            .new(|cx| PhoneView::preview(sharing, help, cx))
                                            .into(),
                                        Scene::Settings => {
                                            cx.new(|cx| PhoneSettingsView::new(window, cx)).into()
                                        }
                                    };
                                    shell.view = Some(view);
                                    cx.notify();
                                })
                                .is_ok()
                        });
                        if !shown {
                            lines.push(format!("{name}-{mode}: FAIL: the window is gone"));
                            ok = false;
                            continue;
                        }
                        pause(900, cx).await;
                        let (line, good) = shoot(&format!("{name}-{mode}"), origin, &dir);
                        lines.push(line);
                        ok &= good;
                    }
                }
                cx.update(|cx| finish(cx, &dir, lines, ok));
            })
            .detach();
        });
    if PASSED.load(Ordering::Relaxed) { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

async fn pause(ms: u64, cx: &mut AsyncApp) {
    cx.background_executor().timer(Duration::from_millis(ms)).await;
}

/// The window's place on the real screen, saved as `<name>.png`.
fn shoot(name: &str, origin: (i32, i32, i32, i32), dir: &Path) -> (String, bool) {
    let picture =
        crate::shot::grab_region(crate::shot::Region::new(origin.0, origin.1, origin.2, origin.3));
    let Some(picture) = picture else {
        return (format!("{name}: FAIL: the screen could not be grabbed"), false);
    };
    let seen: std::collections::HashSet<_> = picture.pixels().step_by(97).map(|p| p.0).collect();
    if let Err(err) = picture.save(dir.join(format!("{name}.png"))) {
        return (format!("{name}: FAIL: saving: {err}"), false);
    }
    let good = seen.len() > 8;
    (format!("{name}: {} colours: {}", seen.len(), if good { "ok" } else { "FAIL" }), good)
}

fn finish(cx: &mut App, dir: &Path, lines: Vec<String>, ok: bool) {
    let text = format!("phone shots: {}\n{}\n", if ok { "PASS" } else { "FAIL" }, lines.join("\n"));
    log::info!("{text}");
    if let Err(err) = std::fs::write(dir.join("report.txt"), &text) {
        log::error!("phone shots: {err}");
    }
    PASSED.store(ok, Ordering::Relaxed);
    cx.quit();
}
