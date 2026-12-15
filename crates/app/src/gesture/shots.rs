//! `arke.exe --gesture-shots <folder>`: opens the Settings "Gestures" page in a window of its own
//! and saves a picture of each tab, dark and light, so the look can be judged from CI.
//! Touches none of the user's data: the config goes under `<folder>\appdata`.
//! ported from GestureSign Go (owner's own project): `view.go` (the pages these pictures show).

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gpui::{
    App, AsyncApp, Bounds, Context, Entity, IntoElement, Render, Window, WindowBackgroundAppearance,
    WindowBounds, WindowKind, WindowOptions, div, point, prelude::*, px, size,
};
use gpui_platform::application;

use super::model::{Action, AppRule, Command, Config};
use super::page::GesturesPage;
use crate::assets::Assets;
use crate::settings::{SettingsStore, ThemeMode};
use crate::theme::{self, UiFont as _};

pub(crate) const ARG: &str = "--gesture-shots";

/// The window as the owner's screen shows it (1080p at 150%): 1232 x 720 at the interface scale
/// of 100%. A smaller screen gets the same layout at a smaller interface scale, 80% at least.
const WIDTH: i32 = 1232;
const HEIGHT: i32 = 720;

static PASSED: AtomicBool = AtomicBool::new(false);

struct Shell {
    page: Entity<GesturesPage>,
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
            .p(theme::s_24())
            .child(self.page.clone())
    }
}

/// The default config, and a rule of its own for one program.
fn sample() -> Config {
    let mut cfg = Config::default_config();
    cfg.apps.push(AppRule {
        exe: "chrome.exe".into(),
        actions: vec![
            Action {
                name: "Next tab".into(),
                gesture: "right".into(),
                commands: vec![Command::new("keys", "ctrl+tab")],
            },
            Action {
                name: "Previous tab".into(),
                gesture: "left".into(),
                commands: vec![Command::new("keys", "ctrl+shift+tab")],
            },
            Action {
                name: "Open the Arke site".into(),
                gesture: "up-down".into(),
                commands: vec![Command::new("browser", "https://example.com"), Command::new("window", "maximize")],
            },
        ],
        ..AppRule::default()
    });
    cfg.apps.push(AppRule { exe: "league of legends.exe".into(), ignore: true, ..AppRule::default() });
    cfg
}

