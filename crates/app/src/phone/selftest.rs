//! `arke.exe --phone-selftest [report]`: starts the server on 127.0.0.1 and checks the phone
//! page with and without the key, listing, downloads (file, range and ZIP), upload,
//! no-overwrite and confinement. Writes `report.txt` when a path is given; exit 0 only when
//! everything passes. The unit tests run the same checks (`server/tests.rs`).
//! ported from file-transfer-to-android (MIT, ctbot000): internal/server/server_test.go

use std::fmt::Display;
use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Shutdown, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::server::{Direction, Hub, Server, TransferState};
use super::settings::PhoneOpts;

pub(crate) const ARG: &str = "--phone-selftest";

#[derive(Default)]
pub(crate) struct Report {
    pub(crate) lines: Vec<String>,
    pub(crate) failed: bool,
}

impl Report {
    fn check(&mut self, pass: bool, what: impl Display) {
        self.failed |= !pass;
        self.lines.push(format!("{}: {what}", if pass { "ok" } else { "FAIL" }));
    }

    fn skip(&mut self, what: impl Display) {
        self.lines.push(format!("skip: {what}"));
    }
}

#[allow(clippy::print_stdout)]
pub(crate) fn run(path: Option<String>) -> ExitCode {
    let r = run_checks();
    let text = r.lines.join("\n");
    println!("{text}");
    if let Some(path) = path {
        let _ = std::fs::write(path, &text);
    }
    if r.failed { ExitCode::FAILURE } else { ExitCode::SUCCESS }
}

/// Every check, on a temporary folder of its own that is removed afterwards.
pub(crate) fn run_checks() -> Report {
    let mut r = Report::default();
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let base = std::env::temp_dir().join(format!("arke-phone-selftest-{}-{nanos}", std::process::id()));
    match Fixture::new(&base) {
        Ok(f) => checks(&mut r, &f),
        Err(e) => r.check(false, format!("could not create the test files: {e}")),
    }
    let _ = std::fs::remove_dir_all(&base);
    r
}

/// The files the checks share and receive.
struct Fixture {
    album: PathBuf,
    pass: PathBuf,
    apk: PathBuf,
    secret: PathBuf,
    inbox: PathBuf,
    big_data: Vec<u8>,
}

