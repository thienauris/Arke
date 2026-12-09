// Ported from Atlas File Manager (https://github.com/neondeex/atlas-filemanager),
// crates/atlas-ui/src/ui/converter/render.rs at af38de5. AGPL-3.0; copyright the Atlas authors.
// Changed for Arke: Arke's theme tokens, components and locale keys.

//! Draws the converter: the wheel, the panel beside it, and the corner card while it works.

use std::path::{Path, PathBuf};

use arke_convert::actions::Action;
use arke_convert::engines::{self, Progress};
use arke_convert::{Backend, ConversionOption, Tool};
use arke_ui::convert_wheel::{ConvertWheel, WheelOption, diameter};
use gpui::{
    AnyElement, ClickEvent, Context, Div, Focusable as _, MouseButton, NavigationDirection, Pixels, Rgba,
    SharedString, Window, deferred, div, prelude::*, px, relative, svg,
};
use rust_i18n::t;

use super::{ConvertEvent, ConvertPanel, Mode, Phase, RingAction};
use crate::assets::Icon;
use crate::components::{Button, ButtonSize, ButtonVariant, IconButton};
use crate::net_dialog::{field, label};
use crate::theme::{self, UiFont as _};

fn text(key: &str) -> String {
    t!(key).into_owned()
}

fn action_label(action: Action) -> String {
    text(match action {
        Action::Resize => "convert.action_resize",
        Action::RotateRight => "convert.action_rotate_right",
        Action::RotateLeft => "convert.action_rotate_left",
        Action::StripMetadata => "convert.action_strip",
        Action::Compress => "convert.action_compress",
        Action::CompressPdf => "convert.action_compress_pdf",
    })
}

/// A few characters that fit a wheel sector.
fn action_short(action: Action) -> String {
    text(match action {
        Action::Resize => "convert.short_resize",
        Action::RotateRight => "convert.short_rotate_right",
        Action::RotateLeft => "convert.short_rotate_left",
        Action::StripMetadata => "convert.short_strip",
        Action::Compress => "convert.short_compress",
        Action::CompressPdf => "convert.short_compress_pdf",
    })
}

fn action_engine(action: Action) -> String {
    action.tool().map_or("Arke", Tool::name).to_string()
}

fn ring_label(action: &RingAction) -> String {
    match action {
        RingAction::Native(action) => action_label(*action),
        RingAction::Extension(command) => command.title.clone(),
    }
}

fn ring_short(action: &RingAction) -> String {
    match action {
        RingAction::Native(action) => action_short(*action),
        RingAction::Extension(command) => command.title.clone(),
    }
}

fn ring_engine(action: &RingAction) -> String {
    match action {
        RingAction::Native(action) => action_engine(*action),
        RingAction::Extension(command) => command.extension.clone(),
    }
}

/// A size as the engine installer states it.
fn mib(bytes: u64) -> String {
    format!("{:.1} MiB", bytes as f64 / 1_048_576.0)
}

fn short_label(option: &ConversionOption) -> &'static str {
    if option.target.extension == "md" {
        "MD"
    } else {
        option.target.label
    }
}

/// What the chosen route does with the settings, and the caveat worth reading.
struct RouteInfo {
    backend: Option<Backend>,
    quality: bool,
    edge: bool,
    note: Option<&'static str>,
}

fn route_info(backend: Option<Backend>, dst: &str) -> RouteInfo {
    let quality = match backend {
        Some(Backend::Image | Backend::Vector | Backend::PdfPages) => dst == "jpg",
        Some(Backend::External(Tool::Magick)) => {
            matches!(dst, "jpg" | "webp" | "avif" | "heic" | "jxl")
        }
        Some(Backend::SystemAudio) => matches!(dst, "mp3" | "aac" | "m4a"),
        Some(
            Backend::SystemVideo | Backend::External(Tool::Ffmpeg) | Backend::External(Tool::Opus),
        ) => true,
        _ => false,
    };
    let edge = matches!(
        backend,
        Some(
            Backend::Image
                | Backend::Vector
                | Backend::PdfPages
                | Backend::SystemVideo
                | Backend::External(Tool::Magick)
        )
    );
    let note = match backend {
        Some(Backend::PdfPages) => Some("convert.note_all_pages"),
        Some(Backend::SystemPdfText) => Some("convert.note_pdf_ocr"),
        Some(Backend::External(Tool::PdfText)) => Some("convert.note_pdf_text"),
        Some(Backend::OfficePackage) => Some("convert.note_word_package"),
        Some(Backend::Sheet) => Some("convert.note_first_sheet"),
        Some(Backend::Data) => Some("convert.note_data"),
        Some(Backend::Subtitles) if matches!(dst, "lrc" | "smi") => {
            Some("convert.note_subtitle_linear")
        }
        Some(Backend::Subtitles) => Some("convert.note_subtitle"),
        Some(Backend::Contacts) => Some("convert.note_contacts"),
        Some(Backend::Book) => Some("convert.note_book"),
        Some(Backend::Pcm) => Some("convert.note_pcm"),
        Some(Backend::Flac) => Some("convert.note_flac"),
        Some(Backend::SystemAudio) => Some("convert.note_windows_audio"),
        Some(Backend::SystemVideo) => Some("convert.note_windows_video"),
        Some(Backend::External(Tool::Opus)) => Some("convert.note_opus"),
        Some(Backend::Text) => Some("convert.note_doc_text"),
        Some(Backend::Vector) if dst == "pdf" => Some("convert.note_svg_pdf"),
        Some(Backend::Image | Backend::Vector | Backend::External(Tool::Magick))
            if dst == "jpg" =>
        {
            Some("convert.note_jpeg")
        }
        Some(Backend::Image) if dst == "webp" => Some("convert.note_webp"),
        _ => None,
    };
    RouteInfo {
        backend,
        quality,
        edge,
        note,
    }
}

