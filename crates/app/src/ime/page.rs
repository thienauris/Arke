//! Settings > Typing: Vietnamese typing on or off, the input method and its options, the
//! shortcut that switches Vietnamese/English, the per-app memory and the abbreviations. Every
//! change is saved and applied at once (`super::apply`).

use gpui::{
    AnyElement, ClickEvent, Context, Entity, Keystroke, SharedString, Subscription, Task, Window,
    div, prelude::*, svg,
};

use super::engine::{self, Method, Tone};
use super::settings::{Abbreviation, ImeOpts, Shortcut};
use super::{ImeService, NAME};
use crate::assets::Icon;
use crate::components::{Button, IconButton, IconButtonSize, Segmented, Switch, segment};
use crate::text_input::{InputEvent, TextInput};
use crate::theme;

/// Settings > Typing.
pub(crate) struct TypingPage {
    opts: ImeOpts,
    /// The new abbreviation's two boxes.
    short: Entity<TextInput>,
    full: Entity<TextInput>,
    /// Takes every key press while the shortcut is being recorded.
    recording: Option<Subscription>,
    /// Why the last change could not be saved or applied, or what is wrong with the new
    /// abbreviation.
    err: Option<String>,
    /// The pictures show the page in two halves (it is taller than their window): 1 the typing
    /// options, 2 switching and abbreviations. `None` in Settings: the whole page.
    part: Option<u8>,
    /// Follows the service: the mode switched by the shortcut, an app remembered by the hook.
    _wake: Task<()>,
    _subs: Vec<Subscription>,
}

/// The Windows virtual-key code of a key as GPUI names it; `None` for keys that cannot be part
/// of the switch shortcut.
pub fn vk_of_key(key: &str) -> Option<u32> {
    let mut chars = key.chars();
    if let (Some(c), None) = (chars.next(), chars.clone().next()) {
        return Some(match c {
            'a'..='z' => c.to_ascii_uppercase() as u32,
            '0'..='9' => c as u32,
            '`' => 0xC0,
            ';' => 0xBA,
            '=' => 0xBB,
            ',' => 0xBC,
            '-' => 0xBD,
            '.' => 0xBE,
            '/' => 0xBF,
            '[' => 0xDB,
            '\\' => 0xDC,
            ']' => 0xDD,
            '\'' => 0xDE,
            _ => return None,
        });
    }
    match key {
        "space" => Some(0x20),
        "tab" => Some(0x09),
        _ => {
            let n: u32 = key.strip_prefix('f')?.parse().ok()?;
            (1..=24).contains(&n).then_some(0x6F + n)
        }
    }
}

/// The shortcut a pressed key makes. A key alone or with only Shift is typing, not a shortcut.
pub fn shortcut_from(ctrl: bool, alt: bool, shift: bool, win: bool, key: &str) -> Option<Shortcut> {
    let vk = vk_of_key(key)?;
    (ctrl || alt || win).then_some(Shortcut { ctrl, shift, alt, win, vk })
}

/// The abbreviation the two boxes make, or what is wrong with it.
pub fn new_abbreviation(
    list: &[Abbreviation],
    short: &str,
    full: &str,
) -> Result<Abbreviation, String> {
    let (short, full) = (short.trim(), full.trim());
    if short.is_empty() || full.is_empty() {
        return Err("Type the short word and the text it stands for".to_owned());
    }
    if list.iter().any(|a| a.short == short) {
        return Err(format!("\"{short}\" is already in the list"));
    }
    match engine::shortcut_error(short, full) {
        Some(_) if !short.chars().all(|c| c.is_ascii_alphanumeric()) || short.len() > 32 => {
            Err("The short word is 1 to 32 letters or digits, without marks or spaces".to_owned())
        }
        Some(_) => Err("The text is 1 to 500 characters on one line".to_owned()),
        None => Ok(Abbreviation { short: short.to_owned(), full: full.to_owned() }),
    }
}