impl Fixture {
    fn new(base: &Path) -> io::Result<Self> {
        let album = base.join("Album");
        std::fs::create_dir_all(album.join("sub"))?;
        std::fs::create_dir_all(album.join(".git"))?;
        std::fs::write(album.join("a.txt"), "alpha")?;
        std::fs::write(album.join("sub").join("b.txt"), "beta")?;
        std::fs::write(album.join(".hidden"), "hidden")?;
        std::fs::write(album.join(".git").join("config"), "hidden too")?;
        std::fs::write(album.join("Thumbs.db"), "thumbs")?;
        let pass = base.join("Boarding pass.pdf");
        std::fs::write(&pass, "0123456789")?;
        let apk = base.join("app.apk");
        std::fs::write(&apk, "PK-apk")?;
        // Bigger than a ZIP chunk and the copy buffer, so both loop.
        let big_data: Vec<u8> = (0..700_000u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(album.join("big.bin"), &big_data)?;
        let secret = base.join("secret.txt");
        std::fs::write(&secret, "secret")?;
        let inbox = base.join("Inbox");
        std::fs::create_dir_all(&inbox)?;
        Ok(Self { album, pass, apk, secret, inbox, big_data })
    }
}

fn opts(inbox: &Path, receive: bool) -> PhoneOpts {
    PhoneOpts {
        port: Some(0),
        receive_dir: Some(inbox.to_owned()),
        allow_receive: receive,
        computer_name: "Test PC".to_owned(),
        start_with_arke: false,
    }
}

fn checks(r: &mut Report, f: &Fixture) {
    let hub = Arc::new(Hub::new());
    let server = match Server::start_on(Arc::clone(&hub), &opts(&f.inbox, true), IpAddr::V4(Ipv4Addr::LOCALHOST)) {
        Ok(s) => s,
        Err(e) => return r.check(false, format!("server starts on 127.0.0.1: {e}")),
    };
    let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), server.port());
    let key = server.key().to_owned();
    r.check(key.len() == 12 && key.bytes().all(|b| b.is_ascii_lowercase() || (b'2'..=b'7').contains(&b)), "key is 12 base32 characters");
    let get = |path: &str| fetch(addr, "GET", path, &[], &[]);
    let k = |path: &str| format!("/{key}/{path}");

    key_checks(r, addr, &key);

    hub.share(vec![f.album.clone(), f.pass.clone(), f.apk.clone()]);
    let shared = hub.shared();
    let id_of = |p: &Path| shared.iter().find(|s| s.path == *p).map_or(0, |s| s.id);
    let (album, pass, apk) = (id_of(&f.album), id_of(&f.pass), id_of(&f.apk));
    r.check(shared.len() == 3 && album != 0 && pass != 0, "three items shared");
    hub.share(vec![f.pass.clone()]);
    r.check(hub.shared().len() == 3, "sharing a path twice adds nothing");

    // The index.
    let index = get(&k("api/items")).ok().and_then(|x| serde_json::from_slice::<serde_json::Value>(&x.body).ok());
    let items = index.as_ref().and_then(|v| v["items"].as_array().cloned()).unwrap_or_default();
    r.check(
        index.as_ref().is_some_and(|v| v["name"] == "Test PC" && v["receive"] == true) && items.len() == 3,
        "index lists the name, receiving and three items",
    );
    let folder = items.iter().find(|i| i["dir"] == true);
    r.check(
        folder.is_some_and(|i| i["files"] == 3 && i["name"] == "Album" && i["id"] == album.to_string()),
        format!("folder counts its 3 visible files ({:?})", folder.map(|i| &i["files"])),
    );
    r.check(items.first().is_some_and(|i| i["id"] == apk.to_string()), "newest item first");

    // Listing.
    let list = get(&k(&format!("api/items/{album}/list?path="))).ok();
    let names = list_names(list.as_ref().map(|x| x.body.as_slice()));
    r.check(
        names == ["a.txt", "big.bin", "sub"],
        format!("folder lists a.txt, big.bin, sub; no hidden entries ({names:?})"),
    );
    let sub = list_names(get(&k(&format!("api/items/{album}/list?path=sub"))).ok().as_ref().map(|x| x.body.as_slice()));
    r.check(sub == ["b.txt"], format!("subfolder lists b.txt ({sub:?})"));
    for bad in ["..", "../..", ".git", "sub/..", "sub%5C..%5C..", "C:%5C", "nul"] {
        let status = get(&k(&format!("api/items/{album}/list?path={bad}"))).map_or(0, |x| x.status);
        r.check(status == 404, format!("listing {bad:?} is refused ({status})"));
    }
    let status = get(&k(&format!("api/items/{pass}/list"))).map_or(0, |x| x.status);
    r.check(status == 404, "a shared file has no listing");

    download_checks(r, addr, &key, f, album, pass, apk);
    zip_checks(r, addr, &key, f, album);
    upload_checks(r, addr, &key, f);
    events_check(r, addr, &key, &hub, f);
    symlink_check(r, addr, &key, f, album);

    // Transfers, both ways.
    let transfers = hub.transfers();
    let done = |d: Direction| transfers.iter().filter(|t| t.direction == d && t.state == TransferState::Done).count();
    r.check(done(Direction::ToPhone) >= 4, format!("downloads are listed as done transfers ({})", done(Direction::ToPhone)));
    r.check(done(Direction::ToComputer) >= 2, format!("uploads are listed as done transfers ({})", done(Direction::ToComputer)));
    r.check(
        transfers.iter().any(|t| t.name == "big.bin" && t.done == f.big_data.len() as u64),
        "a transfer counts every byte",
    );
    r.check(
        transfers.iter().any(|t| t.direction == Direction::ToComputer && matches!(t.state, TransferState::Failed(_))),
        "a cut-short upload is listed as failed",
    );

    repeat_check(r, f);

    // Receiving off.
    match Server::start_on(Arc::new(Hub::new()), &opts(&f.inbox, false), IpAddr::V4(Ipv4Addr::LOCALHOST)) {
        Ok(off) => {
            let off_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), off.port());
            let reply = fetch(off_addr, "POST", &format!("/{}/upload?name=x.txt", off.key()), &[], b"data").ok();
            r.check(reply.as_ref().is_some_and(|x| x.status == 403), "upload refused when receiving is off");
            let index = fetch(off_addr, "GET", &format!("/{}/api/items", off.key()), &[], &[]).ok();
            r.check(index.is_some_and(|x| x.text().contains("\"receive\":false")), "index says receiving is off");
            r.check(off.key() != key, "every start has a new key");
            off.stop();
        }
        Err(e) => r.check(false, format!("second server starts: {e}")),
    }

    server.stop();
    std::thread::sleep(Duration::from_millis(200));
    r.check(get(&k("api/items")).is_err(), "a stopped server answers nothing");
}

