//! The Phone page: the address and its QR code, what is shared, and every transfer's progress.
//! ported from file-transfer-to-android (MIT, ctbot000): the desktop page, redrawn natively.
//!
//! Opening the page starts the server (off the UI thread: the bind may bring up the Windows
//! firewall prompt). Leaving it keeps sharing; "Stop sharing" stops the server. The page reads
//! the service's snapshots whenever the service says something changed, and every few hundred
//! milliseconds while a transfer runs (its speed).

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, ClickEvent, ClipboardItem, Context, FocusHandle,
    Focusable, Hsla, PathPromptOptions, Pixels, SharedString, Window, canvas, div, fill, point,
    prelude::*, px, relative, size, svg,
};

use super::{Direction, PhoneOpts, PhoneService, SharedItem, Transfer, TransferState};
use crate::assets::Icon;
use crate::explorer::drop_policy::Target as DropTarget;
use crate::explorer::{Added, DropPlace, TakesDrops as _};
use crate::components::{Button, ButtonVariant, IconButton, IconButtonSize};
use crate::theme;

/// How often the page looks again while something runs (speeds, the "Copied" note).
const TICK: Duration = Duration::from_millis(300);
/// How long "Copied" stays after a copy.
const COPIED_FOR: Duration = Duration::from_millis(1500);

#[derive(Clone, Debug, PartialEq, Eq)]
enum Status {
    Starting,
    Sharing,
    Stopped,
    /// The server could not start: why.
    Failed(String),
}

/// One transfer's speed, from the bytes moved between two looks (smoothed).
#[derive(Clone, Copy)]
struct Speed {
    at: Instant,
    done: u64,
    bps: f64,
}

pub(crate) struct PhoneView {
    focus: FocusHandle,
    status: Status,
    url: Option<String>,
    alt_urls: Vec<String>,
    shared: Vec<SharedItem>,
    transfers: Vec<Transfer>,
    speeds: HashMap<u64, Speed>,
    /// The QR code of `url`, made once per address.
    qr: Option<(String, std::rc::Rc<Vec<Vec<bool>>>)>,
    /// "Not loading on the phone?" is open.
    help_open: bool,
    /// Which address was copied, and when (the note goes after [`COPIED_FOR`]).
    copied: Option<(String, Instant)>,
    receive_dir: PathBuf,
    allow_receive: bool,
    /// The tab the page is in, for the drop policy: files dragged from Arke's lists or from
    /// other programs are shared when dropped on the page. `None` (the shots' preview): the
    /// page takes no drops.
    drop_tab: Option<crate::spring::Target>,
}

impl PhoneView {
    /// The tab the page is in (`workspace/phone_page.rs`): from then on it takes file drops.
    pub(crate) fn set_drop_tab(&mut self, tab: crate::spring::Target) {
        self.drop_tab = Some(tab);
    }