/// Where the wheel and panel go, in window pixels.
struct Placement {
    left: f32,
    top: f32,
    width: f32,
    height: f32,
    /// Base-px wheel geometry → window px.
    scale: f32,
    /// Panel below the wheel (narrow windows) instead of beside it.
    stack: bool,
    /// Panel to the left of the wheel (anchor near the right edge).
    info_left: bool,
    info_w: f32,
    info_h: f32,
    pad: f32,
    gap: f32,
}

impl Placement {
    const MARGIN: f32 = 8.0;

    /// The wheel is centered on `anchor` like a game radial; the panel goes on whichever side
    /// has room, and everything is clamped inside the window. When even that cannot fit, the
    /// wheel shrinks.
    fn new(anchor: (f32, f32), window: (f32, f32), zoom: f32, wheel_d: f32) -> Self {
        let (ax, ay) = anchor;
        let (ww, wh) = window;
        let m = Self::MARGIN;
        let pad = 12.0 * zoom;
        let gap = 12.0 * zoom;
        let info_w = 264.0 * zoom;
        let min_info_h = 400.0 * zoom;
        let side_room = ww - 2.0 * m - 2.0 * pad - gap - info_w;
        let stack = side_room < wheel_d * zoom * 0.6;
        let stack_info_h = 260.0 * zoom;
        let scale = if stack {
            zoom.min((ww - 2.0 * m - 2.0 * pad) / wheel_d)
                .min((wh - 2.0 * m - 2.0 * pad - gap - stack_info_h) / wheel_d)
        } else {
            zoom.min(side_room / wheel_d)
                .min((wh - 2.0 * m - 2.0 * pad) / wheel_d)
        }
        .max(0.35);
        let d = wheel_d * scale;
        let (width, height, info_h, wheel_x, wheel_y, info_left) = if stack {
            let width = (2.0 * pad + d.max(info_w)).min(ww - 2.0 * m);
            let info_h = stack_info_h.min((wh - 2.0 * m - 2.0 * pad - gap - d).max(80.0));
            let height = 2.0 * pad + d + gap + info_h;
            (width, height, info_h, width * 0.5, pad + d * 0.5, false)
        } else {
            let width = 2.0 * pad + d + gap + info_w;
            let height = (2.0 * pad + d.max(min_info_h)).min(wh - 2.0 * m);
            let right_fits = ax + d * 0.5 + gap + info_w + pad + m <= ww;
            let left_fits = ax - d * 0.5 - gap - info_w - pad - m >= 0.0;
            let info_left = !right_fits && left_fits;
            let wheel_x = if info_left {
                width - pad - d * 0.5
            } else {
                pad + d * 0.5
            };
            (
                width,
                height,
                height - 2.0 * pad,
                wheel_x,
                height * 0.5,
                info_left,
            )
        };
        let clamp = |v: f32, size: f32, room: f32| v.min(room - size - m).max(m);
        Self {
            left: clamp(ax - wheel_x, width, ww),
            top: clamp(ay - wheel_y, height, wh),
            width,
            height,
            scale,
            stack,
            info_left,
            info_w,
            info_h,
            pad,
            gap,
        }
    }
}

fn glyph(icon: Icon, size: Pixels, color: Rgba) -> impl IntoElement {
    svg()
        .path(icon.path())
        .flex_none()
        .size(size)
        .text_color(color)
}

fn column() -> Div {
    div().flex().flex_col().w_full().gap(theme::s_8())
}

fn line_row() -> Div {
    div()
        .flex()
        .w_full()
        .items_center()
        .justify_between()
        .gap(theme::s_8())
        .text_size(theme::fs_12())
}

fn muted(content: impl Into<SharedString>) -> Div {
    div()
        .text_size(theme::fs_12())
        .text_color(theme::text_muted())
        .child(content.into())
}

/// A "label   value" line.
fn fact(label: String, value: String) -> Div {
    line_row()
        .child(div().flex_none().text_color(theme::text_muted()).child(label))
        .child(div().min_w_0().truncate().child(value))
}