/// A phone that fetches one file several times (HEAD, Chrome's GET, the download manager's
/// GET, a range resume) shows one transfer.
fn repeat_check(r: &mut Report, f: &Fixture) {
    let hub = Arc::new(Hub::new());
    let server = match Server::start_on(Arc::clone(&hub), &opts(&f.inbox, true), IpAddr::V4(Ipv4Addr::LOCALHOST)) {
        Ok(s) => s,
        Err(e) => return r.check(false, format!("third server starts: {e}")),
    };
    let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), server.port());
    hub.share(vec![f.pass.clone()]);
    let id = hub.shared().first().map_or(0, |s| s.id);
    let path = format!("/{}/f/{id}/x", server.key());
    let head = fetch(addr, "HEAD", &path, &[], &[]).ok();
    r.check(head.is_some_and(|x| x.status == 200) && hub.transfers().is_empty(), "HEAD makes no transfer");
    let first = fetch(addr, "GET", &path, &[], &[]).ok();
    let second = fetch(addr, "GET", &path, &[], &[]).ok();
    let resume = fetch(addr, "GET", &path, &[("Range", "bytes=4-")], &[]).ok();
    let all_ok = [first, second, resume].iter().all(|x| x.as_ref().is_some_and(|x| x.status == 200 || x.status == 206));
    // The server settles a transfer just after the last byte goes out.
    for _ in 0..50 {
        if hub.transfers().iter().all(|t| t.state != TransferState::Running) {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let transfers = hub.transfers();
    r.check(
        all_ok && transfers.len() == 1 && transfers[0].state == TransferState::Done && transfers[0].done == 10,
        format!(
            "two quick GETs and a range of one file are one done transfer ({} rows: {:?})",
            transfers.len(),
            transfers.iter().map(|t| (t.state.clone(), t.done)).collect::<Vec<_>>()
        ),
    );
    server.stop();
}

fn key_checks(r: &mut Report, addr: SocketAddr, key: &str) {
    let get = |path: &str| fetch(addr, "GET", path, &[], &[]);
    for path in ["/", "/api/items", "/static/style.css", "/wrongkey1234/", "/wrongkey1234/api/items"] {
        let status = get(path).map_or(0, |x| x.status);
        r.check(status == 404, format!("{path} without the key is 404 ({status})"));
    }
    let redirect = get(&format!("/{key}")).ok();
    r.check(
        redirect.as_ref().is_some_and(|x| x.status == 302 && x.header("location") == Some(&format!("/{key}/"))),
        "/<key> redirects to /<key>/",
    );
    let page = get(&format!("/{key}/")).ok();
    r.check(page.as_ref().is_some_and(|x| x.status == 200 && x.text().contains("phone.js")), "phone page served with the key");
    if let Some(page) = &page {
        for (name, want) in [("referrer-policy", "no-referrer"), ("x-content-type-options", "nosniff"), ("cache-control", "no-store")] {
            r.check(page.header(name) == Some(want), format!("{name}: {want}"));
        }
    }
    for (file, kind) in [("style.css", "text/css"), ("phone.js", "text/javascript"), ("common.js", "text/javascript")] {
        let x = get(&format!("/{key}/static/{file}")).ok();
        r.check(
            x.as_ref().is_some_and(|x| x.status == 200 && x.header("content-type").is_some_and(|t| t.starts_with(kind))),
            format!("static/{file} served as {kind}"),
        );
    }
}

fn download_checks(r: &mut Report, addr: SocketAddr, key: &str, f: &Fixture, album: u64, pass: u64, apk: u64) {
    let get = |path: &str, headers: &[(&str, &str)]| fetch(addr, "GET", &format!("/{key}/{path}"), headers, &[]);
    let x = get(&format!("f/{pass}/Boarding%20pass.pdf"), &[]).ok();
    r.check(x.as_ref().is_some_and(|x| x.status == 200 && x.body == b"0123456789"), "shared file downloads");
    if let Some(x) = &x {
        r.check(x.header("content-type") == Some("application/pdf"), "PDF content type");
        r.check(
            x.header("content-disposition")
                == Some("attachment; filename=\"Boarding pass.pdf\"; filename*=UTF-8''Boarding%20pass.pdf"),
            format!("content disposition ({:?})", x.header("content-disposition")),
        );
        r.check(x.header("accept-ranges") == Some("bytes"), "ranges accepted");
    }
    let x = get(&format!("f/{pass}/Boarding%20pass.pdf"), &[("Range", "bytes=2-5")]).ok();
    r.check(
        x.as_ref().is_some_and(|x| x.status == 206 && x.body == b"2345" && x.header("content-range") == Some("bytes 2-5/10")),
        "range request gets 206 and the bytes",
    );
    let x = get(&format!("f/{pass}/x"), &[("Range", "bytes=7-")]).ok();
    r.check(x.as_ref().is_some_and(|x| x.status == 206 && x.body == b"789"), "open-ended range (resume)");
    let x = get(&format!("f/{pass}/x"), &[("Range", "bytes=-3")]).ok();
    r.check(x.as_ref().is_some_and(|x| x.status == 206 && x.body == b"789"), "suffix range");
    let x = get(&format!("f/{pass}/x"), &[("Range", "bytes=100-")]).ok();
    r.check(x.as_ref().is_some_and(|x| x.status == 416), "range past the end is 416");
    let x = get(&format!("f/{apk}/app.apk"), &[]).ok();
    r.check(
        x.as_ref().is_some_and(|x| x.header("content-type") == Some("application/vnd.android.package-archive")),
        "APK served as application/vnd.android.package-archive",
    );
    let x = get(&format!("f/{album}/sub/b.txt"), &[]).ok();
    r.check(x.as_ref().is_some_and(|x| x.status == 200 && x.body == b"beta"), "file inside a shared folder downloads");
    let x = get(&format!("f/{album}/big.bin"), &[]).ok();
    r.check(x.as_ref().is_some_and(|x| x.body == f.big_data), "a 700 kB file arrives whole");
    for bad in ["..%2Fsecret.txt", "../secret.txt", "sub/../../secret.txt", ".hidden", ".git/config", "Thumbs.db", "sub", "", "%2E%2E/secret.txt", "..%5Csecret.txt"] {
        let status = get(&format!("f/{album}/{bad}"), &[]).map_or(0, |x| x.status);
        r.check(status == 404, format!("f/<folder>/{bad} is refused ({status})"));
    }
    let status = get("f/999/x", &[]).map_or(0, |x| x.status);
    r.check(status == 404, "unknown item is 404");
    let head = fetch(addr, "HEAD", &format!("/{key}/f/{pass}/x"), &[], &[]).ok();
    r.check(
        head.as_ref().is_some_and(|x| x.status == 200 && x.body.is_empty() && x.header("content-length") == Some("10")),
        "HEAD gives the length and no body",
    );
}

fn zip_checks(r: &mut Report, addr: SocketAddr, key: &str, f: &Fixture, album: u64) {
    let get = |path: &str| fetch(addr, "GET", &format!("/{key}/{path}"), &[], &[]);
    let x = get(&format!("z/{album}/")).ok();
    r.check(
        x.as_ref().is_some_and(|x| x.status == 200 && x.header("content-type") == Some("application/zip") && x.complete),
        "folder ZIP streams (chunked, complete)",
    );
    if let Some(x) = &x {
        r.check(
            x.header("content-disposition").is_some_and(|d| d.contains("Album.zip")),
            "folder ZIP named after the folder",
        );
        let names = zip_names(&x.body);
        r.check(
            names == ["Album/", "Album/a.txt", "Album/big.bin", "Album/sub/", "Album/sub/b.txt"],
            format!("folder ZIP holds the visible files, nothing hidden ({names:?})"),
        );
        r.check(zip_read(&x.body, "Album/sub/b.txt").as_deref() == Some(b"beta".as_slice()), "ZIP content is right");
        r.check(zip_read(&x.body, "Album/big.bin").is_some_and(|b| b == f.big_data), "big file in the ZIP is whole");
    }
    let x = get(&format!("z/{album}/sub")).ok();
    let names = x.as_ref().map(|x| zip_names(&x.body)).unwrap_or_default();
    r.check(names == ["sub/", "sub/b.txt"], format!("subfolder ZIP ({names:?})"));
    let x = get("z/all").ok();
    let names = x.as_ref().map(|x| zip_names(&x.body)).unwrap_or_default();
    r.check(
        names.iter().any(|n| n == "Boarding pass.pdf") && names.iter().any(|n| n == "app.apk") && names.iter().any(|n| n == "Album/a.txt"),
        format!("everything as one ZIP ({} entries)", names.len()),
    );
    for bad in ["..", ".git", "sub/.."] {
        let status = get(&format!("z/{album}/{bad}")).map_or(0, |x| x.status);
        r.check(status == 404, format!("z/<folder>/{bad} is refused ({status})"));
    }
}

fn upload_checks(r: &mut Report, addr: SocketAddr, key: &str, f: &Fixture) {
    let post = |query: &str, body: &[u8]| fetch(addr, "POST", &format!("/{key}/upload?{query}"), &[], body);
    let x = post("name=photo.jpg&modified=1600000000000", b"hello").ok();
    let saved = f.inbox.join("photo.jpg");
    r.check(
        x.as_ref().is_some_and(|x| x.status == 200 && x.text().contains("\"name\":\"photo.jpg\""))
            && std::fs::read(&saved).ok().as_deref() == Some(b"hello".as_slice()),
        "upload saved into the receive folder",
    );
    let mtime = std::fs::metadata(&saved).and_then(|m| m.modified()).ok();
    r.check(
        mtime == Some(UNIX_EPOCH + Duration::from_secs(1_600_000_000)),
        "upload keeps the phone's modification time",
    );
    let x = post("name=photo.jpg", b"again").ok();
    r.check(
        x.as_ref().is_some_and(|x| x.text().contains("photo (1).jpg"))
            && std::fs::read(&saved).ok().as_deref() == Some(b"hello".as_slice())
            && std::fs::read(f.inbox.join("photo (1).jpg")).ok().as_deref() == Some(b"again".as_slice()),
        "same name again: saved as \"photo (1).jpg\", nothing overwritten",
    );
    let x = post("name=..%2F..%2Fevil.txt", b"x").ok();
    r.check(
        x.is_some_and(|x| x.status == 200) && f.inbox.join("evil.txt").exists() && !f.inbox.parent().is_some_and(|p| p.join("evil.txt").exists()),
        "upload name with .. stays in the receive folder",
    );
    let x = post("name=CON.txt", b"x").ok();
    r.check(x.is_some_and(|x| x.text().contains("_CON.txt")), "device name renamed");
    let x = post("name=a%3Cb%3E.txt", b"x").ok();
    r.check(x.is_some_and(|x| x.text().contains("a_b_.txt")), "characters Windows rejects are replaced");

    // Cut short: the length promises more than arrives.
    let cut = (|| -> io::Result<Reply> {
        let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(5))?;
        s.set_read_timeout(Some(Duration::from_secs(10)))?;
        s.write_all(format!("POST /{key}/upload?name=cut.bin HTTP/1.1\r\nHost: x\r\nContent-Length: 100\r\n\r\nabc").as_bytes())?;
        s.shutdown(Shutdown::Write)?;
        let mut raw = Vec::new();
        s.read_to_end(&mut raw)?;
        parse_reply(&raw)
    })();
    r.check(cut.as_ref().is_ok_and(|x| x.status == 400), "cut-short upload is refused");
    let leftovers: Vec<String> = std::fs::read_dir(&f.inbox)
        .map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    r.check(
        !leftovers.iter().any(|n| n.starts_with("cut") || n.ends_with(".part")),
        format!("nothing left of a cut-short upload ({leftovers:?})"),
    );
}