    pub(crate) fn new(cx: &mut Context<Self>) -> Self {
        let opts = PhoneOpts::load();
        let mut view = Self {
            focus: cx.focus_handle(),
            status: Status::Stopped,
            url: None,
            alt_urls: Vec::new(),
            shared: Vec::new(),
            transfers: Vec::new(),
            speeds: HashMap::new(),
            qr: None,
            help_open: false,
            copied: None,
            receive_dir: opts.receive_dir(),
            allow_receive: opts.allow_receive,
            drop_tab: None,
        };
        view.refresh();
        if !PhoneService::global().is_running() {
            view.start(cx);
        }
        let changes = PhoneService::global().subscribe();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                let changed = changes.drain().count() > 0;
                let alive = this.update(cx, |this, cx| {
                    let busy = this.transfers.iter().any(|t| t.state == TransferState::Running)
                        || this.copied.is_some();
                    if changed || busy {
                        this.refresh();
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
        view
    }

    /// For the pictures of `--phone-shots`: made-up shares and transfers, sharing at a made-up
    /// address, without the server and without following the service. `sharing: false` shows
    /// the stopped page with empty lists.
    pub(crate) fn preview(sharing: bool, help_open: bool, cx: &mut Context<Self>) -> Self {
        let now = Instant::now();
        let url = "http://192.168.1.23:8686/k3m9x2q7vd5ta/".to_owned();
        let ago = |s: u64| now.checked_sub(Duration::from_secs(s)).unwrap_or(now);
        let downloads = super::settings::default_receive_dir();
        let transfer = |id, direction, name: &str, done, total, state, started| Transfer {
            id,
            direction,
            name: name.to_owned(),
            done,
            total,
            state,
            started,
            path: (direction == Direction::ToComputer).then(|| downloads.join(name)),
            client: "192.168.1.40".to_owned(),
        };
        let shared = |id, path: &str, is_dir, size| {
            let path = PathBuf::from(path);
            SharedItem {
                id,
                name: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                path,
                is_dir,
                size,
            }
        };
        let mut view = Self {
            focus: cx.focus_handle(),
            status: if sharing { Status::Sharing } else { Status::Stopped },
            url: sharing.then(|| url.clone()),
            alt_urls: if sharing {
                vec!["http://10.0.0.5:8686/k3m9x2q7vd5ta/".to_owned()]
            } else {
                Vec::new()
            },
            shared: Vec::new(),
            transfers: Vec::new(),
            speeds: HashMap::new(),
            qr: None,
            help_open,
            copied: None,
            receive_dir: downloads.clone(),
            allow_receive: true,
            drop_tab: None,
        };
        if sharing {
            view.shared = vec![
                shared(1, r"C:\Users\me\Videos\Trip.mp4", false, 734_003_200),
                shared(2, r"C:\Users\me\Pictures\Holiday", true, 0),
                shared(3, r"C:\Users\me\Downloads\app-release.apk", false, 48_234_496),
            ];
            view.transfers = vec![
                transfer(11, Direction::ToPhone, "Trip.mp4", 301_989_888, Some(734_003_200), TransferState::Running, ago(40)),
                transfer(12, Direction::ToComputer, "IMG_20261216_0912.jpg", 2_400_000, Some(4_100_000), TransferState::Running, ago(2)),
                transfer(13, Direction::ToPhone, "Holiday.zip", 96_468_992, None, TransferState::Done, ago(300)),
                transfer(14, Direction::ToComputer, "Scan 2026-12-15.pdf", 1_310_720, Some(1_310_720), TransferState::Done, ago(600)),
                transfer(
                    15,
                    Direction::ToComputer,
                    "VID_0042.mp4",
                    12_582_912,
                    Some(88_080_384),
                    TransferState::Failed("The phone closed the connection".into()),
                    ago(900),
                ),
            ];
            view.speeds.insert(11, Speed { at: now, done: 301_989_888, bps: 11_534_336. });
            view.speeds.insert(12, Speed { at: now, done: 2_400_000, bps: 1_258_291. });
            view.qr = Some((url.clone(), std::rc::Rc::new(super::qr::qr_matrix(&url))));
        }
        view
    }

    /// Starts the server on a background thread; the page shows "Starting…" meanwhile.
    fn start(&mut self, cx: &mut Context<Self>) {
        self.status = Status::Starting;
        let opts = PhoneOpts::load();
        self.receive_dir = opts.receive_dir();
        self.allow_receive = opts.allow_receive;
        let started = cx.background_spawn(async move {
            PhoneService::global().start(&opts).map_err(|e| e.to_string())
        });
        cx.spawn(async move |this, cx| {
            let result = started.await;
            let _ = this.update(cx, |this, cx| {
                this.refresh();
                if let Err(e) = result {
                    this.status = Status::Failed(e);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        PhoneService::global().stop();
        self.refresh();
        cx.notify();
    }

    /// Reads the service's state again.
    fn refresh(&mut self) {
        let service = PhoneService::global();
        let running = service.is_running();
        self.status = match (&self.status, running) {
            (_, true) => Status::Sharing,
            (Status::Starting, false) => Status::Starting,
            (Status::Failed(e), false) => Status::Failed(e.clone()),
            _ => Status::Stopped,
        };
        self.url = service.url();
        self.alt_urls = service.alt_urls();
        self.shared = service.shared();
        self.transfers = service.transfers();
        let now = Instant::now();
        for t in &self.transfers {
            let speed = self.speeds.entry(t.id).or_insert(Speed {
                at: t.started,
                done: 0,
                bps: 0.,
            });
            let dt = now.duration_since(speed.at).as_secs_f64();
            if dt >= 0.25 {
                let now_bps = t.done.saturating_sub(speed.done) as f64 / dt;
                speed.bps = if speed.bps == 0. { now_bps } else { speed.bps * 0.6 + now_bps * 0.4 };
                speed.at = now;
                speed.done = t.done;
            }
        }
        let ids: std::collections::HashSet<u64> = self.transfers.iter().map(|t| t.id).collect();
        self.speeds.retain(|id, _| ids.contains(id));
        if self.copied.as_ref().is_some_and(|(_, at)| at.elapsed() > COPIED_FOR) {
            self.copied = None;
        }
        let stale = self.qr.as_ref().map(|(made_for, _)| made_for) != self.url.as_ref();
        if stale {
            self.qr = self
                .url
                .clone()
                .map(|url| {
                    let matrix = super::qr::qr_matrix(&url);
                    (url, std::rc::Rc::new(matrix))
                });
        }
    }

    fn share(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if paths.is_empty() {
            return;
        }
        PhoneService::global().share(paths);
        if !PhoneService::global().is_running() && self.status != Status::Starting {
            self.start(cx);
        }
        self.refresh();
        cx.notify();
    }

    /// The Windows "Open" dialog: files, or one or more folders.
    fn pick(&mut self, folders: bool, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: !folders,
            directories: folders,
            multiple: true,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| this.share(paths, cx));
        })
        .detach();
    }

    fn copy(&mut self, url: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(url.clone()));
        self.copied = Some((url, Instant::now()));
        cx.notify();
    }

    fn speed_of(&self, id: u64) -> f64 {
        self.speeds.get(&id).map_or(0., |s| s.bps)
    }
}

impl Focusable for PhoneView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

// ---------------------------------------------------------------------------------------------
// Drawing
// ---------------------------------------------------------------------------------------------

fn size_text(bytes: u64) -> String {
    arke_core::format::format_size(bytes)
}

fn icon(icon: Icon, color: impl Into<Hsla>) -> gpui::Svg {
    svg().path(icon.path()).flex_none().size(theme::icon_sm()).text_color(color.into())
}

/// A card: the boxes the page is made of.
fn card() -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap(theme::s_12())
        .p(theme::s_16())
        .rounded(theme::r_12())
        .bg(theme::card())
        .border_1()
        .border_color(theme::line())
}

/// The most transfers listed (running first, then the newest).
const MAX_TRANSFER_ROWS: usize = 30;

/// A section's heading, with buttons on the right.
fn heading(title: &str, count: Option<usize>, buttons: Vec<AnyElement>) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(theme::s_8())
        .min_h(theme::h_ctl_sm())
        .child(theme::type_page_section(div()).child(SharedString::from(title.to_owned())))
        .children(count.filter(|n| *n > 0).map(|n| {
            theme::type_caption(div()).child(SharedString::from(n.to_string()))
        }))
        .child(div().flex_1())
        .children(buttons)
        .into_any_element()
}

/// The one-line hint of an empty list.
fn empty(text: impl Into<SharedString>) -> AnyElement {
    div()
        .py(theme::s_12())
        .px(theme::s_12())
        .rounded(theme::r_8())
        .border_1()
        .border_dashed()
        .border_color(theme::line())
        .child(theme::type_caption(div()).child(text.into()))
        .into_any_element()
}

/// A row of a list: icon, two lines, and what goes on the right.
fn list_row(
    id: impl Into<gpui::ElementId>,
    lead: AnyElement,
    title: String,
    detail: AnyElement,
    trail: Option<AnyElement>,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(theme::s_12())
        .px(theme::s_8())
        .py(theme::s_6())
        .rounded(theme::r_8())
        .hover(|s| s.bg(theme::wash()))
        .child(lead)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(theme::s_2())
                .child(
                    div()
                        .text_size(theme::fs_13())
                        .text_color(theme::text())
                        .truncate()
                        .child(SharedString::from(title)),
                )
                .child(detail),
        )
        .children(trail)
}

/// The QR code, dark modules on white whatever the theme (phones read it best that way), with
/// the quiet zone around it.
fn qr_code(matrix: std::rc::Rc<Vec<Vec<bool>>>, side: Pixels) -> AnyElement {
    div()
        .size(side)
        .flex_none()
        .rounded(theme::r_8())
        .bg(gpui::white())
        .child(
            canvas(
                |_, _, _| (),
                move |bounds: Bounds<Pixels>, (), window, _| {
                    let n = matrix.len();
                    if n == 0 {
                        return;
                    }
                    // 4 modules of quiet zone on each side.
                    let cells = n as f32 + 8.;
                    let side = f32::from(bounds.size.width).min(f32::from(bounds.size.height));
                    let cell = (side / cells).floor().max(1.);
                    let used = cell * n as f32;
                    let ox = f32::from(bounds.origin.x) + ((f32::from(bounds.size.width) - used) / 2.).round();
                    let oy = f32::from(bounds.origin.y) + ((f32::from(bounds.size.height) - used) / 2.).round();
                    let ink = gpui::black();
                    for (y, row) in matrix.iter().enumerate() {
                        // One quad per run of dark modules.
                        let mut x = 0;
                        while x < row.len() {
                            if !row[x] {
                                x += 1;
                                continue;
                            }
                            let start = x;
                            while x < row.len() && row[x] {
                                x += 1;
                            }
                            let origin = point(px(ox + start as f32 * cell), px(oy + y as f32 * cell));
                            let extent = size(px((x - start) as f32 * cell), px(cell));
                            window.paint_quad(fill(Bounds::new(origin, extent), ink));
                        }
                    }
                },
            )
            .size_full(),
        )
        .into_any_element()
}

fn progress_bar(fraction: Option<f32>, failed: bool) -> AnyElement {
    let track = div()
        .h(px(4.))
        .w_full()
        .rounded(theme::R_FULL)
        .bg(theme::wash_strong());
    let color = if failed { theme::danger() } else { theme::signal() };
    match fraction {
        Some(f) => track
            .child(div().h_full().rounded(theme::R_FULL).bg(color).w(relative(f.clamp(0., 1.))))
            .into_any_element(),
        None => track.into_any_element(),
    }
}

impl PhoneView {
    fn status_line(&self) -> AnyElement {
        let (dot, text): (Hsla, String) = match &self.status {
            Status::Starting => (theme::text_subtle().into(), "Starting…".into()),
            Status::Sharing => (theme::synced().into(), "Sharing".into()),
            Status::Stopped => (theme::text_subtle().into(), "Stopped".into()),
            Status::Failed(_) => (theme::danger().into(), "Couldn't start".into()),
        };
        div()
            .flex()
            .items_center()
            .gap(theme::s_8())
            .child(div().size(theme::scaled_px(8.)).flex_none().rounded(theme::R_FULL).bg(dot))
            .child(
                div()
                    .text_size(theme::fs_13())
                    .font_weight(theme::FW_STRONG)
                    .text_color(theme::text())
                    .child(SharedString::from(text)),
            )
            .into_any_element()
    }

