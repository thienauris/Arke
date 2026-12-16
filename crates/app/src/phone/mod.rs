//! Phone: send files between this PC and an Android phone over Wi-Fi. The phone opens a page
//! served by Arke (`server.rs`) at `http://<lan-ip>:<port>/<key>/`, shown as a QR code on the
//! Phone page (`page.rs`). Arke talks to the server in-process; there is no desktop web page.
//! ported from file-transfer-to-android (MIT, ctbot000)
//!
//! The server starts only when the user opens the Phone page or uses "Send to phone", never at
//! Arke's start: the first listen may bring up the Windows firewall prompt.

// Parts are filled in by later work (server, net/qr, page).
#![allow(dead_code)]

pub mod net;
pub mod page;
pub mod qr;
pub mod server;
pub mod settings;
pub mod selftest;
pub mod shots;

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use parking_lot::Mutex;

pub use server::{Direction, SharedItem, Transfer, TransferState};
pub use settings::PhoneOpts;

/// Name shown to the user.
pub(crate) const NAME: &str = "Phone";

/// The file context menu's entry (`explorer/menu/build.rs`).
pub(crate) const SEND_TO_PHONE: &str = "Send to phone";

/// The app-wide service. Lazily created; the server runs only between [`start`](Self::start)
/// and [`stop`](Self::stop).
pub struct PhoneService {
    hub: Arc<server::Hub>,
    running: Mutex<Option<server::Server>>,
}

impl PhoneService {
    /// The one service of this process.
    pub fn global() -> &'static PhoneService {
        static SERVICE: OnceLock<PhoneService> = OnceLock::new();
        SERVICE.get_or_init(|| PhoneService {
            hub: Arc::new(server::Hub::new()),
            running: Mutex::new(None),
        })
    }

    /// Starts the server (no-op when it already runs). Blocks only for the bind, never on a
    /// request; call it off the UI thread if the bind may be slow.
    pub fn start(&self, opts: &PhoneOpts) -> std::io::Result<()> {
        let mut running = self.running.lock();
        if running.is_some() {
            return Ok(());
        }
        *running = Some(server::Server::start(Arc::clone(&self.hub), opts)?);
        drop(running);
        self.hub.notify();
        Ok(())
    }

    /// Stops the server; shared items and finished transfers stay listed.
    pub fn stop(&self) {
        let server = self.running.lock().take();
        if let Some(server) = server {
            server.stop();
        }
        self.hub.notify();
    }

    /// The server is listening.
    pub fn is_running(&self) -> bool {
        self.running.lock().is_some()
    }

    /// The phone's address on the best LAN address, with the key: `http://<ip>:<port>/<key>/`.
    pub fn url(&self) -> Option<String> {
        self.running.lock().as_ref().and_then(|s| s.urls().into_iter().next())
    }

    /// The same page on the other LAN addresses (another adapter, best first).
    pub fn alt_urls(&self) -> Vec<String> {
        self.running
            .lock()
            .as_ref()
            .map(|s| s.urls().into_iter().skip(1).collect())
            .unwrap_or_default()
    }

    /// The port the server listens on, while it runs.
    pub fn port(&self) -> Option<u16> {
        self.running.lock().as_ref().map(server::Server::port)
    }

    /// Adds files or folders to what the phone sees.
    pub fn share(&self, paths: Vec<PathBuf>) {
        self.hub.share(paths);
    }

    /// Stops sharing the item with this id.
    pub fn unshare(&self, id: u64) {
        self.hub.unshare(id);
    }

    /// What the phone sees at the top of its list.
    pub fn shared(&self) -> Vec<SharedItem> {
        self.hub.shared()
    }

    /// A snapshot of every transfer, both directions, newest last.
    pub fn transfers(&self) -> Vec<Transfer> {
        self.hub.transfers()
    }

    /// Wakes on every change (start/stop, shares, transfer progress). Progress is throttled by
    /// the server; a receiver that falls behind just sees fewer wakes.
    pub fn subscribe(&self) -> flume::Receiver<()> {
        self.hub.subscribe()
    }

    /// The shared state, for the server's tests and the selftest.
    pub(crate) fn hub(&self) -> &Arc<server::Hub> {
        &self.hub
    }
}
