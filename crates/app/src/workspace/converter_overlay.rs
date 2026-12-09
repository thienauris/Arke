//! Where the converter opens (`converter.rs` is the panel itself): the window keeps it, and when
//! it is done shows the written files selected in their folder.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use arke_core::NavKind;
use gpui::{AnyElement, App, Context, Entity, Pixels, Point, Subscription, Window, prelude::*};
use rust_i18n::t;

use super::Workspace;
use crate::converter::{ConvertEvent, ConvertPanel};
use crate::explorer::NoticeAction;

/// The open converter, if any.
#[derive(Default)]
pub(super) struct Overlay(Option<(Entity<ConvertPanel>, Subscription)>);

impl Overlay {
    pub(super) fn view(&self) -> Option<AnyElement> {
        self.0
            .as_ref()
            .map(|(panel, _)| panel.clone().into_any_element())
    }
}

impl Workspace {
    /// Opens the converter for `paths` (files or folders on this PC) beside `at`. Without paths it
    /// stays shut.
    /// While one is still converting, that one comes back instead.
    pub(crate) fn open_converter(
        &mut self,
        paths: Vec<PathBuf>,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((panel, _)) = &self.converter.0
            && panel.read(cx).running()
        {
            panel.update(cx, |panel, cx| panel.restore(window, cx));
            return;
        }
        if paths.is_empty() {
            return;
        }
        let panel = cx.new(|cx| ConvertPanel::new(paths, at, window, cx));
        let events = cx.subscribe_in(&panel, window, Self::on_converter);
        self.converter.0 = Some((panel, events));
        cx.notify();
    }

    fn on_converter(
        &mut self,
        _: &Entity<ConvertPanel>,
        event: &ConvertEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            ConvertEvent::Closed => {
                self.converter.0 = None;
                self.focus_active(window, cx);
            }
            ConvertEvent::Backgrounded => self.focus_active(window, cx),
            ConvertEvent::Done {
                outputs,
                notice,
                custom_dir,
            } => {
                self.converter.0 = None;
                self.focus_active(window, cx);
                self.report_converted(outputs, notice.clone(), *custom_dir, window, cx);
            }
            ConvertEvent::Compress(targets) => {
                self.converter.0 = None;
                self.focus_active(window, cx);
                self.active_view()
                    .update(cx, |view, cx| view.start_compress(targets, cx));
            }
            ConvertEvent::Show(outputs) => {
                self.converter.0 = None;
                self.focus_active(window, cx);
                self.show_converted(outputs, window, cx);
            }
        }
        cx.notify();
    }

    /// Says what was written. The files are selected when their folder is the one in view, and
    /// opened in a tab when the user picked another folder for them; otherwise the notice offers
    /// to show them, rather than taking the user away from where they went meanwhile.
    fn report_converted(
        &mut self,
        outputs: &[PathBuf],
        notice: String,
        custom_dir: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((dir, names)) = folder_and_names(outputs) else {
            self.active_view().update(cx, |view, cx| {
                view.notice.text = Some(notice);
                cx.notify();
            });
            return;
        };
        let here = self
            .active_view()
            .read(cx)
            .current_path()
            .is_some_and(|path| arke_core::path::same(path, &dir));
        if !here && custom_dir {
            self.show_converted(outputs, window, cx);
        }
        let action = (!here && !custom_dir).then(|| {
            let workspace = cx.entity().downgrade();
            let handle = window.window_handle();
            let outputs = outputs.to_vec();
            let run: Rc<dyn Fn(&mut App)> = Rc::new(move |cx| {
                // The window may be gone: nothing to show then.
                let _ = handle.update(cx, |_, window, cx| {
                    let _ = workspace.update(cx, |this, cx| {
                        this.show_converted(&outputs, window, cx);
                    });
                });
            });
            NoticeAction {
                text: notice.clone(),
                label: t!("convert.show_results").into_owned().into(),
                run,
            }
        });
        self.active_view().update(cx, |view, cx| {
            if here {
                // Listed again, so the new files are there to select.
                view.navigate_selecting_all(dir, NavKind::Refresh, names, cx);
            }
            view.notice.text = Some(notice);
            view.notice.action = action;
            cx.notify();
        });
    }

    /// Shows the written files, selected, in a tab on their folder.
    fn show_converted(
        &mut self,
        outputs: &[PathBuf],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((dir, names)) = folder_and_names(outputs) else {
            return;
        };
        self.open_child_tab(self.active, dir.clone(), true, window, cx);
        self.active_view().update(cx, |explorer, cx| {
            explorer.select_in_folder(&dir, names, cx);
        });
        cx.notify();
    }
}

/// The first output's folder, and the names of the outputs in it.
fn folder_and_names(outputs: &[PathBuf]) -> Option<(PathBuf, Vec<Arc<str>>)> {
    let dir = outputs.first()?.parent()?.to_path_buf();
    let names = outputs
        .iter()
        .filter(|path| path.parent() == Some(Path::new(&dir)))
        .filter_map(|path| path.file_name())
        .map(|name| Arc::from(name.to_string_lossy().as_ref()))
        .collect();
    Some((dir, names))
}
