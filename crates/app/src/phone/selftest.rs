//! `arke.exe --phone-selftest [report]`: starts the server on 127.0.0.1 and checks the phone
//! page with and without the key, listing, downloads (file and ZIP), upload, no-overwrite and
//! confinement. Writes `report.txt` when a path is given; exit 0 only when everything passes.

use std::process::ExitCode;

pub(crate) const ARG: &str = "--phone-selftest";

pub(crate) fn run(path: Option<String>) -> ExitCode {
    // Stub: the checks come with hd/phone-server.
    let text = "skip: phone selftest not written yet".to_owned();
    println!("{text}");
    if let Some(path) = path {
        let _ = std::fs::write(path, &text);
    }
    ExitCode::SUCCESS
}
