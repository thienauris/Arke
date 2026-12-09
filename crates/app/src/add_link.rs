//! "Add link": the dialog that hands a link to HyperDownload. Opened by the HyperDownload page's
//! button, by a folder's "Download from a link…", and by pasting a link into a folder (then it
//! asks whether to download it there).

use std::path::PathBuf;

use gpui::{
    App, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyBinding,
    PathPromptOptions, Subscription, Window, actions, div, prelude::*,
};
use rust_i18n::t;

use crate::hyperdownload::{Client, configured, is_link};
use crate::net_dialog::{field, label};
use crate::text_input::{InputEvent, TextInput};
use crate::theme;

actions!(add_link, [AddLinkCancel]);

const CONTEXT: &str = "AddLink";

pub(crate) fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("escape", AddLinkCancel, Some(CONTEXT))]);
}

/// The link on the clipboard, if what it holds is one.
pub(crate) fn clipboard_link(cx: &App) -> Option<String> {
    let text = cx.read_from_clipboard()?.text()?;
    let text = text.trim();
    is_link(text).then(|| text.to_owned())
}

/// The dialog is done: cancelled, or the download was added.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AddLinkClosed;

pub(crate) struct AddLinkDialog {
    /// Asks about a link pasted into a folder.
    pasted: bool,
    /// HyperDownload is being asked.
    busy: bool,
    /// Why the last try failed.
    error: Option<String>,
    focus: FocusHandle,
    link: Entity<TextInput>,
    folder: Entity<TextInput>,
    _inputs: [Subscription; 2],
}

impl EventEmitter<AddLinkClosed> for AddLinkDialog {}

impl Focusable for AddLinkDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl AddLinkDialog {
    /// Without a `link`, the clipboard's is filled in; without a `dir`, the Downloads folder.
    pub(crate) fn new(
        link: Option<String>,
        dir: Option<PathBuf>,
        pasted: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let url = link.or_else(|| clipboard_link(cx)).unwrap_or_default();
        let dir = dir
            .or_else(|| configured(cx).ok().map(|config| config.downloads))
            .map(|dir| dir.display().to_string())
            .unwrap_or_default();
        let link = cx.new(|cx| {
            let mut input = TextInput::new(t!("add_link.placeholder").into_owned(), cx);
            input.set_text(url, cx);
            input
        });
        let folder = cx.new(|cx| {
            let mut input = TextInput::new("", cx);
            input.set_text(dir, cx);
            input
        });
        let inputs = [
            cx.subscribe_in(&link, window, Self::on_input),
            cx.subscribe_in(&folder, window, Self::on_input),
        ];
        window.focus(&link.focus_handle(cx), cx);
        Self {
            pasted,
            busy: false,
            error: None,
            focus: cx.focus_handle(),
            link,
            folder,
            _inputs: inputs,
        }
    }

    /// Enter adds and Esc cancels in either input; typing clears the error.
    fn on_input(
        &mut self,
        _: &Entity<TextInput>,
        event: &InputEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Confirm => self.submit(cx),
            InputEvent::Cancel => cx.emit(AddLinkClosed),
            InputEvent::Changed => {
                if self.error.take().is_some() {
                    cx.notify();
                }
            }
        }
    }

    /// Lets the user pick the folder in Windows' own dialog.
    fn browse(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            // The dialog may be gone by now: nothing to fill in then.
            let _ = this.update(cx, |this, cx| {
                let text = path.display().to_string();
                this.folder.update(cx, |input, cx| input.set_text(text, cx));
            });
        })
        .detach();
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let url = self.link.read(cx).text().trim().to_owned();
        let dir = PathBuf::from(self.folder.read(cx).text().trim());
        let wrong = if !is_link(&url) {
            Some(t!("add_link.not_a_link").into_owned())
        } else if !dir.is_absolute() {
            Some(t!("add_link.no_folder").into_owned())
        } else {
            None
        };
        if wrong.is_some() {
            self.error = wrong;
            cx.notify();
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        // Starting HyperDownload can take seconds: off the UI thread.
        let config = configured(cx);
        let added = cx.background_executor().spawn(async move {
            let config = config?;
            let client = Client::connect(&config)?;
            client.add_uri(&url, &dir)
        });
        cx.spawn(async move |this, cx| {
            let result = added.await;
            // Cancelled meanwhile: there is no dialog left to tell.
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(_) => cx.emit(AddLinkClosed),
                    Err(error) => this.error = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for AddLinkDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use crate::components::{Button, Dialog, DialogButtons, error_line};
        let title = if self.pasted {
            t!("add_link.ask")
        } else {
            t!("add_link.title")
        };
        let ok = if self.busy {
            t!("add_link.adding")
        } else {
            t!("add_link.ok")
        };
        Dialog::new("add-link", title.into_owned())
            .key_context(CONTEXT)
            .focus_scope(&self.focus)
            .on_action(cx.listener(|_, _: &AddLinkCancel, _, cx| cx.emit(AddLinkClosed)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(theme::s_4())
                    .child(label(t!("add_link.link").into_owned()))
                    .child(field(&self.link, window, cx)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(theme::s_4())
                    .child(label(t!("add_link.folder").into_owned()))
                    .child(field(&self.folder, window, cx))
                    .child(
                        div().flex().child(
                            Button::new("add-link-browse", t!("add_link.browse").into_owned())
                                .on_click(
                                    cx.listener(|this, _: &ClickEvent, _, cx| this.browse(cx)),
                                ),
                        ),
                    ),
            )
            .when(crate::a11y::active(), |d| {
                d.child(crate::a11y::end_label_scope())
            })
            .when_some(self.error.clone(), |d, error| d.child(error_line(error)))
            .buttons(DialogButtons::new(
                Button::new("add-link-cancel", t!("confirm.cancel").into_owned())
                    .on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(AddLinkClosed))),
                Button::new("add-link-ok", ok.into_owned())
                    .disabled(self.busy)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.submit(cx))),
            ))
    }
}
