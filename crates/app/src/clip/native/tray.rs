//! Clip's part of Arke's tray menu. ported from Tinycast EdgeDrop (owner's own project):
//! `core.go` (`trayMenu`).

use arke_platform::tray::{ClipMenu, ClipTray};
use gpui::App;

use super::config::EdgeConfig;
use super::edge::{self, EdgeEvent};
use super::geometry::DisplayEntry;

/// The menu as it should look now; `None` while Clip is not running.
static MENU: parking_lot::Mutex<Option<(ClipMenu, Vec<i64>)>> = parking_lot::Mutex::new(None);

pub(super) fn publish(config: &EdgeConfig, displays: &[DisplayEntry]) {
    let menu = ClipMenu {
        title: "Clip".into(),
        open: "Mở Clip".into(),
        settings: "Cài đặt Clip".into(),
        pause: "Tạm dừng theo dõi".into(),
        paused: config.incognito,
        hover: "Mở khi rê chuột vào mép".into(),
        hover_on: config.hover_activation,
        side: "Dính vào mép".into(),
        left: "Trái".into(),
        right: "Phải".into(),
        on_right: config.is_right(),
        display: "Màn hình".into(),
        displays: displays.iter().map(|d| (d.label.clone(), d.current)).collect(),
        clear: "Xoá lịch sử (giữ mục đã ghim)".into(),
    };
    *MENU.lock() = Some((menu, displays.iter().map(|d| d.id).collect()));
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
    edge.update(cx, |edge, cx| {
        let mut config = edge.config().clone();
        match command {
            ClipTray::Open => return edge.open(cx),
            ClipTray::Settings => return cx.emit(EdgeEvent::OpenSettings),
            ClipTray::ClearHistory => return cx.emit(EdgeEvent::ClearHistory),
            ClipTray::Display(index) => {
                let id = MENU.lock().as_ref().and_then(|(_, ids)| ids.get(usize::from(index)).copied());
                if let Some(id) = id {
                    edge.set_display(id, cx);
                }
                return;
            }
            ClipTray::TogglePause => config.incognito = !config.incognito,
            ClipTray::ToggleHover => config.hover_activation = !config.hover_activation,
            ClipTray::StickLeft => config.stick_position = "left".into(),
            ClipTray::StickRight => config.stick_position = "right".into(),
        }
        edge.set_config(config, cx);
    });
}
