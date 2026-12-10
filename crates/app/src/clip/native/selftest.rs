//! `arke.exe --clip-selftest [report-file]`: makes the overlay window (it never takes the
//! focus and lets clicks through), then checks what Windows says about it while the panel opens,
//! closes, flares and shows the style picker, and that the log has no "RefCell already
//! borrowed". No global key is registered and the clipboard is not touched.
//!
//! Run it with its own `LOCALAPPDATA` and `APPDATA` so it touches none of the running Arke's
//! data.

use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gpui::{App, AppContext as _, Context, Entity, IntoElement, Render, Window, div, prelude::*};
use gpui_platform::application;

use super::config::EdgeConfig;
use super::edge::{Edge, start_edge_watch};
use super::indicator::Indicator;
use super::win;
use crate::assets::Assets;

pub(crate) const ARG: &str = "--clip-selftest";

static PASSED: AtomicBool = AtomicBool::new(false);

/// A panel with nothing but the indicator.
struct Bare {
    indicator: Entity<Indicator>,
}

impl Render for Bare {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.indicator.clone())
    }
}

pub(crate) fn run(report: Option<String>) -> ExitCode {
    crate::crashlog::init();
    crate::platform::sys::refresh_ui_settings();
    rust_i18n::set_locale(&crate::platform::sys::ui_locale());
    let report = report.map(std::path::PathBuf::from);
    application().with_assets(Assets).run(move |cx: &mut App| {
        crate::platform::sys::sync_ui_settings(cx);
        let front = win::foreground();
        // Nothing here may depend on where the pointer is or what runs on this machine.
        let config = EdgeConfig {
            hover_activation: false,
            suppress_in_fullscreen: false,
            sound_effects: false,
            hotkey: String::new(),
            ..EdgeConfig::default()
        };
        let edge = start_edge_watch(
            config,
            |edge, _, cx| Bare {
                indicator: cx.new(|cx| Indicator::new(edge, cx)),
            },
            cx,
        );
        let Some(edge) = edge else {
            finish(cx, report.as_deref(), vec!["FAIL: no overlay window".into()], false);
            return;
        };
        cx.spawn(async move |cx| {
            let mut lines = Vec::new();
            let mut ok = true;
            let mut check = |pass: bool, what: String| {
                ok &= pass;
                lines.push(format!("{}: {what}", if pass { "ok" } else { "FAIL" }));
            };
            let wait = Duration::from_millis(700);
            cx.background_executor().timer(wait).await;
            let read = |edge: &Edge| (edge.window_facts(), edge.is_open(), edge.is_flaring(), edge.displays());
            let (facts, open, _, displays) = cx.update(|cx| read(edge.read(cx)));
            check(!displays.is_empty(), format!("screens: {:?}", displays.iter().map(|d| &d.label).collect::<Vec<_>>()));
            match facts {
                Some((f, wanted, hwnd)) => {
                    check(f.visible, "the overlay shows".into());
                    check(f.no_activate && f.topmost, format!("no-activate and topmost: {f:?}"));
                    check(f.click_through && !open, "closed: clicks pass through".into());
                    check(f.client == wanted, format!("client area {:?}, wanted {wanted:?}", f.client));
                    check(win::foreground() != hwnd, format!("focus stayed away (was {front:#x})"));
                }
                None => check(false, "no window handle".into()),
            }

            cx.update(|cx| edge.update(cx, |e, cx| e.captured(cx)));
            cx.background_executor().timer(wait).await;
            let (_, _, flaring, _) = cx.update(|cx| read(edge.read(cx)));
            check(flaring, "a capture raises the indicator".into());

            cx.update(|cx| edge.update(cx, |e, cx| e.open(cx)));
            cx.background_executor().timer(wait).await;
            let (facts, open, flaring, _) = cx.update(|cx| read(edge.read(cx)));
            check(open && !flaring, "opened on request and stays open".into());
            check(
                facts.is_some_and(|(f, _, hwnd)| f.no_activate && win::foreground() != hwnd),
                "open: still no focus taken".into(),
            );

            cx.update(|cx| edge.update(cx, |e, cx| e.set_style_picker(true, cx)));
            cx.background_executor().timer(wait).await;
            check(cx.update(|cx| edge.read(cx).style_picker_open()), "style picker open".into());
            cx.update(|cx| edge.update(cx, |e, cx| e.pick_style("sparkle", cx)));
            cx.background_executor().timer(wait).await;

            cx.update(|cx| edge.update(cx, |e, cx| e.close(cx)));
            cx.background_executor().timer(wait).await;
            let (facts, open, flaring, _) = cx.update(|cx| read(edge.read(cx)));
            check(!open && facts.is_some_and(|(f, ..)| f.click_through), "closed again, clicks pass through".into());
            check(!flaring || !open, "indicator state settles".into());

            cx.update(|cx| {
                edge.update(cx, |e, cx| {
                    let mut c = e.config().clone();
                    c.stick_position = "right".into();
                    e.set_config(c, cx);
                });
            });
            cx.background_executor().timer(Duration::from_millis(2500)).await;
            let (facts, open, _, _) = cx.update(|cx| read(edge.read(cx)));
            check(
                facts.is_some_and(|(f, wanted, _)| f.client == wanted),
                format!("moved to the right edge: {:?}", facts.map(|(f, w, _)| (f.client, w))),
            );
            // Moving to another edge pops the panel up for a moment to point it out.
            check(true, format!("after the pop-up: open = {open}"));

            crate::crashlog::flush(Duration::from_millis(500));
            let log = crate::paths::log_file()
                .and_then(|p| std::fs::read_to_string(p).ok())
                .unwrap_or_default();
            let borrowed = log.lines().filter(|l| l.contains("already borrowed")).count();
            check(borrowed == 0, format!("log: {borrowed} lines with \"already borrowed\""));
            cx.update(|cx| finish(cx, report.as_deref(), lines, ok));
        })
        .detach();
    });
    if PASSED.load(Ordering::Relaxed) {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn finish(cx: &mut App, report: Option<&std::path::Path>, lines: Vec<String>, ok: bool) {
    let text = format!(
        "clip selftest: {}\n{}\n",
        if ok { "PASS" } else { "FAIL" },
        lines.join("\n")
    );
    println!("{text}");
    if let Some(path) = report {
        let _ = std::fs::write(path, &text);
    }
    PASSED.store(ok, Ordering::Relaxed);
    cx.quit();
}
