//! "Convert files" (Ctrl+Alt+C, the file menu, the command palette): which files the converter
//! gets. Behaviour ported from Atlas (github.com/neondeex/atlas-filemanager, AGPL-3.0),
//! `ui/shell_context_menu.rs` and `ui/converter/mod.rs`.

use std::path::PathBuf;

use gpui::{Context, Pixels, Point, Window};
use rust_i18n::t;

use super::{ConvertFiles, Explorer, ExplorerEvent};

impl Explorer {
    /// The key and the palette: the selected files, beside the pointer.
    pub(super) fn convert_files(
        &mut self,
        _: &ConvertFiles,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let targets = self.menu_targets();
        self.convert_paths(&targets, window.mouse_position(), cx);
    }

    /// Asks for the converter beside `at`. It takes local files only.
    pub(super) fn convert_paths(
        &mut self,
        targets: &[(PathBuf, bool)],
        at: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let usable = !targets.is_empty()
            && targets
                .iter()
                .all(|(path, dir)| !dir && !arke_core::remote::is_remote(path));
        if !usable {
            self.notice.text = Some(t!("convert.select_files").into_owned());
            cx.notify();
            return;
        }
        let files = targets.iter().map(|(path, _)| path.clone()).collect();
        cx.emit(ExplorerEvent::Convert { files, at });
    }
}
