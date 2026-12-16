//! The phone's HTTP server: shared files, folders as streamed ZIPs, uploads, live transfers.
//! ported from file-transfer-to-android (MIT, ctbot000): internal/server/*.go
//!
//! A small HTTP/1.1 server on `std::net`, one thread per connection and `Connection: close` on
//! every answer: the phone page makes few requests, and owning the socket lets a ZIP stream
//! straight to it (no temp file) and be cut short on failure. Every URL starts with the random
//! key (`/<key>/...`); anything else is 404. Shared folders are confined: paths are checked
//! element by element, resolved, and must stay inside the folder (no `..`, no link out), and
//! hidden entries are neither listed nor served.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::net::{IpAddr, Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use parking_lot::{Condvar, Mutex};
use serde_json::json;

use super::settings::{DEFAULT_PORT, PhoneOpts};

/// A file or folder the phone sees at the top of its list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SharedItem {
    /// Stable id, used in the phone's URLs.
    pub id: u64,
    /// Absolute path on this computer.
    pub path: PathBuf,
    /// The name shown (the last part of the path).
    pub name: String,
    /// A folder (sent as a ZIP, or browsed).
    pub is_dir: bool,
    /// Bytes for a file; 0 for a folder.
    pub size: u64,
}

/// Which way a transfer goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    /// The phone downloads from the computer.
    ToPhone,
    /// The phone sends to the computer.
    ToComputer,
}

/// Where a transfer stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TransferState {
    /// Bytes are moving.
    Running,
    /// Finished, everything arrived.
    Done,
    /// Stopped before the end; the text says why, in English.
    Failed(String),
}

/// One file (or ZIP) moving between the computer and a phone.
#[derive(Clone, Debug)]
pub struct Transfer {
    /// Unique among transfers and shared items.
    pub id: u64,
    /// Which way it goes.
    pub direction: Direction,
    /// File name, or the ZIP's name.
    pub name: String,
    /// Bytes moved so far.
    pub done: u64,
    /// Total bytes when known (a ZIP's is the sum of its files, so close but not exact).
    pub total: Option<u64>,
    /// Running, done or failed.
    pub state: TransferState,
    /// When the first byte was asked for.
    pub started: Instant,
    /// Where it was saved (to the computer) or what was sent (to the phone).
    pub path: Option<PathBuf>,
    /// The phone's address.
    pub client: String,
}

/// How many finished transfers stay listed.
const KEEP_FINISHED: usize = 50;

/// A request for a file the same phone fetched this recently joins that transfer instead of
/// adding a row. Android's Chrome fetches a tapped file once itself and then hands the link to
/// the download manager, which fetches it again (and may probe or resume with ranges): for the
/// user that is one download.
const MERGE_WINDOW: Duration = Duration::from_secs(60);

/// A transfer with what the server needs to merge requests into it. A file download can span
/// several requests: download managers split a big file into parallel range requests and resume
/// a broken one with a range request. Requests with the same key are one transfer.
struct Rec {
    t: Transfer,
    key: String,
    /// Bytes the phone already had when the first request began (a resumed download).
    base: u64,
    moved: Arc<AtomicU64>,
    /// Requests in flight.
    parts: u32,
    /// A request ended before moving everything it promised.
    broken: bool,
    /// When it last settled (done or failed); `None` while running.
    ended: Option<Instant>,
    /// It was done before a later request joined it: a repeat that breaks off doesn't undo that.
    done_before: bool,
}

impl Rec {
    fn progress(&self) -> u64 {
        let p = self.base + self.moved.load(Ordering::Relaxed);
        self.t.total.map_or(p, |total| p.min(total))
    }

    fn snapshot(&self) -> Transfer {
        let mut t = self.t.clone();
        t.done = self.progress();
        t
    }
}

/// One request's share of a transfer: counts bytes without taking a lock.
pub(crate) struct TransferHandle {
    id: u64,
    moved: Arc<AtomicU64>,
    changed: Arc<AtomicBool>,
}

impl TransferHandle {
    fn add(&self, n: u64) {
        self.moved.fetch_add(n, Ordering::Relaxed);
        self.changed.store(true, Ordering::Relaxed);
    }
}

/// State shared by the server threads and the UI.
pub struct Hub {
    next_id: AtomicU64,
    shared: Mutex<Vec<SharedItem>>,
    transfers: Mutex<Vec<Rec>>,
    subscribers: Mutex<Vec<flume::Sender<()>>>,
    /// Transfer bytes moved since the last notify; the server's ticker notifies at most a few
    /// times a second, however many bytes are moving.
    progress_changed: Arc<AtomicBool>,
    /// Bumped on every change to the shared list, so open phone pages refetch.
    shared_version: AtomicU64,
}

impl Default for Hub {
    fn default() -> Self {
        Self::new()
    }
}

impl Hub {
    /// An empty hub: nothing shared, no transfers.
    pub fn new() -> Self {
        Self {
            next_id: AtomicU64::new(1),
            shared: Mutex::new(Vec::new()),
            transfers: Mutex::new(Vec::new()),
            subscribers: Mutex::new(Vec::new()),
            progress_changed: Arc::new(AtomicBool::new(false)),
            shared_version: AtomicU64::new(0),
        }
    }

