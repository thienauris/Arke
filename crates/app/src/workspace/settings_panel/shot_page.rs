//! Settings › Shot: the screenshot tool's Configuration window (General, Interface, Filename
//! Editor, Shortcuts), kept in `flameshot.ini` like FlameSharp keeps it (`shot/config.rs`), not in
//! Arke's `settings.json`. The global keys (Print, Ctrl+Print) are given back to the system while
//! a shortcut is being recorded, and a note says when another program holds Print.
//!
//! Ported from FlameSharp (owner's own project): `settings.go`. The labels are FlameSharp's own.

use std::borrow::Cow;

use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, Focusable as _, Keystroke, SharedString,
    Subscription, Window, div, prelude::*,
};
use rust_i18n::t;

use super::rows::{card, choice_with, row, row_desc};
use super::{Page, SettingsPanel};
use crate::assets::Icon;
use crate::settings::SettingsStore;
use crate::shot::config::{self, EXTRA_SHORTCUTS, TOOLS};
use crate::shot::keys;
use crate::shot::scroll_ui::settings as scroll;
use crate::text_input::{InputEvent, TextInput};
use crate::theme;

const SAVE_PATH: usize = 0;
const UNDO: usize = 1;
const JPEG: usize = 2;
const GEOM_TIME: usize = 3;
const UI_COLOR: usize = 4;
const CONTRAST: usize = 5;
const OPACITY: usize = 6;
const PALETTE: usize = 7;
const PATTERN: usize = 8;
const SCROLL_AMOUNT: usize = 9;
const SCROLL_DELAY: usize = 10;
const SCROLL_HEIGHT: usize = 11;
const FIELDS: usize = 12;

/// The page's own state: its text boxes, the shortcut being recorded, what to tell.
pub(super) struct State {
    inputs: Vec<Entity<TextInput>>,
    /// The shortcut waiting for a key, and what takes the key presses meanwhile.
    recording: Option<&'static str>,
    _keys: Option<Subscription>,
    /// Why the last key was not taken.
    note: Option<String>,
    /// "Reset" was clicked once.
    reset_armed: bool,
}

impl Drop for State {
    fn drop(&mut self) {
        // Closing Settings while a key is waited for gives the global keys back.
        if self.recording.is_some() {
            keys::pause(false);
        }
    }
}

/// The geometry display places, in the order of `showSelectionGeometry`.
const GEOMETRY: [&str; 6] = ["None", "Top Left", "Bottom Left", "Top Right", "Bottom Right", "Center"];
const EXTENSIONS: [&str; 3] = ["png", "jpg", "bmp"];

/// The on/off options: key, default, label, what it does.
const FLAGS: [(&str, bool, &str, &str); 11] = [
    ("showDesktopNotification", true, "Show desktop notifications", "Enable desktop notifications"),
    ("showAbortNotification", true, "Show abort notifications", "Enable abort notifications"),
    ("saveLastRegion", false, "Use last region for GUI mode", "Use the last region as the default selection for the next screenshot in GUI mode"),
    ("copyOnDoubleClick", true, "Copy on double click", "Enable Copy to clipboard on Double Click"),
    ("saveAfterCopy", false, "Save image after copy", "After copying the screenshot, save it to a file as well"),
    ("copyPathAfterSave", false, "Copy file path after save", "Copy the file path to clipboard after the file is saved"),
    ("antialiasingPinZoom", true, "Anti-aliasing image when zoom the pinned image", "After zooming the pinned image, should the image get smoothened or stay pixelated"),
    ("reverseArrow", false, "Reverse arrow", "Draw the arrow head first"),
    ("drawCircleCounterOutline", true, "Draw outline around circle counter", "Draw a contrasting ring around the counter bubble so it stays visible on any background"),
    ("insecurePixelate", false, "Insecure Pixelate", "Draw the pixelation effect in an insecure but more asethetic way."),
    ("predefinedColorPaletteLarge", false, "Use large predefined color palette", "Use a large predefined color palette"),
];

