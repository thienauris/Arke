//! The "Downloading" block of the HyperDownload page: one row per download that is running,
//! waiting or paused, with its progress, speed, time left, pause/resume and cancel.
//!
//! The list is asked for about every 600 ms on a background thread and drawn again only when the
//! answer changed. Looking never starts HyperDownload: while it is not running, nothing is
//! downloading.
//!
//! The shape of a row follows rustyfiles' `downloads_view.rs` (MIT, see
//! `THIRD_PARTY_NOTICES.md`).

use std::path::Path;
use std::time::Duration;

use gpui::{
    AnyElement, Context, IntoElement, Render, SharedString, Task, Window, div, prelude::*,
    relative,
};
use rust_i18n::t;

use arke_core::filetype::kind_for_extension;
use arke_core::format::{format_count, format_size};

use crate::a11y::A11yExt as _;
use crate::assets::Icon;
use crate::components::{IconButton, IconButtonSize};
use crate::explorer::kind_icon;
use crate::hyperdownload::{Client, Config, Job, Status, configured};
use crate::theme;

/// How long after one answer the list is asked for again.
const EVERY: Duration = Duration::from_millis(600);

/// How far a download is (0 to 1); `None` while its size is unknown.
fn fraction(job: &Job) -> Option<f32> {
    (job.total > 0).then(|| (job.done as f64 / job.total as f64).min(1.) as f32)
}

/// Seconds left, when it can be told.
fn seconds_left(job: &Job) -> Option<u64> {
    (job.status == Status::Active && job.speed > 0 && job.total > job.done)
        .then(|| (job.total - job.done).div_ceil(job.speed))
}

/// The line under the bar: size done and total, then speed and time left, or why it is not
/// moving.
fn detail(job: &Job) -> String {
    let sizes = if job.total > 0 {
        format!("{} / {}", format_size(job.done), format_size(job.total))
    } else {
        format_size(job.done)
    };
    let mut parts = vec![sizes];
    match job.status {
        Status::Paused => parts.push(t!("hd_active.paused").into_owned()),
        Status::Waiting => parts.push(t!("hd_active.waiting").into_owned()),
        Status::Error => parts.push(job.error.clone()),
        _ => {
            if job.speed > 0 {
                let size = format_size(job.speed);
                parts.push(t!("ops.rate_bytes", size = size).into_owned());
            }
            if let Some(secs) = seconds_left(job) {
                let time = crate::op_center::duration_text(Duration::from_secs(secs));
                parts.push(t!("ops.eta", time = time).into_owned());
            }
        }
    }
    let separator = t!("ops.separator");
    parts.join(&*separator)
}

/// The unfinished downloads, asked of the client kept from last time, or of the one running
/// now. Blocks. Empty while HyperDownload does not answer.
fn fetch(config: &Config, kept: Option<Client>) -> (Option<Client>, Vec<Job>) {
    if let Some(client) = kept
        && let Ok(jobs) = client.active()
    {
        return (Some(client), jobs);
    }
    let Some(client) = Client::running(config) else {
        return (None, Vec::new());
    };
    match client.active() {
        Ok(jobs) => (Some(client), jobs),
        Err(error) => {
            log::debug!("HyperDownload's list: {error}");
            (None, Vec::new())
        }
    }
}

/// What a row's buttons ask for.
#[derive(Clone, Copy, Debug)]
enum Ask {
    Pause,
    Resume,
    Cancel,
}

/// The "Downloading N" block.
pub(crate) struct HdActive {
    /// The HyperDownload that answered last.
    client: Option<Client>,
    jobs: Vec<Job>,
    /// Asks for the list for as long as the view lives.
    _watch: Task<()>,
}

impl HdActive {
    pub(crate) fn new(cx: &mut Context<Self>) -> Self {
        let found = configured(cx);
        let watch = cx.spawn(async move |this, cx| {
            let config = match found {
                Ok(config) => config,
                Err(error) => {
                    log::warn!("HyperDownload: {error}");
                    return;
                }
            };
            let mut client: Option<Client> = None;
            loop {
                let (asked, kept) = (config.clone(), client.take());
                let (answered, jobs) = cx
                    .background_executor()
                    .spawn(async move { fetch(&asked, kept) })
                    .await;
                client.clone_from(&answered);
                let alive = this.update(cx, |this, cx| {
                    this.client = answered;
                    if this.jobs != jobs {
                        this.jobs = jobs;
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
            client: None,
            jobs: Vec::new(),
            _watch: watch,
        }
    }

    /// Pauses, resumes or cancels one download, off the UI thread; the next answer shows it.
    fn command(&self, ask: Ask, gid: String, cx: &mut Context<Self>) {
        let Some(client) = self.client.clone() else {
            return;
        };
        cx.background_executor()
            .spawn(async move {
                let done = match ask {
                    Ask::Pause => client.pause(&gid),
                    Ask::Resume => client.unpause(&gid),
                    Ask::Cancel => client.remove(&gid),
                };
                if let Err(error) = done {
                    log::warn!("{ask:?} {gid}: {error}");
                }
            })
            .detach();
    }

    fn render_row(row: &Job, cx: &mut Context<Self>) -> AnyElement {
        let extension = Path::new(&row.name)
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let paused = row.status == Status::Paused;
        let fraction = fraction(row);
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

        let (toggle_ask, toggle_icon, toggle_label) = if paused {
            (Ask::Resume, Icon::PlayBadge, t!("hd_active.resume"))
        } else {
            (Ask::Pause, Icon::Pause, t!("hd_active.pause"))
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
            this.command(toggle_ask, toggle_gid.clone(), cx);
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
            this.command(Ask::Cancel, cancel_gid.clone(), cx);
        }));

        let detail_color = if row.status == Status::Error {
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
                            .child(SharedString::from(detail(row))),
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
                    .font_weight(theme::FW_STRONG)
                    .text_color(theme::text())
                    .child(SharedString::from(t!("hd_active.title").into_owned())),
            )
            .child(
                div()
                    .text_color(theme::text_muted())
                    .child(SharedString::from(format_count(self.jobs.len()))),
            );
        let block = div()
            .flex()
            .flex_col()
            .w_full()
            .gap(theme::s_8())
            .child(heading);
        if self.jobs.is_empty() {
            return block.child(
                div()
                    .py(theme::s_8())
                    .text_size(theme::fs_14())
                    .text_color(theme::text_muted())
                    .child(SharedString::from(t!("hd_active.empty").into_owned())),
            );
        }
        let rows: Vec<AnyElement> = self
            .jobs
            .iter()
            .map(|job| Self::render_row(job, cx))
            .collect();
        block.child(div().flex().flex_col().children(rows))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_and_time_left_come_from_the_sizes() {
        let job = Job {
            status: Status::Active,
            total: 1000,
            done: 250,
            speed: 100,
            ..Job::default()
        };
        assert_eq!(fraction(&job), Some(0.25));
        assert_eq!(seconds_left(&job), Some(8));
    }

    #[test]
    fn a_paused_download_of_unknown_size_tells_neither() {
        let job = Job {
            status: Status::Paused,
            ..Job::default()
        };
        assert_eq!(fraction(&job), None);
        assert_eq!(seconds_left(&job), None);
    }
}