    /// A fresh id for a shared item or a transfer.
    pub fn next_id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::Relaxed)
    }

    /// Adds paths not already shared; missing paths and anything but files and folders are
    /// skipped.
    pub fn share(&self, paths: Vec<PathBuf>) {
        let mut added = false;
        {
            let mut shared = self.shared.lock();
            for path in paths {
                let path = std::path::absolute(&path).unwrap_or(path);
                if shared.iter().any(|s| s.path == path) {
                    continue;
                }
                let Ok(meta) = fs::metadata(&path) else { continue };
                if !meta.is_dir() && !meta.is_file() {
                    continue;
                }
                // A drive root has no file name.
                let name = path
                    .file_name()
                    .map_or_else(|| "Files".to_owned(), |n| n.to_string_lossy().into_owned());
                shared.push(SharedItem {
                    id: self.next_id(),
                    is_dir: meta.is_dir(),
                    size: if meta.is_dir() { 0 } else { meta.len() },
                    name,
                    path,
                });
                added = true;
            }
        }
        if added {
            self.shared_version.fetch_add(1, Ordering::Relaxed);
        }
        self.notify();
    }

    /// Stops sharing one item.
    pub fn unshare(&self, id: u64) {
        self.shared.lock().retain(|s| s.id != id);
        self.shared_version.fetch_add(1, Ordering::Relaxed);
        self.notify();
    }

    /// What is shared, in the order it was added.
    pub fn shared(&self) -> Vec<SharedItem> {
        self.shared.lock().clone()
    }

    /// One shared item.
    pub fn get(&self, id: u64) -> Option<SharedItem> {
        self.shared.lock().iter().find(|s| s.id == id).cloned()
    }

    /// A snapshot of every transfer, newest last.
    pub fn transfers(&self) -> Vec<Transfer> {
        self.transfers.lock().iter().map(Rec::snapshot).collect()
    }

    /// Adds a transfer and returns its id.
    pub fn begin_transfer(&self, mut t: Transfer) -> u64 {
        let id = self.next_id();
        t.id = id;
        self.transfers.lock().push(Rec {
            t,
            key: String::new(),
            base: 0,
            moved: Arc::new(AtomicU64::new(0)),
            parts: 0,
            broken: false,
            ended: None,
            done_before: false,
        });
        self.notify();
        id
    }

    /// Changes a transfer in place (progress, end).
    pub fn update_transfer(&self, id: u64, f: impl FnOnce(&mut Transfer)) {
        if let Some(r) = self.transfers.lock().iter_mut().find(|r| r.t.id == id) {
            f(&mut r.t);
        }
        self.notify();
    }

    /// Registers one request of a transfer. A request joins the newest transfer with the same
    /// (non-empty) key (the same file for the same phone) while that one runs, or when it
    /// settled less than [`MERGE_WINDOW`] ago: a repeat or a resume of a download is the same
    /// row. A repeat from the start counts its own bytes (the progress is the latest
    /// request's); a resume of a broken download carries on from what arrived.
    pub(crate) fn begin(&self, new: NewTransfer) -> TransferHandle {
        let handle = {
            let mut list = self.transfers.lock();
            let joined = if new.key.is_empty() {
                None
            } else {
                list.iter_mut().rev().find(|r| r.key == new.key).and_then(|r| {
                    let recent = r.ended.is_some_and(|at| at.elapsed() < MERGE_WINDOW);
                    if r.t.state == TransferState::Running {
                        r.parts += 1;
                    } else if recent {
                        let resume = new.offset > 0 && matches!(r.t.state, TransferState::Failed(_));
                        r.done_before |= r.t.state == TransferState::Done;
                        if !resume {
                            r.base = new.offset;
                            r.moved = Arc::new(AtomicU64::new(0));
                        }
                        r.parts = 1;
                        r.broken = false;
                        r.ended = None;
                        r.t.state = TransferState::Running;
                    } else {
                        return None;
                    }
                    Some(TransferHandle {
                        id: r.t.id,
                        moved: Arc::clone(&r.moved),
                        changed: Arc::clone(&self.progress_changed),
                    })
                })
            };
            joined.unwrap_or_else(|| {
                let moved = Arc::new(AtomicU64::new(0));
                let id = self.next_id();
                list.push(Rec {
                    t: Transfer {
                        id,
                        direction: new.direction,
                        name: new.name,
                        done: 0,
                        total: new.total,
                        state: TransferState::Running,
                        started: Instant::now(),
                        path: new.path,
                        client: new.client,
                    },
                    key: new.key,
                    base: new.offset,
                    moved: Arc::clone(&moved),
                    parts: 1,
                    broken: false,
                    ended: None,
                    done_before: false,
                });
                trim(&mut list);
                TransferHandle { id, moved, changed: Arc::clone(&self.progress_changed) }
            })
        };
        self.notify();
        handle
    }

    /// Ends one request of a transfer; `ok` says it moved everything it set out to. When it was
    /// the last request in flight the transfer settles and is returned.
    ///
    /// A transfer made of one request is done when that request is ok. A file download (one
    /// with a key) is done once the file is covered, however many requests that took, and
    /// failed if a request broke off before that. One whose requests all succeeded without
    /// covering the file was a client reading part of it, such as a player seeking: it is
    /// dropped rather than reported as failed.
    pub(crate) fn end(&self, h: &TransferHandle, ok: bool, why: &str) -> Option<Transfer> {
        let settled = {
            let mut list = self.transfers.lock();
            let i = list.iter().position(|r| r.t.id == h.id)?;
            let r = &mut list[i];
            r.parts = r.parts.saturating_sub(1);
            r.broken |= !ok;
            if r.parts > 0 {
                None
            } else {
                let covered = r.t.total.is_some_and(|total| r.progress() >= total);
                r.ended = Some(Instant::now());
                if (r.key.is_empty() && ok) || (!r.key.is_empty() && covered) {
                    r.t.state = TransferState::Done;
                    Some(r.snapshot())
                } else if r.done_before {
                    // A repeat of a finished download broke off (a probe, a cancelled second
                    // fetch): the file did arrive, the row stays done.
                    r.base = r.t.total.unwrap_or(r.base);
                    r.moved = Arc::new(AtomicU64::new(0));
                    r.t.state = TransferState::Done;
                    Some(r.snapshot())
                } else if !r.key.is_empty() && !r.broken {
                    list.remove(i);
                    None
                } else {
                    r.t.state = TransferState::Failed(why.to_owned());
                    Some(r.snapshot())
                }
            }
        };
        self.notify();
        settled
    }

    /// Wakes the subscribers if bytes moved since the last call. The server calls it a few
    /// times a second.
    pub(crate) fn flush_progress(&self) {
        if self.progress_changed.swap(false, Ordering::Relaxed) {
            self.notify();
        }
    }

    /// A channel that wakes on every change. Bounded to one: a slow reader sees fewer wakes.
    pub fn subscribe(&self) -> flume::Receiver<()> {
        let (tx, rx) = flume::bounded(1);
        self.subscribers.lock().push(tx);
        rx
    }

    /// Wakes every subscriber; drops the ones that went away.
    pub fn notify(&self) {
        self.subscribers
            .lock()
            .retain(|tx| !matches!(tx.try_send(()), Err(flume::TrySendError::Disconnected(()))));
    }
}

/// What [`Hub::begin`] needs to start or join a transfer.
pub(crate) struct NewTransfer {
    pub(crate) key: String,
    pub(crate) name: String,
    pub(crate) direction: Direction,
    pub(crate) client: String,
    pub(crate) total: Option<u64>,
    pub(crate) offset: u64,
    pub(crate) path: Option<PathBuf>,
}

/// Drops the oldest finished transfers beyond [`KEEP_FINISHED`].
fn trim(list: &mut Vec<Rec>) {
    let mut finished = list.iter().filter(|r| r.t.state != TransferState::Running).count();
    list.retain(|r| {
        if r.t.state != TransferState::Running && finished > KEEP_FINISHED {
            finished -= 1;
            return false;
        }
        true
    });
}

// ---------- The server ----------

/// Connections served at once; more wait in the listen backlog's place (they are dropped).
const MAX_CONNECTIONS: usize = 64;

/// Idle time after which a stalled connection is given up.
const IO_TIMEOUT: Duration = Duration::from_secs(60);

/// How often transfer progress reaches the UI.
const PROGRESS_TICK: Duration = Duration::from_millis(250);

/// Event streams send a comment this often, so a dead phone is noticed.
const KEEP_ALIVE: Duration = Duration::from_secs(25);

struct Inner {
    hub: Arc<Hub>,
    key: String,
    name: String,
    /// `None`: receiving is off.
    receive_dir: Option<PathBuf>,
    done: AtomicBool,
    /// Open connections, so stop can cut them.
    conns: Mutex<HashMap<u64, TcpStream>>,
    next_conn: AtomicU64,
    active: AtomicUsize,
    /// Wakes the event streams when the shared list changes or the server stops.
    events: (Mutex<u64>, Condvar),
    /// Cached folder sizes: (when, files, bytes) per shared item id.
    stats: Mutex<HashMap<u64, (Instant, u64, u64)>>,
}

/// A running server. Dropping it without [`stop`](Self::stop) leaves the threads running.
pub struct Server {
    inner: Arc<Inner>,
    addr: SocketAddr,
}

impl Server {
    /// Binds every interface and starts serving on its own threads.
    pub fn start(hub: Arc<Hub>, opts: &PhoneOpts) -> io::Result<Self> {
        Self::start_on(hub, opts, IpAddr::V4(Ipv4Addr::UNSPECIFIED))
    }

    /// Binds `ip` (the selftest uses 127.0.0.1) and starts serving on its own threads.
    pub fn start_on(hub: Arc<Hub>, opts: &PhoneOpts, ip: IpAddr) -> io::Result<Self> {
        let listener = match opts.port {
            Some(port) => TcpListener::bind((ip, port))?,
            None => TcpListener::bind((ip, DEFAULT_PORT)).or_else(|_| TcpListener::bind((ip, 0)))?,
        };
        let addr = listener.local_addr()?;
        let inner = Arc::new(Inner {
            hub,
            key: new_key()?,
            name: opts.computer_name(),
            receive_dir: opts.allow_receive.then(|| opts.receive_dir()),
            done: AtomicBool::new(false),
            conns: Mutex::new(HashMap::new()),
            next_conn: AtomicU64::new(1),
            active: AtomicUsize::new(0),
            events: (Mutex::new(0), Condvar::new()),
            stats: Mutex::new(HashMap::new()),
        });
        let accept = Arc::clone(&inner);
        std::thread::Builder::new()
            .name("phone-accept".into())
            .spawn(move || accept_loop(&accept, &listener))?;
        let tick = Arc::clone(&inner);
        std::thread::Builder::new().name("phone-progress".into()).spawn(move || {
            let mut seen = tick.hub.shared_version.load(Ordering::Relaxed);
            while !tick.done.load(Ordering::Relaxed) {
                std::thread::sleep(PROGRESS_TICK);
                tick.hub.flush_progress();
                let now = tick.hub.shared_version.load(Ordering::Relaxed);
                if now != seen {
                    seen = now;
                    tick.wake_events();
                }
            }
        })?;
        Ok(Self { inner, addr })
    }

    /// The port it listens on.
    pub fn port(&self) -> u16 {
        self.addr.port()
    }