/// Date and time pieces for the file name: label, what it adds.
const SPECIFIERS: [(&str, &str); 22] = [
    ("Century (00-99)", "%C"),
    ("Year (00-99)", "%y"),
    ("Year (2000)", "%Y"),
    ("Month Name (jan)", "%b"),
    ("Month Name (january)", "%B"),
    ("Month (01-12)", "%m"),
    ("Week Day (1-7)", "%u"),
    ("Week (01-53)", "%V"),
    ("Day Name (mon)", "%a"),
    ("Day Name (monday)", "%A"),
    ("Day (01-31)", "%d"),
    ("Day of Month (1-31)", "%e"),
    ("Day (001-366)", "%j"),
    ("Time (%H-%M-%S)", "%H-%M-%S"),
    ("Time (%H-%M)", "%H-%M"),
    ("Hour (00-23)", "%H"),
    ("Hour (01-12)", "%I"),
    ("Minute (00-59)", "%M"),
    ("Second (00-59)", "%S"),
    ("Full Date (%m/%d/%y)", "%D"),
    ("Full Date (%Y-%m-%d)", "%F"),
    ("Full Date (%d-%m-%Y)", "%d-%m-%Y"),
];

fn placeholder(ix: usize) -> &'static str {
    match ix {
        SAVE_PATH => r"C:\Users\you\Pictures",
        UI_COLOR | CONTRAST => "#14b8a6",
        PALETTE => "picker, #ff0000, #00ff00",
        PATTERN => config::DEFAULT_PATTERN,
        _ => "",
    }
}

/// What box `ix` shows while the file says so.
fn text_of(ix: usize) -> String {
    config::with(|c| match ix {
        SAVE_PATH => c.save_path(),
        UNDO => c.int("undoLimit", 100, 1, 999).to_string(),
        JPEG => c.int("jpegQuality", 75, 0, 100).to_string(),
        GEOM_TIME => c.int("showSelectionGeometryHideTime", 3000, 0, 60_000).to_string(),
        UI_COLOR => c.color("uiColor", config::DEFAULT_UI_COLOR),
        CONTRAST => c.color("contrastUiColor", config::DEFAULT_CONTRAST_COLOR),
        OPACITY => (c.opacity() * 100 / 255).to_string(),
        PALETTE => c.user_colors().join(", "),
        PATTERN => c.text("filenamePattern", config::DEFAULT_PATTERN),
        SCROLL_AMOUNT => scroll::Settings::read(c).amount.to_string(),
        SCROLL_DELAY => scroll::Settings::read(c).delay_ms.to_string(),
        SCROLL_HEIGHT => scroll::Settings::read(c).max_height.to_string(),
        _ => String::new(),
    })
}

/// Puts what was typed in box `ix` into the file; what isn't valid stays as it was.
fn commit(ix: usize, text: &str) {
    let number = |lo: i32, hi: i32| text.parse::<i32>().ok().filter(|n| (lo..=hi).contains(n));
    config::with(|c| match ix {
        SAVE_PATH => {
            if std::path::Path::new(text).is_dir() {
                c.set("savePath", text);
            }
        }
        UNDO => {
            if let Some(n) = number(1, 999) {
                c.set_int("undoLimit", n);
            }
        }
        JPEG => {
            if let Some(n) = number(0, 100) {
                c.set_int("jpegQuality", n);
            }
        }
        GEOM_TIME => {
            if let Some(n) = number(0, 60_000) {
                c.set_int("showSelectionGeometryHideTime", n);
            }
        }
        UI_COLOR | CONTRAST => {
            if let Some(col) = config::parse_color(text) {
                let key = if ix == UI_COLOR { "uiColor" } else { "contrastUiColor" };
                c.set(key, &config::hex(col));
            }
        }
        OPACITY => {
            if let Some(n) = number(0, 100) {
                c.set_int("contrastOpacity", (n * 255 + 50) / 100);
            }
        }
        PALETTE => {
            let ok = text
                .split(',')
                .map(str::trim)
                .filter(|s| *s == "picker" || config::parse_color(s).is_some())
                .count();
            if ok >= 3 {
                c.set("userColors", text);
            }
        }
        PATTERN => c.set("filenamePattern", if text.is_empty() { config::DEFAULT_PATTERN } else { text }),
        SCROLL_AMOUNT => {
            if let Some(n) = number(scroll::AMOUNT.1, scroll::AMOUNT.2) {
                c.set_int(scroll::AMOUNT_KEY, n);
            }
        }
        SCROLL_DELAY => {
            if let Some(n) = number(scroll::DELAY.1, scroll::DELAY.2) {
                c.set_int(scroll::DELAY_KEY, n);
            }
        }
        SCROLL_HEIGHT => {
            if let Some(n) = number(scroll::HEIGHT.1, scroll::HEIGHT.2) {
                c.set_int(scroll::HEIGHT_KEY, n);
            }
        }
        _ => {}
    });
}

