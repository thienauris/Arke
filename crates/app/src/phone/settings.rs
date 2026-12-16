//! Phone settings, at `%APPDATA%\Arke\phone\settings.json`, and the Settings > Phone section.
//! ported from file-transfer-to-android (MIT, ctbot000)

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// The port tried first when none is set; any free port is taken if it is busy.
pub const DEFAULT_PORT: u16 = 8686;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PhoneOpts {
    /// `None`: [`DEFAULT_PORT`], or any free port when it is taken. `Some`: exactly this one.
    pub port: Option<u16>,
    /// Where files sent from the phone go; `None` is the user's Downloads folder.
    pub receive_dir: Option<PathBuf>,
    /// The phone may send files to the computer.
    pub allow_receive: bool,
    /// Shown on the phone's page; empty is the computer's name.
    pub computer_name: String,
    /// Start the server with Arke (off: it starts when the Phone page opens).
    pub start_with_arke: bool,
}

impl Default for PhoneOpts {
    fn default() -> Self {
        Self {
            port: None,
            receive_dir: None,
            allow_receive: true,
            computer_name: String::new(),
            start_with_arke: false,
        }
    }
}

impl PhoneOpts {
    /// The folder files from the phone are saved in.
    pub fn receive_dir(&self) -> PathBuf {
        self.receive_dir.clone().unwrap_or_else(default_receive_dir)
    }

    /// The name shown on the phone.
    pub fn computer_name(&self) -> String {
        let name = self.computer_name.trim();
        if !name.is_empty() {
            return name.to_owned();
        }
        std::env::var("COMPUTERNAME").unwrap_or_else(|_| "Computer".to_owned())
    }

    /// Reads the settings file; defaults when it is missing or broken.
    pub fn load() -> Self {
        path()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    /// Writes the settings file (through a temporary file).
    pub fn save(&self) -> std::io::Result<()> {
        let Some(path) = path() else {
            return Err(std::io::Error::other("no %APPDATA%"));
        };
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let json = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, json)?;
        std::fs::rename(&tmp, &path)
    }
}

/// `%APPDATA%\Arke\phone\settings.json`.
pub fn path() -> Option<PathBuf> {
    arke_platform::paths::roaming_file("phone").map(|d| d.join("settings.json"))
}

/// `%USERPROFILE%\Downloads`.
pub fn default_receive_dir() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .map(|h| PathBuf::from(h).join("Downloads"))
        .unwrap_or_else(std::env::temp_dir)
}

// ---------------------------------------------------------------------------------------------
// Settings > Phone
// ---------------------------------------------------------------------------------------------

use gpui::{
    AnyElement, ClickEvent, Context, Entity, PathPromptOptions, SharedString, Subscription,
    Window, div, prelude::*, svg,
};

use crate::assets::Icon;
use crate::components::{Button, Switch};
use crate::text_input::{InputEvent, TextInput};
use crate::theme;

/// Settings > Phone: the port, where files from the phone go, whether the phone may send files,
/// and the name the phone shows. Every change is saved at once; the server reads them when it
/// starts.
pub(crate) struct PhoneSettingsView {
    opts: PhoneOpts,
    port: Entity<TextInput>,
    name: Entity<TextInput>,
    dir: Entity<TextInput>,
    /// Why the last save or the typed port failed.
    err: Option<String>,
    _subs: Vec<Subscription>,
}

/// The port typed in the box: empty is "any" (`None`); anything else must be 1-65535.
pub fn parse_port(text: &str) -> Result<Option<u16>, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    match text.parse::<u16>() {
        Ok(0) | Err(_) => Err("The port is a number from 1 to 65535".to_owned()),
        Ok(n) => Ok(Some(n)),
    }
}

impl PhoneSettingsView {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let opts = PhoneOpts::load();
        let port = cx.new(|cx| {
            let mut input = TextInput::new(DEFAULT_PORT.to_string(), cx).key_stop();
            input.set_text(opts.port.map(|p| p.to_string()).unwrap_or_default(), cx);
            input
        });
        let name = cx.new(|cx| {
            let host = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "Computer".to_owned());
            let mut input = TextInput::new(host, cx).key_stop();
            input.set_text(opts.computer_name.clone(), cx);
            input
        });
        let dir = cx.new(|cx| {
            let mut input =
                TextInput::new(default_receive_dir().display().to_string(), cx).key_stop();
            input.set_text(
                opts.receive_dir.as_ref().map(|d| d.display().to_string()).unwrap_or_default(),
                cx,
            );
            input
        });
        let mut subs = Vec::new();
        subs.push(cx.subscribe_in(&port, window, |this, input, event, _, cx| {
            if matches!(event, InputEvent::Changed) {
                match parse_port(input.read(cx).text()) {
                    Ok(port) => {
                        this.opts.port = port;
                        this.commit(cx);
                    }
                    Err(e) => {
                        this.err = Some(e);
                        cx.notify();
                    }
                }
            }
        }));
        subs.push(cx.subscribe_in(&name, window, |this, input, event, _, cx| {
            if matches!(event, InputEvent::Changed) {
                this.opts.computer_name = input.read(cx).text().trim().to_owned();
                this.commit(cx);
            }
        }));
        subs.push(cx.subscribe_in(&dir, window, |this, input, event, _, cx| {
            if matches!(event, InputEvent::Changed) {
                let text = input.read(cx).text().trim().to_owned();
                this.opts.receive_dir = (!text.is_empty()).then(|| PathBuf::from(text));
                this.commit(cx);
            }
        }));
        Self { opts, port, name, dir, err: None, _subs: subs }
    }

    fn commit(&mut self, cx: &mut Context<Self>) {
        self.err = self.opts.save().err().map(|e| format!("Couldn't save the Phone settings: {e}"));
        cx.notify();
    }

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
            let _ = this.update(cx, |this, cx| {
                let text = path.display().to_string();
                // The box's Changed event saves it.
                this.dir.update(cx, |input, cx| input.set_text(text, cx));
            });
        })
        .detach();
    }
}

