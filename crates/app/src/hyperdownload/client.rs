//! The JSON-RPC client and the start of `hyperdownload.exe`.

use std::io::{Read as _, Write as _};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde_json::{Value, json};

use crate::platform::hyperdownload as system;

/// Names another `hyperdownload.exe` than the installed one.
const EXE_VAR: &str = "ARKE_HYPERDOWNLOAD_EXE";
const FOLDER: &str = "HyperDownload";
const EXE: &str = "hyperdownload.exe";
/// How long one call may take.
const CALL_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a program just started has to answer.
const START_TIMEOUT: Duration = Duration::from_secs(15);
/// The longest answer read.
const MAX_ANSWER: u64 = 32 * 1024 * 1024;

/// The program and download folder chosen in Settings; empty means the default.
static CHOSEN: Mutex<(String, String)> = Mutex::new((String::new(), String::new()));

/// Takes over what Settings names, for every [`Config::detect`] from now on.
pub fn choose(exe: &str, downloads: &str) {
    *CHOSEN.lock() = (exe.trim().to_owned(), downloads.trim().to_owned());
}

/// Where HyperDownload is and where it keeps things.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// The program.
    pub exe: PathBuf,
    /// Its data folder, where it writes `rpc.json`.
    pub data: PathBuf,
    /// Where it saves what is added without a folder.
    pub downloads: PathBuf,
}

impl Config {
    /// `%LOCALAPPDATA%\HyperDownload\hyperdownload.exe` (or the one `ARKE_HYPERDOWNLOAD_EXE`
    /// names), its data beside it, and the user's Downloads folder. Looks at no file.
    pub fn detect() -> Result<Self, Error> {
        let local = std::env::var_os("LOCALAPPDATA").ok_or(Error::NoFolder)?;
        let data = PathBuf::from(local).join(FOLDER);
        let exe = std::env::var_os(EXE_VAR)
            .filter(|v| !v.is_empty())
            .map_or_else(|| data.join(EXE), PathBuf::from);
        let downloads = system::downloads_dir()
            .or_else(|| std::env::var_os("USERPROFILE").map(|p| PathBuf::from(p).join("Downloads")))
            .ok_or(Error::NoFolder)?;
        let (chosen_exe, chosen_downloads) = CHOSEN.lock().clone();
        let exe = Some(chosen_exe)
            .filter(|v| !v.is_empty())
            .map_or(exe, PathBuf::from);
        let downloads = Some(chosen_downloads)
            .filter(|v| !v.is_empty())
            .map_or(downloads, PathBuf::from);
        Ok(Self {
            exe,
            data,
            downloads,
        })
    }

    /// With the user's own program and download folder; an empty text keeps what was found.
    pub fn with_overrides(mut self, exe: &str, downloads: &str) -> Self {
        if !exe.trim().is_empty() {
            self.exe = PathBuf::from(exe.trim());
        }
        if !downloads.trim().is_empty() {
            self.downloads = PathBuf::from(downloads.trim());
        }
        self
    }
}

/// Why a call failed.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The system named no folder for local data or downloads.
    #[error("no local data or Downloads folder")]
    NoFolder,
    /// There is no program at this path.
    #[error("HyperDownload is not installed: {0}")]
    NotInstalled(PathBuf),
    /// It could not be started, or did not answer in time.
    #[error("HyperDownload did not start: {0}")]
    Start(String),
    /// The connection to it failed.
    #[error("no answer from HyperDownload: {0}")]
    Io(#[from] std::io::Error),
    /// An answer that is not what JSON-RPC over HTTP gives.
    #[error("unexpected answer from HyperDownload: {0}")]
    Answer(String),
    /// HyperDownload refused the call, in its own words.
    #[error("{0}")]
    Refused(String),
}

/// What a download is doing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Status {
    /// Downloading (or seeding).
    Active,
    /// Not started yet.
    #[default]
    Waiting,
    /// Paused by the user, or left unfinished when HyperDownload last quit.
    Paused,
    /// Finished.
    Complete,
    /// Failed; [`Job::error`] says why.
    Error,
    /// Cancelled.
    Removed,
}

impl Status {
    fn parse(text: &str) -> Self {
        match text {
            "active" => Self::Active,
            "paused" => Self::Paused,
            "complete" => Self::Complete,
            "error" => Self::Error,
            "removed" => Self::Removed,
            _ => Self::Waiting,
        }
    }
}

/// One download, as aria2's `tellStatus` describes it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Job {
    /// Its id, which the other calls take.
    pub gid: String,
    /// The file's (or torrent's) name; from the link until the server has said.
    pub name: String,
    /// Size in bytes, 0 while unknown.
    pub total: u64,
    /// Bytes downloaded.
    pub done: u64,
    /// Bytes per second.
    pub speed: u64,
    /// What it is doing.
    pub status: Status,
    /// The folder it downloads into.
    pub dir: PathBuf,
    /// The file, when HyperDownload names it in full (an HTTP download's).
    pub path: Option<PathBuf>,
    /// The link it came from, empty when not known.
    pub url: String,
    /// Why it failed, else empty.
    pub error: String,
}