impl TypingPage {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let short = cx.new(|cx| TextInput::new("vn", cx).key_stop());
        let full = cx.new(|cx| TextInput::new("Việt Nam", cx).key_stop());
        let mut subs = Vec::new();
        for input in [&short, &full] {
            subs.push(cx.subscribe_in(input, window, |this, _, event, _, cx| match event {
                InputEvent::Confirm => this.add_abbreviation(cx),
                InputEvent::Changed if this.err.is_some() => {
                    this.err = None;
                    cx.notify();
                }
                _ => {}
            }));
        }
        let changes = ImeService::global().subscribe();
        let wake = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(200)).await;
                if changes.drain().count() == 0 {
                    continue;
                }
                let alive = this.update(cx, |this, cx| {
                    if this.part.is_none() {
                        this.opts = super::current_opts();
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        });
        Self {
            opts: super::current_opts(),
            short,
            full,
            recording: None,
            err: None,
            part: None,
            _wake: wake,
            _subs: subs,
        }
    }

    /// The page with made-up content, for the pictures (`shots.rs`): one half of it (`part`);
    /// `filled` is on with a few remembered apps and abbreviations; `recording` shows the
    /// shortcut being recorded.
    pub(crate) fn preview(
        &mut self,
        part: u8,
        filled: bool,
        recording: bool,
        cx: &mut Context<Self>,
    ) {
        self.part = Some(part);
        let mut opts = ImeOpts::default();
        if filled {
            opts.enabled = true;
            opts.abbreviations_on = true;
            opts.abbreviations = engine::builtin_shortcuts()
                .into_iter()
                .take(4)
                .map(|(short, full)| Abbreviation { short, full })
                .collect();
            opts.app_modes.insert("chrome.exe".into(), true);
            opts.app_modes.insert("code.exe".into(), false);
            opts.app_modes.insert("zalo.exe".into(), true);
        }
        self.opts = opts;
        self.recording = None;
        if recording {
            self.record(cx);
        }
        cx.notify();
    }

    /// Saves and applies the settings as they are now.
    fn commit(&mut self, cx: &mut Context<Self>) {
        self.err = super::apply(&self.opts).err();
        cx.notify();
    }

    fn record(&mut self, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        let keys = cx.intercept_keystrokes(move |event, _, cx| {
            cx.stop_propagation();
            let key = event.keystroke.clone();
            // The page may be closed by now; the key then goes nowhere.
            let _ = this.update(cx, |this, cx| this.shortcut_pressed(&key, cx));
        });
        self.recording = Some(keys);
        cx.notify();
    }

    /// A key pressed while recording: Esc gives up, a key with Ctrl, Alt or Win is taken, any
    /// other key is ignored.
    fn shortcut_pressed(&mut self, key: &Keystroke, cx: &mut Context<Self>) {
        if self.recording.is_none() {
            return;
        }
        let m = key.modifiers;
        if key.key == "escape" && !m.modified() {
            self.recording = None;
            cx.notify();
            return;
        }
        if let Some(shortcut) = shortcut_from(m.control, m.alt, m.shift, m.platform, &key.key) {
            self.set_shortcut(shortcut, cx);
        }
    }

    fn set_shortcut(&mut self, shortcut: Shortcut, cx: &mut Context<Self>) {
        self.recording = None;
        self.opts.shortcut = shortcut;
        self.commit(cx);
    }

    fn add_abbreviation(&mut self, cx: &mut Context<Self>) {
        let short = self.short.read(cx).text().to_owned();
        let full = self.full.read(cx).text().to_owned();
        match new_abbreviation(&self.opts.abbreviations, &short, &full) {
            Ok(a) => {
                self.opts.abbreviations.push(a);
                self.opts.abbreviations_on = true;
                self.short.update(cx, |input, cx| input.set_text("", cx));
                self.full.update(cx, |input, cx| input.set_text("", cx));
                self.commit(cx);
            }
            Err(e) => {
                self.err = Some(e);
                cx.notify();
            }
        }
    }

    /// Adds Rustkey's common abbreviations that are not in the list yet.
    fn add_common(&mut self, cx: &mut Context<Self>) {
        for (short, full) in engine::builtin_shortcuts() {
            if !self.opts.abbreviations.iter().any(|a| a.short == short) {
                self.opts.abbreviations.push(Abbreviation { short, full });
            }
        }
        self.opts.abbreviations_on = true;
        self.commit(cx);
    }

    fn switch(
        &self,
        id: &'static str,
        on: bool,
        put: fn(&mut ImeOpts, bool),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let view = cx.entity();
        Switch::new(id, on)
            .key_stop()
            .on_toggle(move |on, _, cx| {
                view.update(cx, |this, cx| {
                    put(&mut this.opts, on);
                    this.commit(cx);
                });
            })
            .into_any_element()
    }

    /// A two-way choice as a segmented control.
    fn choice<T: Copy + PartialEq + 'static>(
        id: &'static str,
        items: [(T, &'static str); 2],
        current: T,
        put: fn(&mut ImeOpts, T),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut bar = Segmented::new();
        for (ix, (value, label)) in items.into_iter().enumerate() {
            let el = div()
                .id(SharedString::from(format!("{id}-{ix}")))
                .h(theme::h_ctl_sm())
                .px(theme::s_12())
                .flex()
                .items_center()
                .cursor_pointer()
                .text_size(theme::fs_13())
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    put(&mut this.opts, value);
                    this.commit(cx);
                }))
                .child(label);
            bar = bar.child(segment(el, current == value, theme::text_muted()).into_any_element());
        }
        bar.into_div().into_any_element()
    }

    /// The shortcut's control: its keys and "Change", or the recording prompt.
    fn shortcut_control(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.recording.is_none() {
            return div()
                .flex()
                .items_center()
                .gap(theme::s_8())
                .child(keys_label(self.opts.shortcut.label()))
                .child(
                    Button::new("ime-shortcut-change", "Change")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.record(cx))),
                )
                .into_any_element();
        }
        let alt_z = Shortcut { ctrl: false, shift: false, alt: true, win: false, vk: 0x5A };
        let mut bar = div().flex().items_center().gap(theme::s_8()).child(
            div()
                .text_size(theme::fs_12())
                .text_color(theme::text_subtle())
                .child("Press the keys, or pick:"),
        );
        for (id, shortcut) in
            [("ime-shortcut-ctrl-shift", Shortcut::default()), ("ime-shortcut-alt-z", alt_z)]
        {
            bar = bar.child(Button::new(id, shortcut.label()).on_click(cx.listener(
                move |this, _: &ClickEvent, _, cx| this.set_shortcut(shortcut, cx),
            )));
        }
        bar.child(Button::new("ime-shortcut-cancel", "Cancel").on_click(cx.listener(
            |this, _: &ClickEvent, _, cx| {
                this.recording = None;
                cx.notify();
            },
        )))
            .into_any_element()
    }

    /// The remembered apps, one line each: the program, its language, a button to forget it.
    fn app_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        self.opts
            .app_modes
            .iter()
            .enumerate()
            .map(|(ix, (exe, vietnamese))| {
                let (name, on) = (exe.clone(), *vietnamese);
                let mut bar = Segmented::new();
                for (label, value) in [("VI", true), ("EN", false)] {
                    let name = name.clone();
                    let el = div()
                        .id(SharedString::from(format!("ime-app-{ix}-{label}")))
                        .h(theme::h_ctl_sm())
                        .px(theme::s_8())
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .text_size(theme::fs_12())
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.opts.app_modes.insert(name.clone(), value);
                            this.commit(cx);
                        }))
                        .child(label);
                    bar = bar.child(segment(el, on == value, theme::text_muted()).into_any_element());
                }
                let forget = name.clone();
                list_row(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(theme::fs_13())
                        .child(SharedString::from(name))
                        .into_any_element(),
                    div()
                        .flex()
                        .items_center()
                        .gap(theme::s_8())
                        .child(bar.into_div())
                        .child(
                            IconButton::new(
                                SharedString::from(format!("ime-app-forget-{ix}")),
                                Icon::Trash,
                                "Forget this app",
                            )
                            .size(IconButtonSize::Small)
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.opts.app_modes.remove(&forget);
                                this.commit(cx);
                            })),
                        )
                        .into_any_element(),
                )
            })
            .collect()
    }

    /// The abbreviations, one line each, then the line that adds one.
    fn abbreviation_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut rows: Vec<AnyElement> = self
            .opts
            .abbreviations
            .iter()
            .enumerate()
            .map(|(ix, a)| {
                list_row(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(theme::s_12())
                        .text_size(theme::fs_13())
                        .child(
                            div()
                                .w(theme::scaled_px(96.))
                                .flex_none()
                                .truncate()
                                .font_weight(theme::FW_STRONG)
                                .child(SharedString::from(a.short.clone())),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(theme::text_muted())
                                .child(SharedString::from(a.full.clone())),
                        )
                        .into_any_element(),
                    IconButton::new(
                        SharedString::from(format!("ime-abbr-remove-{ix}")),
                        Icon::Trash,
                        "Remove this abbreviation",
                    )
                    .size(IconButtonSize::Small)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if ix < this.opts.abbreviations.len() {
                            this.opts.abbreviations.remove(ix);
                            this.commit(cx);
                        }
                    }))
                    .into_any_element(),
                )
            })
            .collect();
        let has_common = engine::builtin_shortcuts()
            .iter()
            .all(|(short, _)| self.opts.abbreviations.iter().any(|a| &a.short == short));
        rows.push(list_row(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(theme::s_8())
                .child(div().w(theme::scaled_px(96.)).flex_none().child(field_for(&self.short)))
                .child(div().flex_1().min_w_0().child(field_for(&self.full)))
                .into_any_element(),
            div()
                .flex()
                .items_center()
                .gap(theme::s_8())
                .child(
                    Button::new("ime-abbr-add", "Add")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.add_abbreviation(cx);
                        })),
                )
                .when(!has_common, |d| {
                    d.child(Button::new("ime-abbr-common", "Add common ones").on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| this.add_common(cx)),
                    ))
                })
                .into_any_element(),
        ));
        rows
    }
}

