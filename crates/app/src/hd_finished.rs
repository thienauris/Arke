//! The "Finished" block of the HyperDownload page: how many files and how much, the free space of
//! the download folder's drive, "Clear list", and one row per file (double-click opens it; show
//! it in its folder; take it off the list, which leaves the file alone).
//!
//! A view of its own, so the page only has to make one and put it in:
//! `cx.new(|cx| FinishedSection::new(shell, cx))`. Every couple of seconds, on a background
//! thread, it takes what a running HyperDownload has finished (`tellStopped`, never starting it)
//! into `hd_history` and reads the list again; the other disk actions run there too.

#![allow(
    dead_code,
    reason = "made once the HyperDownload page puts this section in"
)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui::{AnyElement, ClickEvent, Context, SharedString, Task, Window, div, prelude::*};
use rust_i18n::t;

use arke_core::format::format_size;
use arke_core::{Entry as FileEntry, EntryKind};

use crate::assets::Icon;
use crate::components::{Button, ButtonVariant, IconButton, IconButtonSize};
use crate::explorer::entry_visual;
use crate::hd_history::{self, Entry};
use crate::hyperdownload::{Client, Config, configured};
use crate::shell::Shell;
use crate::theme;

const REFRESH: Duration = Duration::from_secs(2);

/// What the block shows, read off the UI thread.
#[derive(Clone, PartialEq)]
struct Listed {
    /// Each entry, and whether it is a folder (a torrent's).
    rows: Vec<(Entry, bool)>,
    free: Option<u64>,
    /// Whole minutes since 1970, so the "ago" texts move on.
    minute: i64,
}

fn now_minute() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| i64::try_from(since.as_secs() / 60).unwrap_or(i64::MAX))
}

fn read(shell: &dyn Shell, dir: &Path) -> Listed {
    let rows = hd_history::load()
        .into_iter()
        .map(|entry| {
            let is_dir = entry.torrent && entry.path.is_dir();
            (entry, is_dir)
        })
        .collect();
    let free = dir.ancestors().last().and_then(|root| {
        shell
            .disk_spaces(&[root.to_path_buf()])
            .first()
            .map(|(_, (free, _))| *free)
    });
    Listed {
        rows,
        free,
        minute: now_minute(),
    }
}

/// Moves what HyperDownload has finished into the history.
fn collect(config: &Config) {
    let Some(client) = Client::running(config) else {
        return;
    };
    match client.stopped() {
        Ok(jobs) => {
            for gid in hd_history::absorb(&jobs) {
                if let Err(error) = client.remove_result(&gid) {
                    log::debug!("removeDownloadResult: {error}");
                }
            }
        }
        Err(error) => log::debug!("tellStopped: {error}"),
    }
}

/// "12 min ago".
fn ago(minutes: i64) -> String {
    match minutes {
        i64::MIN..1 => t!("hd.finished_just_now"),
        1..60 => t!("hd.finished_min_ago", count = minutes),
        60..1440 => t!("hd.finished_hours_ago", count = minutes / 60),
        _ => t!("hd.finished_days_ago", count = minutes / 1440),
    }
    .into_owned()
}

/// The "Finished" block.
pub(crate) struct FinishedSection {
    shell: Arc<dyn Shell>,
    /// The download folder.
    dir: PathBuf,
    listed: Listed,
    _watch: Task<()>,
}

impl FinishedSection {
    pub(crate) fn new(shell: Arc<dyn Shell>, cx: &mut Context<Self>) -> Self {
        let config = configured(cx).ok();
        let dir = config
            .as_ref()
            .map(|config| config.downloads.clone())
            .unwrap_or_default();
        let watch = cx.spawn(async move |this, cx| {
            loop {
                let Ok((shell, dir)) =
                    this.read_with(cx, |this, _| (Arc::clone(&this.shell), this.dir.clone()))
                else {
                    break;
                };
                let config = config.clone();
                let listed = cx
                    .background_spawn(async move {
                        if let Some(config) = &config {
                            collect(config);
                        }
                        read(&*shell, &dir)
                    })
                    .await;
                if this
                    .update(cx, |this, cx| this.show(listed, cx))
                    .is_err()
                {
                    break;
                }
                cx.background_executor().timer(REFRESH).await;
            }
        });
        Self {
            shell,
            dir,
            listed: Listed {
                rows: Vec::new(),
                free: None,
                minute: now_minute(),
            },
            _watch: watch,
        }
    }

    fn show(&mut self, listed: Listed, cx: &mut Context<Self>) {
        if self.listed != listed {
            self.listed = listed;
            cx.notify();
        }
    }

    /// Changes the list on a background thread, then reads it again.
    fn change(&mut self, change: impl FnOnce() + Send + 'static, cx: &mut Context<Self>) {
        let shell = Arc::clone(&self.shell);
        let dir = self.dir.clone();
        cx.spawn(async move |this, cx| {
            let listed = cx
                .background_spawn(async move {
                    change();
                    read(&*shell, &dir)
                })
                .await;
            let _ = this.update(cx, |this, cx| this.show(listed, cx));
        })
        .detach();
    }