fn events_check(r: &mut Report, addr: SocketAddr, key: &str, hub: &Hub, f: &Fixture) {
    let result = (|| -> io::Result<String> {
        let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(5))?;
        s.set_read_timeout(Some(Duration::from_secs(5)))?;
        s.write_all(format!("GET /{key}/api/events HTTP/1.1\r\nHost: x\r\n\r\n").as_bytes())?;
        let mut seen = Vec::new();
        let mut buf = [0u8; 1024];
        let mut shared = false;
        while !String::from_utf8_lossy(&seen).contains("event: changed") {
            let n = s.read(&mut buf)?;
            if n == 0 {
                break;
            }
            seen.extend_from_slice(&buf[..n]);
            if !shared && String::from_utf8_lossy(&seen).contains("retry: 2000") {
                shared = true;
                hub.share(vec![f.secret.clone()]);
            }
        }
        Ok(String::from_utf8_lossy(&seen).into_owned())
    })();
    r.check(
        result.as_ref().is_ok_and(|s| s.contains("text/event-stream") && s.contains("event: changed")),
        "event stream tells the phone the list changed",
    );
    if let Some(id) = hub.shared().iter().find(|s| s.path == f.secret).map(|s| s.id) {
        hub.unshare(id);
    }
    r.check(!hub.shared().iter().any(|s| s.path == f.secret), "unshare removes the item");
}