    /// An address in a field, with its copy button.
    fn url_field(&self, id: &'static str, url: &str, cx: &mut Context<Self>) -> AnyElement {
        let copied = self.copied.as_ref().is_some_and(|(u, _)| u == url);
        let owned = url.to_owned();
        div()
            .flex()
            .items_center()
            .gap(theme::s_4())
            .h(theme::h_ctl())
            .pl(theme::s_12())
            .pr(theme::s_4())
            .rounded(theme::r_8())
            .bg(theme::surface())
            .border_1()
            .border_color(theme::line_strong())
            .child(
                theme::type_mono(div())
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(theme::text())
                    .child(SharedString::from(url.to_owned())),
            )
            .child(if copied {
                div()
                    .px(theme::s_8())
                    .flex()
                    .items_center()
                    .gap(theme::s_4())
                    .child(icon(Icon::Check, theme::synced()))
                    .child(theme::type_caption(div()).child("Copied"))
                    .into_any_element()
            } else {
                IconButton::new(id, Icon::Copy, "Copy address")
                    .size(IconButtonSize::Small)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.copy(owned.clone(), cx);
                    }))
                    .into_any_element()
            })
            .into_any_element()
    }

    fn help(&self, cx: &mut Context<Self>) -> AnyElement {
        let open = self.help_open;
        let toggle = div()
            .id("phone-help")
            .flex()
            .items_center()
            .gap(theme::s_4())
            .cursor_pointer()
            .text_size(theme::fs_12())
            .text_color(theme::text_muted())
            .hover(|s| s.text_color(theme::text()))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.help_open = !this.help_open;
                cx.notify();
            }))
            .child(icon(Icon::ChevronRight, theme::text_subtle()).when(open, |s| {
                s.with_transformation(gpui::Transformation::rotate(gpui::radians(
                    std::f32::consts::FRAC_PI_2,
                )))
            }))
            .child("Not loading on the phone?");
        let body = open.then(|| {
            let alts: Vec<AnyElement> = self
                .alt_urls
                .iter()
                .enumerate()
                .map(|(ix, url)| {
                    let id: &'static str = match ix {
                        0 => "phone-alt-0",
                        1 => "phone-alt-1",
                        2 => "phone-alt-2",
                        _ => "phone-alt-n",
                    };
                    self.url_field(id, url, cx)
                })
                .take(4)
                .collect();
            let tip = |text: &'static str| {
                div()
                    .flex()
                    .gap(theme::s_8())
                    .child(theme::type_caption(div()).child("•"))
                    .child(theme::type_caption(div()).flex_1().child(text))
            };
            div()
                .flex()
                .flex_col()
                .gap(theme::s_8())
                .pl(theme::s_16())
                .when(!alts.is_empty(), |d| {
                    d.child(theme::type_detail(div()).child("Try another address of this PC:"))
                        .children(alts)
                })
                .child(tip("The phone and this PC must be on the same Wi-Fi network."))
                .child(tip(
                    "Guest networks and some office Wi-Fi keep devices apart: use your home network.",
                ))
                .child(tip(
                    "No shared Wi-Fi? Turn on the phone's hotspot and connect this PC to it.",
                ))
                .child(tip(
                    "If Windows asked about the firewall, allow Arke on private networks.",
                ))
        });
        div()
            .flex()
            .flex_col()
            .gap(theme::s_8())
            .child(toggle)
            .children(body)
            .into_any_element()
    }

    fn left(&self, cx: &mut Context<Self>) -> AnyElement {
        let side = theme::scaled_px(232.);
        let qr = match (&self.status, &self.qr) {
            (Status::Sharing, Some((_, m))) if !m.is_empty() => qr_code(m.clone(), side),
            _ => div()
                .size(side)
                .flex_none()
                .rounded(theme::r_8())
                .bg(theme::wash())
                .flex()
                .items_center()
                .justify_center()
                .child(
                    svg()
                        .path(Icon::Phone.path())
                        .size(theme::icon_hero())
                        .text_color(theme::text_subtle()),
                )
                .into_any_element(),
        };
        let sharing = self.status == Status::Sharing;
        let address = match (&self.status, &self.url) {
            (Status::Sharing, Some(url)) => Some(self.url_field("phone-copy", url, cx)),
            _ => None,
        };
        let note: Option<SharedString> = match &self.status {
            Status::Sharing if self.url.is_none() => Some(
                "No Wi-Fi or network address found. Connect this PC to the phone's network.".into(),
            ),
            Status::Sharing => {
                Some("Scan with the phone's camera, or type the address in its browser.".into())
            }
            Status::Starting => Some("Starting the server…".into()),
            Status::Stopped => Some("The phone can't reach this PC until you start sharing.".into()),
            Status::Failed(e) => Some(format!("Couldn't start the server: {e}").into()),
        };
        let failed = matches!(self.status, Status::Failed(_));
        let button = if sharing {
            Button::new("phone-stop", "Stop sharing")
                .icon(Icon::Power)
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.stop(cx)))
                .into_any_element()
        } else {
            Button::new("phone-start", "Start sharing")
                .variant(ButtonVariant::Primary)
                .icon(Icon::Power)
                .disabled(self.status == Status::Starting)
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.start(cx)))
                .into_any_element()
        };
        card()
            .w(theme::scaled_px(296.))
            .flex_none()
            .child(self.status_line())
            .child(div().flex().justify_center().child(qr))
            .children(note.map(|n| {
                div()
                    .text_size(theme::fs_12())
                    .text_color(if failed { theme::danger() } else { theme::text_muted() })
                    .child(n)
            }))
            .children(address)
            .when(sharing, |d| d.child(self.help(cx)))
            .child(div().flex().child(button))
            .into_any_element()
    }

    fn shared_section(&self, cx: &mut Context<Self>) -> AnyElement {
        let buttons = vec![
            Button::new("phone-add-files", "Add files")
                .icon(Icon::Plus)
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.pick(false, cx)))
                .into_any_element(),
            Button::new("phone-add-folder", "Add folder")
                .icon(Icon::FolderPlus)
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.pick(true, cx)))
                .into_any_element(),
        ];
        let rows: Vec<AnyElement> = self
            .shared
            .iter()
            .map(|item| {
                let id = item.id;
                let lead = if item.is_dir {
                    icon(Icon::Folder, theme::text_muted())
                } else {
                    icon(Icon::PageLine, theme::text_muted())
                };
                let detail = if item.is_dir {
                    "Folder · downloads as ZIP".to_owned()
                } else {
                    size_text(item.size)
                };
                list_row(
                    ("phone-shared", id as usize),
                    lead.into_any_element(),
                    item.name.clone(),
                    theme::type_caption(div()).truncate().child(SharedString::from(detail)).into_any_element(),
                    Some(
                        IconButton::new(("phone-unshare", id as usize), Icon::Close, "Stop sharing this")
                            .size(IconButtonSize::Small)
                            .on_click(move |_, _, cx| {
                                PhoneService::global().unshare(id);
                                let _ = cx;
                            })
                            .into_any_element(),
                    ),
                )
                .into_any_element()
            })
            .collect();
        card()
            .child(heading("Shared with phone", Some(self.shared.len()), buttons))
            .when(rows.is_empty(), |d| {
                d.child(empty("Nothing shared yet. Add files or folders, or drop them on this page."))
            })
            .children(rows)
            .into_any_element()
    }

    fn transfer_row(&self, t: &Transfer) -> AnyElement {
        let (arrow, way) = match t.direction {
            Direction::ToPhone => (0., "To phone"),
            Direction::ToComputer => (std::f32::consts::PI, "From phone"),
        };
        let lead = div()
            .size(theme::scaled_px(28.))
            .flex_none()
            .rounded(theme::R_FULL)
            .bg(theme::wash())
            .flex()
            .items_center()
            .justify_center()
            .child(
                icon(Icon::ArrowUp, theme::text_muted())
                    .with_transformation(gpui::Transformation::rotate(gpui::radians(arrow))),
            );
        let fraction = t
            .total
            .filter(|n| *n > 0)
            .map(|n| t.done as f32 / n as f32);
        let failed = matches!(t.state, TransferState::Failed(_));
        let (text, color): (String, Hsla) = match &t.state {
            TransferState::Running => {
                let moved = match t.total {
                    Some(total) => format!("{} of {}", size_text(t.done), size_text(total)),
                    None => size_text(t.done),
                };
                let speed = self.speed_of(t.id);
                let speed = if speed > 0. {
                    format!(" · {}/s", size_text(speed as u64))
                } else {
                    String::new()
                };
                (format!("{way} · {moved}{speed}"), theme::text_muted().into())
            }
            TransferState::Done => (
                format!("{way} · Done · {}", size_text(t.total.unwrap_or(t.done))),
                theme::text_muted().into(),
            ),
            TransferState::Failed(e) => (format!("{way} · Failed: {e}"), theme::danger().into()),
        };
        let bar = match t.state {
            TransferState::Running => Some(progress_bar(fraction, false)),
            TransferState::Failed(_) => Some(progress_bar(fraction, true)),
            TransferState::Done => None,
        };
        let trail = match t.state {
            TransferState::Done => Some(icon(Icon::Check, theme::synced()).into_any_element()),
            TransferState::Failed(_) => Some(icon(Icon::Close, theme::danger()).into_any_element()),
            TransferState::Running => fraction.map(|f| {
                theme::type_caption(div())
                    .child(SharedString::from(format!("{}%", (f * 100.).floor() as u32)))
                    .into_any_element()
            }),
        };
        let detail = div()
            .flex()
            .flex_col()
            .gap(theme::s_4())
            .child(
                div()
                    .text_size(theme::fs_12())
                    .text_color(color)
                    .truncate()
                    .child(SharedString::from(text)),
            )
            .children(bar)
            .into_any_element();
        let _ = failed;
        list_row(("phone-transfer", t.id as usize), lead.into_any_element(), t.name.clone(), detail, trail)
            .into_any_element()
    }

    fn transfers_section(&self) -> AnyElement {
        let mut list: Vec<&Transfer> = self.transfers.iter().collect();
        // Running first, then the newest.
        list.sort_by_key(|t| (t.state != TransferState::Running, std::cmp::Reverse(t.started)));
        let rows: Vec<AnyElement> = list
            .into_iter()
            .take(MAX_TRANSFER_ROWS)
            .map(|t| self.transfer_row(t))
            .collect();
        // The count beside the heading is the rows shown, as for "Shared with phone".
        card()
            .child(heading("Transfers", Some(rows.len()), Vec::new()))
            .when(rows.is_empty(), |d| {
                d.child(empty("Downloads to the phone and files it sends show up here as they run."))
            })
            .children(rows)
            .into_any_element()
    }

    fn received_section(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut got: Vec<&Transfer> = self
            .transfers
            .iter()
            .filter(|t| t.direction == Direction::ToComputer && t.state == TransferState::Done)
            .filter(|t| t.path.is_some())
            .collect();
        got.sort_by_key(|t| std::cmp::Reverse(t.started));
        let rows: Vec<AnyElement> = got
            .into_iter()
            .take(50)
            .map(|t| {
                let path = t.path.clone().unwrap_or_default();
                let folder = path
                    .parent()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default();
                let detail = format!("{} · {folder}", size_text(t.total.unwrap_or(t.done)));
                let shown = path.clone();
                list_row(
                    ("phone-received", t.id as usize),
                    icon(Icon::KfDownload, theme::text_muted()).into_any_element(),
                    t.name.clone(),
                    theme::type_caption(div()).truncate().child(SharedString::from(detail)).into_any_element(),
                    Some(
                        Button::new(("phone-show", t.id as usize), "Show in folder")
                            .variant(ButtonVariant::Subtle)
                            .on_click(move |_, _, cx| reveal(shown.clone(), cx))
                            .into_any_element(),
                    ),
                )
                .into_any_element()
            })
            .collect();
        let hint = if self.allow_receive {
            format!(
                "Files the phone sends are saved to {}.",
                self.receive_dir.display()
            )
        } else {
            "Receiving is off. Turn on \"Allow phone to send files\" in Settings › Phone.".to_owned()
        };
        let _ = cx;
        card()
            .child(heading("Received", None, Vec::new()))
            .when(rows.is_empty(), |d| d.child(empty(hint)))
            .children(rows)
            .into_any_element()
    }
}