pub(crate) fn run(out: Option<String>) -> ExitCode {
    crate::crashlog::init();
    crate::platform::sys::refresh_ui_settings();
    rust_i18n::set_locale("en");
    let dir = out.map_or_else(|| std::env::temp_dir().join("gesture-shots"), PathBuf::from);
    if let Err(err) = std::fs::create_dir_all(&dir) {
        eprintln!("gesture shots: {err}");
        return ExitCode::FAILURE;
    }
    // The config goes beside the pictures, never into the user's.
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
            super::apps::warm();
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
            let opened = cx.open_window(options, |window, cx| {
                let page = cx.new(|cx| GesturesPage::new(window, cx));
                cx.new(|_| Shell { page })
            });
            let Ok(handle) = opened else {
                finish(cx, &dir, vec!["FAIL: the window could not be made".into()], false);
                return;
            };
            let origin = (at.x, at.y, width, height);
            cx.spawn(async move |cx| {
                let mut lines = Vec::new();
                let mut ok = true;
                pause(600, cx).await;
                let page = cx.update(|cx| {
                    handle
                        .update(cx, |shell, window, cx| {
                            let page = shell.page.clone();
                            page.update(cx, |page, cx| page.set_config(sample(), window, cx));
                            page
                        })
                        .ok()
                });
                let Some(page) = page else {
                    finish_async(cx, &dir, vec!["FAIL: the page is gone".into()], false);
                    return;
                };
                for dark in [true, false] {
                    cx.update(|cx| {
                        SettingsStore::global(cx).update(cx, |store, cx| {
                            store.update(
                                |s| s.theme = if dark { ThemeMode::Dark } else { ThemeMode::Light },
                                cx,
                            );
                        });
                    });
                    cx.update(|cx| {
                        let _ = handle.update(cx, |_, window, cx| {
                            crate::workspace::apply_theme(window, cx);
                        });
                    });
                    pause(300, cx).await;
                    let mode = if dark { "dark" } else { "light" };
                    let scenes: [(&str, u8, usize, bool); 8] = [
                        ("actions", 0, 0, false),
                        ("actions-program", 0, 1, false),
                        ("actions-add-program", 0, 0, true),
                        ("gestures", 1, 0, false),
                        ("options", 2, 0, false),
                        ("new-action-app-chooser", 255, 0, false),
                        ("new-action-app-chosen", 254, 0, false),
                        ("new-action-default", 253, 0, false),
                    ];
                    for (name, tab, app, add) in scenes {
                        if tab == 253 {
                            cx.update(|cx| {
                                let _ = handle.update(cx, |_, window, cx| {
                                    page.update(cx, |page, cx| {
                                        page.preview(0, 0, false, cx);
                                        page.preview_dialog_plain(window, cx);
                                    });
                                });
                            });
                            pause(1500, cx).await;
                        } else if tab == 254 {
                            cx.update(|cx| {
                                let _ = handle.update(cx, |_, window, cx| {
                                    page.update(cx, |page, cx| {
                                        page.preview(0, 0, false, cx);
                                        page.preview_dialog_app(r"C:\Windows\System32\notepad.exe", window, cx);
                                    });
                                });
                            });
                            pause(3000, cx).await;
                        } else if tab == 255 {
                            // The dialog with the app picker open; the Launcher's scan needs a moment.
                            cx.update(|cx| {
                                let _ = handle.update(cx, |_, window, cx| {
                                    page.update(cx, |page, cx| {
                                        page.preview(0, 0, false, cx);
                                        page.preview_dialog(window, cx);
                                    });
                                });
                            });
                            // The Launcher's scan and its icons take a while on a fresh machine.
                            for _ in 0..50 {
                                if super::apps::icons_ready() {
                                    break;
                                }
                                pause(500, cx).await;
                            }
                            pause(800, cx).await;
                        } else {
                            cx.update(|cx| page.update(cx, |page, cx| page.preview(tab, app, add, cx)));
                            pause(700, cx).await;
                        }
                        let (line, good) = shoot(&format!("{name}-{mode}"), origin, &dir);
                        if tab >= 253 {
                            cx.update(|cx| page.update(cx, |page, cx| page.close_preview(cx)));
                        }
                        lines.push(line);
                        ok &= good;
                    }
                }
                finish_async(cx, &dir, lines, ok);
            })
            .detach();
        });
    if PASSED.load(Ordering::Relaxed) {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

async fn pause(ms: u64, cx: &mut AsyncApp) {
    cx.background_executor().timer(Duration::from_millis(ms)).await;
}

/// The window's place on the real screen, saved as `<name>.png`.
fn shoot(name: &str, origin: (i32, i32, i32, i32), dir: &Path) -> (String, bool) {
    let picture = crate::shot::grab_region(crate::shot::Region::new(origin.0, origin.1, origin.2, origin.3));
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

fn finish_async(cx: &mut AsyncApp, dir: &Path, lines: Vec<String>, ok: bool) {
    cx.update(|cx| finish(cx, dir, lines, ok));
}

fn finish(cx: &mut App, dir: &Path, lines: Vec<String>, ok: bool) {
    let text = format!("gesture shots: {}\n{}\n", if ok { "PASS" } else { "FAIL" }, lines.join("\n"));
    log::info!("{text}");
    if let Err(err) = std::fs::write(dir.join("report.txt"), &text) {
        log::error!("gesture shots: {err}");
    }
    PASSED.store(ok, Ordering::Relaxed);
    cx.quit();
}