fn field_for(input: &Entity<TextInput>) -> AnyElement {
    crate::components::field_frame(false).child(input.clone()).into_any_element()
}

/// Keys as a small framed label (`Ctrl + Shift`).
fn keys_label(text: String) -> AnyElement {
    div()
        .h(theme::h_ctl_sm())
        .px(theme::s_8())
        .flex()
        .items_center()
        .rounded(theme::r_4())
        .border_1()
        .border_color(theme::line())
        .text_size(theme::fs_12())
        .text_color(theme::text())
        .child(SharedString::from(text))
        .into_any_element()
}

/// A box with hairlines between its rows, as the other Settings pages draw a group.
fn boxed(rows: Vec<AnyElement>) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .rounded(theme::r_8())
        .bg(theme::card())
        .border_1()
        .border_color(theme::line())
        .overflow_hidden()
        .children(rows.into_iter().enumerate().map(|(ix, row)| {
            div().when(ix > 0, |d| d.border_t_1().border_color(theme::line())).child(row)
        }))
        .into_any_element()
}

fn heading(text: &'static str) -> AnyElement {
    div()
        .pt(theme::s_8())
        .px(theme::s_4())
        .text_size(theme::fs_13())
        .font_weight(theme::FW_STRONG)
        .text_color(theme::text_muted())
        .child(text)
        .into_any_element()
}

