//! Settings › Launcher: the bar's key, which sources it searches, the folders for file and content
//! search, the quicklinks, snippets and commands, the window-arranging keys, the AI key, and the
//! import from Tinycast. The data is [`LauncherSettings`]; this draws it.
//!
//! The lists are edited as Tinycast's own settings file is: each entry is a row with a Remove
//! button, and a box under the list adds one from a line (`keyword | name | address`), taken on
//! Enter. Folders are one line, separated by `;`.
//!
//! Ported from Tinycast (owner's own project).

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, Focusable as _, SharedString, Subscription,
    Window, div, prelude::*,
};
use rust_i18n::t;

use super::rows::{card, command_field, row, row_desc, set, switch, text_button};
use super::{Page, SettingsPanel};
use crate::assets::Icon;
use crate::launcher::settings::{self as ls, LauncherSettings};
use crate::settings::{Settings, SettingsStore};
use crate::text_input::{InputEvent, TextInput};
use crate::theme;

/// The text boxes, by place in `SettingsPanel::launcher_inputs`.
pub(super) const HOTKEY: usize = 0;
pub(super) const FOLDERS: usize = 1;
pub(super) const CONTENT: usize = 2;
pub(super) const AI_KEY: usize = 3;
pub(super) const AI_MODEL: usize = 4;
/// From here the boxes add an entry on Enter; before, they are the setting itself.
pub(super) const ADD_LINK: usize = 5;
pub(super) const ADD_SNIPPET: usize = 6;
pub(super) const ADD_COMMAND: usize = 7;
pub(super) const WINDOW_KEY: usize = 8;
const FIELDS: usize = 9;

fn placeholder(ix: usize) -> String {
    match ix {
        HOTKEY => ls::DEFAULT_HOTKEY.to_owned(),
        FOLDERS | CONTENT => r"%USERPROFILE%; D:\dev".to_owned(),
        AI_KEY => t!("launcher.ai_key_ph").into_owned(),
        AI_MODEL => ls::DEFAULT_AI_MODEL.to_owned(),
        ADD_LINK => t!("launcher.quicklinks_ph").into_owned(),
        ADD_SNIPPET => t!("launcher.snippets_ph").into_owned(),
        ADD_COMMAND => t!("launcher.commands_ph").into_owned(),
        _ => t!("launcher.windows_ph").into_owned(),
    }
}

/// What the box of `ix` holds while the setting is as `l` says.
fn text_of(l: &LauncherSettings, ix: usize) -> String {
    match ix {
        HOTKEY => l.hotkey.clone(),
        FOLDERS => ls::folders_to_line(&l.file_folders),
        CONTENT => ls::folders_to_line(&l.content_folders),
        AI_KEY => l.ai_key.clone(),
        AI_MODEL => l.ai_model.clone(),
        _ => String::new(),
    }
}

/// Puts what was typed in box `ix` into the setting.
fn commit(l: &mut LauncherSettings, ix: usize, text: &str) {
    match ix {
        HOTKEY => {
            // An empty key would leave the bar with no way in: the default stays.
            let key = if text.is_empty() { ls::DEFAULT_HOTKEY } else { text };
            l.hotkey = key.to_owned();
        }
        FOLDERS => l.file_folders = ls::folders_from_line(text),
        CONTENT => l.content_folders = ls::folders_from_line(text),
        AI_KEY => l.ai_key = text.to_owned(),
        AI_MODEL => {
            let model = if text.is_empty() { ls::DEFAULT_AI_MODEL } else { text };
            l.ai_model = model.to_owned();
        }
        _ => {}
    }
}

/// Adds the entry a line says to box `ix`'s list; `false` if the line isn't one.
fn add(l: &mut LauncherSettings, ix: usize, text: &str) -> bool {
    match ix {
        ADD_LINK => l.add_quicklink(text),
        ADD_SNIPPET => l.add_snippet(text),
        ADD_COMMAND => l.add_command(text),
        WINDOW_KEY => text
            .split_once('=')
            .is_some_and(|(name, key)| l.set_window_hotkey(name.trim(), key.trim())),
        _ => false,
    }
}

