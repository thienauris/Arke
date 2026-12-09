//! The "Downloading" block of the HyperDownload page: one row per download that is running,
//! waiting or paused, with its progress, speed, time left, pause/resume and cancel.
//!
//! HyperDownload speaks aria2's JSON-RPC. This view asks it for `tellActive` and `tellWaiting`
//! about every 600 ms on a background thread and is drawn again only when the answer changed. It
//! reaches HyperDownload through [`ActiveSource`], which the RPC client implements.
//!
//! The reading of a status object and the shape of a row follow rustyfiles'
//! `downloads_view.rs` (MIT, see `THIRD_PARTY_NOTICES.md`).

// Nothing opens the view until the HyperDownload page holds it; once it does, this goes.
#![cfg_attr(
    not(test),
    expect(dead_code, reason = "the HyperDownload page is not wired to it yet")
)]

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnyElement, Context, FontWeight, IntoElement, Render, SharedString, Task, Window, div,
    prelude::*, relative,
};
use rust_i18n::t;
use serde_json::{Value, json};

use arke_core::filetype::kind_for_extension;
use arke_core::format::{format_count, format_size};

use crate::a11y::A11yExt as _;
use crate::assets::Icon;
use crate::components::{IconButton, IconButtonSize};
use crate::explorer::kind_icon;
use crate::theme;

/// How long after one answer the list is asked for again.
const EVERY: Duration = Duration::from_millis(600);

/// What the view needs of the HyperDownload client.
pub(crate) trait ActiveSource: Send + Sync + 'static {
    /// One aria2 JSON-RPC call (`aria2.tellActive`, `aria2.pause`, ...), giving its `result`.
    /// Blocks: the view calls it on a background thread only.
    fn call(&self, method: &str, params: Vec<Value>) -> Result<Value, String>;
}

/// One download, as a row shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Row {
    gid: String,
    name: String,
    /// aria2's: "active", "waiting", "paused", "error".
    status: String,
    total: u64,
    done: u64,
    speed: u64,
    /// Seconds left, when it can be told.
    eta: Option<u64>,
    error: String,
}

impl Row {
    /// How far it is (0 to 1); `None` while the size is unknown.
    fn fraction(&self) -> Option<f32> {
        (self.total > 0).then(|| (self.done as f64 / self.total as f64).min(1.) as f32)
    }

    /// The line under the bar: size done and total, then speed and time left, or why it is
    /// not moving.
    fn detail(&self) -> String {
        let sizes = if self.total > 0 {
            format!("{} / {}", format_size(self.done), format_size(self.total))
        } else {
            format_size(self.done)
        };
        let mut parts = vec![sizes];
        match self.status.as_str() {
            "paused" => parts.push(t!("hd_active.paused").into_owned()),
            "waiting" => parts.push(t!("hd_active.waiting").into_owned()),
            "error" => parts.push(self.error.clone()),
            _ => {
                if self.speed > 0 {
                    let size = format_size(self.speed);
                    parts.push(t!("ops.rate_bytes", size = size).into_owned());
                }
                if let Some(secs) = self.eta {
                    let time = crate::op_center::duration_text(Duration::from_secs(secs));
                    parts.push(t!("ops.eta", time = time).into_owned());
                }
            }
        }
        let separator = t!("ops.separator");
        parts.join(&*separator)
    }
}

/// aria2 gives numbers as strings; HyperDownload's own fields may be numbers.
fn number(v: &Value, key: &str) -> u64 {
    v.get(key)
        .and_then(|x| x.as_str().and_then(|s| s.parse().ok()).or_else(|| x.as_u64()))
        .unwrap_or(0)
}

fn text<'a>(v: &'a Value, pointer: &str) -> Option<&'a str> {
    v.pointer(pointer)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
}

