//! The `panel` part of `arke.exe --clip-selftest`: opens the panel on a made-up history, without
//! taking the focus, in a few states, and saves a picture of each into the folder (EdgeDrop's `TestShots`).
//! Checks that cards were really laid out, that something was painted, and that the log has no
//! "RefCell already borrowed". Writes `report.txt` there too. Exit 0 when all pass.
//!
//! Run it with its own `LOCALAPPDATA` and `APPDATA` so it touches none of the running Arke's data.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui::{App, AsyncApp, Entity};
use gpui_platform::application;

use super::demo::Demo;
use super::prefs;
use super::rows::Filter;
use super::view::PanelView;
use crate::assets::Assets;
use crate::clip::native::{self, Edge, EdgeConfig};
use crate::settings::{SettingsStore, ThemeMode};

static PASSED: AtomicBool = AtomicBool::new(false);

struct Scene {
    name: &'static str,
    dark: bool,
    right: bool,
    intro: bool,
    pinned_open: bool,
    filter: Filter,
    query: &'static str,
    unfold: Option<&'static str>,
}

const BASE: Scene = Scene {
    name: "",
    dark: true,
    right: false,
    intro: false,
    pinned_open: false,
    filter: Filter::All,
    query: "",
    unfold: None,
};

const SCENES: [Scene; 8] = [
    Scene { name: "1-toi", ..BASE },
    Scene { name: "2-sang", dark: false, ..BASE },
    Scene { name: "3-ghim-mo-ben-phai", right: true, pinned_open: true, ..BASE },
    Scene { name: "4-lan-dau", dark: false, intro: true, ..BASE },
    Scene { name: "5-loc-anh", filter: Filter::Images, ..BASE },
    Scene { name: "6-tim", dark: false, query: "arke", ..BASE },
    Scene { name: "7-mo-nhom-file", filter: Filter::Files, unfold: Some("demo-5"), ..BASE },
    Scene { name: "8-khong-thay", query: "zzzz", ..BASE },
];

/// The panel and the controller it follows.
#[derive(Clone)]
struct Shown {
    edge: Entity<Edge>,
    view: Entity<PanelView>,
}