    /// The random key in every phone URL.
    pub fn key(&self) -> &str {
        &self.inner.key
    }

    /// The phone's URL on every LAN address, best first.
    pub fn urls(&self) -> Vec<String> {
        super::net::lan_addrs().into_iter().map(|ip| self.url_for(IpAddr::V4(ip))).collect()
    }

    /// The phone's URL on one address: `http://<ip>:<port>/<key>/`.
    pub fn url_for(&self, ip: IpAddr) -> String {
        format!("http://{}/{}/", SocketAddr::new(ip, self.port()), self.inner.key)
    }

    /// Stops listening and cuts every open connection. Returns at once.
    pub fn stop(self) {
        let inner = &self.inner;
        inner.done.store(true, Ordering::Relaxed);
        let conns: Vec<TcpStream> = inner.conns.lock().drain().map(|(_, s)| s).collect();
        for s in conns {
            let _ = s.shutdown(Shutdown::Both);
        }
        inner.wake_events();
        // Wakes the accept loop, which then sees `done`.
        let ip = match self.addr.ip() {
            IpAddr::V4(ip) if ip.is_unspecified() => IpAddr::V4(Ipv4Addr::LOCALHOST),
            ip => ip,
        };
        let _ = TcpStream::connect_timeout(&SocketAddr::new(ip, self.addr.port()), Duration::from_millis(300));
    }
}

impl Inner {
    fn wake_events(&self) {
        *self.events.0.lock() += 1;
        self.events.1.notify_all();
    }
}

/// 12 random characters of lowercase base32: 60 bits, as the original's token.
fn new_key() -> io::Result<String> {
    const ALPHABET: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";
    let mut b = [0u8; 8];
    getrandom::getrandom(&mut b).map_err(|e| io::Error::other(e.to_string()))?;
    let v = u64::from_le_bytes(b);
    Ok((0..12).map(|i| char::from(ALPHABET[((v >> (5 * i)) & 31) as usize])).collect())
}

fn accept_loop(inner: &Arc<Inner>, listener: &TcpListener) {
    for stream in listener.incoming() {
        if inner.done.load(Ordering::Relaxed) {
            break;
        }
        let Ok(stream) = stream else {
            std::thread::sleep(Duration::from_millis(50));
            continue;
        };
        if inner.active.load(Ordering::Relaxed) >= MAX_CONNECTIONS {
            continue;
        }
        inner.active.fetch_add(1, Ordering::Relaxed);
        let conn = Arc::clone(inner);
        let spawned = std::thread::Builder::new().name("phone-http".into()).spawn(move || {
            serve_connection(&conn, stream);
            conn.active.fetch_sub(1, Ordering::Relaxed);
        });
        if spawned.is_err() {
            inner.active.fetch_sub(1, Ordering::Relaxed);
        }
    }
}

fn serve_connection(inner: &Arc<Inner>, stream: TcpStream) {
    let id = inner.next_conn.fetch_add(1, Ordering::Relaxed);
    if let Ok(clone) = stream.try_clone() {
        inner.conns.lock().insert(id, clone);
    }
    let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
    let _ = stream.set_nodelay(true);
    let peer = stream.peer_addr().map_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED), |a| a.ip().to_canonical());
    if let Ok(read_half) = stream.try_clone() {
        let mut reader = BufReader::with_capacity(64 * 1024, read_half);
        let mut out = stream;
        match read_request(&mut reader, peer) {
            Ok(Some(req)) => {
                let _ = route(inner, &req, &mut reader, &mut out);
            }
            Ok(None) => {}
            Err(_) => {
                let _ = text(&mut out, 400, "Bad request.");
            }
        }
        let _ = out.flush();
        // Closing with unread bytes would reset the connection, and the phone might lose the
        // answer: say we're done, then read what is left for a moment.
        let _ = out.shutdown(Shutdown::Write);
        let _ = out.set_read_timeout(Some(Duration::from_secs(1)));
        let _ = io::copy(&mut reader.take(1 << 20), &mut io::sink());
    }
    inner.conns.lock().remove(&id);
}

// ---------- HTTP ----------

struct Request {
    method: String,
    /// The raw path, still percent-encoded.
    path: String,
    query: String,
    /// Names in lowercase.
    headers: Vec<(String, String)>,
    peer: IpAddr,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
    }

    /// A query parameter, decoded as Go's `URL.Query().Get` does (`+` is a space).
    fn param(&self, key: &str) -> Option<String> {
        self.query.split('&').find_map(|pair| {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            (decode_query(k) == key).then(|| decode_query(v))
        })
    }

    fn client(&self) -> String {
        self.peer.to_string()
    }
}

fn decode_query(s: &str) -> String {
    let s = s.replace('+', " ");
    percent_encoding::percent_decode_str(&s).decode_utf8_lossy().into_owned()
}

/// Reads one line of the request head, within what is left of `budget`.
fn read_line(r: &mut impl BufRead, budget: &mut usize) -> io::Result<Option<String>> {
    let mut buf = Vec::new();
    let n = r.by_ref().take(*budget as u64).read_until(b'\n', &mut buf)?;
    if n == 0 {
        return Ok(None);
    }
    *budget -= n;
    if buf.pop() != Some(b'\n') {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "request head too long"));
    }
    if buf.last() == Some(&b'\r') {
        buf.pop();
    }
    String::from_utf8(buf).map(Some).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "not UTF-8"))
}

fn read_request(r: &mut impl BufRead, peer: IpAddr) -> io::Result<Option<Request>> {
    let mut budget = 32 * 1024;
    let Some(line) = read_line(r, &mut budget)? else { return Ok(None) };
    let mut parts = line.split(' ');
    let (Some(method), Some(target), Some(version)) = (parts.next(), parts.next(), parts.next()) else {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "bad request line"));
    };
    if !version.starts_with("HTTP/1.") || !target.starts_with('/') {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "bad request line"));
    }
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let mut headers = Vec::new();
    loop {
        let Some(line) = read_line(r, &mut budget)? else {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "request head cut short"));
        };
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            headers.push((name.trim().to_ascii_lowercase(), value.trim().to_owned()));
        }
    }
    Ok(Some(Request {
        method: method.to_owned(),
        path: path.to_owned(),
        query: query.to_owned(),
        headers,
        peer,
    }))
}

fn reason(status: u16) -> &'static str {
    match status {
        100 => "Continue",
        200 => "OK",
        206 => "Partial Content",
        302 => "Found",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        411 => "Length Required",
        416 => "Range Not Satisfiable",
        _ => "Internal Server Error",
    }
}

/// Writes the status line and headers, with the ones every answer carries.
fn write_head(out: &mut impl Write, status: u16, headers: &[(&str, String)]) -> io::Result<()> {
    let mut head = format!(
        "HTTP/1.1 {status} {}\r\n\
         X-Content-Type-Options: nosniff\r\n\
         Referrer-Policy: no-referrer\r\n\
         X-Frame-Options: DENY\r\n\
         Cache-Control: no-store\r\n\
         Connection: close\r\n",
        reason(status)
    );
    for (name, value) in headers {
        head.push_str(name);
        head.push_str(": ");
        head.push_str(value);
        head.push_str("\r\n");
    }
    head.push_str("\r\n");
    out.write_all(head.as_bytes())
}

fn respond(out: &mut impl Write, status: u16, content_type: &str, body: &[u8], head_only: bool) -> io::Result<()> {
    write_head(
        out,
        status,
        &[("Content-Type", content_type.to_owned()), ("Content-Length", body.len().to_string())],
    )?;
    if !head_only {
        out.write_all(body)?;
    }
    Ok(())
}

fn text(out: &mut impl Write, status: u16, message: &str) -> io::Result<()> {
    respond(out, status, "text/plain; charset=utf-8", format!("{message}\n").as_bytes(), false)
}

fn send_json(out: &mut impl Write, value: &serde_json::Value) -> io::Result<()> {
    let mut body = serde_json::to_vec(value).map_err(io::Error::other)?;
    body.push(b'\n');
    respond(out, 200, "application/json", &body, false)
}

fn not_found(out: &mut impl Write) -> io::Result<()> {
    text(out, 404, "Not found. On your phone, open the link shown on the computer; it includes a code.")
}