/// The page redraws: the panel follows the settings store.
fn changed(cx: &mut App) {
    SettingsStore::global(cx).update(cx, |_, cx| cx.notify());
}

impl State {
    pub(super) fn new(
        subscriptions: &mut Vec<Subscription>,
        window: &mut Window,
        cx: &mut Context<SettingsPanel>,
    ) -> Self {
        let inputs = (0..FIELDS)
            .map(|ix| {
                let input = cx.new(|cx| {
                    let mut input = TextInput::new(placeholder(ix), cx).key_stop();
                    input.set_text(text_of(ix), cx);
                    input
                });
                subscriptions.push(cx.subscribe_in(
                    &input,
                    window,
                    move |this, input, event, window, cx| {
                        let text = input.read(cx).committed_text().trim().to_owned();
                        commit(ix, &text);
                        if matches!(event, InputEvent::Confirm | InputEvent::Cancel) {
                            window.focus(&this.focus, cx);
                        }
                        changed(cx);
                    },
                ));
                input
            })
            .collect();
        Self {
            inputs,
            recording: None,
            _keys: None,
            note: None,
            reset_armed: false,
        }
    }
}

impl SettingsPanel {
    /// The boxes follow the file when it changed elsewhere (a reset, an import), while they don't
    /// have the keyboard.
    pub(super) fn sync_shot_inputs(&mut self, window: &Window, cx: &mut Context<Self>) {
        for (ix, input) in self.shot.inputs.clone().into_iter().enumerate() {
            if input.focus_handle(cx).is_focused(window) {
                continue;
            }
            let text = text_of(ix);
            input.update(cx, |input, cx| {
                if input.text() != text {
                    input.set_text(text, cx);
                }
            });
        }
    }

    /// Starts recording a key for `name`; the global keys are given back meanwhile.
    fn shot_record(&mut self, name: &'static str, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        let sub = cx.intercept_keystrokes(move |event, _, cx| {
            cx.stop_propagation();
            let key = event.keystroke.clone();
            let _ = this.update(cx, |this, cx| this.shot_key_pressed(&key, cx));
        });
        keys::pause(true);
        self.shot.recording = Some(name);
        self.shot._keys = Some(sub);
        self.shot.note = None;
        cx.notify();
    }

    fn shot_stop(&mut self, cx: &mut Context<Self>) {
        self.shot.recording = None;
        self.shot._keys = None;
        keys::pause(false);
        cx.notify();
    }

    /// A key while recording: Esc gives up, Backspace takes the key away, a key another action
    /// has is refused, anything else is taken.
    fn shot_key_pressed(&mut self, key: &Keystroke, cx: &mut Context<Self>) {
        let Some(name) = self.shot.recording else {
            return;
        };
        let m = key.modifiers;
        if key.key == "escape" && !m.modified() {
            self.shot_stop(cx);
            return;
        }
        if key.key == "backspace" && !m.modified() {
            config::with(|c| c.set_shortcut(name, ""));
            self.shot_stop(cx);
            changed(cx);
            return;
        }
        if key.is_modifier_key() {
            return;
        }
        let Some(text) = config::shortcut_text((m.control, m.alt, m.shift, m.platform), &key.key) else {
            return;
        };
        if config::with(|c| c.holder(&text, name)).is_some() {
            self.shot.note = Some(t!("shot.taken", key = text).into_owned());
            self.shot_stop(cx);
            return;
        }
        config::with(|c| c.set_shortcut(name, &text));
        self.shot.note = None;
        self.shot_stop(cx);
        changed(cx);
    }
}

// ----------------------------------------------------------------------------- pieces