fn field_for(input: &Entity<TextInput>) -> AnyElement {
    crate::components::field_frame(false).child(input.clone()).into_any_element()
}

/// A row: icon, title over a second line, the control on the right.
fn row(icon: Icon, title: &'static str, desc: String, control: AnyElement, first: bool) -> AnyElement {
    div()
        .min_h(theme::scaled_px(64.))
        .px(theme::s_16())
        .py(theme::s_12())
        .flex()
        .items_center()
        .gap(theme::s_16())
        .when(!first, |d| d.border_t_1().border_color(theme::line()))
        .child(
            div().w(theme::scaled_px(20.)).flex_none().flex().justify_center().child(
                svg()
                    .path(icon.path())
                    .flex_none()
                    .size(theme::icon())
                    .text_color(theme::text_muted()),
            ),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(theme::s_2())
                .child(div().text_size(theme::fs_13()).text_color(theme::text()).child(title))
                .child(
                    div()
                        .text_size(theme::fs_12())
                        .text_color(theme::text_subtle())
                        .child(SharedString::from(desc)),
                ),
        )
        .child(div().flex_none().child(control))
        .into_any_element()
}

impl Render for PhoneSettingsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let allow = self.opts.allow_receive;
        let view = cx.entity();
        let switch = Switch::new("phone-allow-receive", allow)
            .key_stop()
            .on_toggle(move |on, _, cx| {
                view.update(cx, |this, cx| {
                    this.opts.allow_receive = on;
                    this.commit(cx);
                });
            })
            .into_any_element();
        let dir_control = div()
            .flex()
            .gap(theme::s_8())
            .child(div().w(theme::scaled_px(260.)).child(field_for(&self.dir)))
            .child(
                Button::new("phone-browse-dir", "Browse…")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.browse(cx))),
            )
            .into_any_element();
        let rows = vec![
            row(
                Icon::Globe,
                "Port",
                format!(
                    "Empty: {DEFAULT_PORT}, or any free port when it is taken. Used the next time sharing starts."
                ),
                div().w(theme::scaled_px(100.)).child(field_for(&self.port)).into_any_element(),
                true,
            ),
            row(
                Icon::KfDownload,
                "Save files from phone to",
                format!(
                    "Empty: {}. A file never replaces one already there.",
                    default_receive_dir().display()
                ),
                dir_control,
                false,
            ),
            row(
                Icon::Phone,
                "Allow phone to send files",
                "Shows \"Send to the computer\" on the phone's page".to_owned(),
                switch,
                false,
            ),
            row(
                Icon::Window,
                "Computer name",
                "The name the phone's page shows for this PC".to_owned(),
                div().w(theme::scaled_px(220.)).child(field_for(&self.name)).into_any_element(),
                false,
            ),
        ];
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(theme::s_12())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .rounded(theme::r_8())
                    .bg(theme::card())
                    .border_1()
                    .border_color(theme::line())
                    .children(rows),
            )
            .children(self.err.clone().map(|e| {
                div()
                    .text_size(theme::fs_12())
                    .text_color(theme::danger())
                    .child(SharedString::from(e))
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn port_box() {
        assert_eq!(parse_port(""), Ok(None));
        assert_eq!(parse_port(" 8686 "), Ok(Some(8686)));
        assert!(parse_port("0").is_err());
        assert!(parse_port("70000").is_err());
        assert!(parse_port("abc").is_err());
    }

    #[test]
    fn opts_round_trip_and_defaults() {
        let opts = PhoneOpts {
            port: Some(9000),
            receive_dir: Some(PathBuf::from(r"D:\in")),
            allow_receive: false,
            computer_name: "Desk".into(),
            start_with_arke: false,
        };
        let json = serde_json::to_vec(&opts).unwrap();
        let back: PhoneOpts = serde_json::from_slice(&json).unwrap();
        assert_eq!(back, opts);
        // Missing fields take their defaults.
        let empty: PhoneOpts = serde_json::from_slice(b"{}").unwrap();
        assert_eq!(empty, PhoneOpts::default());
        assert!(empty.allow_receive);
    }
}