/// A "label   control" line.
fn knob(label: String, control: impl IntoElement) -> Div {
    line_row()
        .child(div().flex_none().text_color(theme::text_muted()).child(label))
        .child(control)
}

fn chip(label: String, strong: bool) -> Div {
    div()
        .min_w_0()
        .truncate()
        .px(theme::s_8())
        .py(theme::s_2())
        .rounded(theme::r_4())
        .bg(if strong {
            theme::signal_wash()
        } else {
            theme::wash()
        })
        .when(strong, |d| d.text_color(theme::signal()))
        .font_weight(theme::FW_STRONG)
        .child(label)
}

fn keys_hint(key: &str) -> Div {
    div()
        .w_full()
        .text_center()
        .text_size(theme::fs_11())
        .text_color(theme::text_muted())
        .child(text(key))
}

fn progress_bar(fraction: f32) -> Div {
    div()
        .w_full()
        .h(theme::s_4())
        .rounded(theme::r_4())
        .bg(theme::wash_strong())
        .child(
            div()
                .h_full()
                .w(relative(fraction.clamp(0., 1.)))
                .rounded(theme::r_4())
                .bg(theme::signal()),
        )
}

fn ease_out_cubic(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(3)
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

/// The round backing of the wheel's place while there is no wheel.
fn disc(size: f32) -> Div {
    div()
        .size(px(size))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(theme::s_8())
        .p(theme::s_24())
        .text_center()
        .rounded(px(size / 2.))
        .bg(theme::overlay())
        .border_1()
        .border_color(theme::line())
        .shadow(theme::elev_float())
}

impl ConvertPanel {
    fn click<F: Fn(&mut Self, &mut Context<Self>) + 'static>(
        cx: &mut Context<Self>,
        run: F,
    ) -> impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static + use<F> {
        // Not `cx.listener`: its closure type holds on to the borrow of `cx`, and callers need
        // `cx` again for the next button.
        let panel = cx.entity().downgrade();
        move |_: &ClickEvent, _: &mut Window, cx: &mut gpui::App| {
            // A panel that is gone has nothing left to do.
            let _ = panel.update(cx, |this, cx| {
                run(this, cx);
                cx.notify();
            });
        }
    }

    /// The wheel of the side that is showing, at `scale`.
    fn wheel(&mut self, scale: f32, cx: &mut Context<Self>) -> gpui::Entity<ConvertWheel> {
        if self.wheel.is_none() {
            let options: Vec<WheelOption> = match self.mode {
                Mode::Convert => self
                    .catalog
                    .iter()
                    .map(|option| WheelOption {
                        label: short_label(option).into(),
                        available: option.available(),
                        engine: option.engines.first().copied().unwrap_or("Arke").into(),
                    })
                    .collect(),
                Mode::Actions => self
                    .actions
                    .iter()
                    .map(|action| WheelOption {
                        label: ring_short(action).into(),
                        available: true,
                        engine: ring_engine(action).into(),
                    })
                    .collect(),
            };
            let engine_needed = SharedString::from(text("convert.engine_needed"));
            let wheel = cx.new(|_| ConvertWheel::new(options, engine_needed));
            let events = cx.subscribe(&wheel, Self::on_wheel);
            self.wheel = Some((wheel, events));
            self.wheel_scale = 0.;
        }
        let (wheel, _) = self.wheel.as_ref().expect("made above");
        let wheel = wheel.clone();
        if (self.wheel_scale - scale).abs() > f32::EPSILON {
            self.wheel_scale = scale;
            let selected = self.selected;
            wheel.update(cx, |wheel, cx| {
                wheel.set_scale(scale, cx);
                wheel.set_selected(selected, cx);
            });
        }
        wheel
    }

    fn wheel_slot(&mut self, size: f32, scale: f32, cx: &mut Context<Self>) -> AnyElement {
        // The wheel itself first: making it changes the panel.
        if matches!(self.phase, Phase::Choosing) && self.len() > 0 {
            return div()
                .size(px(size))
                .flex()
                .items_center()
                .justify_center()
                .child(self.wheel(scale, cx))
                .into_any_element();
        }
        match &self.phase {
            Phase::Discovering => disc(size)
                .child(muted(text("convert.discovering")))
                .into_any_element(),
            Phase::Choosing => {
                let (message, other) = match self.mode {
                    Mode::Convert => (
                        "convert.no_formats",
                        (!self.actions.is_empty()).then_some("convert.mode_actions"),
                    ),
                    Mode::Actions => (
                        "convert.no_actions",
                        (!self.catalog.is_empty()).then_some("convert.mode_convert"),
                    ),
                };
                let zip = (self.mode == Mode::Convert).then(|| {
                    Button::new("convert-zip", text("convert.pack_zip"))
                        .on_click(Self::click(cx, Self::compress))
                });
                disc(size)
                    .child(muted(text(message)))
                    .children(zip)
                    .children(other.map(|key| {
                        Button::new("convert-other-side", text(key))
                            .on_click(Self::click(cx, Self::toggle_mode))
                    }))
                    .into_any_element()
            }
            Phase::Prompting { command, .. } => disc(size)
                .child(div().font_weight(theme::FW_STRONG).child(command.title.clone()))
                .child(muted(command.extension.clone()))
                .into_any_element(),
            Phase::Running {
                done,
                total,
                current,
                cancelling,
                ..
            } => disc(size)
                .child(div().font_weight(theme::FW_STRONG).child(text(if *cancelling {
                    "convert.cancelling"
                } else {
                    "convert.running"
                })))
                .child(
                    div()
                        .text_size(theme::fs_20())
                        .font_weight(theme::FW_STRONG)
                        .text_color(theme::signal())
                        .child(format!("{done} / {total}")),
                )
                .child(
                    div()
                        .w(px(size * 0.6))
                        .child(progress_bar(*done as f32 / (*total).max(1) as f32)),
                )
                .child(muted(file_name(current)).max_w(px(size * 0.8)).truncate())
                .into_any_element(),
            Phase::Finished(report) => {
                let errors = report.errors().len();
                let summary = t!(
                    "convert.summary",
                    created = report.outputs().len(),
                    failed = errors,
                    cancelled = report.cancelled()
                )
                .into_owned();
                disc(size)
                    .child(
                        div()
                            .font_weight(theme::FW_STRONG)
                            .text_color(theme::danger())
                            .child(text("convert.review")),
                    )
                    .child(muted(summary))
                    .into_any_element()
            }
        }
    }

    /// File name (or "N files"), close button and the Convert / Actions switch.
    fn header(&self, cx: &mut Context<Self>) -> Div {
        let title = match self.sources.as_slice() {
            [one] => file_name(one),
            many => t!("convert.files", count = many.len()).into_owned(),
        };
        let header = column().flex_none().child(
            line_row()
                .child(
                    div()
                        .flex()
                        .min_w_0()
                        .items_center()
                        .gap(theme::s_6())
                        .child(glyph(Icon::FtText, theme::icon(), theme::signal()))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .font_weight(theme::FW_STRONG)
                                .child(title),
                        ),
                )
                .child(
                    IconButton::new("convert-dismiss", Icon::Close, text("convert.close"))
                        .quiet()
                        .on_click(Self::click(cx, Self::dismiss)),
                ),
        );
        if !matches!(self.phase, Phase::Choosing) {
            return header;
        }
        let mut switch = div()
            .flex()
            .w_full()
            .gap(theme::s_2())
            .p(theme::s_2())
            .rounded(theme::r_8())
            .bg(theme::wash());
        for (mode, id, key, count) in [
            (
                Mode::Convert,
                "convert-side-convert",
                "convert.mode_convert",
                self.catalog.len(),
            ),
            (
                Mode::Actions,
                "convert-side-actions",
                "convert.mode_actions",
                self.actions.len(),
            ),
        ] {
            let active = self.mode == mode;
            switch = switch.child(
                div()
                    .id(id)
                    .flex_1()
                    .py(theme::s_2())
                    .rounded(theme::r_4())
                    .text_center()
                    .text_size(theme::fs_12())
                    .cursor_pointer()
                    .when(active, |d| {
                        d.bg(theme::signal_wash()).text_color(theme::signal())
                    })
                    .when(!active, |d| {
                        d.text_color(theme::text_muted())
                            .hover(|d| d.bg(theme::wash_strong()))
                    })
                    .on_click(Self::click(cx, move |this, cx| this.set_mode(mode, cx)))
                    .child(format!("{} · {count}", text(key))),
            );
        }
        header.child(switch)
    }

    /// The scrolling middle of the panel and its pinned foot.
    fn info(&self, window: &Window, cx: &mut Context<Self>) -> (Div, Option<Div>) {
        match &self.phase {
            Phase::Prompting {
                command, inputs, ..
            } => {
                let mut body = column().child(muted(command.extension.clone()));
                for (prompt, input, _) in inputs {
                    body = body
                        .child(label(prompt.label.clone()))
                        .child(field(input, window, cx));
                }
                let run = Button::new("convert-prompt-run", command.title.clone())
                    .variant(ButtonVariant::Primary)
                    .size(ButtonSize::Regular)
                    .on_click(Self::click(cx, Self::run_prompted));
                let back = Button::new("convert-prompt-back", text("convert.back"))
                    .size(ButtonSize::Regular)
                    .on_click(Self::click(cx, Self::back));
                (body, Some(column().child(run).child(back)))
            }
            Phase::Discovering => (column().child(muted(text("convert.keep_originals"))), None),
            Phase::Choosing => match self.mode {
                Mode::Convert => self.convert_info(cx),
                Mode::Actions => self.action_info(cx),
            },
            Phase::Running { .. } => (
                column()
                    .child(muted(text("convert.background")))
                    .child(
                        Button::new("convert-minimize", text("convert.minimize"))
                            .on_click(Self::click(cx, Self::minimize)),
                    )
                    .child(
                        Button::new("convert-cancel", text("convert.cancel"))
                            .on_click(Self::click(cx, Self::cancel)),
                    ),
                None,
            ),
            Phase::Finished(report) => {
                let outputs: Vec<PathBuf> = report.outputs();
                let mut body = column().children(report.errors().into_iter().take(20).map(|e| {
                    div()
                        .w_full()
                        .text_size(theme::fs_12())
                        .text_color(theme::danger())
                        .child(e)
                }));
                if !outputs.is_empty() {
                    body = body.child(
                        Button::new("convert-reveal", text("convert.reveal")).on_click(
                            Self::click(cx, move |_, cx| {
                                cx.emit(ConvertEvent::Show(outputs.clone()));
                            }),
                        ),
                    );
                }
                let again = Button::new("convert-again", text("convert.again")).on_click(
                    Self::click(cx, Self::back),
                );
                (body.child(again), None)
            }
        }
    }

    fn convert_info(&self, cx: &mut Context<Self>) -> (Div, Option<Div>) {
        let (Some(option), Some(source)) = (self.catalog.get(self.shown()), self.sources.first())
        else {
            return (column().child(muted(text("convert.no_formats_hint"))), None);
        };
        let backend = arke_convert::route(source, option.target, &self.tools);
        let info = route_info(backend, option.target.extension);
        let enabled = option.available();
        let extension = option.target.extension;

        // Source formats → target: the one-glance summary of the conversion.
        let mut kinds: Vec<String> = Vec::new();
        for path in &self.sources {
            let kind = arke_convert::extension(path).to_uppercase();
            if !kind.is_empty() && !kinds.contains(&kind) {
                kinds.push(kind);
            }
        }
        let from = match kinds.len() {
            0 => "—".to_string(),
            1..=3 => kinds.join(", "),
            n => format!("{}, +{}", kinds[..2].join(", "), n - 2),
        };
        let engines = if option.engines.is_empty() {
            info.backend.map_or("Arke", Backend::name).to_string()
        } else {
            option.engines.join(" + ")
        };
        let output = if self.sources.len() == 1 {
            let stem = source.file_stem().unwrap_or_default().to_string_lossy();
            if info.backend == Some(Backend::PdfPages) {
                format!("{stem}/*.{extension}")
            } else {
                format!("{stem}.{extension}")
            }
        } else {
            t!(
                "convert.output_multi",
                count = self.sources.len(),
                ext = extension
            )
            .into_owned()
        };
        let mut body = column()
            .child(
                div()
                    .flex()
                    .w_full()
                    .items_center()
                    .gap(theme::s_8())
                    .child(chip(from, false))
                    .child(glyph(
                        Icon::ArrowRight,
                        theme::icon_sm(),
                        theme::text_muted(),
                    ))
                    .child(chip(option.target.label.to_string(), enabled)),
            )
            .child(fact(text("convert.engine"), engines))
            .child(fact(text("convert.output"), output));
        if info.quality {
            let quality = self.settings.quality;
            body = body.child(knob(
                text("convert.quality"),
                Button::new("convert-quality", format!("{quality}%")).on_click(Self::click(
                    cx,
                    |this, _| {
                        this.settings.quality = match this.settings.quality {
                            90 => 75,
                            75 => 100,
                            _ => 90,
                        };
                    },
                )),
            ));
        }
        if info.edge {
            let edge = self
                .settings
                .max_edge
                .map_or_else(|| text("convert.original"), |n| format!("{n} px"));
            body = body.child(knob(
                text("convert.max_size"),
                Button::new("convert-size", edge).on_click(Self::click(cx, |this, _| {
                    this.settings.max_edge = match this.settings.max_edge {
                        None => Some(1920),
                        Some(1920) => Some(1280),
                        _ => None,
                    };
                })),
            ));
        }
        body = body.children(self.destination(cx));
        if let Some(note) = info.note {
            body = body.child(
                muted(text(note))
                    .w_full()
                    .p(theme::s_8())
                    .rounded(theme::r_4())
                    .bg(theme::wash()),
            );
        }
        body = body.children(self.engine_detail(option, cx));
        body = body.children(self.locked_engines(cx));
        let apply = Button::new(
            "convert-apply",
            format!("{} · .{extension}", text("convert.apply")),
        )
        .variant(ButtonVariant::Primary)
        .size(ButtonSize::Regular)
        .disabled(!enabled)
        .on_click(Self::click(cx, Self::start));
        let keys = if self.several_rings() {
            "convert.keys_rings"
        } else {
            "convert.keys"
        };
        (body, Some(column().child(apply).child(keys_hint(keys))))
    }

    /// Why the picked format cannot run yet, and installing what it needs.
    fn engine_detail(&self, option: &ConversionOption, cx: &mut Context<Self>) -> Option<Div> {
        let installing = self.package.as_ref();
        if option.available() && installing.is_none() && self.package_error.is_none() {
            return None;
        }
        let mut detail = column()
            .items_center()
            .text_size(theme::fs_12())
            .text_color(theme::text_muted());
        if !option.available()
            && installing.is_none_or(|package| !option.missing.contains(&package.tool))
        {
            let names = option
                .missing
                .iter()
                .map(|tool| tool.name())
                .collect::<Vec<_>>()
                .join(" + ");
            detail = detail.child(
                div()
                    .text_center()
                    .text_color(theme::danger())
                    .child(t!("convert.needs", engine = names).into_owned()),
            );
            for tool in &option.missing {
                let engine = *tool;
                if let Some(package) = engines::package(engine).filter(|_| installing.is_none()) {
                    detail = detail.child(
                        Button::new(
                            "convert-install-package",
                            t!(
                                "convert.install_package",
                                engine = tool.name(),
                                size = mib(package.download_bytes)
                            )
                            .into_owned(),
                        )
                        .on_click(Self::click(cx, move |this, cx| {
                            this.install_engine(engine, cx);
                        })),
                    );
                    detail = detail.children(self.package_facts(package, cx));
                    continue;
                }
                let url = tool.url();
                detail = detail.child(
                    Button::new(
                        tool.executable(),
                        t!("convert.get_engine", engine = tool.name()).into_owned(),
                    )
                    .on_click(Self::click(cx, move |_, cx| cx.open_url(url))),
                );
            }
            detail = detail.child(
                Button::new("convert-rescan", text("convert.rescan"))
                    .on_click(Self::click(cx, Self::discover)),
            );
        }
        detail = detail.children(self.install_progress(cx));
        if let Some(error) = &self.package_error {
            detail = detail.child(
                div()
                    .text_center()
                    .text_color(theme::danger())
                    .child(error.clone()),
            );
        }
        Some(detail)
    }

    /// What installing a package puts on disk and where, and its license.
    fn package_facts(
        &self,
        package: &'static engines::Package,
        cx: &mut Context<Self>,
    ) -> Vec<Div> {
        let mut facts = vec![
            div().text_center().child(
                t!("convert.package_disk", size = mib(package.installed_bytes)).into_owned(),
            ),
        ];
        if let Some(root) = &self.engines_dir {
            facts.push(div().text_center().child(
                t!("convert.install_to", folder = root.display().to_string()).into_owned(),
            ));
        }
        let url = package.license_url;
        facts.push(
            div().child(
                Button::new("convert-package-license", package.license)
                    .on_click(Self::click(cx, move |_, cx| cx.open_url(url))),
            ),
        );
        facts
    }

    /// The download or unpacking under way, and its Cancel.
    fn install_progress(&self, cx: &mut Context<Self>) -> Vec<Div> {
        let Some(package) = &self.package else {
            return Vec::new();
        };
        let engine = package.tool.name();
        let label = match package.progress {
            Progress::Download { bytes, total } => t!(
                "convert.package_downloading",
                engine = engine,
                amount = format!("{} / {}", mib(bytes), mib(total))
            )
            .into_owned(),
            Progress::Extracting => {
                t!("convert.package_extracting", engine = engine).into_owned()
            }
        };
        let mut lines = vec![div().text_center().child(label)];
        if let Progress::Download { bytes, total } = package.progress {
            lines.push(div().w_full().child(progress_bar(bytes as f32 / total.max(1) as f32)));
        }
        if package.cancel.load(std::sync::atomic::Ordering::Relaxed) {
            lines.push(div().child(text("convert.package_cancelling")));
        } else {
            let key = if matches!(package.progress, Progress::Download { .. }) {
                "convert.package_cancel_download"
            } else {
                "convert.package_cancel_install"
            };
            lines.push(
                div().child(
                    Button::new("convert-package-cancel", text(key))
                        .on_click(Self::click(cx, Self::cancel_install)),
                ),
            );
        }
        lines
    }

    /// Engines that would add formats for this selection, offered to install.
    fn locked_engines(&self, cx: &mut Context<Self>) -> Option<Div> {
        if self.package.is_some() || self.locked.is_empty() {
            return None;
        }
        let mut column = column().text_size(theme::fs_12());
        let mut any = false;
        for tool in &self.locked {
            let engine = *tool;
            let Some(package) = engines::package(engine) else {
                continue;
            };
            any = true;
            column = column
                .child(muted(
                    t!("convert.more_formats", engine = tool.name()).into_owned(),
                ))
                .child(
                    Button::new(
                        "convert-unlock-engine",
                        t!(
                            "convert.unlock_package",
                            engine = tool.name(),
                            size = mib(package.download_bytes)
                        )
                        .into_owned(),
                    )
                    .on_click(Self::click(cx, move |this, cx| {
                        this.install_engine(engine, cx);
                    })),
                )
                .children(self.package_facts(package, cx));
        }
        any.then_some(column)
    }

    fn several_rings(&self) -> bool {
        diameter(self.len().max(1)) > diameter(1)
    }

    /// "Save to": Folder… or beside each original, and where that is now.
    fn destination(&self, cx: &mut Context<Self>) -> [Div; 2] {
        let custom = self.settings.output_dir.is_some();
        let shown = self.settings.output_dir.as_ref().map_or_else(
            || text("convert.beside"),
            |folder| folder.display().to_string(),
        );
        let buttons = div()
            .flex()
            .gap(theme::s_4())
            .child(
                Button::new("convert-folder", text("convert.folder"))
                    .on_click(Self::click(cx, Self::choose_directory)),
            )
            .when(custom, |d| {
                d.child(
                    Button::new("convert-reset-folder", text("convert.reset"))
                        .on_click(Self::click(cx, |this, _| this.settings.output_dir = None)),
                )
            });
        [
            knob(text("convert.save_to"), buttons),
            muted(shown).w_full().truncate(),
        ]
    }

    fn action_info(&self, cx: &mut Context<Self>) -> (Div, Option<Div>) {
        let Some(ring) = self.actions.get(self.shown()).cloned() else {
            return (column().child(muted(text("convert.no_actions"))), None);
        };
        let title = ring_label(&ring);
        let apply = Button::new("convert-action-apply", title.clone())
            .variant(ButtonVariant::Primary)
            .size(ButtonSize::Regular)
            .on_click(Self::click(cx, Self::start));
        let keys = if self.several_rings() {
            "convert.action_keys_rings"
        } else {
            "convert.action_keys"
        };
        let foot = column().child(apply).child(keys_hint(keys));
        let RingAction::Native(action) = ring.clone() else {
            let body = column()
                .child(div().flex().child(chip(title, true)))
                .child(muted(text("convert.desc_extension")))
                .child(fact(text("convert.engine"), ring_engine(&ring)));
            return (body, Some(foot));
        };
        let description = text(match action {
            Action::Resize => "convert.desc_resize",
            Action::RotateRight | Action::RotateLeft => "convert.desc_rotate",
            Action::StripMetadata => "convert.desc_strip",
            Action::Compress => "convert.desc_compress",
            Action::CompressPdf => "convert.desc_compress_pdf",
        });
        let settings = &self.action_settings;
        let suffix = match action {
            Action::Resize => format!("-{}px", settings.edge),
            Action::RotateRight | Action::RotateLeft => "-rotated".to_string(),
            Action::StripMetadata => "-clean".to_string(),
            Action::Compress | Action::CompressPdf => "-compressed".to_string(),
        };
        let output = match self.sources.as_slice() {
            [source] => {
                let stem = source.file_stem().unwrap_or_default().to_string_lossy();
                let ext = source.extension().unwrap_or_default().to_string_lossy();
                format!("{stem}{suffix}.{ext}")
            }
            many => t!(
                "convert.action_output_multi",
                count = many.len(),
                suffix = suffix
            )
            .into_owned(),
        };
        let mut body = column()
            .child(div().flex().child(chip(title.clone(), true)))
            .child(muted(description))
            .child(fact(text("convert.engine"), action_engine(action)))
            .child(fact(text("convert.output"), output));
        // Quality only matters for JPEG; PNG compression is lossless.
        let has_jpeg = self
            .sources
            .iter()
            .any(|path| arke_convert::extension(path) == "jpg");
        match action {
            Action::Resize => {
                body = body.child(knob(
                    text("convert.max_edge"),
                    Button::new("convert-edge", format!("{} px", settings.edge)).on_click(
                        Self::click(cx, |this, _| {
                            const EDGES: [u32; 5] = [800, 1280, 1920, 2560, 3840];
                            let next = EDGES
                                .iter()
                                .position(|edge| *edge == this.action_settings.edge)
                                .map_or(0, |i| (i + 1) % EDGES.len());
                            this.action_settings.edge = EDGES[next];
                        }),
                    ),
                ));
            }
            Action::Compress if has_jpeg => {
                body = body.child(knob(
                    text("convert.quality"),
                    Button::new("convert-action-quality", format!("{}%", settings.quality))
                        .on_click(Self::click(cx, |this, _| {
                            this.action_settings.quality = match this.action_settings.quality {
                                90 => 80,
                                80 => 60,
                                _ => 90,
                            };
                        })),
                ));
            }
            _ => {}
        }
        body = body.children(self.destination(cx));
        (body, Some(foot))
    }

    /// The corner card shown while it works in the background.
    fn corner(&self, cx: &mut Context<Self>) -> AnyElement {
        let (done, total) = match &self.phase {
            Phase::Running { done, total, .. } => (*done, *total),
            _ => (0, self.sources.len()),
        };
        let card = div()
            .id("convert-corner")
            .absolute()
            .right(theme::s_24())
            .bottom(theme::h_bar() + theme::s_24())
            .flex()
            .items_center()
            .gap(theme::s_12())
            .px(theme::s_12())
            .py(theme::s_8())
            .rounded(theme::r_12())
            .bg(theme::overlay())
            .border_1()
            .border_color(theme::line())
            .shadow(theme::elev_float())
            .ui_font()
            .text_color(theme::text())
            .occlude()
            .child(glyph(Icon::Refresh, theme::icon(), theme::signal()))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(theme::s_4())
                    .w(theme::tooltip_max_w() / 3.)
                    .child(
                        div()
                            .text_size(theme::fs_12())
                            .child(format!("{done} / {total}")),
                    )
                    .child(progress_bar(done as f32 / total.max(1) as f32)),
            )
            .child(
                Button::new("convert-reopen", text("convert.show")).on_click(cx.listener(
                    |this, _: &ClickEvent, window, cx| this.restore(window, cx),
                )),
            )
            .child(
                IconButton::new("convert-corner-cancel", Icon::Close, text("convert.cancel"))
                    .quiet()
                    .on_click(Self::click(cx, Self::cancel)),
            );
        deferred(card).with_priority(1).into_any_element()
    }
}

