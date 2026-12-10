//! `arke.exe --clip-selftest [folder]`: runs Clip's self-checks, each in its own child process
//! (every part starts its own GPUI application), and writes `report.txt` into the folder. Exit 0
//! only when all pass. `--clip-selftest-<part> <folder>` runs one.
//!
//! - `window`: the copy indicator's window (no focus, click-through, which edge) and the style
//!   picker.
//! - `panel`: the panel drawn light and dark on a made-up history; the pictures stay in
//!   `folder\panel`.
//! - `e2e`: copy text, a picture and files; search, filter, pin, delete; take over a sample
//!   EdgeDrop history; open and close with Alt+C; paste into a test window.
//!
//! `--clip-selftest-import <folder>` is not part of the run: it takes over the real EdgeDrop
//! history (only read) into `folder\data` and counts what came across, without showing any of
//! it.
//!
//! Every part gets its own `APPDATA` and `LOCALAPPDATA` under the folder, so none of the
//! user's data is touched.

mod e2e;
mod import;

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::{Duration, Instant};

const ARG: &str = "--clip-selftest";
const PARTS: [&str; 3] = ["window", "panel", "e2e"];
/// A part that has not ended by then is stuck.
const PATIENCE: Duration = Duration::from_secs(150);

pub(crate) fn is_arg(a: &str) -> bool {
    a == ARG || a.strip_prefix(ARG).is_some_and(|r| r.starts_with('-'))
}

pub(crate) fn run(args: &[String]) -> ExitCode {
    let dir = args.get(1).map_or_else(
        || std::env::temp_dir().join("arke-clip-selftest"),
        PathBuf::from,
    );
    if let Err(err) = std::fs::create_dir_all(&dir) {
        eprintln!("clip selftest: {err}");
        return ExitCode::FAILURE;
    }
    match args[0].strip_prefix("--clip-selftest-") {
        Some("window") => super::native::run_selftest(Some(
            dir.join("report.txt").to_string_lossy().into_owned(),
        )),
        Some("panel") => super::panel::selftest::run(Some(dir.to_string_lossy().into_owned())),
        Some("e2e") => e2e::run(dir),
        Some("import") => import::run(&dir),
        Some(other) => {
            eprintln!("unknown Clip selftest part: {other}");
            ExitCode::FAILURE
        }
        None => run_all(&dir),
    }
}

fn run_all(dir: &Path) -> ExitCode {
    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(err) => {
            eprintln!("FAIL: cannot find own exe: {err}");
            return ExitCode::FAILURE;
        }
    };
    let mut all_ok = true;
    let mut out = String::new();
    for part in PARTS {
        let folder = dir.join(part);
        let (appdata, local) = (folder.join("appdata"), folder.join("localappdata"));
        // What an earlier run left would count as this one's history.
        let _ = std::fs::remove_dir_all(&folder);
        let _ = std::fs::create_dir_all(&appdata);
        let _ = std::fs::create_dir_all(&local);
        let status = Command::new(&exe)
            .arg(format!("{ARG}-{part}"))
            .arg(&folder)
            .env("APPDATA", &appdata)
            .env("LOCALAPPDATA", &local)
            .env_remove("ARKE_CLIP_DIR")
            .spawn()
            .and_then(|mut child| {
                let started = Instant::now();
                loop {
                    if let Some(status) = child.try_wait()? {
                        return Ok(status.success());
                    }
                    if started.elapsed() > PATIENCE {
                        child.kill()?;
                        return Err(std::io::Error::other("timed out"));
                    }
                    std::thread::sleep(Duration::from_millis(200));
                }
            });
        let ok = matches!(status, Ok(true));
        all_ok &= ok;
        out.push_str(&format!("=== {part}: {}\n", if ok { "PASS" } else { "FAIL" }));
        match std::fs::read_to_string(folder.join("report.txt")) {
            Ok(text) => out.push_str(&text),
            Err(err) => out.push_str(&format!("FAIL: no report: {err}; {status:?}\n")),
        }
        if !out.ends_with('\n') {
            out.push('\n');
        }
    }
    out.push_str(&format!("CLIP SELFTEST: {}\n", if all_ok { "PASS" } else { "FAIL" }));
    print!("{out}");
    if let Err(err) = std::fs::write(dir.join("report.txt"), &out) {
        eprintln!("clip selftest: {err}");
    }
    if all_ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