fn symlink_check(r: &mut Report, addr: SocketAddr, key: &str, f: &Fixture, album: u64) {
    let link = f.album.join("link.txt");
    #[cfg(windows)]
    let made = std::os::windows::fs::symlink_file(&f.secret, &link);
    #[cfg(not(windows))]
    let made = std::os::unix::fs::symlink(&f.secret, &link);
    if made.is_err() {
        return r.skip("link out of a shared folder (no right to create links here)");
    }
    let status = fetch(addr, "GET", &format!("/{key}/f/{album}/link.txt"), &[], &[]).map_or(0, |x| x.status);
    r.check(status == 404, format!("a link out of the shared folder is not followed ({status})"));
    let names = list_names(
        fetch(addr, "GET", &format!("/{key}/api/items/{album}/list?path="), &[], &[]).ok().as_ref().map(|x| x.body.as_slice()),
    );
    r.check(!names.iter().any(|n| n == "link.txt"), "a link out of the shared folder is not listed");
    let _ = std::fs::remove_file(&link);
}

fn list_names(body: Option<&[u8]>) -> Vec<String> {
    let v: serde_json::Value = body.and_then(|b| serde_json::from_slice(b).ok()).unwrap_or_default();
    let mut names: Vec<String> = v["entries"]
        .as_array()
        .map(|a| a.iter().filter_map(|e| e["name"].as_str().map(str::to_owned)).collect())
        .unwrap_or_default();
    names.sort();
    names
}