/// The name to show: a torrent's title, else the file's name, else the end of the address.
fn name_of(v: &Value) -> String {
    let title = text(v, "/hdTitle").or_else(|| text(v, "/bittorrent/info/name"));
    let file = text(v, "/files/0/path")
        .and_then(|p| Path::new(p).file_name())
        .map(|n| n.to_string_lossy().into_owned());
    let address = || {
        text(v, "/files/0/uris/0/uri").map(|uri| {
            let path = uri.split(['?', '#']).next().unwrap_or(uri);
            let last = path.trim_end_matches('/').rsplit('/').next();
            last.unwrap_or(path).to_owned()
        })
    };
    title
        .map(str::to_owned)
        .or(file)
        .or_else(address)
        .unwrap_or_default()
}

/// One row from aria2's status object.
fn row_of(v: &Value) -> Row {
    let total = number(v, "totalLength");
    let done = number(v, "completedLength");
    let speed = number(v, "downloadSpeed");
    let status = text(v, "/status").unwrap_or_default().to_owned();
    let eta = (status == "active" && speed > 0 && total > done).then(|| {
        v.get("hdEta")
            .and_then(Value::as_u64)
            .unwrap_or_else(|| (total - done).div_ceil(speed))
    });
    Row {
        gid: text(v, "/gid").unwrap_or_default().to_owned(),
        name: name_of(v),
        status,
        total,
        done,
        speed,
        eta,
        error: text(v, "/errorMessage").unwrap_or_default().to_owned(),
    }
}

/// The running downloads, then the waiting and paused ones. Empty while HyperDownload does not
/// answer: nothing is downloading then.
fn fetch(source: &dyn ActiveSource) -> Vec<Row> {
    let calls = [
        ("aria2.tellActive", Vec::new()),
        ("aria2.tellWaiting", vec![json!(0), json!(1000)]),
    ];
    let mut rows = Vec::new();
    for (method, params) in calls {
        match source.call(method, params) {
            Ok(Value::Array(list)) => rows.extend(list.iter().map(row_of)),
            Ok(_) => {}
            Err(error) => log::debug!("{method}: {error}"),
        }
    }
    rows
}

/// The "Downloading N" block.
pub(crate) struct HdActive {
    source: Arc<dyn ActiveSource>,
    rows: Vec<Row>,
    /// Asks for the list for as long as the view lives.
    _watch: Task<()>,
}