/// The page's boxes, made with the panel.
pub(super) fn new_inputs(
    settings: &Settings,
    subscriptions: &mut Vec<Subscription>,
    window: &mut Window,
    cx: &mut Context<SettingsPanel>,
) -> Vec<Entity<TextInput>> {
    (0..FIELDS)
        .map(|ix| {
            let input = cx.new(|cx| {
                let mut input = TextInput::new(placeholder(ix), cx).key_stop();
                input.set_text(text_of(&settings.launcher, ix), cx);
                if ix == AI_KEY {
                    input.set_masked(true, cx);
                }
                input
            });
            subscriptions.push(cx.subscribe_in(
                &input,
                window,
                move |this, input, event, window, cx| {
                    this.on_launcher_input(ix, input, event, window, cx);
                },
            ));
            input
        })
        .collect()
}

impl SettingsPanel {
    fn on_launcher_input(
        &mut self,
        ix: usize,
        input: &Entity<TextInput>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = input.read(cx).committed_text().trim().to_owned();
        if ix < ADD_LINK {
            set(cx, move |s| commit(&mut s.launcher, ix, &text));
        } else if matches!(event, InputEvent::Confirm) && !text.is_empty() {
            let added = Rc::new(Cell::new(false));
            let flag = added.clone();
            set(cx, move |s| flag.set(add(&mut s.launcher, ix, &text)));
            if added.get() {
                input.update(cx, |input, cx| input.set_text("", cx));
            }
        }
        if matches!(event, InputEvent::Confirm | InputEvent::Cancel) {
            window.focus(&self.focus, cx);
        }
    }

    /// The boxes follow the settings changed elsewhere (a reset, an import), while they don't have
    /// the keyboard.
    pub(super) fn sync_launcher_inputs(&mut self, window: &Window, cx: &mut Context<Self>) {
        let launcher = SettingsStore::global(cx).read(cx).settings.launcher.clone();
        for ix in 0..ADD_LINK {
            let Some(input) = self.launcher_inputs.get(ix).cloned() else {
                continue;
            };
            if input.focus_handle(cx).is_focused(window) {
                continue;
            }
            let text = text_of(&launcher, ix);
            input.update(cx, |input, cx| {
                if input.text() != text {
                    input.set_text(text, cx);
                }
            });
        }
    }
}

fn field(p: &Page<'_>, ix: usize, cx: &Context<SettingsPanel>) -> AnyElement {
    let input = &p.panel.launcher_inputs[ix];
    let focused = input.focus_handle(cx).is_focused(p.window);
    command_field((input, focused))
}

/// A field wide enough for a line.
fn wide(p: &Page<'_>, ix: usize, cx: &Context<SettingsPanel>) -> AnyElement {
    let input = &p.panel.launcher_inputs[ix];
    let focused = input.focus_handle(cx).is_focused(p.window);
    crate::components::field_frame(focused)
        .w(theme::scaled_px(420.))
        .child(input.clone())
        .into_any_element()
}

pub(super) fn enabled(p: &Page<'_>, _: &mut Context<SettingsPanel>) -> AnyElement {
    card(
        Icon::Bolt,
        t!("launcher.enabled"),
        Some(t!("launcher.enabled_desc")),
        switch("launcher-enabled", p.s.launcher.enabled, |st| {
            st.launcher.enabled = !st.launcher.enabled;
            // The key only works while Arke stays in the background.
            if st.launcher.enabled {
                st.keep_running = true;
            }
        }),
    )
}

pub(super) fn hotkey(p: &Page<'_>, cx: &mut Context<SettingsPanel>) -> AnyElement {
    card(
        Icon::Bolt,
        t!("launcher.hotkey"),
        Some(t!("launcher.hotkey_desc")),
        field(p, HOTKEY, cx),
    )
}

/// One source's on/off row.
fn source(p: &Page<'_>, name: &'static str, id: &'static str, title: SharedString) -> AnyElement {
    card(
        Icon::Search,
        title,
        None,
        switch(id, p.s.launcher.source_on(name), move |st| {
            let on = st.launcher.source_on(name);
            st.launcher.set_source(name, !on);
        }),
    )
}