/// Compares in time that does not depend on where the strings differ.
fn same_key(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

// The phone page, embedded.
const PHONE_HTML: &str = include_str!("web/phone.html");
const PHONE_JS: &str = include_str!("web/phone.js");
const COMMON_JS: &str = include_str!("web/common.js");
const STYLE_CSS: &str = include_str!("web/style.css");
const ICON_SVG: &str = include_str!("web/icon.svg");

fn route(inner: &Arc<Inner>, req: &Request, reader: &mut impl BufRead, out: &mut TcpStream) -> io::Result<()> {
    let raw = req.path.trim_start_matches('/');
    let (first, rest) = match raw.split_once('/') {
        Some((first, rest)) => (first, Some(rest)),
        None => (raw, None),
    };
    if !same_key(first, &inner.key) {
        return not_found(out);
    }
    let Some(rest) = rest else {
        return write_head(out, 302, &[("Location", format!("/{}/", inner.key)), ("Content-Length", "0".into())]);
    };
    let Some(segs) = rest
        .split('/')
        .map(|s| percent_encoding::percent_decode_str(s).decode_utf8().ok().map(|c| c.into_owned()))
        .collect::<Option<Vec<String>>>()
    else {
        return not_found(out);
    };
    let segs: Vec<&str> = segs.iter().map(String::as_str).collect();
    let get = req.method == "GET" || req.method == "HEAD";
    let head_only = req.method == "HEAD";
    match (req.method.as_str(), segs.as_slice()) {
        (_, [""]) if get => respond(out, 200, "text/html; charset=utf-8", PHONE_HTML.as_bytes(), head_only),
        (_, ["static", name]) if get => {
            let (body, kind) = match *name {
                "phone.js" => (PHONE_JS, "text/javascript; charset=utf-8"),
                "common.js" => (COMMON_JS, "text/javascript; charset=utf-8"),
                "style.css" => (STYLE_CSS, "text/css; charset=utf-8"),
                "icon.svg" => (ICON_SVG, "image/svg+xml"),
                _ => return not_found(out),
            };
            respond(out, 200, kind, body.as_bytes(), head_only)
        }
        ("GET", ["api", "items"]) => send_json(out, &index_json(inner)),
        ("GET", ["api", "items", id, "list"]) => match list_json(inner, id, &req.param("path").unwrap_or_default()) {
            Some(v) => send_json(out, &v),
            None => not_found(out),
        },
        ("GET", ["api", "events"]) => events(inner, out),
        (_, ["f", id, rel @ ..]) if get => download(inner, req, out, id, &rel.join("/")),
        (_, ["z", "all"]) if get => download_all(inner, req, out),
        (_, ["z", id, rel @ ..]) if get => download_folder(inner, req, out, id, &rel.join("/")),
        ("POST", ["upload"]) => upload(inner, req, reader, out),
        _ => not_found(out),
    }
}

// ---------- Paths inside shared folders ----------

/// Entries people don't mean to send: dotfiles such as .DS_Store, and Windows' thumbnail and
/// folder settings files.
pub(crate) fn hidden(name: &str) -> bool {
    name.starts_with('.') || name.eq_ignore_ascii_case("Thumbs.db") || name.eq_ignore_ascii_case("desktop.ini")
}

pub(crate) fn is_windows_device_name(stem: &str) -> bool {
    let s = stem.trim_end_matches(' ').to_ascii_uppercase();
    match s.as_str() {
        "CON" | "PRN" | "AUX" | "NUL" => true,
        _ => {
            let b = s.as_bytes();
            b.len() == 4 && (s.starts_with("COM") || s.starts_with("LPT")) && (b'1'..=b'9').contains(&b[3])
        }
    }
}

/// Validates a slash-separated path inside a shared folder, as sent by the phone. `""` is the
/// folder itself. Every element must be a plain name: not empty, `.` or `..`, no backslash,
/// colon (drive, alternate stream) or NUL, not a device name, not hidden.
pub(crate) fn clean_rel(rel: &str) -> Option<&str> {
    if rel.is_empty() {
        return Some(rel);
    }
    let ok = rel.split('/').all(|e| {
        !e.is_empty()
            && e != "."
            && e != ".."
            && !e.contains(['\\', ':', '\0'])
            && !hidden(e)
            && !is_windows_device_name(e.split('.').next().unwrap_or(e))
    });
    ok.then_some(rel)
}

/// Resolves `rel` (already [`clean_rel`]) inside `root`, following links, and returns the real
/// path only when it stays inside the root and no part of it is hidden (an 8.3 short name or a
/// link can name a hidden entry under another name).
pub(crate) fn resolve_inside(root: &Path, rel: &str) -> Option<PathBuf> {
    let root = fs::canonicalize(root).ok()?;
    let mut p = root.clone();
    if !rel.is_empty() {
        p.extend(rel.split('/'));
    }
    let real = fs::canonicalize(&p).ok()?;
    let inside = real.strip_prefix(&root).ok()?;
    if inside.components().any(|c| hidden(&c.as_os_str().to_string_lossy())) {
        return None;
    }
    Some(real)
}

/// Calls `f(rel, path, meta)` for every folder (`meta` is `None`) and regular file under `dir`,
/// skipping hidden entries, in name order; `rel` is relative to `dir`, `""` for `dir` itself. A
/// link is followed when it points to a regular file inside `root`; links to folders are
/// skipped, which also rules out cycles. Entries that cannot be read are skipped.
pub(crate) fn walk_files(
    root: &Path,
    dir: &Path,
    rel: &str,
    f: &mut dyn FnMut(&str, &Path, Option<&fs::Metadata>) -> io::Result<()>,
) -> io::Result<()> {
    f(rel, dir, None)?;
    let Ok(read) = fs::read_dir(dir) else { return Ok(()) };
    let mut entries: Vec<(String, fs::DirEntry)> =
        read.flatten().filter_map(|e| e.file_name().to_str().map(|n| (n.to_owned(), e))).collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    for (name, entry) in entries {
        if hidden(&name) {
            continue;
        }
        let Ok(kind) = entry.file_type() else { continue };
        let child = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
        if kind.is_symlink() {
            if let Some(real) = fs::canonicalize(entry.path()).ok().filter(|r| r.starts_with(root))
                && let Ok(meta) = fs::metadata(&real)
                && meta.is_file()
            {
                f(&child, &real, Some(&meta))?;
            }
        } else if kind.is_dir() {
            walk_files(root, &entry.path(), &child, f)?;
        } else if kind.is_file()
            && let Ok(meta) = entry.metadata()
        {
            f(&child, &entry.path(), Some(&meta))?;
        }
    }
    Ok(())
}

/// Files and bytes a shared folder would send, cached for a few seconds however many phones ask.
fn folder_stats(inner: &Inner, item: &SharedItem) -> (u64, u64) {
    if let Some(&(at, files, size)) = inner.stats.lock().get(&item.id)
        && at.elapsed() < Duration::from_secs(5)
    {
        return (files, size);
    }
    let (mut files, mut size) = (0, 0);
    if let Ok(root) = fs::canonicalize(&item.path) {
        let _ = walk_files(&root, &root, "", &mut |_, _, meta| {
            if let Some(meta) = meta {
                files += 1;
                size += meta.len();
            }
            Ok(())
        });
    }
    inner.stats.lock().insert(item.id, (Instant::now(), files, size));
    (files, size)
}

// ---------- Listing ----------

fn index_json(inner: &Inner) -> serde_json::Value {
    let mut items = Vec::new();
    // Newest first, as the original lists them.
    for item in inner.hub.shared().into_iter().rev() {
        let Ok(meta) = fs::metadata(&item.path) else { continue };
        if meta.is_dir() != item.is_dir {
            continue;
        }
        let (files, size) = if item.is_dir { folder_stats(inner, &item) } else { (1, meta.len()) };
        items.push(json!({
            "id": item.id.to_string(),
            "name": item.name,
            "dir": item.is_dir,
            "size": size,
            "files": files,
            "modified": rfc3339(meta.modified().ok()),
        }));
    }
    json!({ "name": inner.name, "receive": inner.receive_dir.is_some(), "items": items })
}

fn list_json(inner: &Inner, id: &str, rel: &str) -> Option<serde_json::Value> {
    let item = inner.hub.get(id.parse().ok()?)?;
    if !item.is_dir {
        return None;
    }
    let rel = clean_rel(rel)?;
    let root = fs::canonicalize(&item.path).ok()?;
    let dir = resolve_inside(&root, rel)?;
    let mut entries = Vec::new();
    for entry in fs::read_dir(&dir).ok()?.flatten() {
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else { continue };
        if hidden(&name) {
            continue;
        }
        let Ok(kind) = entry.file_type() else { continue };
        if kind.is_dir() && !kind.is_symlink() {
            let modified = entry.metadata().ok().and_then(|m| m.modified().ok());
            entries.push(json!({ "name": name, "dir": true, "size": 0, "modified": rfc3339(modified) }));
            continue;
        }
        let meta = if kind.is_symlink() {
            fs::canonicalize(entry.path())
                .ok()
                .filter(|r| r.starts_with(&root))
                .and_then(|r| fs::metadata(r).ok())
        } else {
            entry.metadata().ok()
        };
        if let Some(meta) = meta.filter(fs::Metadata::is_file) {
            entries.push(json!({
                "name": name,
                "dir": false,
                "size": meta.len(),
                "modified": rfc3339(meta.modified().ok()),
            }));
        }
    }
    let name = if rel.is_empty() { item.name.clone() } else { rel.rsplit('/').next().unwrap_or(rel).to_owned() };
    Some(json!({ "item": item.id.to_string(), "name": name, "path": rel, "entries": entries }))
}

/// The phone's event stream: `changed` whenever the shared list changes, so the page refetches.
fn events(inner: &Inner, out: &mut TcpStream) -> io::Result<()> {
    write_head(out, 200, &[("Content-Type", "text/event-stream".into())])?;
    // Browsers reconnect by themselves; two seconds keeps a restarted Arke from looking dead.
    out.write_all(b"retry: 2000\n\n")?;
    let (lock, cv) = &inner.events;
    let mut seen = *lock.lock();
    loop {
        let now = {
            let mut version = lock.lock();
            if *version == seen && !inner.done.load(Ordering::Relaxed) {
                cv.wait_for(&mut version, KEEP_ALIVE);
            }
            *version
        };
        if inner.done.load(Ordering::Relaxed) {
            return Ok(());
        }
        if now == seen {
            out.write_all(b": keep-alive\n\n")?;
        } else {
            seen = now;
            out.write_all(b"event: changed\ndata: {}\n\n")?;
        }
    }
}

// ---------- Downloads ----------

/// Content types for what people usually send to a phone. The APK type matters most: with it,
/// Android offers to install the download.
pub(crate) fn content_type(name: &str) -> &'static str {
    let ext = Path::new(name).extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "apk" => "application/vnd.android.package-archive",
        "epub" => "application/epub+zip",
        "zip" => "application/zip",
        "pdf" => "application/pdf",
        "txt" => "text/plain; charset=utf-8",
        "csv" => "text/csv; charset=utf-8",
        "srt" => "application/x-subrip",
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "heic" => "image/heic",
        "heif" => "image/heif",
        "avif" => "image/avif",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "mkv" => "video/x-matroska",
        "webm" => "video/webm",
        "avi" => "video/x-msvideo",
        "3gp" => "video/3gpp",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "aac" => "audio/aac",
        "flac" => "audio/flac",
        "wav" => "audio/wav",
        "ogg" | "opus" => "audio/ogg",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "ppt" => "application/vnd.ms-powerpoint",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        _ => "application/octet-stream",
    }
}