impl Job {
    fn parse(v: &Value) -> Self {
        let text = |pointer: &str| {
            v.pointer(pointer)
                .and_then(Value::as_str)
                .unwrap_or_default()
        };
        // aria2 sends numbers as strings.
        let number = |pointer: &str| text(pointer).parse().unwrap_or(0);
        let gid = text("/gid").to_owned();
        let url = text("/files/0/uris/0/uri").to_owned();
        let file = text("/files/0/path");
        let path = Some(PathBuf::from(file)).filter(|p| p.is_absolute());
        let name = [
            text("/bittorrent/info/name"),
            last_part(file),
            last_part(url.split(['?', '#']).next().unwrap_or_default()),
        ]
        .into_iter()
        .find(|n| !n.is_empty())
        .unwrap_or(&gid)
        .to_owned();
        Self {
            name,
            total: number("/totalLength"),
            done: number("/completedLength"),
            speed: number("/downloadSpeed"),
            status: Status::parse(text("/status")),
            dir: PathBuf::from(text("/dir")),
            path,
            error: text("/errorMessage").to_owned(),
            url,
            gid,
        }
    }
}

/// What follows the last `/` or `\`.
fn last_part(text: &str) -> &str {
    text.rsplit(['/', '\\']).next().unwrap_or_default()
}

/// Totals over every download, from `getGlobalStat`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GlobalStat {
    /// Bytes per second coming in.
    pub download_speed: u64,
    /// Bytes per second going out.
    pub upload_speed: u64,
    /// Downloads running.
    pub active: u64,
    /// Downloads waiting or paused.
    pub waiting: u64,
    /// Downloads finished, failed or removed.
    pub stopped: u64,
}

/// Whether `text` is a link HyperDownload takes: http, https or magnet, with no spaces inside.
pub fn is_link(text: &str) -> bool {
    let t = text.trim().to_ascii_lowercase();
    ["http://", "https://", "magnet:?"]
        .iter()
        .any(|start| t.starts_with(start) && t.len() > start.len())
        && !t.contains(char::is_whitespace)
}

/// A running HyperDownload: its port and secret.
#[derive(Clone)]
pub struct Client {
    port: u16,
    token: String,
}

impl std::fmt::Debug for Client {
    // The secret stays out of logs.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Client")
            .field("port", &self.port)
            .finish_non_exhaustive()
    }
}

impl Client {
    /// The HyperDownload already running, `None` when there is none. Starts nothing. Blocks.
    pub fn running(config: &Config) -> Option<Self> {
        let client = Self::read(&config.data)?;
        client.call("aria2.getVersion", Vec::new()).ok()?;
        Some(client)
    }

    /// The running HyperDownload, started first (hidden) when there is none. Blocks, up to 15
    /// seconds when it has to start.
    pub fn connect(config: &Config) -> Result<Self, Error> {
        // Two callers at once must not start two programs.
        static STARTING: Mutex<()> = Mutex::new(());
        let _one_at_a_time = STARTING.lock();
        if let Some(client) = Self::running(config) {
            return Ok(client);
        }
        if !config.exe.is_file() {
            return Err(Error::NotInstalled(config.exe.clone()));
        }
        std::fs::create_dir_all(&config.data)?;
        // Left by a program that did not quit cleanly. Ignored: usually there is no file, and
        // the new program writes over it anyway.
        let _ = std::fs::remove_file(config.data.join("rpc.json"));
        let mut command = Command::new(&config.exe);
        command
            .arg("serve")
            .arg("--data")
            .arg(&config.data)
            .arg("--downloads")
            .arg(&config.downloads)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        system::hidden(&mut command);
        // The child is not waited for: it goes on downloading when Arke quits.
        let mut child = command.spawn().map_err(|e| Error::Start(e.to_string()))?;
        let until = Instant::now() + START_TIMEOUT;
        while Instant::now() < until {
            std::thread::sleep(Duration::from_millis(150));
            if let Some(client) = Self::running(config) {
                return Ok(client);
            }
            if let Ok(Some(status)) = child.try_wait() {
                return Err(Error::Start(format!("it quit at once ({status})")));
            }
        }
        Err(Error::Start("it did not answer in time".to_owned()))
    }

    fn read(data: &Path) -> Option<Self> {
        let v: Value = serde_json::from_slice(&std::fs::read(data.join("rpc.json")).ok()?).ok()?;
        Some(Self {
            port: u16::try_from(v.get("port")?.as_u64()?).ok()?,
            token: v.get("token")?.as_str()?.to_owned(),
        })
    }