macro_rules! sources {
    ($($func:ident, $name:literal, $id:literal, $key:literal;)*) => {$(
        pub(super) fn $func(p: &Page<'_>, _: &mut Context<SettingsPanel>) -> AnyElement {
            source(p, $name, $id, SharedString::from(t!($key).into_owned()))
        }
    )*};
}

sources! {
    source_apps, "apps", "launcher-src-apps", "launcher.source_apps";
    source_files, "files", "launcher-src-files", "launcher.source_files";
    source_content, "content", "launcher-src-content", "launcher.source_content";
    source_windows, "windows", "launcher-src-windows", "launcher.source_windows";
    source_quicklinks, "quicklinks", "launcher-src-quicklinks", "launcher.source_quicklinks";
    source_snippets, "snippets", "launcher-src-snippets", "launcher.source_snippets";
    source_commands, "commands", "launcher-src-commands", "launcher.source_commands";
    source_emoji, "emoji", "launcher-src-emoji", "launcher.source_emoji";
    source_units, "units", "launcher-src-units", "launcher.source_units";
    source_ai, "ai", "launcher-src-ai", "launcher.source_ai";
}

pub(super) fn file_folders(p: &Page<'_>, cx: &mut Context<SettingsPanel>) -> AnyElement {
    card(
        Icon::Folder,
        t!("launcher.folders"),
        Some(t!("launcher.folders_desc")),
        wide(p, FOLDERS, cx),
    )
}

pub(super) fn content_folders(p: &Page<'_>, cx: &mut Context<SettingsPanel>) -> AnyElement {
    card(
        Icon::Folder,
        t!("launcher.content"),
        Some(t!("launcher.content_desc")),
        wide(p, CONTENT, cx),
    )
}

/// A Remove button for entry `ix` of a list; `remove` takes it out of the settings.
fn remove_button(
    id: &'static str,
    ix: usize,
    remove: fn(&mut LauncherSettings, usize),
) -> AnyElement {
    let button = crate::components::Button::new(
        SharedString::from(format!("{id}-{ix}")),
        t!("launcher.remove").to_string(),
    )
    .in_row()
    .key_stop()
    .on_click(move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
        set(cx, |s| remove(&mut s.launcher, ix));
    });
    button.into_any_element()
}

/// A list: its card (title, how to add, the box) and a row per entry.
fn list(
    heading: (SharedString, SharedString),
    add_box: AnyElement,
    entries: Vec<AnyElement>,
) -> AnyElement {
    let (title, desc) = heading;
    let mut column = div().flex().flex_col().child(row(
        Icon::Plus,
        title,
        Some(row_desc(desc.to_string().into())),
        add_box,
    ));
    for entry in entries {
        column = column.child(entry);
    }
    column.into_any_element()
}

fn entry(icon: Icon, title: String, desc: String, button: AnyElement) -> AnyElement {
    row(
        icon,
        SharedString::from(title),
        (!desc.is_empty()).then(|| row_desc(desc.into())),
        button,
    )
}

fn heading(title: &str, desc: &str) -> (SharedString, SharedString) {
    (
        SharedString::from(t!(title).into_owned()),
        SharedString::from(t!(desc).into_owned()),
    )
}

pub(super) fn quicklinks(p: &Page<'_>, cx: &mut Context<SettingsPanel>) -> AnyElement {
    let entries = p
        .s
        .launcher
        .quicklinks
        .iter()
        .enumerate()
        .map(|(ix, l)| {
            entry(
                Icon::Link,
                format!("{}  ·  {}", l.keyword, l.name),
                l.url.clone(),
                remove_button("launcher-link-rm", ix, |l, ix| {
                    if ix < l.quicklinks.len() {
                        l.quicklinks.remove(ix);
                    }
                }),
            )
        })
        .collect();
    list(
        heading("launcher.quicklinks", "launcher.quicklinks_desc"),
        wide(p, ADD_LINK, cx),
        entries,
    )
}