/// A Content-Disposition value that survives any file name: an ASCII approximation in
/// `filename` for old clients, and the exact name as an RFC 5987 value in `filename*`.
pub(crate) fn content_disposition(kind: &str, name: &str) -> String {
    let fallback: String =
        name.chars().map(|c| if (' '..='~').contains(&c) && c != '"' && c != '\\' { c } else { '_' }).collect();
    let mut exact = String::new();
    for b in name.bytes() {
        if b.is_ascii_alphanumeric() || b"!#$&+-.^_`|~".contains(&b) {
            exact.push(char::from(b));
        } else {
            exact.push_str(&format!("%{b:02X}"));
        }
    }
    format!("{kind}; filename=\"{fallback}\"; filename*=UTF-8''{exact}")
}

/// A `Range: bytes=...` header for a file of `size` bytes: `Ok(None)` for the whole file (no
/// header, or several ranges, which are answered with the whole file), `Ok(Some((first,
/// last)))` for one range, `Err(())` when it cannot be satisfied.
pub(crate) fn parse_range(header: Option<&str>, size: u64) -> Result<Option<(u64, u64)>, ()> {
    let Some(spec) = header else { return Ok(None) };
    let spec = spec.trim().strip_prefix("bytes=").ok_or(())?;
    if spec.contains(',') {
        return Ok(None);
    }
    let (a, b) = spec.trim().split_once('-').ok_or(())?;
    let (a, b) = (a.trim(), b.trim());
    if a.is_empty() {
        let n: u64 = b.parse().map_err(|_| ())?;
        if n == 0 || size == 0 {
            return Err(());
        }
        return Ok(Some((size.saturating_sub(n), size - 1)));
    }
    let first: u64 = a.parse().map_err(|_| ())?;
    if first >= size {
        return Err(());
    }
    let last = if b.is_empty() { size - 1 } else { b.parse::<u64>().map_err(|_| ())?.min(size - 1) };
    if last < first {
        return Err(());
    }
    Ok(Some((first, last)))
}

/// Serves one file: a shared file, or a file inside a shared folder. For a shared file the
/// path is only there so the URL ends in the file name, which download managers use.
fn download(inner: &Inner, req: &Request, out: &mut TcpStream, id: &str, rel: &str) -> io::Result<()> {
    let Some(item) = id.parse().ok().and_then(|id| inner.hub.get(id)) else { return not_found(out) };
    let (path, name) = if item.is_dir {
        let Some(rel) = clean_rel(rel).filter(|r| !r.is_empty()) else { return not_found(out) };
        let Some(path) = resolve_inside(&item.path, rel) else { return not_found(out) };
        (path, rel.rsplit('/').next().unwrap_or(rel).to_owned())
    } else {
        (item.path.clone(), item.name.clone())
    };
    let Ok(mut file) = File::open(&path) else { return not_found(out) };
    let Ok(meta) = file.metadata() else { return not_found(out) };
    if !meta.is_file() {
        return not_found(out);
    }
    let size = meta.len();
    // What phones actually ask for (Chrome, then its download manager; HEAD and range probes)
    // goes to the log, as the transfers merge these requests into one row.
    log::info!(
        "phone: {} {name} ({size} B) range {:?} from {} ({})",
        req.method,
        req.header("range"),
        req.client(),
        req.header("user-agent").unwrap_or("-"),
    );
    let range = match parse_range(req.header("range"), size) {
        Ok(range) => range,
        Err(()) => {
            return write_head(
                out,
                416,
                &[("Content-Range", format!("bytes */{size}")), ("Content-Length", "0".into())],
            );
        }
    };
    let (first, last) = range.unwrap_or((0, size.saturating_sub(1)));
    let length = if size == 0 { 0 } else { last - first + 1 };
    let mut headers = vec![
        ("Content-Type", content_type(&name).to_owned()),
        ("Content-Disposition", content_disposition("attachment", &name)),
        // Should a browser ever render a shared file instead of saving it, it must not run
        // with this origin's access to the phone's API.
        ("Content-Security-Policy", "sandbox".to_owned()),
        ("Accept-Ranges", "bytes".to_owned()),
        ("Content-Length", length.to_string()),
    ];
    if let Some(modified) = meta.modified().ok().and_then(http_date) {
        headers.push(("Last-Modified", modified));
    }
    let status = if range.is_some() {
        headers.push(("Content-Range", format!("bytes {first}-{last}/{size}")));
        206
    } else {
        200
    };
    write_head(out, status, &headers)?;
    if req.method == "HEAD" {
        return Ok(());
    }
    let t = inner.hub.begin(NewTransfer {
        key: format!("{}\0{}\0{rel}", req.client(), item.id),
        name,
        direction: Direction::ToPhone,
        client: req.client(),
        total: Some(size),
        offset: first,
        path: Some(path),
    });
    let result = copy_range(&mut file, out, first, length, &t);
    let ok = matches!(result, Ok(n) if n == length);
    inner.hub.end(&t, ok, "Stopped before the end");
    result.map(|_| ())
}

