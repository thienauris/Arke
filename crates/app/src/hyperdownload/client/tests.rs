//! The client against a stand-in server on 127.0.0.1.

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{Ipv4Addr, TcpListener};
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;

use serde_json::{Value, json};

use super::{Client, Config, Error, Job, Status, is_link};

/// Answers one request per entry of `replies` (each the JSON-RPC `result` or `error` member) and
/// gives back the requests it was sent: the head and the body.
fn serve(replies: Vec<Value>) -> (Client, JoinHandle<Vec<(String, Value)>>) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let mut seen = Vec::new();
        for reply in replies {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream);
            let mut head = String::new();
            let mut length = 0;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line == "\r\n" {
                    break;
                }
                if let Some(n) = line.strip_prefix("Content-Length: ") {
                    length = n.trim().parse().unwrap();
                }
                head.push_str(&line);
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            seen.push((head, serde_json::from_slice(&body).unwrap()));
            let mut answer = json!({ "jsonrpc": "2.0", "id": 1 });
            for (key, value) in reply.as_object().unwrap() {
                answer[key] = value.clone();
            }
            let answer = answer.to_string();
            write!(
                reader.get_mut(),
                "HTTP/1.0 200 OK\r\nContent-Length: {}\r\n\r\n{answer}",
                answer.len()
            )
            .unwrap();
        }
        seen
    });
    let client = Client {
        port,
        token: "secret".to_owned(),
    };
    (client, server)
}

#[test]
fn add_uri_sends_the_secret_first_and_gives_the_gid() {
    let (client, server) = serve(vec![json!({ "result": "0000000000000001" })]);
    let gid = client
        .add_uri(" https://example.com/a.zip ", Path::new("D:/in"))
        .unwrap();
    assert_eq!(gid, "0000000000000001");
    let seen = server.join().unwrap();
    let (head, body) = &seen[0];
    assert!(head.starts_with("POST /jsonrpc HTTP/1.0\r\n"));
    assert!(head.contains(&format!("Host: 127.0.0.1:{}\r\n", client.port)));
    assert!(!head.contains("Origin"));
    assert_eq!(body["method"], "aria2.addUri");
    assert_eq!(
        body["params"],
        json!(["token:secret", ["https://example.com/a.zip"], { "dir": "D:/in" }])
    );
}

#[test]
fn active_lists_running_then_waiting_jobs() {
    let running = json!({
        "gid": "01", "status": "active", "totalLength": "100", "completedLength": "40",
        "downloadSpeed": "7", "dir": "D:\\in", "errorMessage": "",
        "files": [{ "path": "D:\\in\\a.zip", "uris": [{ "uri": "https://x/a.zip?k=1" }] }],
    });
    let paused = json!({ "gid": "02", "status": "paused", "files": [] });
    let (client, server) = serve(vec![
        json!({ "result": [running] }),
        json!({ "result": [paused] }),
    ]);
    let jobs = client.active().unwrap();
    assert_eq!(jobs.len(), 2);
    assert_eq!(jobs[0].name, "a.zip");
    assert_eq!((jobs[0].total, jobs[0].done, jobs[0].speed), (100, 40, 7));
    assert_eq!(jobs[0].status, Status::Active);
    assert_eq!(jobs[0].dir, PathBuf::from("D:\\in"));
    assert_eq!(jobs[0].url, "https://x/a.zip?k=1");
    assert_eq!(jobs[1].status, Status::Paused);
    assert_eq!(jobs[1].name, "02");
    let methods: Vec<Value> = server
        .join()
        .unwrap()
        .into_iter()
        .map(|(_, body)| body["method"].clone())
        .collect();
    assert_eq!(methods, ["aria2.tellActive", "aria2.tellWaiting"]);
}

#[test]
fn controls_and_totals_use_aria2_methods() {
    let (client, server) = serve(vec![
        json!({ "result": "01" }),
        json!({ "result": "01" }),
        json!({ "result": "01" }),
        json!({ "result": "OK" }),
        json!({ "result": [] }),
        json!({ "result": { "downloadSpeed": "5", "numActive": "2", "numStopped": "3" } }),
    ]);
    client.pause("01").unwrap();
    client.unpause("01").unwrap();
    client.remove("01").unwrap();
    client.remove_result("01").unwrap();
    assert!(client.stopped().unwrap().is_empty());
    let stat = client.global_stat().unwrap();
    assert_eq!((stat.download_speed, stat.active, stat.stopped), (5, 2, 3));
    let methods: Vec<Value> = server
        .join()
        .unwrap()
        .into_iter()
        .map(|(_, body)| body["method"].clone())
        .collect();
    assert_eq!(
        methods,
        [
            "aria2.pause",
            "aria2.unpause",
            "aria2.remove",
            "aria2.removeDownloadResult",
            "aria2.tellStopped",
            "aria2.getGlobalStat",
        ]
    );
}

#[test]
fn a_refusal_keeps_the_programs_words() {
    let (client, server) = serve(vec![
        json!({ "error": { "code": 1, "message": "no such" } }),
    ]);
    let error = client.pause("ff").unwrap_err();
    assert!(matches!(error, Error::Refused(ref m) if m == "no such"));
    server.join().unwrap();
}

#[test]
fn running_reads_rpc_json_and_connect_needs_the_program() {
    let data = tempfile::tempdir().unwrap();
    let config = Config {
        exe: data.path().join("absent.exe"),
        data: data.path().to_path_buf(),
        downloads: data.path().to_path_buf(),
    };
    assert!(Client::running(&config).is_none());
    assert!(matches!(
        Client::connect(&config),
        Err(Error::NotInstalled(_))
    ));
    let (client, server) = serve(vec![json!({ "result": { "version": "0.2.0-go" } })]);
    let rpc = json!({ "port": client.port, "token": "secret" }).to_string();
    std::fs::write(data.path().join("rpc.json"), rpc).unwrap();
    assert_eq!(Client::running(&config).unwrap().port, client.port);
    server.join().unwrap();
}

#[test]
fn a_torrent_is_named_by_its_info_and_links_are_recognised() {
    let job = Job::parse(&json!({
        "gid": "7470000000000001", "status": "waiting",
        "bittorrent": { "info": { "name": "Movie" } },
        "files": [{ "path": "Movie/film.mkv" }],
    }));
    assert_eq!(job.name, "Movie");
    assert_eq!(job.path, None);
    assert!(is_link(" HTTPS://example.com/a "));
    assert!(is_link("magnet:?xt=urn:btih:abc"));
    assert!(!is_link("https://"));
    assert!(!is_link("ftp://example.com/a"));
    assert!(!is_link("https://a b"));
}

#[test]
fn overrides_replace_only_what_is_filled_in() {
    let found = Config {
        exe: PathBuf::from("a.exe"),
        data: PathBuf::from("data"),
        downloads: PathBuf::from("in"),
    };
    assert_eq!(found.clone().with_overrides("", "  "), found);
    let own = found.with_overrides(" b.exe ", "out");
    assert_eq!(own.exe, PathBuf::from("b.exe"));
    assert_eq!(own.downloads, PathBuf::from("out"));
}
