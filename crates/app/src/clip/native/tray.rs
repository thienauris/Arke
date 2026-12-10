//! Clip's part of Arke's tray menu. ported from Tinycast EdgeDrop (owner's own project):
//! `core.go` (`trayMenu`).

use arke_platform::tray::{ClipMenu, ClipTray};
use gpui::App;

use super::edge;
use super::geometry::DisplayEntry;
use crate::clip::model::Settings;

/// The menu as it should look now, and the screens' ids; `None` while Clip is not running.
static MENU: parking_lot::Mutex<Option<(ClipMenu, Vec<i64>)>> = parking_lot::Mutex::new(None);

pub(super) fn publish(s: &Settings, displays: &[DisplayEntry]) {
    let menu = ClipMenu {
        title: "Clip".into(),
        open: "Mở Clip".into(),
        settings: "Cài đặt Clip".into(),
        pause: "Tạm dừng theo dõi".into(),
        paused: s.incognito,
        hover: "Mở khi rê chuột vào mép".into(),
        hover_on: s.hover_activation,
        side: "Dính vào mép".into(),
        left: "Trái".into(),
        right: "Phải".into(),
        on_right: s.is_right(),
        display: "Màn hình".into(),
        displays: displays.iter().map(|d| (d.label.clone(), d.current)).collect(),
        clear: "Xoá lịch sử (giữ mục đã ghim)".into(),
    };
    *MENU.lock() = Some((menu, displays.iter().map(|d| d.id).collect()));
}

/// Clip is off: no menu of its own.
pub(super) fn withdraw() {
    *MENU.lock() = None;
}

/// For the tray's labels, asked each time the menu opens.
pub(crate) fn menu() -> Option<ClipMenu> {
    MENU.lock().as_ref().map(|(menu, _)| menu.clone())
}

/// A choice in the menu.
pub(crate) fn command(command: ClipTray, cx: &mut App) {
    let Some(edge) = edge::running(cx) else {
        return;
    };
    let (host, mut settings) = {
        let e = edge.read(cx);
        (e.host, e.settings().clone())
    };
    match command {
        ClipTray::Open => return (host.open)(cx),
        ClipTray::Settings => return (host.open_settings)(cx),
        ClipTray::ClearHistory => return edge.update(cx, |e, cx| e.clear_history(cx)),
        ClipTray::Display(index) => {
            let id = MENU
                .lock()
                .as_ref()
                .and_then(|(_, ids)| ids.get(usize::from(index)).copied());
            match id.and_then(|id| edge.read(cx).on_display(id)) {
                Some(moved) => settings = moved,
                None => return,
            }
        }
        ClipTray::TogglePause => settings.incognito = !settings.incognito,
        ClipTray::ToggleHover => settings.hover_activation = !settings.hover_activation,
        ClipTray::StickLeft => settings.stick_position = "left".into(),
        ClipTray::StickRight => settings.stick_position = "right".into(),
    }
    (host.update_settings)(settings, cx);
    edge.update(cx, |e, cx| e.reload(cx));
}