/// Copies `length` bytes from `offset`, counting them; returns how many went out.
fn copy_range(file: &mut File, out: &mut impl Write, offset: u64, length: u64, t: &TransferHandle) -> io::Result<u64> {
    file.seek(SeekFrom::Start(offset))?;
    let mut buf = vec![0u8; 256 * 1024];
    let mut left = length;
    while left > 0 {
        let want = buf.len().min(usize::try_from(left).unwrap_or(usize::MAX));
        let n = file.read(&mut buf[..want])?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n])?;
        t.add(n as u64);
        left -= n as u64;
    }
    Ok(length - left)
}

/// Streams a shared folder, or a folder inside one, as a ZIP named after it.
fn download_folder(inner: &Inner, req: &Request, out: &mut TcpStream, id: &str, rel: &str) -> io::Result<()> {
    let Some(item) = id.parse().ok().and_then(|id| inner.hub.get(id)) else { return not_found(out) };
    let Some(rel) = clean_rel(rel).filter(|_| item.is_dir) else { return not_found(out) };
    let mut z = ZipPlan::default();
    let Some(name) = z.add_item(&item, rel) else { return not_found(out) };
    send_zip(inner, req, out, &format!("{name}.zip"), &z)
}

/// Streams every shared item as one ZIP.
fn download_all(inner: &Inner, req: &Request, out: &mut TcpStream) -> io::Result<()> {
    let mut z = ZipPlan::default();
    for item in inner.hub.shared().iter().rev() {
        // An item deleted from disk since it was shared is left out.
        let _ = z.add_item(item, "");
    }
    if z.entries.is_empty() {
        return text(out, 404, "Nothing is shared right now.");
    }
    send_zip(inner, req, out, "Shared files.zip", &z)
}

fn send_zip(inner: &Inner, req: &Request, out: &mut TcpStream, filename: &str, z: &ZipPlan) -> io::Result<()> {
    write_head(
        out,
        200,
        &[
            ("Content-Type", "application/zip".into()),
            ("Content-Disposition", content_disposition("attachment", filename)),
            ("Transfer-Encoding", "chunked".into()),
        ],
    )?;
    if req.method == "HEAD" {
        return Ok(());
    }
    let t = inner.hub.begin(NewTransfer {
        key: String::new(),
        name: filename.to_owned(),
        direction: Direction::ToPhone,
        client: req.client(),
        total: Some(z.size()),
        offset: 0,
        path: None,
    });
    let mut chunked = Chunked { out: &mut *out, buf: Vec::with_capacity(CHUNK) };
    let mut result = z.write(&mut Counting { w: &mut chunked, t: &t });
    if result.is_ok() {
        result = chunked.finish();
    }
    inner.hub.end(&t, result.is_ok(), "Stopped before the end");
    if result.is_err() {
        // The status line is long gone; the only way left to report the failure is to cut the
        // response short, without the last chunk, so the phone does not keep a broken archive.
        let _ = out.shutdown(Shutdown::Both);
    }
    result
}

const CHUNK: usize = 64 * 1024;

/// HTTP chunked encoding over a stream, in chunks of about [`CHUNK`] bytes.
struct Chunked<'a, W: Write> {
    out: &'a mut W,
    buf: Vec<u8>,
}

impl<W: Write> Chunked<'_, W> {
    fn emit(&mut self) -> io::Result<()> {
        if self.buf.is_empty() {
            return Ok(());
        }
        self.out.write_all(format!("{:x}\r\n", self.buf.len()).as_bytes())?;
        self.out.write_all(&self.buf)?;
        self.out.write_all(b"\r\n")?;
        self.buf.clear();
        Ok(())
    }

    fn finish(&mut self) -> io::Result<()> {
        self.emit()?;
        self.out.write_all(b"0\r\n\r\n")?;
        self.out.flush()
    }
}

impl<W: Write> Write for Chunked<'_, W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.buf.extend_from_slice(data);
        if self.buf.len() >= CHUNK {
            self.emit()?;
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.emit()?;
        self.out.flush()
    }
}

/// Counts the bytes written into a transfer.
struct Counting<'a, W: Write> {
    w: &'a mut W,
    t: &'a TransferHandle,
}

impl<W: Write> Write for Counting<'_, W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let n = self.w.write(data)?;
        self.t.add(n as u64);
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.w.flush()
    }
}

// ---------- ZIP ----------

/// One entry of an archive being planned: a folder (`file` is `None`, the name ends in `/`)
/// or a file.
struct ZipEntry {
    name: String,
    modified: Option<SystemTime>,
    size: u64,
    file: Option<PathBuf>,
}

/// The entries of an archive of shared items, collected first, then streamed. Nothing is
/// written to disk.
#[derive(Default)]
pub(crate) struct ZipPlan {
    entries: Vec<ZipEntry>,
    /// Top-level names, kept unique.
    used: Vec<String>,
}

impl ZipPlan {
    /// Adds a shared item; for a folder, `rel` picks the subfolder (`""` for all of it).
    /// Returns its top-level name in the archive, made unique among the items so far.
    pub(crate) fn add_item(&mut self, item: &SharedItem, rel: &str) -> Option<String> {
        if !item.is_dir {
            let meta = fs::metadata(&item.path).ok().filter(fs::Metadata::is_file)?;
            let name = self.unique(&item.name);
            self.entries.push(ZipEntry {
                name: name.clone(),
                modified: meta.modified().ok(),
                size: meta.len(),
                file: Some(item.path.clone()),
            });
            return Some(name);
        }
        let root = fs::canonicalize(&item.path).ok()?;
        let dir = resolve_inside(&root, rel)?;
        if !fs::metadata(&dir).ok()?.is_dir() {
            return None;
        }
        let top = self.unique(if rel.is_empty() { &item.name } else { rel.rsplit('/').next().unwrap_or(rel) });
        let entries = &mut self.entries;
        let _ = walk_files(&root, &dir, "", &mut |sub, path, meta| {
            let name = if sub.is_empty() { top.clone() } else { format!("{top}/{sub}") };
            match meta {
                None => entries.push(ZipEntry {
                    name: name + "/",
                    modified: fs::metadata(path).ok().and_then(|m| m.modified().ok()),
                    size: 0,
                    file: None,
                }),
                Some(meta) => entries.push(ZipEntry {
                    name,
                    modified: meta.modified().ok(),
                    size: meta.len(),
                    file: Some(path.to_path_buf()),
                }),
            }
            Ok(())
        });
        Some(top)
    }

    fn unique(&mut self, name: &str) -> String {
        let mut candidate = name.to_owned();
        let mut i = 2;
        while self.used.contains(&candidate) {
            candidate = numbered(name, i);
            i += 1;
        }
        self.used.push(candidate.clone());
        candidate
    }

    /// The bytes of the files, which the archive's size is close to.
    pub(crate) fn size(&self) -> u64 {
        self.entries.iter().map(|e| e.size).sum()
    }

    /// Streams the archive. Files are stored, not deflated: most of what goes to a phone
    /// (photos, video, music, APKs) is compressed already, and storing keeps the download at
    /// full network speed.
    pub(crate) fn write(&self, w: &mut impl Write) -> io::Result<()> {
        let offset = crate::platform::sys::clock().utc_offset;
        let mut z = ZipWriter { w, offset: 0, central: Vec::new(), count: 0, utc_offset: offset };
        for e in &self.entries {
            match &e.file {
                None => z.add(&e.name, e.modified, None)?,
                Some(path) => {
                    let mut f = File::open(path)?;
                    z.add(&e.name, e.modified, Some(&mut f))?;
                }
            }
        }
        z.finish()
    }
}

/// A minimal streaming ZIP writer: stored entries with data descriptors, UTF-8 names, ZIP64
/// when sizes or offsets need it. It never seeks, so it can write to a socket.
struct ZipWriter<'a, W: Write> {
    w: &'a mut W,
    offset: u64,
    central: Vec<u8>,
    count: u64,
    /// Seconds east of UTC, for the entries' MS-DOS times (local time by convention).
    utc_offset: i64,
}

const U32_MAX: u64 = 0xFFFF_FFFF;