/// Shows `path` selected in its folder, in Arke.
fn reveal(path: PathBuf, cx: &mut App) {
    crate::properties::show_in_arke_selected(&path, cx);
}

impl Render for PhoneView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let left = self.left(cx);
        let right = div()
            .flex_1()
            .min_w(theme::scaled_px(320.))
            .flex()
            .flex_col()
            .gap(theme::s_16())
            .child(self.shared_section(cx))
            .child(self.transfers_section())
            .child(self.received_section(cx));
        div()
            .id("phone-page")
            .track_focus(&self.focus)
            .size_full()
            .overflow_y_scroll()
            .when_some(self.drop_tab.clone(), |d, tab| {
                let page = cx.entity().downgrade();
                d.drop_target(
                    DropPlace::new(DropTarget::Phone, tab)
                        .key("phone-page")
                        .on_add(move |added, _, cx| {
                            if let Added::Shelf(items) = added {
                                let paths = items.into_iter().map(|(path, _)| path).collect();
                                let _ = page.update(cx, |this, cx| this.share(paths, cx));
                            }
                        }),
                )
            })
            .child(
                div()
                    .w_full()
                    .max_w(theme::scaled_px(1100.))
                    .mx_auto()
                    .p(theme::s_24())
                    .flex()
                    .flex_col()
                    .gap(theme::s_16())
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(theme::s_4())
                            .child(theme::type_page_title(div()).child(super::NAME))
                            .child(theme::type_detail(div()).child(
                                "Send files between this PC and an Android phone over Wi-Fi. No app or cable needed.",
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_start()
                            .gap(theme::s_16())
                            .child(left)
                            .child(right),
                    ),
            )
    }
}