pub(super) fn snippets(p: &Page<'_>, cx: &mut Context<SettingsPanel>) -> AnyElement {
    let entries = p
        .s
        .launcher
        .snippets
        .iter()
        .enumerate()
        .map(|(ix, s)| {
            entry(
                Icon::Copy,
                format!("{}  ·  {}", s.keyword, s.name),
                s.text.replace('\n', " ⏎ "),
                remove_button("launcher-snippet-rm", ix, |l, ix| {
                    if ix < l.snippets.len() {
                        l.snippets.remove(ix);
                    }
                }),
            )
        })
        .collect();
    list(
        heading("launcher.snippets", "launcher.snippets_desc"),
        wide(p, ADD_SNIPPET, cx),
        entries,
    )
}

pub(super) fn commands(p: &Page<'_>, cx: &mut Context<SettingsPanel>) -> AnyElement {
    let entries = p
        .s
        .launcher
        .commands
        .iter()
        .enumerate()
        .map(|(ix, c)| {
            entry(
                Icon::Terminal,
                format!("{}  ·  {}", c.name, c.shell),
                c.command.clone(),
                remove_button("launcher-command-rm", ix, |l, ix| {
                    if ix < l.commands.len() {
                        l.commands.remove(ix);
                    }
                }),
            )
        })
        .collect();
    list(
        heading("launcher.commands", "launcher.commands_desc"),
        wide(p, ADD_COMMAND, cx),
        entries,
    )
}

/// The window actions with their keys, and the box that sets one.
pub(super) fn window_keys(p: &Page<'_>, cx: &mut Context<SettingsPanel>) -> AnyElement {
    let entries = ls::WINDOW_ACTIONS
        .iter()
        .map(|(name, _, _)| {
            let key = p.s.launcher.window_hotkey(name);
            let key = if key.is_empty() {
                t!("launcher.no_key").into_owned()
            } else {
                key
            };
            row(
                Icon::Window,
                SharedString::from((*name).to_owned()),
                None,
                div()
                    .text_size(theme::fs_12())
                    .text_color(theme::text_subtle())
                    .child(SharedString::from(key))
                    .into_any_element(),
            )
        })
        .collect();
    list(
        heading("launcher.windows", "launcher.windows_desc"),
        wide(p, WINDOW_KEY, cx),
        entries,
    )
}

pub(super) fn ai_key(p: &Page<'_>, cx: &mut Context<SettingsPanel>) -> AnyElement {
    card(
        Icon::Lock,
        t!("launcher.ai_key"),
        Some(t!("launcher.ai_key_desc")),
        field(p, AI_KEY, cx),
    )
}

pub(super) fn ai_model(p: &Page<'_>, cx: &mut Context<SettingsPanel>) -> AnyElement {
    card(Icon::Globe, t!("launcher.ai_model"), None, field(p, AI_MODEL, cx))
}

pub(super) fn ai_images(p: &Page<'_>, _: &mut Context<SettingsPanel>) -> AnyElement {
    card(
        Icon::Image,
        t!("launcher.ai_images"),
        Some(t!("launcher.ai_images_desc")),
        switch("launcher-ai-images", p.s.launcher.ai_images, |st| {
            st.launcher.ai_images = !st.launcher.ai_images;
        }),
    )
}

/// "Import from Tinycast": reads `%APPDATA%\TinycastWin` again, over the lists and keys here.
pub(super) fn import(_: &Page<'_>, _: &mut Context<SettingsPanel>) -> AnyElement {
    card(
        Icon::Refresh,
        t!("launcher.import"),
        Some(t!("launcher.import_desc")),
        text_button("launcher-import", t!("launcher.import_button"), |_, _, cx| {
            let dir = crate::paths::settings_file().and_then(|f| f.parent().map(ToOwned::to_owned));
            let mut taken = LauncherSettings::default();
            let found = crate::launcher::import::tinycast_dir()
                .zip(dir)
                .map(|(from, to)| crate::launcher::import::import_from(&from, &to, &mut taken));
            if found.is_some_and(|f| f.settings) {
                set(cx, move |s| {
                    taken.imported = true;
                    s.launcher = taken;
                });
            }
        }),
    )
}