impl<W: Write> ZipWriter<'_, W> {
    fn put(&mut self, b: &[u8]) -> io::Result<()> {
        self.w.write_all(b)?;
        self.offset += b.len() as u64;
        Ok(())
    }

    fn add(&mut self, name: &str, modified: Option<SystemTime>, data: Option<&mut File>) -> io::Result<()> {
        let unix = modified
            .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0));
        let (dos_time, dos_date) = dos_datetime(unix + self.utc_offset);
        // Extended timestamp (0x5455): the exact modification time, in UTC.
        let mut ext = Vec::with_capacity(9);
        ext.extend_from_slice(&0x5455u16.to_le_bytes());
        ext.extend_from_slice(&5u16.to_le_bytes());
        ext.push(1);
        ext.extend_from_slice(&u32::try_from(unix.max(0)).unwrap_or(u32::MAX).to_le_bytes());
        let is_file = data.is_some();
        // Bit 11: the name is UTF-8. Bit 3: sizes and CRC follow the data.
        let flags: u16 = if is_file { 0x0808 } else { 0x0800 };
        let header_at = self.offset;
        let mut h = Vec::with_capacity(30 + name.len() + ext.len());
        h.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        h.extend_from_slice(&20u16.to_le_bytes());
        h.extend_from_slice(&flags.to_le_bytes());
        h.extend_from_slice(&0u16.to_le_bytes()); // stored
        h.extend_from_slice(&dos_time.to_le_bytes());
        h.extend_from_slice(&dos_date.to_le_bytes());
        h.extend_from_slice(&[0; 12]); // CRC and sizes: in the data descriptor
        h.extend_from_slice(&u16::try_from(name.len()).unwrap_or(u16::MAX).to_le_bytes());
        h.extend_from_slice(&u16::try_from(ext.len()).unwrap_or(0).to_le_bytes());
        h.extend_from_slice(name.as_bytes());
        h.extend_from_slice(&ext);
        self.put(&h)?;

        let (mut crc, mut size) = (crc32fast::Hasher::new(), 0u64);
        if let Some(src) = data {
            let mut buf = vec![0u8; 256 * 1024];
            loop {
                let n = src.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                crc.update(&buf[..n]);
                self.put(&buf[..n])?;
                size += n as u64;
            }
        }
        let crc = crc.finalize();
        let zip64_size = size >= U32_MAX;
        if is_file {
            let mut d = Vec::with_capacity(24);
            d.extend_from_slice(&0x0807_4b50u32.to_le_bytes());
            d.extend_from_slice(&crc.to_le_bytes());
            if zip64_size {
                d.extend_from_slice(&size.to_le_bytes());
                d.extend_from_slice(&size.to_le_bytes());
            } else {
                d.extend_from_slice(&(size as u32).to_le_bytes());
                d.extend_from_slice(&(size as u32).to_le_bytes());
            }
            self.put(&d)?;
        }

        // The central directory entry, with a ZIP64 field for what does not fit 32 bits.
        let zip64_offset = header_at >= U32_MAX;
        let mut z64 = Vec::new();
        if zip64_size {
            z64.extend_from_slice(&size.to_le_bytes());
            z64.extend_from_slice(&size.to_le_bytes());
        }
        if zip64_offset {
            z64.extend_from_slice(&header_at.to_le_bytes());
        }
        let mut extra = ext;
        if !z64.is_empty() {
            extra.extend_from_slice(&0x0001u16.to_le_bytes());
            extra.extend_from_slice(&u16::try_from(z64.len()).unwrap_or(0).to_le_bytes());
            extra.extend_from_slice(&z64);
        }
        let version: u16 = if z64.is_empty() { 20 } else { 45 };
        let c = &mut self.central;
        c.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        c.extend_from_slice(&version.to_le_bytes()); // made by: MS-DOS
        c.extend_from_slice(&version.to_le_bytes());
        c.extend_from_slice(&flags.to_le_bytes());
        c.extend_from_slice(&0u16.to_le_bytes());
        c.extend_from_slice(&dos_time.to_le_bytes());
        c.extend_from_slice(&dos_date.to_le_bytes());
        c.extend_from_slice(&crc.to_le_bytes());
        let small = if zip64_size { u32::MAX } else { size as u32 };
        c.extend_from_slice(&small.to_le_bytes());
        c.extend_from_slice(&small.to_le_bytes());
        c.extend_from_slice(&u16::try_from(name.len()).unwrap_or(u16::MAX).to_le_bytes());
        c.extend_from_slice(&u16::try_from(extra.len()).unwrap_or(0).to_le_bytes());
        c.extend_from_slice(&[0; 4]); // comment length, disk number
        c.extend_from_slice(&0u16.to_le_bytes()); // internal attributes
        let attrs: u32 = if is_file { 0 } else { 0x10 }; // MS-DOS directory bit
        c.extend_from_slice(&attrs.to_le_bytes());
        let at = if zip64_offset { u32::MAX } else { header_at as u32 };
        c.extend_from_slice(&at.to_le_bytes());
        c.extend_from_slice(name.as_bytes());
        c.extend_from_slice(&extra);
        self.count += 1;
        Ok(())
    }

    fn finish(mut self) -> io::Result<()> {
        let cd_at = self.offset;
        let central = std::mem::take(&mut self.central);
        self.put(&central)?;
        let cd_size = central.len() as u64;
        let count = self.count;
        let mut e = Vec::new();
        if count >= 0xFFFF || cd_size >= U32_MAX || cd_at >= U32_MAX {
            let record_at = self.offset;
            e.extend_from_slice(&0x0606_4b50u32.to_le_bytes());
            e.extend_from_slice(&44u64.to_le_bytes());
            e.extend_from_slice(&45u16.to_le_bytes());
            e.extend_from_slice(&45u16.to_le_bytes());
            e.extend_from_slice(&[0; 8]); // disk numbers
            e.extend_from_slice(&count.to_le_bytes());
            e.extend_from_slice(&count.to_le_bytes());
            e.extend_from_slice(&cd_size.to_le_bytes());
            e.extend_from_slice(&cd_at.to_le_bytes());
            e.extend_from_slice(&0x0706_4b50u32.to_le_bytes());
            e.extend_from_slice(&0u32.to_le_bytes());
            e.extend_from_slice(&record_at.to_le_bytes());
            e.extend_from_slice(&1u32.to_le_bytes());
        }
        let n16 = u16::try_from(count).unwrap_or(u16::MAX);
        e.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        e.extend_from_slice(&[0; 4]); // disk numbers
        e.extend_from_slice(&n16.to_le_bytes());
        e.extend_from_slice(&n16.to_le_bytes());
        e.extend_from_slice(&(cd_size.min(U32_MAX) as u32).to_le_bytes());
        e.extend_from_slice(&(cd_at.min(U32_MAX) as u32).to_le_bytes());
        e.extend_from_slice(&0u16.to_le_bytes());
        self.put(&e)?;
        self.w.flush()
    }
}

/// MS-DOS time and date of seconds since 1970 (already shifted to local time); clamped to
/// 1980, the format's first year.
fn dos_datetime(secs: i64) -> (u16, u16) {
    let secs = secs.max(315_532_800); // 1980-01-01
    let (y, m, d) = arke_core::time::civil_from_days(secs.div_euclid(86_400));
    let s = secs.rem_euclid(86_400);
    let time = ((s / 3600) << 11) | (((s % 3600) / 60) << 5) | ((s % 60) / 2);
    let date = (((y - 1980).min(127)) << 9) | (m << 5) | d;
    (time as u16, date as u16)
}

/// `2026-12-16T11:00:00Z`, or `null` without a time.
fn rfc3339(t: Option<SystemTime>) -> serde_json::Value {
    let Some(secs) = t.and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs()) else {
        return serde_json::Value::Null;
    };
    let secs = i64::try_from(secs).unwrap_or(0);
    let (y, m, d) = arke_core::time::civil_from_days(secs.div_euclid(86_400));
    let s = secs.rem_euclid(86_400);
    json!(format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", s / 3600, (s % 3600) / 60, s % 60))
}

/// `Wed, 16 Dec 2026 11:00:00 GMT`.
fn http_date(t: SystemTime) -> Option<String> {
    const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let secs = i64::try_from(t.duration_since(UNIX_EPOCH).ok()?.as_secs()).ok()?;
    let days = secs.div_euclid(86_400);
    let (y, m, d) = arke_core::time::civil_from_days(days);
    let s = secs.rem_euclid(86_400);
    Some(format!(
        "{}, {d:02} {} {y:04} {:02}:{:02}:{:02} GMT",
        DAYS[days.rem_euclid(7) as usize],
        MONTHS[(m - 1) as usize],
        s / 3600,
        (s % 3600) / 60,
        s % 60
    ))
}

