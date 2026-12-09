//! HyperDownload page. Opened from its row in the sidebar; replaces the panes, like Settings.
//! The page itself is in `hyperdownload/view.rs`; this handles open/close and the top bar.

use std::path::Path;
use std::sync::Arc;

use gpui::{AnyElement, App, Context, Entity, Focusable as _, Window, div, prelude::*};
use rust_i18n::t;

use super::Workspace;
use crate::assets::Icon;
use crate::hd_finished::ShowInFolder;
use crate::hyperdownload::view::{AddLinkPressed, HyperDownloadView};
use crate::theme;

pub(super) struct HyperDownloadPage {
    view: Entity<HyperDownloadView>,
    /// Tab that owns the page.
    pub(super) owner: super::pages::Owner,
}

impl Workspace {
    /// Whether the active tab is showing HyperDownload.
    pub(super) fn hyperdownload_open(&self) -> bool {
        self.pages
            .hyperdownload
            .as_ref()
            .is_some_and(|p| self.shows(&p.owner))
    }

    /// Switches to the tab that already has it open, otherwise opens it in a new or the current tab.
    pub(super) fn open_hyperdownload(
        &mut self,
        new_tab: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let existing = self.pages.hyperdownload.as_ref().map(|p| p.owner.clone());
        if self.go_to_page(existing.as_ref(), window, cx) {
            return;
        }
        if new_tab {
            self.open_page_tab(window, cx);
        } else {
            self.clear_pages_here();
        }
        self.show_hyperdownload(new_tab, window, cx);
    }

    /// Shows the page over the active tab (`new_tab`: the tab was opened for it).
    pub(super) fn show_hyperdownload(
        &mut self,
        new_tab: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let shell = Arc::clone(&self.services.shell);
        let view = cx.new(|cx| HyperDownloadView::new(shell, cx));
        let focus = view.focus_handle(cx);
        // Lasts as long as the view does.
        cx.subscribe_in(&view, window, |this, _, _: &AddLinkPressed, window, cx| {
            this.open_add_link(None, None, false, window, cx);
        })
        .detach();
        cx.subscribe_in(&view, window, |this, _, event: &ShowInFolder, window, cx| {
            this.show_download(&event.0, window, cx);
        })
        .detach();
        self.pages.hyperdownload = Some(HyperDownloadPage {
            view,
            owner: self.owner_here(new_tab, cx),
        });
        window.focus(&focus, cx);
        cx.notify();
    }

    /// Shows a downloaded file, selected and scrolled to, in a tab on its folder (not in File
    /// Explorer), as "Open file location in new tab" does: the HyperDownload tab stays, and a
    /// tab already on that folder comes forward.
    fn show_download(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
            return;
        };
        let names = vec![Arc::from(name.to_string_lossy().as_ref())];
        self.open_child_tab(self.active, dir.to_path_buf(), true, window, cx);
        self.active_view().update(cx, |explorer, cx| {
            explorer.select_in_folder(dir, names, cx);
        });
        cx.notify();
    }

    pub(super) fn hyperdownload_focus(&self, cx: &App) -> Option<gpui::FocusHandle> {
        self.pages
            .hyperdownload
            .as_ref()
            .map(|p| p.view.focus_handle(cx))
    }

    /// Called before paint: closes the page once its tab is gone or has navigated elsewhere.
    pub(super) fn hyperdownload_follow_navigation(&mut self, cx: &App) {
        let Some(page) = &self.pages.hyperdownload else {
            return;
        };
        if !self.owner_alive(&page.owner, cx) {
            self.pages.hyperdownload = None;
        }
    }

    /// HyperDownload page for the content area, or `None` when closed.
    pub(super) fn render_hyperdownload_page(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let page = self
            .pages
            .hyperdownload
            .as_ref()
            .filter(|p| self.shows(&p.owner))?;
        // Tabs in the title bar: no title row of the page's own.
        let top_bar = (!Self::tabs_in_title(cx)).then(|| {
            let middle = Self::page_title_middle(
                t!("hyperdownload.title").into_owned(),
                Icon::KfDownload,
                None,
                ["hyperdownload-drag", "hyperdownload-drag-end"],
                &cx.entity().downgrade(),
                window,
                cx,
            );
            div()
                .h(theme::h_bar())
                .flex_none()
                .flex()
                .items_center()
                .gap(theme::s_2())
                .pr(theme::s_8())
                .children(Self::page_lead(cx))
                .children(middle)
                .children(Self::page_caption(window, cx))
        });
        Some(
            div()
                .id("hyperdownload-page")
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .flex_col()
                .children(top_bar)
                .children(self.tab_strip_under_bar(window, cx))
                .child(
                    // Same paper surface as the file list.
                    div()
                        .relative()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h_0()
                        .mr(theme::paper_gap())
                        .mb(theme::paper_gap())
                        .rounded(theme::r_paper())
                        .bg(theme::paper())
                        .shadow(theme::elev_2())
                        .overflow_hidden()
                        .child(div().flex().flex_1().min_h_0().child(page.view.clone())),
                )
                .into_any_element(),
        )
    }
}