fn zip_names(bytes: &[u8]) -> Vec<String> {
    let Ok(mut z) = zip::ZipArchive::new(io::Cursor::new(bytes)) else { return Vec::new() };
    let mut names = Vec::new();
    for i in 0..z.len() {
        if let Ok(e) = z.by_index(i) {
            if let Ok(name) = e.name() {
                names.push(name.into_owned());
            }
        }
    }
    names.sort();
    names
}

fn zip_read(bytes: &[u8], name: &str) -> Option<Vec<u8>> {
    let mut z = zip::ZipArchive::new(io::Cursor::new(bytes)).ok()?;
    let mut e = z.by_name(name).ok()?;
    let mut out = Vec::new();
    e.read_to_end(&mut out).ok()?;
    Some(out)
}

// ---------- A tiny HTTP client ----------

/// An answer from the server.
pub(crate) struct Reply {
    pub(crate) status: u16,
    /// Names in lowercase.
    pub(crate) headers: Vec<(String, String)>,
    pub(crate) body: Vec<u8>,
    /// A chunked body ended with its last chunk (always true otherwise).
    pub(crate) complete: bool,
}

impl Reply {
    pub(crate) fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
    }

    pub(crate) fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

/// One request; the server closes the connection after its answer.
pub(crate) fn fetch(addr: SocketAddr, method: &str, path: &str, headers: &[(&str, &str)], body: &[u8]) -> io::Result<Reply> {
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(5))?;
    s.set_read_timeout(Some(Duration::from_secs(20)))?;
    let mut head = format!("{method} {path} HTTP/1.1\r\nHost: {addr}\r\n");
    if method == "POST" {
        head.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    s.write_all(head.as_bytes())?;
    s.write_all(body)?;
    let mut raw = Vec::new();
    s.read_to_end(&mut raw)?;
    parse_reply(&raw)
}