impl HdActive {
    pub(crate) fn new(source: Arc<dyn ActiveSource>, cx: &mut Context<Self>) -> Self {
        let asked = Arc::clone(&source);
        let watch = cx.spawn(async move |this, cx| {
            loop {
                let source = Arc::clone(&asked);
                let rows = cx
                    .background_executor()
                    .spawn(async move { fetch(&*source) })
                    .await;
                let alive = this.update(cx, |this, cx| {
                    if this.rows != rows {
                        this.rows = rows;
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
                cx.background_executor().timer(EVERY).await;
            }
        });
        Self {
            source,
            rows: Vec::new(),
            _watch: watch,
        }
    }

    /// Pauses, resumes or cancels one download, off the UI thread; the next answer shows it.
    fn command(&self, method: &'static str, gid: String, cx: &mut Context<Self>) {
        let source = Arc::clone(&self.source);
        cx.background_executor()
            .spawn(async move {
                if let Err(error) = source.call(method, vec![json!(gid)]) {
                    log::warn!("{method} {gid}: {error}");
                }
            })
            .detach();
    }

    fn render_row(row: &Row, cx: &mut Context<Self>) -> AnyElement {
        let extension = Path::new(&row.name)
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let paused = row.status == "paused";
        let fraction = row.fraction();
        let fill = if paused {
            theme::text_subtle()
        } else {
            theme::signal()
        };
        let bar = div()
            .id(SharedString::from(format!("hd-progress-{}", row.gid)))
            .a11y_progress(fraction)
            .w_full()
            .h(theme::s_4())
            .rounded(theme::r_4())
            .bg(theme::wash_strong())
            .child(
                div()
                    .h_full()
                    .w(relative(fraction.unwrap_or(0.)))
                    .rounded(theme::r_4())
                    .bg(fill),
            );

        let (toggle_method, toggle_icon, toggle_label) = if paused {
            ("aria2.unpause", Icon::PlayBadge, t!("hd_active.resume"))
        } else {
            ("aria2.pause", Icon::Pause, t!("hd_active.pause"))
        };
        let toggle_gid = row.gid.clone();
        let toggle = IconButton::new(
            SharedString::from(format!("hd-toggle-{}", row.gid)),
            toggle_icon,
            toggle_label.into_owned(),
        )
        .size(IconButtonSize::Medium)
        .quiet()
        .key_stop()
        .on_click(cx.listener(move |this, _, _, cx| {
            this.command(toggle_method, toggle_gid.clone(), cx);
        }));
        let cancel_gid = row.gid.clone();
        let cancel = IconButton::new(
            SharedString::from(format!("hd-cancel-{}", row.gid)),
            Icon::Close,
            t!("hd_active.cancel").into_owned(),
        )
        .size(IconButtonSize::Medium)
        .danger(true)
        .key_stop()
        .on_click(cx.listener(move |this, _, _, cx| {
            this.command("aria2.remove", cancel_gid.clone(), cx);
        }));

        let detail_color = if row.status == "error" {
            theme::danger()
        } else {
            theme::text_muted()
        };
        div()
            .flex()
            .items_center()
            .gap(theme::s_12())
            .py(theme::s_8())
            .child(kind_icon(kind_for_extension(&extension), theme::s_32()))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(theme::s_4())
                    .child(
                        div()
                            .truncate()
                            .text_size(theme::fs_14())
                            .text_color(theme::text())
                            .child(SharedString::from(row.name.clone())),
                    )
                    .child(bar)
                    .child(
                        div()
                            .truncate()
                            .text_size(theme::fs_12())
                            .text_color(detail_color)
                            .child(SharedString::from(row.detail())),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .gap(theme::s_4())
                    .child(toggle)
                    .child(cancel),
            )
            .into_any_element()
    }
}

impl Render for HdActive {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let heading = div()
            .flex()
            .items_center()
            .gap(theme::s_8())
            .text_size(theme::fs_15())
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::text())
                    .child(SharedString::from(t!("hd_active.title").into_owned())),
            )
            .child(
                div()
                    .text_color(theme::text_muted())
                    .child(SharedString::from(format_count(self.rows.len()))),
            );
        let block = div()
            .flex()
            .flex_col()
            .w_full()
            .gap(theme::s_8())
            .child(heading);
        if self.rows.is_empty() {
            return block.child(
                div()
                    .py(theme::s_8())
                    .text_size(theme::fs_14())
                    .text_color(theme::text_muted())
                    .child(SharedString::from(t!("hd_active.empty").into_owned())),
            );
        }
        let rows: Vec<AnyElement> = self
            .rows
            .iter()
            .map(|row| Self::render_row(row, cx))
            .collect();
        block.child(div().flex().flex_col().children(rows))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_status_becomes_a_row() {
        let row = row_of(&json!({
            "gid": "a1",
            "status": "active",
            "totalLength": "1000",
            "completedLength": "250",
            "downloadSpeed": "100",
            "files": [{ "path": "C:/Downloads/setup.exe" }],
        }));
        assert_eq!(row.name, "setup.exe");
        assert_eq!(row.fraction(), Some(0.25));
        assert_eq!(row.eta, Some(8));
    }

    #[test]
    fn a_paused_download_without_a_file_is_named_by_its_address() {
        let row = row_of(&json!({
            "gid": "a2",
            "status": "paused",
            "files": [{ "path": "", "uris": [{ "uri": "https://example.com/a/b.zip?x=1" }] }],
        }));
        assert_eq!(row.name, "b.zip");
        assert_eq!(row.fraction(), None);
        assert_eq!(row.eta, None);
    }
}