/// A row: icon, title over a second line, the control on the right.
fn row(icon: Icon, title: &'static str, desc: &'static str, control: AnyElement) -> AnyElement {
    div()
        .min_h(theme::scaled_px(64.))
        .px(theme::s_16())
        .py(theme::s_12())
        .flex()
        .items_center()
        .gap(theme::s_16())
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
                    div().text_size(theme::fs_12()).text_color(theme::text_subtle()).child(desc),
                ),
        )
        .child(div().flex_none().child(control))
        .into_any_element()
}

/// A line of a list inside a group (an app, an abbreviation), lined up with the rows' text.
fn list_row(body: AnyElement, control: AnyElement) -> AnyElement {
    div()
        .min_h(theme::scaled_px(44.))
        .pl(theme::scaled_px(52.))
        .pr(theme::s_16())
        .py(theme::s_6())
        .flex()
        .items_center()
        .gap(theme::s_12())
        .child(body)
        .child(div().flex_none().child(control))
        .into_any_element()
}

impl Render for TypingPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let o = self.opts.clone();
        let typing = vec![
            row(
                Icon::Power,
                "Vietnamese typing",
                "Type Vietnamese in every app. Off: Arke leaves the keyboard alone",
                self.switch("ime-enabled", o.enabled, |o, on| o.enabled = on, cx),
            ),
            row(
                Icon::Globe,
                "Language",
                "What the keys type now; the tray's VI/EN icon and the shortcut switch it too",
                Self::choice(
                    "ime-mode",
                    [(true, "Vietnamese"), (false, "English")],
                    o.vietnamese,
                    |o, on| o.vietnamese = on,
                    cx,
                ),
            ),
            row(
                Icon::Keyboard,
                "Input method",
                "Telex: aa \u{2192} â, s \u{2192} sắc. VNI: a6 \u{2192} â, a1 \u{2192} sắc",
                Self::choice(
                    "ime-method",
                    [(Method::Telex, "Telex"), (Method::Vni, "VNI")],
                    o.method,
                    |o, m| o.method = m,
                    cx,
                ),
            ),
            row(
                Icon::Font,
                "Tone mark",
                "Where the mark goes in oa, oe and uy",
                Self::choice(
                    "ime-tone",
                    [(Tone::Old, "Old (hòa)"), (Tone::New, "New (hoà)")],
                    o.tone,
                    |o, t| o.tone = t,
                    cx,
                ),
            ),
            row(
                Icon::Bolt,
                "Quick Telex",
                "cc \u{2192} ch, gg \u{2192} gi, kk \u{2192} kh, nn \u{2192} ng, pp \u{2192} ph, qq \u{2192} qu, tt \u{2192} th",
                self.switch("ime-quick", o.quick_telex, |o, on| o.quick_telex = on, cx),
            ),
            row(
                Icon::Undo,
                "Restore English words",
                "An English word gets its letters back when it ends: text, not tẽt",
                self.switch("ime-restore", o.restore_english, |o, on| o.restore_english = on, cx),
            ),
            row(
                Icon::History,
                "Escape restores keys",
                "Press Esc in a word to get back the keys you typed: việt \u{2192} vieejt",
                self.switch("ime-escape", o.escape_restores, |o, on| o.escape_restores = on, cx),
            ),
        ];
        let mut switching = vec![
            row(
                Icon::Sort,
                "Switch shortcut",
                "Switches between Vietnamese and English in any app",
                self.shortcut_control(cx),
            ),
            row(
                Icon::Fullscreen,
                "Off in full-screen apps",
                "A game or another full-screen app gets every key untouched",
                self.switch(
                    "ime-fullscreen",
                    o.off_in_fullscreen,
                    |o, on| o.off_in_fullscreen = on,
                    cx,
                ),
            ),
            row(
                Icon::Lock,
                "Detect password boxes in browsers",
                "Leaves password boxes of web pages alone. It asks the browser, which can slow it down",
                self.switch(
                    "ime-web-passwords",
                    o.detect_web_passwords,
                    |o, on| o.detect_web_passwords = on,
                    cx,
                ),
            ),
            row(
                Icon::Window,
                "Remember the language per app",
                "Each app keeps the language you last switched to in it",
                self.switch("ime-per-app", o.per_app, |o, on| o.per_app = on, cx),
            ),
        ];
        if o.per_app {
            switching.extend(self.app_rows(cx));
        }
        let mut abbreviations = vec![row(
            Icon::Rename,
            "Abbreviations",
            "Type the short word; it becomes the full text when the word ends",
            self.switch("ime-abbr", o.abbreviations_on, |o, on| o.abbreviations_on = on, cx),
        )];
        abbreviations.extend(self.abbreviation_rows(cx));
        let (first, second) = (self.part != Some(2), self.part != Some(1));
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(theme::s_12())
            .when(first, |d| d.child(boxed(typing)))
            .when(second, |d| {
                d.child(heading("Switching"))
                    .child(boxed(switching))
                    .child(heading("Abbreviations"))
                    .child(boxed(abbreviations))
            })
            .children(self.err.clone().map(|e| {
                div()
                    .text_size(theme::fs_12())
                    .text_color(theme::danger())
                    .child(SharedString::from(e))
            }))
            .child(
                div()
                    .px(theme::s_4())
                    .text_size(theme::fs_12())
                    .text_color(theme::text_subtle())
                    .child(SharedString::from(format!(
                        "{NAME} uses the Rustkey engine (GPL-3.0). Windows may not let it type into apps running as administrator."
                    ))),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_for_the_switch_shortcut() {
        assert_eq!(vk_of_key("z"), Some(0x5A));
        assert_eq!(vk_of_key("1"), Some(0x31));
        assert_eq!(vk_of_key("space"), Some(0x20));
        assert_eq!(vk_of_key("f1"), Some(0x70));
        assert_eq!(vk_of_key("f24"), Some(0x87));
        assert_eq!(vk_of_key("`"), Some(0xC0));
        assert_eq!(vk_of_key("f25"), None);
        assert_eq!(vk_of_key("escape"), None);
        assert_eq!(vk_of_key("é"), None);
    }

    #[test]
    fn a_shortcut_needs_ctrl_alt_or_win() {
        assert_eq!(shortcut_from(false, false, false, false, "z"), None);
        assert_eq!(shortcut_from(false, false, true, false, "z"), None);
        let s = shortcut_from(false, true, false, false, "z").unwrap();
        assert_eq!(s.label(), "Alt + Z");
        let s = shortcut_from(true, false, true, false, "space").unwrap();
        assert_eq!(s.label(), "Ctrl + Shift + Space");
        assert_eq!(shortcut_from(true, false, false, false, "enter"), None);
    }

    #[test]
    fn new_abbreviations_are_checked() {
        let list = vec![Abbreviation { short: "vn".into(), full: "Việt Nam".into() }];
        assert!(new_abbreviation(&list, "", "x").is_err());
        assert!(new_abbreviation(&list, "x", " ").is_err());
        assert!(new_abbreviation(&list, "vn", "x").unwrap_err().contains("already"));
        assert!(new_abbreviation(&list, "a b", "x").unwrap_err().contains("letters or digits"));
        assert!(new_abbreviation(&list, "việt", "x").unwrap_err().contains("letters or digits"));
        assert!(new_abbreviation(&list, "ab", &"x".repeat(501)).unwrap_err().contains("500"));
        let a = new_abbreviation(&list, " ko ", " không ").unwrap();
        assert_eq!((a.short.as_str(), a.full.as_str()), ("ko", "không"));
    }
}
