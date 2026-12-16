//! The phone's HTTP server: shared files, folders as streamed ZIPs, uploads, live transfers.
//! ported from file-transfer-to-android (MIT, ctbot000): internal/server/*.go

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use parking_lot::Mutex;

use super::settings::PhoneOpts;

/// A file or folder the phone sees at the top of its list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SharedItem {
    pub id: u64,
    pub path: PathBuf,
    /// The name shown (the last part of the path).
    pub name: String,
    pub is_dir: bool,
    /// Bytes for a file; 0 for a folder.
    pub size: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    /// The phone downloads from the computer.
    ToPhone,
    /// The phone sends to the computer.
    ToComputer,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TransferState {
    Running,
    Done,
    Failed(String),
}

#[derive(Clone, Debug)]
pub struct Transfer {
    pub id: u64,
    pub direction: Direction,
    /// File name, or the ZIP's name.
    pub name: String,
    /// Bytes moved so far.
    pub done: u64,
    /// Total bytes when known (a ZIP's is not).
    pub total: Option<u64>,
    pub state: TransferState,
    pub started: Instant,
    /// Where it was saved (to the computer) or what was sent (to the phone).
    pub path: Option<PathBuf>,
    /// The phone's address.
    pub client: String,
}

/// State shared by the server threads and the UI.
pub struct Hub {
    next_id: AtomicU64,
    shared: Mutex<Vec<SharedItem>>,
    transfers: Mutex<Vec<Transfer>>,
    subscribers: Mutex<Vec<flume::Sender<()>>>,
}

impl Default for Hub {
    fn default() -> Self {
        Self::new()
    }
}

impl Hub {
    pub fn new() -> Self {
        Self {
            next_id: AtomicU64::new(1),
            shared: Mutex::new(Vec::new()),
            transfers: Mutex::new(Vec::new()),
            subscribers: Mutex::new(Vec::new()),
        }
    }

    pub fn next_id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::Relaxed)
    }

    /// Adds paths not already shared; missing paths are skipped.
    pub fn share(&self, paths: Vec<PathBuf>) {
        {
            let mut shared = self.shared.lock();
            for path in paths {
                if shared.iter().any(|s| s.path == path) {
                    continue;
                }
                let Ok(meta) = std::fs::metadata(&path) else { continue };
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.to_string_lossy().into_owned());
                shared.push(SharedItem {
                    id: self.next_id(),
                    is_dir: meta.is_dir(),
                    size: if meta.is_dir() { 0 } else { meta.len() },
                    name,
                    path,
                });
            }
        }
        self.notify();
    }

    pub fn unshare(&self, id: u64) {
        self.shared.lock().retain(|s| s.id != id);
        self.notify();
    }

    pub fn shared(&self) -> Vec<SharedItem> {
        self.shared.lock().clone()
    }

    pub fn transfers(&self) -> Vec<Transfer> {
        self.transfers.lock().clone()
    }

    /// Adds a transfer and returns its id.
    pub fn begin_transfer(&self, mut t: Transfer) -> u64 {
        let id = self.next_id();
        t.id = id;
        self.transfers.lock().push(t);
        self.notify();
        id
    }

    /// Changes a transfer in place (progress, end).
    pub fn update_transfer(&self, id: u64, f: impl FnOnce(&mut Transfer)) {
        if let Some(t) = self.transfers.lock().iter_mut().find(|t| t.id == id) {
            f(t);
        }
        self.notify();
    }

    pub fn subscribe(&self) -> flume::Receiver<()> {
        let (tx, rx) = flume::bounded(1);
        self.subscribers.lock().push(tx);
        rx
    }

    /// Wakes every subscriber; drops the ones that went away.
    pub fn notify(&self) {
        self.subscribers.lock().retain(|tx| !matches!(tx.try_send(()), Err(flume::TrySendError::Disconnected(_))));
    }
}

/// A running server. Dropping it without [`stop`](Self::stop) leaves the threads running.
pub struct Server {
    port: u16,
    key: String,
}

impl Server {
    /// Binds and starts serving on its own threads.
    pub fn start(hub: Arc<Hub>, opts: &PhoneOpts) -> std::io::Result<Server> {
        // Stub: filled in by hd/phone-server.
        let _ = (hub, opts);
        Err(std::io::Error::other("the phone server is not built yet"))
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// The random key in every phone URL.
    pub fn key(&self) -> &str {
        &self.key
    }

    /// The phone's URL on every LAN address, best first.
    pub fn urls(&self) -> Vec<String> {
        super::net::lan_addrs()
            .into_iter()
            .map(|ip| format!("http://{ip}:{}/{}/", self.port, self.key))
            .collect()
    }

    pub fn stop(self) {}
}