fn stack(items: Vec<AnyElement>) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .children(items.into_iter().enumerate().map(|(ix, item)| {
            div()
                .when(ix > 0, |d| d.border_t_1().border_color(theme::line()))
                .child(item)
        }))
        .into_any_element()
}

fn button(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    crate::components::Button::new(id, label)
        .in_row()
        .key_stop()
        .on_click(on_click)
        .into_any_element()
}

fn field(p: &Page<'_>, ix: usize, cx: &Context<SettingsPanel>, wide: bool) -> AnyElement {
    let input = &p.panel.shot.inputs[ix];
    let focused = input.focus_handle(cx).is_focused(p.window);
    crate::components::field_frame(focused)
        .w(theme::scaled_px(if wide { 420. } else { 140. }))
        .child(input.clone())
        .into_any_element()
}

fn title(key: &str) -> SharedString {
    SharedString::from(t!(key).into_owned())
}

fn text(s: &'static str) -> Option<Cow<'static, str>> {
    (!s.is_empty()).then_some(Cow::Borrowed(s))
}

fn flag_card(key: &'static str, def: bool, label: &'static str, tip: &'static str) -> AnyElement {
    let on = config::with(|c| c.flag(key, def));
    card(
        Icon::Check,
        label,
        text(tip),
        crate::components::Switch::new(SharedString::from(format!("shot-flag-{key}")), on)
            .key_stop()
            .on_toggle(move |on, _, cx| {
                config::with(|c| c.set_flag(key, on));
                changed(cx);
            })
            .into_any_element(),
    )
}

// ----------------------------------------------------------------------------- General

pub(super) fn flags(_: &Page<'_>, _: &mut Context<SettingsPanel>) -> AnyElement {
    stack(FLAGS.iter().map(|(k, d, l, tip)| flag_card(*k, *d, *l, *tip)).collect())
}

pub(super) fn save_path(p: &Page<'_>, cx: &mut Context<SettingsPanel>) -> AnyElement {
    card(Icon::Folder, title("shot.save_path"), Some(t!("shot.save_path_desc")), field(p, SAVE_PATH, cx, true))
}

pub(super) fn save_ext(p: &Page<'_>, _: &mut Context<SettingsPanel>) -> AnyElement {
    let options: Vec<(usize, Cow<'static, str>)> = EXTENSIONS
        .iter()
        .enumerate()
        .map(|(ix, e)| (ix, Cow::Borrowed(*e)))
        .collect();
    let current = config::with(|c| EXTENSIONS.iter().position(|e| *e == c.save_ext()).unwrap_or(0));
    card(
        Icon::Image,
        title("shot.save_ext"),
        None,
        choice_with(
            "shot-ext",
            &options,
            current,
            |ix, cx| {
                config::with(|c| c.set("saveAsFileExtension", EXTENSIONS[ix]));
                changed(cx);
            },
            None,
            p.ui,
        ),
    )
}

pub(super) fn undo(p: &Page<'_>, cx: &mut Context<SettingsPanel>) -> AnyElement {
    card(Icon::Undo, title("shot.undo"), Some(t!("shot.range_1_999")), field(p, UNDO, cx, false))
}

pub(super) fn jpeg(p: &Page<'_>, cx: &mut Context<SettingsPanel>) -> AnyElement {
    card(Icon::Image, title("shot.jpeg"), Some(t!("shot.range_0_100")), field(p, JPEG, cx, false))
}

pub(super) fn geometry(p: &Page<'_>, _: &mut Context<SettingsPanel>) -> AnyElement {
    let options: Vec<(usize, Cow<'static, str>)> = GEOMETRY
        .iter()
        .enumerate()
        .map(|(ix, g)| (ix, Cow::Borrowed(*g)))
        .collect();
    let current = config::with(|c| usize::try_from(c.int("showSelectionGeometry", 4, 0, 5)).unwrap_or(4));
    card(
        Icon::Dimensions,
        title("shot.geometry"),
        None,
        choice_with(
            "shot-geometry",
            &options,
            current,
            |ix, cx| {
                config::with(|c| c.set_int("showSelectionGeometry", i32::try_from(ix).unwrap_or(4)));
                changed(cx);
            },
            None,
            p.ui,
        ),
    )
}

pub(super) fn geometry_time(p: &Page<'_>, cx: &mut Context<SettingsPanel>) -> AnyElement {
    card(Icon::Dimensions, title("shot.geometry_time"), Some(t!("shot.geometry_time_desc")), field(p, GEOM_TIME, cx, false))
}

/// The file's place, and "Reset" (asks twice).
pub(super) fn config_file(p: &Page<'_>, cx: &mut Context<SettingsPanel>) -> AnyElement {
    let path = config::with(|c| c.path().display().to_string());
    let armed = p.panel.shot.reset_armed;
    let label = if armed { t!("shot.reset_confirm") } else { t!("shot.reset") };
    card(
        Icon::Restore,
        title("shot.config_file"),
        Some(Cow::Owned(path)),
        button(
            "shot-reset",
            SharedString::from(label.into_owned()),
            cx.listener(move |this, _: &ClickEvent, _, cx| {
                if this.shot.reset_armed {
                    this.shot.reset_armed = false;
                    config::with(config::Config::reset_options);
                    changed(cx);
                } else {
                    this.shot.reset_armed = true;
                    cx.notify();
                }
            }),
        ),
    )
}

// ----------------------------------------------------------------------------- Scrolling capture

pub(super) fn scroll_method(p: &Page<'_>, _: &mut Context<SettingsPanel>) -> AnyElement {
    let options: Vec<(usize, Cow<'static, str>)> = scroll::METHODS
        .iter()
        .enumerate()
        .map(|(ix, m)| (ix, Cow::Borrowed(m.1)))
        .collect();
    let current = scroll::Settings::from_config().method;
    card(
        Icon::Bolt,
        title("shot.scroll_method"),
        Some(t!("shot.scroll_method_desc")),
        choice_with(
            "shot-scroll-method",
            &options,
            current,
            |ix, cx| {
                if let Some(m) = scroll::METHODS.get(ix) {
                    config::with(|c| c.set(scroll::METHOD_KEY, m.0));
                    changed(cx);
                }
            },
            None,
            p.ui,
        ),
    )
}

pub(super) fn scroll_amount(p: &Page<'_>, cx: &mut Context<SettingsPanel>) -> AnyElement {
    card(Icon::Dimensions, title("shot.scroll_amount"), Some(t!("shot.scroll_amount_desc")), field(p, SCROLL_AMOUNT, cx, false))
}

pub(super) fn scroll_delay(p: &Page<'_>, cx: &mut Context<SettingsPanel>) -> AnyElement {
    card(Icon::Dimensions, title("shot.scroll_delay"), Some(t!("shot.scroll_delay_desc")), field(p, SCROLL_DELAY, cx, false))
}

pub(super) fn scroll_top(_: &Page<'_>, _: &mut Context<SettingsPanel>) -> AnyElement {
    let on = scroll::Settings::from_config().to_top;
    card(
        Icon::Check,
        title("shot.scroll_top"),
        Some(t!("shot.scroll_top_desc")),
        crate::components::Switch::new("shot-scroll-top", on)
            .key_stop()
            .on_toggle(|on, _, cx| {
                config::with(|c| c.set_flag(scroll::TOP_KEY, on));
                changed(cx);
            })
            .into_any_element(),
    )
}

pub(super) fn scroll_height(p: &Page<'_>, cx: &mut Context<SettingsPanel>) -> AnyElement {
    card(Icon::Dimensions, title("shot.scroll_height"), Some(t!("shot.scroll_height_desc")), field(p, SCROLL_HEIGHT, cx, false))
}

pub(super) fn scroll_cut(_: &Page<'_>, _: &mut Context<SettingsPanel>) -> AnyElement {
    let on = scroll::Settings::from_config().cut_sides;
    card(
        Icon::Check,
        title("shot.scroll_cut"),
        Some(t!("shot.scroll_cut_desc")),
        crate::components::Switch::new("shot-scroll-cut", on)
            .key_stop()
            .on_toggle(|on, _, cx| {
                config::with(|c| c.set_flag(scroll::CUT_KEY, on));
                changed(cx);
            })
            .into_any_element(),
    )
}

// ----------------------------------------------------------------------------- Interface

pub(super) fn ui_color(p: &Page<'_>, cx: &mut Context<SettingsPanel>) -> AnyElement {
    card(Icon::Theme, title("shot.ui_color"), Some(t!("shot.color_desc")), field(p, UI_COLOR, cx, false))
}

pub(super) fn contrast_color(p: &Page<'_>, cx: &mut Context<SettingsPanel>) -> AnyElement {
    card(Icon::Theme, title("shot.contrast_color"), Some(t!("shot.color_desc")), field(p, CONTRAST, cx, false))
}

pub(super) fn opacity(p: &Page<'_>, cx: &mut Context<SettingsPanel>) -> AnyElement {
    card(Icon::Preview, title("shot.opacity"), Some(t!("shot.range_0_100")), field(p, OPACITY, cx, false))
}

/// The palette line, and the way back to the default one.
pub(super) fn palette(p: &Page<'_>, cx: &mut Context<SettingsPanel>) -> AnyElement {
    let reset = button(
        "shot-palette-reset",
        title("shot.palette_reset"),
        |_, _, cx| {
            config::with(|c| c.remove("userColors"));
            changed(cx);
        },
    );
    card(
        Icon::Theme,
        title("shot.palette"),
        Some(t!("shot.palette_desc")),
        div()
            .flex()
            .items_center()
            .gap(theme::s_8())
            .child(field(p, PALETTE, cx, true))
            .child(reset)
            .into_any_element(),
    )
}

pub(super) fn buttons(_: &Page<'_>, _: &mut Context<SettingsPanel>) -> AnyElement {
    let shown = config::with(|c| c.buttons());
    let mut items: Vec<AnyElement> = TOOLS
        .iter()
        .map(|t| {
            let code = t.code;
            card(
                Icon::Check,
                t.name,
                text(t.desc),
                crate::components::Switch::new(
                    SharedString::from(format!("shot-button-{}", t.key)),
                    shown.contains(&code),
                )
                .key_stop()
                .on_toggle(move |on, _, cx| {
                    config::with(|c| c.set_button(code, on));
                    changed(cx);
                })
                .into_any_element(),
            )
        })
        .collect();
    items.push(row(
        Icon::Check,
        title("shot.select_all"),
        None,
        button("shot-buttons-all", title("shot.select_all_button"), |_, _, cx| {
            let all: Vec<i32> = TOOLS.iter().map(|t| t.code).collect();
            config::with(|c| c.set_buttons(&all));
            changed(cx);
        }),
    ));
    stack(items)
}

// ----------------------------------------------------------------------------- Filename

pub(super) fn pattern(p: &Page<'_>, cx: &mut Context<SettingsPanel>) -> AnyElement {
    let preview = config::with(|c| {
        format!(
            "{}.{}",
            config::parsed_pattern(&c.text("filenamePattern", config::DEFAULT_PATTERN), config::local_now()),
            c.save_ext()
        )
    });
    let clear = button(
        "shot-pattern-clear",
        title("shot.pattern_clear"),
        cx.listener(|this, _: &ClickEvent, _, cx| {
            this.shot.inputs[PATTERN].update(cx, |i, cx| i.set_text(config::DEFAULT_PATTERN, cx));
            commit(PATTERN, config::DEFAULT_PATTERN);
            changed(cx);
        }),
    );
    stack(vec![
        card(
            Icon::Rename,
            title("shot.pattern"),
            Some(t!("shot.pattern_desc")),
            div()
                .flex()
                .items_center()
                .gap(theme::s_8())
                .child(field(p, PATTERN, cx, true))
                .child(clear)
                .into_any_element(),
        ),
        row(
            Icon::Preview,
            title("shot.preview"),
            None,
            div()
                .text_size(theme::fs_12())
                .text_color(theme::text_subtle())
                .child(SharedString::from(preview))
                .into_any_element(),
        ),
    ])
}

/// The pieces that can be added to the name, one button each.
pub(super) fn specifiers(_: &Page<'_>, cx: &mut Context<SettingsPanel>) -> AnyElement {
    let buttons = SPECIFIERS.iter().enumerate().map(|(ix, (label, spec))| {
        let spec = *spec;
        button(
            SharedString::from(format!("shot-spec-{ix}")),
            *label,
            cx.listener(move |this, _: &ClickEvent, _, cx| {
                let now = this.shot.inputs[PATTERN].read(cx).text().to_string();
                if now.len() + spec.len() <= 70 {
                    let next = format!("{now}{spec}");
                    this.shot.inputs[PATTERN].update(cx, |i, cx| i.set_text(next.clone(), cx));
                    commit(PATTERN, &next);
                    changed(cx);
                }
            }),
        )
    });
    row(
        Icon::Plus,
        title("shot.specifiers"),
        Some(row_desc(t!("shot.specifiers_desc"))),
        div()
            .flex()
            .flex_wrap()
            .justify_end()
            .gap(theme::s_6())
            .max_w(theme::scaled_px(460.))
            .children(buttons)
            .into_any_element(),
    )
}

// ----------------------------------------------------------------------------- Shortcuts

/// What to tell about the keys: that two work in every program, that another program holds
/// Print, why the last key wasn't taken.
pub(super) fn keys_note(p: &Page<'_>, cx: &mut Context<SettingsPanel>) -> AnyElement {
    let mut items = vec![row(
        Icon::Info,
        title("shot.global"),
        Some(row_desc(t!("shot.global_desc"))),
        div().into_any_element(),
    )];
    if keys::print_taken_cached() {
        items.push(row(
            Icon::Info,
            title("shot.print_taken"),
            Some(row_desc(t!("shot.print_taken_desc"))),
            button("shot-print-recheck", title("shot.recheck"), |_, _, cx| {
                keys::forget_probe();
                changed(cx);
            }),
        ));
    }
    // The daemon's warnings (`shot/daemon.rs`): a key another program holds, and Windows
    // keeping Print Screen for the Snipping Tool. Lines, never a pop-up.
    if let Some(problem) = crate::shot::status(cx) {
        items.push(row(Icon::Info, SharedString::from(problem), None, div().into_any_element()));
    }
    if let Some(warning) = crate::shot::snipping_warning(cx) {
        items.push(row(
            Icon::Info,
            SharedString::from(warning),
            None,
            button("shot-snipping-off", SharedString::from("Turn off Snipping Tool"), |_, _, cx| {
                crate::shot::turn_off_snipping(cx);
                changed(cx);
            }),
        ));
    }
    if let Some(note) = p.panel.shot.note.clone() {
        items.push(row(Icon::Info, SharedString::from(note), None, div().into_any_element()));
    }
    let _ = cx;
    stack(items)
}

fn key_row(
    ix: usize,
    name: &'static str,
    label: &'static str,
    recording: Option<&'static str>,
    cx: &mut Context<SettingsPanel>,
) -> AnyElement {
    let mine = recording == Some(name);
    let key = config::with(|c| c.shortcut(name));
    let shown = if mine {
        t!("shot.press").into_owned()
    } else if key.is_empty() {
        t!("shot.none").into_owned()
    } else {
        key
    };
    let key_button = button(
        SharedString::from(format!("shot-key-{name}")),
        SharedString::from(shown),
        cx.listener(move |this, _: &ClickEvent, _, cx| {
            if this.shot.recording == Some(name) {
                this.shot_stop(cx);
            } else {
                this.shot_record(name, cx);
            }
        }),
    );
    let _ = ix;
    let default = button(
        SharedString::from(format!("shot-key-default-{name}")),
        title("shot.default"),
        move |_, _, cx| {
            config::with(|c| c.reset_shortcut(name));
            changed(cx);
        },
    );
    row(
        Icon::Bolt,
        SharedString::from(label),
        None,
        div()
            .flex()
            .items_center()
            .gap(theme::s_8())
            .child(key_button)
            .child(default)
            .into_any_element(),
    )
}

pub(super) fn key_list(p: &Page<'_>, cx: &mut Context<SettingsPanel>) -> AnyElement {
    let recording = p.panel.shot.recording;
    let mut items: Vec<AnyElement> = Vec::new();
    for (ix, t) in TOOLS.iter().enumerate() {
        items.push(key_row(ix, t.key, t.desc, recording, cx));
    }
    for (ix, (name, label, _)) in EXTRA_SHORTCUTS.iter().enumerate() {
        items.push(key_row(TOOLS.len() + ix, *name, *label, recording, cx));
    }
    stack(items)
}
