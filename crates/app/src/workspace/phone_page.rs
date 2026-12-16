//! Phone page. Opened from its row in the sidebar (under HyperDownload) or by "Send to phone";
//! replaces the panes, like HyperDownload. The page itself is in `phone/page.rs`; this handles
//! open/close, the top bar and starting the server.
//! ported from file-transfer-to-android (MIT, ctbot000)

use std::path::PathBuf;

use gpui::{AnyElement, App, Context, Entity, Focusable as _, Window, div, prelude::*};

use super::Workspace;
use crate::assets::Icon;
use crate::phone::page::PhoneView;
use crate::phone::{PhoneOpts, PhoneService};
use crate::theme;

pub(super) struct PhonePage {
    view: Entity<PhoneView>,
    /// Tab that owns the page.
    pub(super) owner: super::pages::Owner,
}

/// Starts the server off the UI thread (the bind, and the firewall prompt the first listen may
/// bring up, never hold up a frame). Only ever called from the user opening the page or
/// sending files: never at Arke's start.
pub(crate) fn start_service() {
    if PhoneService::global().is_running() {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("phone-start".into())
        .spawn(|| {
            let opts = PhoneOpts::load();
            if let Err(err) = PhoneService::global().start(&opts) {
                log::warn!("phone: the server didn't start: {err}");
            }
        });
    if let Err(err) = spawned {
        log::warn!("phone: no thread to start the server: {err}");
    }
}

impl Workspace {
    /// Whether the active tab is showing the Phone page.
    pub(super) fn phone_open(&self) -> bool {
        self.pages.phone.as_ref().is_some_and(|p| self.shows(&p.owner))
    }

    /// Switches to the tab that already has it open, otherwise opens it in a new or the current
    /// tab. Starts the server.
    pub(super) fn open_phone(&mut self, new_tab: bool, window: &mut Window, cx: &mut Context<Self>) {
        start_service();
        let existing = self.pages.phone.as_ref().map(|p| p.owner.clone());
        if self.go_to_page(existing.as_ref(), window, cx) {
            return;
        }
        if new_tab {
            self.open_page_tab(window, cx);
        } else {
            self.clear_pages_here();
        }
        self.show_phone(new_tab, window, cx);
    }

    /// "Send to phone": shares `paths`, starts the server and opens (or focuses) the page in a
    /// tab of its own.
    pub(crate) fn send_to_phone(
        &mut self,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !paths.is_empty() {
            PhoneService::global().share(paths);
        }
        self.open_phone(true, window, cx);
    }

    /// Shows the page over the active tab (`new_tab`: the tab was opened for it).
    pub(super) fn show_phone(&mut self, new_tab: bool, window: &mut Window, cx: &mut Context<Self>) {
        start_service();
        let view = cx.new(PhoneView::new);
        // Files dragged onto the page (from Arke's lists or other programs) are shared; drops
        // run through this window, as the shelf's do.
        let tab = crate::spring::Target::Workspace(cx.entity().downgrade());
        view.update(cx, |view, _| view.set_drop_tab(tab));
        let focus = view.focus_handle(cx);
        self.pages.phone = Some(PhonePage {
            view,
            owner: self.owner_here(new_tab, cx),
        });
        window.focus(&focus, cx);
        cx.notify();
    }

    pub(super) fn phone_focus(&self, cx: &App) -> Option<gpui::FocusHandle> {
        self.pages.phone.as_ref().map(|p| p.view.focus_handle(cx))
    }

    /// Called before paint: closes the page once its tab is gone or has navigated elsewhere.
    pub(super) fn phone_follow_navigation(&mut self, cx: &App) {
        let Some(page) = &self.pages.phone else {
            return;
        };
        if !self.owner_alive(&page.owner, cx) {
            self.pages.phone = None;
        }
    }

    /// Phone page for the content area, or `None` when closed.
    pub(super) fn render_phone_page(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let page = self.pages.phone.as_ref().filter(|p| self.shows(&p.owner))?;
        // Tabs in the title bar: no title row of the page's own.
        let top_bar = (!Self::tabs_in_title(cx)).then(|| {
            let middle = Self::page_title_middle(
                crate::phone::NAME.to_owned(),
                Icon::Phone,
                None,
                ["phone-drag", "phone-drag-end"],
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
                .id("phone-page")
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