    fn open(&self, path: PathBuf, cx: &mut Context<Self>) {
        let shell = Arc::clone(&self.shell);
        cx.background_spawn(async move {
            if let Err(error) = shell.open(&path, None) {
                log::warn!("could not open a finished download: {error}");
            }
        })
        .detach();
    }

    fn reveal(&self, path: PathBuf, cx: &mut Context<Self>) {
        let shell = Arc::clone(&self.shell);
        cx.background_spawn(async move {
            if let Err(error) = shell.reveal_in_explorer(&path, true) {
                log::warn!("could not show a finished download: {error}");
            }
        })
        .detach();
    }

    fn header(&self, cx: &mut Context<Self>) -> AnyElement {
        let rows = &self.listed.rows;
        let total: u64 = rows.iter().map(|(entry, _)| entry.size).sum();
        let summary = (!rows.is_empty()).then(|| {
            tn!("hd.finished_files", rows.len(), size = format_size(total)).into_owned()
        });
        let folder = self
            .dir
            .file_name()
            .map_or_else(|| self.dir.display().to_string(), |name| {
                name.to_string_lossy().into_owned()
            });
        let free = self.listed.free.map(|free| {
            t!(
                "hd.finished_free",
                size = format_size(free),
                folder = folder
            )
            .into_owned()
        });
        div()
            .flex()
            .items_center()
            .gap(theme::s_12())
            .h(theme::h_row())
            .px(theme::s_8())
            .child(theme::type_page_section(div()).child(SharedString::from(
                t!("hd.finished_title").into_owned(),
            )))
            .children(summary.map(|text| {
                div()
                    .text_size(theme::fs_12())
                    .text_color(theme::text_muted())
                    .child(SharedString::from(text))
            }))
            .child(div().flex_1())
            .children(free.map(|text| {
                div()
                    .text_size(theme::fs_12())
                    .text_color(theme::text_muted())
                    .child(SharedString::from(text))
            }))
            .when(!rows.is_empty(), |d| {
                d.child(
                    Button::new("hd-finished-clear", t!("hd.finished_clear").into_owned())
                        .variant(ButtonVariant::Quiet)
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.change(hd_history::clear, cx);
                        })),
                )
            })
            .into_any_element()
    }

    fn row(
        &self,
        ix: usize,
        entry: &Entry,
        is_dir: bool,
        scale: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let kind = if is_dir {
            EntryKind::Dir
        } else {
            EntryKind::File
        };
        let icon = FileEntry::new(entry.name.as_str(), kind, entry.size, None, 0);
        let when = ago(self.listed.minute - entry.finished_ms / 60_000);
        let open = entry.path.clone();
        let reveal = entry.path.clone();
        let forget = entry.path.clone();
        let show_label = t!("hd.finished_show").into_owned();
        let remove_label = t!("hd.finished_remove").into_owned();
        div()
            .flex()
            .items_center()
            .gap(theme::s_8())
            .h(theme::h_row())
            .px(theme::s_8())
            .child(entry_visual(
                &icon,
                None,
                theme::icon(),
                theme::icon(),
                scale,
            ))
            .child(
                div()
                    .id(("hd-finished-name", ix))
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(SharedString::from(entry.name.clone()))
                    .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                        if event.click_count() == 2 {
                            this.open(open.clone(), cx);
                        }
                    })),
            )
            .child(
                div()
                    .flex_none()
                    .text_color(theme::text_muted())
                    .child(SharedString::from(format_size(entry.size))),
            )
            .child(
                div()
                    .flex_none()
                    .text_color(theme::text_muted())
                    .child(SharedString::from(when)),
            )
            .child(
                IconButton::new(("hd-finished-show", ix), Icon::Open, show_label.clone())
                    .size(IconButtonSize::Compact)
                    .quiet()
                    .key_stop()
                    .tooltip(crate::workspace::tooltip(show_label))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.reveal(reveal.clone(), cx);
                    })),
            )
            .child(
                IconButton::new(("hd-finished-remove", ix), Icon::Close, remove_label.clone())
                    .size(IconButtonSize::Compact)
                    .quiet()
                    .key_stop()
                    .tooltip(crate::workspace::tooltip(remove_label))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        let path = forget.clone();
                        this.change(move || hd_history::forget(&path), cx);
                    })),
            )
            .into_any_element()
    }
}

impl Render for FinishedSection {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let scale = window.scale_factor();
        let header = self.header(cx);
        let rows: Vec<AnyElement> = self
            .listed
            .rows
            .iter()
            .enumerate()
            .map(|(ix, (entry, is_dir))| self.row(ix, entry, *is_dir, scale, cx))
            .collect();
        div()
            .flex()
            .flex_col()
            .w_full()
            .child(header)
            .children(rows)
    }
}
