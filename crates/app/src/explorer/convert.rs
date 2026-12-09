//! "Convert files" (Ctrl+Alt+C, the context menu, the command palette): what the converter
//! gets. Behaviour ported from Atlas (github.com/neondeex/atlas-filemanager, AGPL-3.0),
//! `ui/shell_context_menu.rs` and `ui/converter/mod.rs`.

use std::path::PathBuf;

use gpui::{Context, Pixels, Point, Window};
use rust_i18n::t;

use super::{ConvertFiles, Explorer, ExplorerEvent};

impl Explorer {
    /// The key and the palette: the selection, beside the pointer.
    pub(super) fn convert_files(
        &mut self,
        _: &ConvertFiles,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let targets = self.menu_targets();
        self.convert_paths(&targets, window.mouse_position(), cx);
    }

    /// Asks for the converter beside `at`. It takes items on this PC. A folder goes in as it is,
    /// as in Atlas: its files are not converted, so the converter has no format to offer for it.
    pub(super) fn convert_paths(
        &mut self,
        targets: &[(PathBuf, bool)],
        at: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let usable = !targets.is_empty()
            && targets
                .iter()
                .all(|(path, _)| !arke_core::remote::is_remote(path));
        if !usable {
            self.notice.text = Some(t!("convert.select_files").into_owned());
            cx.notify();
            return;
        }
        let files = targets.iter().map(|(path, _)| path.clone()).collect();
        cx.emit(ExplorerEvent::Convert { files, at });
    }
}
