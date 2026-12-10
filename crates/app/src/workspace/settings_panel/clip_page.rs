//! Settings › Clip: what the clipboard history keeps and the screen edge it slides out of.
//! The data is Clip's own `settings.json` (`clip/model.rs`), as Shot keeps its own file.
//!
//! Ported from Tinycast EdgeDrop (owner's own project): `settings.go`.

use std::borrow::Cow;

use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, Focusable as _, SharedString, Subscription,
    Window, div, prelude::*,
};
use rust_i18n::t;

use super::rows::{card, choice_with, command_field, row, row_desc};
use super::{Page, SettingsPanel};
use crate::assets::Icon;
use crate::clip::model::Settings;
use crate::clip::native;
use crate::clip::panel::prefs;
use crate::components::{Button, Switch};
use crate::text_input::{InputEvent, TextInput};
use crate::theme;

fn text(key: &'static str) -> Cow<'static, str> {
    t!(key)
}

fn toggle(
    cx: &App,
    icon: Icon,
    (id, title, desc): (&'static str, &'static str, &'static str),
    get: fn(&Settings) -> bool,
    put: fn(&mut Settings, bool),
) -> AnyElement {
    let control = Switch::new(id, get(&prefs::get(cx)))
        .key_stop()
        .on_toggle(move |on, _, cx| prefs::update(cx, |s| put(s, on)))
        .into_any_element();
    card(icon, text(title), Some(text(desc)), control)
}

fn pick<T: Copy + PartialEq + 'static>(
    p: &Page<'_>,
    icon: Icon,
    (id, title, desc): (&'static str, &'static str, &'static str),
    options: &[(T, Cow<'static, str>)],
    current: T,
    apply: fn(&mut Settings, T),
) -> AnyElement {
    let control = choice_with(
        id,
        options,
        current,
        move |v, cx| prefs::update(cx, |s| apply(s, v)),
        None,
        p.ui,
    );
    card(icon, text(title), Some(text(desc)), control)
}

fn plain<T: Copy>(values: &[(T, &'static str)]) -> Vec<(T, Cow<'static, str>)> {
    values
        .iter()
        .map(|(v, label)| (*v, Cow::Borrowed(*label)))
        .collect()
}

fn sizes<T: Copy>(values: [T; 3]) -> [(T, Cow<'static, str>); 3] {
    [
        (values[0], text("clip.small")),
        (values[1], text("clip.medium")),
        (values[2], text("clip.large")),
    ]
}

/// What the key box shows for the stored spelling.
fn key_text(cx: &App) -> String {
    prefs::get(cx).hotkey
}

/// The key box, made with the panel. The key is taken on Enter, so a half-typed one is never
/// registered; an empty box turns the key off, and what isn't a key leaves the old one.
pub(super) fn new_input(
    subscriptions: &mut Vec<Subscription>,
    window: &mut Window,
    cx: &mut Context<SettingsPanel>,
) -> Entity<TextInput> {
    let current = key_text(cx);
    let input = cx.new(|cx| {
        let mut input = TextInput::new("alt-c", cx).key_stop();
        input.set_text(current, cx);
        input
    });
    subscriptions.push(cx.subscribe_in(
        &input,
        window,
        |this, input, event, window, cx| {
            if matches!(event, InputEvent::Confirm) {
                let text = input.read(cx).committed_text().trim().to_owned();
                let key = if text.is_empty() {
                    Some(String::new())
                } else {
                    crate::commands::canonical(&crate::launcher::settings::to_arke_key(&text))
                };
                if let Some(key) = key {
                    prefs::update(cx, |s| s.hotkey = key);
                }
            }
            if matches!(event, InputEvent::Confirm | InputEvent::Cancel) {
                window.focus(&this.focus, cx);
                let stored = key_text(cx);
                input.update(cx, |input, cx| input.set_text(stored, cx));
            }
        },
    ));
    input
}

impl SettingsPanel {
    /// The box follows the setting changed elsewhere, while it doesn't have the keyboard.
    pub(super) fn sync_clip_input(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.clip_hotkey.focus_handle(cx).is_focused(window) {
            return;
        }
        let stored = key_text(cx);
        self.clip_hotkey.update(cx, |input, cx| {
            if input.text() != stored {
                input.set_text(stored, cx);
            }
        });
    }
}

pub(super) fn hotkey(p: &Page<'_>, cx: &mut Context<SettingsPanel>) -> AnyElement {
    let input = &p.panel.clip_hotkey;
    let focused = input.focus_handle(cx).is_focused(p.window);
    // Why the key does not work (another program holds it), in place of the description.
    let desc = match native::hotkey_problem(cx) {
        Some(problem) => div()
            .text_size(theme::fs_12())
            .text_color(theme::danger())
            .child(problem)
            .into_any_element(),
        None => row_desc(text("clip.hotkey_desc")),
    };
    row(
        Icon::Bolt,
        SharedString::from(text("clip.hotkey").into_owned()),
        Some(desc),
        command_field((input, focused)),
    )
}

pub(super) fn enabled(_: &Page<'_>, cx: &mut Context<SettingsPanel>) -> AnyElement {
    toggle(
        cx,
        Icon::Power,
        ("clip-enabled", "clip.enabled", "clip.enabled_desc"),
        |s| s.enabled,
        |s, on| s.enabled = on,
    )
}

/// Deleting can't be undone, so the first press only asks for a second one.
pub(super) fn clear(p: &Page<'_>, cx: &mut Context<SettingsPanel>) -> AnyElement {
    let armed = p.panel.clip_clear_armed;
    let label = if armed {
        text("clip.clear_confirm")
    } else {
        text("clip.clear_button")
    };
    let button = Button::new("clip-clear", label.into_owned())
        .in_row()
        .key_stop()
        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
            if std::mem::replace(&mut this.clip_clear_armed, false) {
                native::clear_history(cx);
            } else {
                this.clip_clear_armed = true;
            }
            cx.notify();
        }));
    card(
        Icon::Trash,
        text("clip.clear"),
        Some(text("clip.clear_desc")),
        button.into_any_element(),
    )
}

pub(super) fn paused(_: &Page<'_>, cx: &mut Context<SettingsPanel>) -> AnyElement {
    toggle(
        cx,
        Icon::EyeOff,
        ("clip-paused", "clip.paused", "clip.paused_desc"),
        |s| s.incognito,
        |s, on| s.incognito = on,
    )
}

pub(super) fn history_limit(p: &Page<'_>, cx: &mut Context<SettingsPanel>) -> AnyElement {
    let s = prefs::get(cx);
    pick(
        p,
        Icon::History,
        ("clip-limit", "clip.limit", "clip.limit_desc"),
        &plain(&[(100, "100"), (250, "250"), (500, "500"), (1000, "1000")]),
        s.history_limit,
        |s, v| s.history_limit = v,
    )
}

pub(super) fn auto_delete(p: &Page<'_>, cx: &mut Context<SettingsPanel>) -> AnyElement {
    let s = prefs::get(cx);
    let mut options = vec![(0., text("clip.never"))];
    options.extend(plain(&[(1., "1h"), (6., "6h"), (24., "24h"), (168., "7d")]));
    pick(
        p,
        Icon::Clock,
        ("clip-auto-delete", "clip.auto_delete", "clip.auto_delete_desc"),
        &options,
        s.auto_delete_hours,
        |s, v| s.auto_delete_hours = v,
    )
}

pub(super) fn clear_on_restart(_: &Page<'_>, cx: &mut Context<SettingsPanel>) -> AnyElement {
    toggle(
        cx,
        Icon::History,
        ("clip-clear-restart", "clip.clear_restart", "clip.clear_restart_desc"),
        |s| s.clear_unpinned_on_restart,
        |s, on| s.clear_unpinned_on_restart = on,
    )
}

pub(super) fn sounds(_: &Page<'_>, cx: &mut Context<SettingsPanel>) -> AnyElement {
    toggle(
        cx,
        Icon::Volume,
        ("clip-sounds", "clip.sounds", "clip.sounds_desc"),
        |s| s.sound_effects,
        |s, on| s.sound_effects = on,
    )
}

pub(super) fn side(p: &Page<'_>, cx: &mut Context<SettingsPanel>) -> AnyElement {
    let s = prefs::get(cx);
    pick(
        p,
        Icon::Sidebar,
        ("clip-side", "clip.side", "clip.side_desc"),
        &[(false, text("clip.left")), (true, text("clip.right"))],
        s.is_right(),
        |s, right| s.stick_position = if right { "right" } else { "left" }.to_owned(),
    )
}

pub(super) fn monitor(p: &Page<'_>, cx: &mut Context<SettingsPanel>) -> AnyElement {
    let s = prefs::get(cx);
    let monitors = crate::clip::panel::monitors();
    let options: Vec<(usize, Cow<'static, str>)> = monitors
        .iter()
        .enumerate()
        .map(|(n, m)| {
            let label = format!("{} · {}×{}", n + 1, m.bounds.width, m.bounds.height);
            (n, Cow::Owned(label))
        })
        .collect();
    let current = crate::clip::panel::chosen(&monitors, &s)
        .and_then(|c| monitors.iter().position(|m| m.id == c.id))
        .unwrap_or(0);
    pick(
        p,
        Icon::Window,
        ("clip-monitor", "clip.monitor", "clip.monitor_desc"),
        &options,
        current,
        |s, n| {
            // Its shape is remembered too, to find it again if Windows renames it.
            if let Some(m) = crate::clip::panel::monitors().get(n) {
                s.stick_display_id = Some(m.id);
                s.stick_display_work_area = Some(m.work_area);
                s.stick_display_scale_factor = Some(m.scale);
            }
        },
    )
}

pub(super) fn height(p: &Page<'_>, cx: &mut Context<SettingsPanel>) -> AnyElement {
    let s = prefs::get(cx);
    pick(
        p,
        Icon::Dimensions,
        ("clip-height", "clip.height", "clip.height_desc"),
        &sizes([0.5, 0.65, 0.8]),
        s.panel_height,
        |s, v| s.panel_height = v,
    )
}

pub(super) fn position(p: &Page<'_>, cx: &mut Context<SettingsPanel>) -> AnyElement {
    let s = prefs::get(cx);
    pick(
        p,
        Icon::Sort,
        ("clip-position", "clip.position", "clip.position_desc"),
        &[
            (0., text("clip.top")),
            (0.25, Cow::Borrowed("25%")),
            (0.5, text("clip.center")),
            (0.75, Cow::Borrowed("75%")),
            (1., text("clip.bottom")),
        ],
        s.vertical_offset,
        |s, v| s.vertical_offset = v,
    )
}

pub(super) fn hover_open(_: &Page<'_>, cx: &mut Context<SettingsPanel>) -> AnyElement {
    toggle(
        cx,
        Icon::Open,
        ("clip-hover", "clip.hover", "clip.hover_desc"),
        |s| s.hover_activation,
        |s, on| s.hover_activation = on,
    )
}

pub(super) fn trigger_height(p: &Page<'_>, cx: &mut Context<SettingsPanel>) -> AnyElement {
    let s = prefs::get(cx);
    pick(
        p,
        Icon::Density,
        ("clip-trigger-height", "clip.trigger_height", "clip.trigger_height_desc"),
        &sizes([0.25, 0.4, 0.6]),
        s.hot_zone_height,
        |s, v| s.hot_zone_height = v,
    )
}

pub(super) fn trigger_width(p: &Page<'_>, cx: &mut Context<SettingsPanel>) -> AnyElement {
    let s = prefs::get(cx);
    pick(
        p,
        Icon::Split,
        ("clip-trigger-width", "clip.trigger_width", "clip.trigger_width_desc"),
        &sizes([3, 6, 12]),
        s.hot_zone_width,
        |s, v| s.hot_zone_width = v,
    )
}

pub(super) fn trigger_align(p: &Page<'_>, cx: &mut Context<SettingsPanel>) -> AnyElement {
    let s = prefs::get(cx);
    let current = ["top", "bottom"]
        .into_iter()
        .find(|a| *a == s.trigger_alignment)
        .unwrap_or("center");
    pick(
        p,
        Icon::Sort,
        ("clip-trigger-align", "clip.trigger_align", "clip.trigger_align_desc"),
        &[
            ("top", text("clip.top")),
            ("center", text("clip.center")),
            ("bottom", text("clip.bottom")),
        ],
        current,
        |s, v| v.clone_into(&mut s.trigger_alignment),
    )
}

pub(super) fn edge_hint(_: &Page<'_>, cx: &mut Context<SettingsPanel>) -> AnyElement {
    toggle(
        cx,
        Icon::Info,
        ("clip-hint", "clip.hint", "clip.hint_desc"),
        |s| s.show_edge_location_hint,
        |s, on| s.show_edge_location_hint = on,
    )
}

pub(super) fn fullscreen(_: &Page<'_>, cx: &mut Context<SettingsPanel>) -> AnyElement {
    toggle(
        cx,
        Icon::Fullscreen,
        ("clip-fullscreen", "clip.fullscreen", "clip.fullscreen_desc"),
        |s| s.suppress_in_fullscreen,
        |s, on| s.suppress_in_fullscreen = on,
    )
}

pub(super) fn indicator(_: &Page<'_>, cx: &mut Context<SettingsPanel>) -> AnyElement {
    toggle(
        cx,
        Icon::Copy,
        ("clip-indicator", "clip.indicator", "clip.indicator_desc"),
        |s| s.show_copy_indicator,
        |s, on| s.show_copy_indicator = on,
    )
}

/// The copy indicator's look: the picker opens beside the screen edge, as in EdgeDrop.
pub(super) fn indicator_style(_: &Page<'_>, cx: &mut Context<SettingsPanel>) -> AnyElement {
    let s = prefs::get(cx);
    let name = native::STYLES
        .iter()
        .find(|(style, _)| *style == s.copy_indicator_style)
        .map_or(native::STYLES[0].1, |(_, name)| *name);
    let button = Button::new("clip-style", t!("clip.style_change", name = name).to_string())
        .in_row()
        .key_stop()
        .disabled(!s.show_copy_indicator)
        .on_click(|_: &ClickEvent, _: &mut Window, cx: &mut App| native::open_style_picker(cx));
    card(
        Icon::Theme,
        text("clip.style"),
        Some(text("clip.style_desc")),
        button.into_any_element(),
    )
}