// ---------- Uploads ----------

/// Leaves room under the usual 255-byte limit for a " (99)" suffix and the ".part" of a file
/// still being received.
const MAX_NAME_BYTES: usize = 200;

const PART_SUFFIX: &str = ".part";

/// Turns a name chosen by the sending device into one safe to create: a single path element,
/// no characters Windows rejects, not hidden, not a device name, not too long.
pub(crate) fn sanitize_filename(name: &str) -> String {
    let name = name.replace('\\', "/");
    // path.Base: the last non-empty element; "/" alone gives "/", turned into "_" below.
    let trimmed = name.trim_end_matches('/');
    let base = if trimmed.is_empty() && !name.is_empty() {
        "/"
    } else {
        trimmed.rsplit('/').next().unwrap_or("")
    };
    let mut cleaned = String::with_capacity(base.len());
    for c in base.chars() {
        match c {
            // Control characters and invalid UTF-8 (already U+FFFD) are dropped.
            c if c.is_ascii_control() || c == '\u{fffd}' => {}
            '<' | '>' | ':' | '"' | '/' | '|' | '?' | '*' => cleaned.push('_'),
            c => cleaned.push(c),
        }
    }
    // A leading dot would hide the file; Windows rejects trailing dots and spaces.
    let name = cleaned.trim_matches([' ', '.']);
    let name = if name.is_empty() { "file" } else { name };
    let (stem, mut ext) = split_ext(name);
    let mut stem = stem.to_owned();
    if is_windows_device_name(&stem) {
        stem.insert(0, '_');
    }
    if ext.len() > 20 {
        stem.push_str(ext);
        ext = "";
    }
    let room = MAX_NAME_BYTES - ext.len();
    if stem.len() > room {
        let mut cut = room;
        while !stem.is_char_boundary(cut) {
            cut -= 1;
        }
        stem.truncate(cut);
    }
    stem + ext
}

/// Splits `name` before its extension as Go's `filepath.Ext` does: from the last dot.
fn split_ext(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(i) => name.split_at(i),
        None => (name, ""),
    }
}

/// `name` with " (i)" before its extension, or `name` itself for 0.
pub(crate) fn numbered(name: &str, i: u32) -> String {
    if i == 0 {
        return name.to_owned();
    }
    let (stem, ext) = split_ext(name);
    format!("{stem} ({i}){ext}")
}

/// A file being received: written as `<final>.part`, renamed once complete, so a half-received
/// file never has the real name.
pub(crate) struct Incoming {
    dir: PathBuf,
    name: String,
    index: u32,
    pub(crate) final_path: PathBuf,
    pub(crate) part: PathBuf,
}

fn part_of(p: &Path) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(PART_SUFFIX);
    PathBuf::from(s)
}

/// Creates the partial file for `name`, choosing the first of "name", "name (1)", ... for which
/// neither the file nor its partial file exists. The exclusive create keeps two uploads of the
/// same name apart. The file is returned open for writing; close it before [`Incoming::commit`].
pub(crate) fn reserve_file(dir: &Path, name: &str) -> io::Result<(Incoming, File)> {
    for i in 0..10_000 {
        let final_path = dir.join(numbered(name, i));
        if exists(&final_path)? {
            continue;
        }
        let part = part_of(&final_path);
        match File::options().write(true).create_new(true).open(&part) {
            Ok(file) => {
                let incoming = Incoming { dir: dir.to_owned(), name: name.to_owned(), index: i, final_path, part };
                return Ok((incoming, file));
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other(format!("too many files named {name}")))
}

impl Incoming {
    /// Gives the finished (closed) file its final name and returns it. If something took that
    /// name meanwhile, the next free number is used rather than overwriting it.
    pub(crate) fn commit(&self) -> io::Result<PathBuf> {
        for i in self.index..self.index + 10_000 {
            let candidate = self.dir.join(numbered(&self.name, i));
            if exists(&candidate)? {
                continue;
            }
            // Another upload may be writing this name's partial file.
            if i != self.index && exists(&part_of(&candidate))? {
                continue;
            }
            // Not fs::rename: it replaces a file that appeared in between.
            rename_no_replace(&self.part, &candidate)?;
            return Ok(candidate);
        }
        Err(io::Error::other(format!("too many files named {}", self.name)))
    }
}

/// Renames without replacing an existing target (fails instead).
fn rename_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    // A hard link fails when the target exists, which is the guarantee wanted; then the
    // partial name goes. Where links are not supported (FAT drives), fall back to a checked
    // rename.
    match fs::hard_link(from, to) {
        Ok(()) => fs::remove_file(from),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Err(e),
        Err(_) => {
            if exists(to)? {
                return Err(io::Error::from(io::ErrorKind::AlreadyExists));
            }
            fs::rename(from, to)
        }
    }
}

fn exists(p: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(p) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// Saves a file sent from the phone into the receive folder. The body is the raw file; the name
/// comes from the query string, with the file's modification time in milliseconds, which is
/// kept.
fn upload(inner: &Inner, req: &Request, reader: &mut impl BufRead, out: &mut TcpStream) -> io::Result<()> {
    let Some(dir) = &inner.receive_dir else {
        return text(out, 403, "This computer is not accepting files.");
    };
    if req.header("transfer-encoding").is_some() {
        return text(out, 411, "Send the file with its length.");
    }
    let Some(length) = req.header("content-length").and_then(|v| v.parse::<u64>().ok()) else {
        return text(out, 411, "Send the file with its length.");
    };
    let name = sanitize_filename(&req.param("name").unwrap_or_default());
    let _ = fs::create_dir_all(dir);
    let Ok((incoming, mut file)) = reserve_file(dir, &name) else {
        return text(out, 500, "The computer could not save the file.");
    };
    if req.header("expect").is_some_and(|v| v.eq_ignore_ascii_case("100-continue")) {
        out.write_all(b"HTTP/1.1 100 Continue\r\n\r\n")?;
    }
    let t = inner.hub.begin(NewTransfer {
        key: String::new(),
        name: name.clone(),
        direction: Direction::ToComputer,
        client: req.client(),
        total: Some(length),
        offset: 0,
        path: Some(incoming.final_path.clone()),
    });
    let mut body = reader.take(length);
    let mut buf = vec![0u8; 256 * 1024];
    let mut received = 0u64;
    let mut write_error = false;
    let mut read_error = false;
    loop {
        let n = match body.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => {
                read_error = true;
                break;
            }
        };
        if file.write_all(&buf[..n]).is_err() {
            write_error = true;
            break;
        }
        received += n as u64;
        t.add(n as u64);
    }
    let complete = !read_error && !write_error && received == length;
    let mtime = req
        .param("modified")
        .and_then(|v| v.parse::<i64>().ok())
        .and_then(|ms| u64::try_from(ms).ok())
        .map(|ms| UNIX_EPOCH + Duration::from_millis(ms))
        .filter(|t| {
            *t >= UNIX_EPOCH + Duration::from_secs(315_532_800)
                && *t < SystemTime::now() + Duration::from_secs(24 * 3600)
        });
    let finished = if complete {
        if let Some(mtime) = mtime {
            let _ = file.set_modified(mtime);
        }
        let flushed = file.sync_all();
        // Closed before the rename.
        drop(file);
        flushed.and_then(|()| incoming.commit())
    } else {
        drop(file);
        Err(io::Error::from(io::ErrorKind::UnexpectedEof))
    };
    let part = incoming.part;
    match finished {
        Ok(saved) => {
            let saved_name = saved.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or(name);
            inner.hub.update_transfer(t.id, |tr| {
                tr.name.clone_from(&saved_name);
                tr.path = Some(saved.clone());
            });
            inner.hub.end(&t, true, "");
            send_json(out, &json!({ "name": saved_name, "size": received }))
        }
        Err(_) => {
            let _ = fs::remove_file(&part);
            if complete || write_error {
                inner.hub.end(&t, false, "Could not save the file");
                text(out, 500, "The computer could not save the file.")
            } else {
                inner.hub.end(&t, false, "The file did not arrive completely");
                text(out, 400, "The file did not arrive completely. Try again.")
            }
        }
    }
}

#[cfg(test)]
mod tests;