fn parse_reply(raw: &[u8]) -> io::Result<Reply> {
    let bad = || io::Error::new(io::ErrorKind::InvalidData, "bad reply");
    let end = raw.windows(4).position(|w| w == b"\r\n\r\n").ok_or_else(bad)?;
    let head = std::str::from_utf8(&raw[..end]).map_err(|_| bad())?;
    let mut lines = head.split("\r\n");
    let status = lines.next().and_then(|l| l.split(' ').nth(1)).and_then(|s| s.parse().ok()).ok_or_else(bad)?;
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| l.split_once(':').map(|(n, v)| (n.trim().to_ascii_lowercase(), v.trim().to_owned())))
        .collect();
    let rest = &raw[end + 4..];
    let chunked = headers.iter().any(|(n, v)| n == "transfer-encoding" && v.eq_ignore_ascii_case("chunked"));
    let (body, complete) = if chunked { dechunk(rest) } else { (rest.to_vec(), true) };
    Ok(Reply { status, headers, body, complete })
}

/// The body of a chunked answer, and whether it ended with the last chunk.
fn dechunk(mut rest: &[u8]) -> (Vec<u8>, bool) {
    let mut body = Vec::new();
    loop {
        let Some(eol) = rest.windows(2).position(|w| w == b"\r\n") else { return (body, false) };
        let Some(size) = std::str::from_utf8(&rest[..eol]).ok().and_then(|s| usize::from_str_radix(s.trim(), 16).ok()) else {
            return (body, false);
        };
        rest = &rest[eol + 2..];
        if size == 0 {
            return (body, true);
        }
        if rest.len() < size + 2 {
            body.extend_from_slice(&rest[..rest.len().min(size)]);
            return (body, false);
        }
        body.extend_from_slice(&rest[..size]);
        rest = &rest[size + 2..];
    }
}