impl Render for ConvertPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.minimized {
            return self.corner(cx);
        }
        let count = match self.phase {
            Phase::Choosing => self.len(),
            _ => 0,
        };
        let wheel_d = diameter(count.max(1));
        let viewport = window.viewport_size();
        let place = Placement::new(
            (f32::from(self.at.x), f32::from(self.at.y)),
            (f32::from(viewport.width), f32::from(viewport.height)),
            theme::scale_pct() as f32 / 100.,
            wheel_d,
        );
        let d = wheel_d * place.scale;
        let slot = self.wheel_slot(d, place.scale, cx);
        let header = self.header(cx);
        let (body, footer) = self.info(window, cx);
        // The first field of a command's questions takes the keyboard once it is drawn.
        if let Phase::Prompting {
            inputs,
            focus_first,
            ..
        } = &mut self.phase
            && std::mem::take(focus_first)
            && let Some((_, input, _)) = inputs.first()
        {
            window.focus(&input.focus_handle(cx), cx);
        }
        // The wheel grows in first; the panel follows, sliding away from it.
        let progress = if crate::motion::enabled() {
            (self.opened.elapsed().as_secs_f32() / 0.45).min(1.0)
        } else {
            1.0
        };
        if progress < 1.0 {
            window.request_animation_frame();
        }
        let appear = ease_out_cubic(((progress - 0.18) / 0.55).clamp(0.0, 1.0));
        let slide = (1.0 - appear) * 14.0 * theme::scale_pct() as f32 / 100.0;
        let (slide_x, slide_y) = if place.stack {
            (0.0, slide)
        } else if place.info_left {
            (-slide, 0.0)
        } else {
            (slide, 0.0)
        };

        let panel = div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(theme::s_8())
            .p(theme::s_12())
            .when(place.stack, |d| d.w_full())
            .when(!place.stack, |d| d.w(px(place.info_w)))
            .h(px(place.info_h))
            .opacity(appear)
            .relative()
            .left(px(slide_x))
            .top(px(slide_y))
            .rounded(theme::r_12())
            .bg(theme::overlay())
            .border_1()
            .border_color(theme::line())
            .shadow(theme::elev_float())
            .child(header)
            .child(
                div()
                    .id("convert-info")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scroll()
                    .child(body),
            )
            .children(footer);

        let card = div()
            .id("convert-card")
            .absolute()
            .left(px(place.left))
            .top(px(place.top))
            .w(px(place.width))
            .h(px(place.height))
            .flex()
            .items_center()
            .when(place.stack, |d| d.flex_col())
            .when(!place.stack && place.info_left, |d| d.flex_row_reverse())
            .gap(px(place.gap))
            .p(px(place.pad))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .child(div().flex_none().size(px(d)).child(slot))
            .child(panel);

        // A transparent catcher for outside clicks and the keyboard; nothing is dimmed.
        let layer = div()
            .id("convert-layer")
            .key_context("ConvertPanel")
            .track_focus(&self.focus)
            .absolute()
            .inset_0()
            .occlude()
            .ui_font()
            .text_size(theme::fs_13())
            .text_color(theme::text())
            .on_key_down(cx.listener(Self::on_key))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.dismiss(cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.dismiss(cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Back),
                cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.back(cx);
                }),
            )
            // The window moves the tab on release; not from under the panel.
            .on_mouse_up(
                MouseButton::Navigate(NavigationDirection::Back),
                |_, _, cx| cx.stop_propagation(),
            )
            .on_mouse_up(
                MouseButton::Navigate(NavigationDirection::Forward),
                |_, _, cx| cx.stop_propagation(),
            )
            .child(card);
        deferred(layer).with_priority(1).into_any_element()
    }
}