pub(in crate::clip) fn run(dir: PathBuf) -> ExitCode {
    crate::crashlog::init();
    crate::platform::sys::refresh_ui_settings();
    rust_i18n::set_locale("vi");
    if let Err(err) = std::fs::create_dir_all(&dir) {
        log::error!("clip selftest: {err}");
        return ExitCode::FAILURE;
    }
    // Clip's own files go beside the pictures, never into the user's.
    // SAFETY: set before any other thread exists.
    unsafe { std::env::set_var("ARKE_CLIP_DIR", dir.join("data")) };
    application()
        .with_assets(Assets)
        .with_quit_mode(gpui::QuitMode::Explicit)
        .run(move |cx: &mut App| {
            crate::platform::sys::sync_ui_settings(cx);
            let store = SettingsStore::init(None, cx);
            crate::commands::init(&store, cx);
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(0));
            let demo = Rc::new(Demo::sample(&dir, now));
            // Nothing here may depend on where the pointer is or what runs on this machine.
            let config = EdgeConfig {
                hover_activation: false,
                suppress_in_fullscreen: false,
                sound_effects: false,
                hotkey: String::new(),
                panel_height: 1.,
                ..EdgeConfig::default()
            };
            let made: Rc<RefCell<Option<Entity<PanelView>>>> = Rc::default();
            let keep = Rc::clone(&made);
            let edge = native::start_edge_watch(
                config,
                move |edge, window, cx| {
                    *keep.borrow_mut() = Some(cx.entity());
                    PanelView::new(demo, edge, window, cx)
                },
                cx,
            );
            let (Some(edge), Some(view)) = (edge, made.borrow_mut().take()) else {
                finish(cx, &dir, vec!["FAIL: the window could not be made".into()], false);
                return;
            };
            let shown = Shown { edge, view };
            cx.spawn(async move |cx| {
                let mut lines = Vec::new();
                let mut ok = true;
                for scene in &SCENES {
                    let (line, good) = shoot(scene, &shown, &dir, cx).await;
                    lines.push(line);
                    ok &= good;
                }
                crate::crashlog::flush(Duration::from_millis(500));
                let log = crate::paths::log_file()
                    .and_then(|p| std::fs::read_to_string(p).ok())
                    .unwrap_or_default();
                let borrowed = log.lines().filter(|l| l.contains("already borrowed")).count();
                lines.push(format!("log: {borrowed} lines with \"already borrowed\""));
                ok &= borrowed == 0;
                cx.update(|cx| finish(cx, &dir, lines, ok));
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
    cx.background_executor()
        .timer(Duration::from_millis(ms))
        .await;
}

async fn shoot(scene: &Scene, shown: &Shown, dir: &Path, cx: &mut AsyncApp) -> (String, bool) {
    cx.update(|cx| {
        SettingsStore::global(cx).update(cx, |store, cx| {
            store.update(
                |s| {
                    s.theme = if scene.dark {
                        ThemeMode::Dark
                    } else {
                        ThemeMode::Light
                    };
                },
                cx,
            );
        });
        prefs::set_pinned_open("all", scene.pinned_open);
        prefs::update(cx, |s| {
            s.stick_position = if scene.right { "right" } else { "left" }.to_owned();
            s.tutorial_completed = !scene.intro;
        });
        shown.edge.update(cx, |edge, cx| {
            let mut config = edge.config().clone();
            config.stick_position = if scene.right { "right" } else { "left" }.to_owned();
            edge.set_config(config, cx);
        });
    });
    // Moving to the other edge pops the panel up for a moment; let that pass.
    pause(2200, cx).await;
    cx.update(|cx| shown.edge.update(cx, |edge, cx| edge.open(cx)));
    pause(200, cx).await;
    cx.update(|cx| {
        shown.view.update(cx, |view, cx| {
            view.set_filter(scene.filter, cx);
            view.set_query(scene.query, cx);
            if let Some(id) = scene.unfold {
                view.unfold(id, cx);
            }
        });
    });
    // The slide ends and the thumbnails decode.
    pause(1500, cx).await;
    let (total, drawn) = cx.update(|cx| shown.view.read(cx).counts());
    let rect = cx.update(|cx| shown.edge.read(cx).panel_rect());
    let picture = crate::shot::grab_region(crate::shot::Region::new(rect.0, rect.1, rect.2, rect.3));
    let mut colors = 0;
    if let Some(picture) = &picture {
        let seen: std::collections::HashSet<_> = picture.pixels().step_by(97).map(|p| p.0).collect();
        colors = seen.len();
        if let Err(err) = picture.save(dir.join(format!("{}.png", scene.name))) {
            return (format!("{}: FAIL: saving: {err}", scene.name), false);
        }
    }
    cx.update(|cx| shown.edge.update(cx, |edge, cx| edge.close(cx)));
    pause(900, cx).await;
    // "8-khong-thay" lists nothing on purpose.
    let want_cards = scene.query != "zzzz";
    let good = picture.is_some() && colors > 2 && (!want_cards || drawn > 0);
    (
        format!(
            "{}: {total} items, {drawn} cards drawn, {colors} colours, at {rect:?}: {}",
            scene.name,
            if good { "ok" } else { "FAIL" }
        ),
        good,
    )
}

fn finish(cx: &mut App, dir: &Path, lines: Vec<String>, ok: bool) {
    let text = format!(
        "clip selftest: {}\n{}\n",
        if ok { "PASS" } else { "FAIL" },
        lines.join("\n")
    );
    log::info!("{text}");
    if let Err(err) = std::fs::write(dir.join("report.txt"), &text) {
        log::error!("clip selftest: {err}");
    }
    PASSED.store(ok, Ordering::Relaxed);
    cx.quit();
}