    /// Adds a link, to be saved into `dir`, and gives the new download's gid.
    pub fn add_uri(&self, url: &str, dir: &Path) -> Result<String, Error> {
        let params = vec![json!([url.trim()]), json!({ "dir": dir.to_string_lossy() })];
        match self.call("aria2.addUri", params)? {
            Value::String(gid) => Ok(gid),
            other => Err(Error::Answer(other.to_string())),
        }
    }

    /// The unfinished downloads: running ones, then waiting and paused ones.
    pub fn active(&self) -> Result<Vec<Job>, Error> {
        let mut jobs = self.jobs("aria2.tellActive", Vec::new())?;
        jobs.extend(self.jobs("aria2.tellWaiting", vec![json!(0), json!(1000)])?);
        Ok(jobs)
    }

    /// The downloads that ended: finished, failed or removed.
    pub fn stopped(&self) -> Result<Vec<Job>, Error> {
        self.jobs("aria2.tellStopped", vec![json!(0), json!(1000)])
    }

    /// One download.
    pub fn status(&self, gid: &str) -> Result<Job, Error> {
        Ok(Job::parse(
            &self.call("aria2.tellStatus", vec![json!(gid)])?,
        ))
    }

    /// Pauses a download.
    pub fn pause(&self, gid: &str) -> Result<(), Error> {
        self.on("aria2.pause", gid)
    }

    /// Goes on with a paused download.
    pub fn unpause(&self, gid: &str) -> Result<(), Error> {
        self.on("aria2.unpause", gid)
    }

    /// Cancels an unfinished download; its partial file is deleted.
    pub fn remove(&self, gid: &str) -> Result<(), Error> {
        self.on("aria2.remove", gid)
    }

    /// Takes an ended download off HyperDownload's list; the file stays.
    pub fn remove_result(&self, gid: &str) -> Result<(), Error> {
        self.on("aria2.removeDownloadResult", gid)
    }

    /// Speeds and counts over every download.
    pub fn global_stat(&self) -> Result<GlobalStat, Error> {
        let v = self.call("aria2.getGlobalStat", Vec::new())?;
        let number = |key: &str| {
            v.get(key)
                .and_then(Value::as_str)
                .and_then(|s| s.parse().ok())
                .unwrap_or(0)
        };
        Ok(GlobalStat {
            download_speed: number("downloadSpeed"),
            upload_speed: number("uploadSpeed"),
            active: number("numActive"),
            waiting: number("numWaiting"),
            stopped: number("numStopped"),
        })
    }

    fn on(&self, method: &str, gid: &str) -> Result<(), Error> {
        self.call(method, vec![json!(gid)]).map(drop)
    }

    fn jobs(&self, method: &str, params: Vec<Value>) -> Result<Vec<Job>, Error> {
        match self.call(method, params)? {
            Value::Array(list) => Ok(list.iter().map(Job::parse).collect()),
            other => Err(Error::Answer(other.to_string())),
        }
    }

    /// One JSON-RPC call; the secret goes first, as aria2 wants it.
    fn call(&self, method: &str, params: Vec<Value>) -> Result<Value, Error> {
        let mut all = vec![json!(format!("token:{}", self.token))];
        all.extend(params);
        let body = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": all });
        let answer = post(self.port, &body.to_string())?;
        let mut v: Value =
            serde_json::from_slice(&answer).map_err(|e| Error::Answer(e.to_string()))?;
        if let Some(e) = v.get("error") {
            let message = e.get("message").and_then(Value::as_str).unwrap_or("error");
            return Err(Error::Refused(message.to_owned()));
        }
        v.get_mut("result")
            .map(Value::take)
            .ok_or_else(|| Error::Answer("no result".to_owned()))
    }
}

/// POSTs `body` to `/jsonrpc` on this computer and gives the answer's body. HTTP/1.0, so the
/// answer is never chunked and ends when the connection does. No `Origin` header: HyperDownload
/// refuses requests that have one.
fn post(port: u16, body: &str) -> Result<Vec<u8>, Error> {
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(2))?;
    stream.set_read_timeout(Some(CALL_TIMEOUT))?;
    stream.set_write_timeout(Some(CALL_TIMEOUT))?;
    let request = format!(
        "POST /jsonrpc HTTP/1.0\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes())?;
    let mut answer = Vec::new();
    stream.take(MAX_ANSWER).read_to_end(&mut answer)?;
    let split = answer
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| Error::Answer("not HTTP".to_owned()))?;
    let head = String::from_utf8_lossy(&answer[..split]);
    let status = head.lines().next().unwrap_or_default();
    if status.split_whitespace().nth(1) != Some("200") {
        return Err(Error::Answer(status.to_owned()));
    }
    Ok(answer.split_off(split + 4))
}

#[cfg(test)]
mod tests;
