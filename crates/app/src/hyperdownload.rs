//! HyperDownload, the download manager Arke hands links to. It is a program of its own
//! (`hyperdownload.exe`): Arke starts it (`serve`) when something is to be downloaded, reads its
//! port and secret from `rpc.json` and speaks aria2's JSON-RPC to it on 127.0.0.1.
//!
//! **Every call that talks to HyperDownload blocks** (starting it can take 15 seconds): call from
//! the background executor, never from the UI thread.
//!
//! ```text
//! let config = Config::detect()?;
//! let client = Client::connect(&config)?;       // starts it when it isn't running
//! client.add_uri(url, &config.downloads)?;
//! let jobs = client.active()?;                  // running, waiting and paused
//! // A page that only looks uses `Client::running(&config)`, which never starts it.
//! ```
//!
//! The client and its way of starting the program follow rustyfiles' `hyperdownload.rs` (MIT,
//! see THIRD_PARTY_NOTICES.md).

pub(crate) mod active;
mod client;
pub(crate) mod view;

pub use client::{Client, Config, Error, GlobalStat, Job, Status, is_link};

/// What [`Config::detect`] finds, with the program and download folder named in
/// Settings > Integration > HyperDownload.
pub(crate) fn configured(cx: &mut gpui::App) -> Result<Config, Error> {
    let store = crate::settings::SettingsStore::global(cx);
    let settings = &store.read(cx).settings;
    Ok(Config::detect()?.with_overrides(
        &settings.hyperdownload_exe,
        &settings.hyperdownload_downloads,
    ))
}
