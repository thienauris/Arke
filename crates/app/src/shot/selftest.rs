//! `arke.exe --shot-selftest [report-file]`: runs every part's self-check, each in its own
//! child process (every part starts its own GPUI application, and one process can only have one),
//! and prints one line per part. Exit 0 only when all pass. `--shot-selftest-<part> [report]`
//! runs a single part in this process.
//!
//! Run it with its own `LOCALAPPDATA` and `APPDATA` so it touches none of the running Arke's data.

use std::process::{Command, ExitCode};

pub(crate) const ARG: &str = "--shot-selftest";

/// The parts, by the name after `--shot-selftest-`.
const PARTS: &[&str] = &[
    "capture",
    "annot",
    "editor",
    "e2e",
    "daemon",
    "pin",
    "buttons",
    "bar",
    "dpi",
    "stitch",
    "scroll-driver",
    "scroll-ui",
    "scroll",
];

pub(crate) fn is_arg(a: &str) -> bool {
    a == ARG || a.strip_prefix(ARG).is_some_and(|r| r.starts_with('-'))
}

pub(crate) fn run(args: &[String]) -> ExitCode {
    let report = args.get(1).cloned();
    match args[0].strip_prefix("--shot-selftest-") {
        Some(part) => run_part(part, report),
        None => run_all(report),
    }
}

fn run_part(part: &str, report: Option<String>) -> ExitCode {
    match part {
        "capture" => super::st_capture::run(report),
        "annot" => super::annot::selftest::run(report),
        "editor" => super::annot::selftest::run_window(report),
        "e2e" => super::st_e2e::run(report),
        "daemon" => super::st_daemon::run(report),
        "pin" => super::st_pin::run(report),
        "buttons" => super::st_buttons::run(args_from(report)),
        "bar" => super::st_bar::run(report),
        "dpi" => super::st_dpi::run(report),
        "stitch" => super::scroll::stitch_selftest::run(report),
        "scroll-driver" => super::scroll::st_driver::run(report),
        "scroll-ui" => super::st_scroll_ui::run(report),
        "scroll" => super::st_scroll::run(report),
        "scroll-page" => super::st_scroll::page_process(report),
        "scroll-real" => super::scroll::st_real::run(report),
        other => {
            eprintln!("unknown Shot selftest part: {other}");
            ExitCode::FAILURE
        }
    }
}

fn run_all(report: Option<String>) -> ExitCode {
    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(err) => {
            eprintln!("FAIL: cannot find own exe: {err}");
            return ExitCode::FAILURE;
        }
    };
    let dir = std::env::temp_dir().join(format!("shot-selftest-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let mut all_ok = true;
    let mut out = String::new();
    for part in PARTS {
        let file = dir.join(format!("{part}.txt"));
        let mut cmd = Command::new(&exe);
        cmd.arg(format!("--shot-selftest-{part}")).arg(&file);
        if *part == "editor" {
            // The editor writes flameshot.ini (colors, sizes) and refuses to touch a real one.
            let appdata = dir.join("arke-shot-editor-selftest");
            let _ = std::fs::create_dir_all(&appdata);
            cmd.env("APPDATA", appdata);
        }
        let status = cmd.status();
        let ok = matches!(&status, Ok(s) if s.success());
        all_ok &= ok;
        out.push_str(&format!("=== {part}: {}\n", if ok { "PASS" } else { "FAIL" }));
        match std::fs::read_to_string(&file) {
            Ok(text) => out.push_str(&text),
            Err(err) => out.push_str(&format!("(no report: {err}; status {status:?})\n")),
        }
        if !out.ends_with('\n') {
            out.push('\n');
        }
    }
    out.push_str(&format!("SHOT SELFTEST: {}\n", if all_ok { "PASS" } else { "FAIL" }));
    print!("{out}");
    if let Some(r) = report {
        let _ = std::fs::write(r, &out);
    }
    let _ = std::fs::remove_dir_all(&dir);
    if all_ok { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

fn args_from(report: Option<String>) -> Vec<String> {
    report.into_iter().collect()
}
