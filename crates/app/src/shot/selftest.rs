//! `arke.exe --shot-selftest [report-file]`: checks the capture without taking the focus or
//! opening a window: lists the monitors, grabs a small corner of each (and the foreground
//! window when there is one), checks the pixels are not all one colour and the sizes match.
//! Prints the result, writes the report file when named, exits 0 (pass) or 1 (fail).

use std::process::ExitCode;
use std::time::Instant;

pub(crate) const ARG: &str = "--shot-selftest";

pub(crate) fn run(report: Option<String>) -> ExitCode {
    let started = Instant::now();
    let mut lines = Vec::new();
    let mut ok = true;
    let monitors = super::monitors();
    lines.push(format!("monitors: {}", monitors.len()));
    if monitors.is_empty() {
        ok = false;
        lines.push("FAIL: no monitor found".into());
    }
    for (i, m) in monitors.iter().enumerate() {
        lines.push(format!(
            "  #{i}{} {}x{} at ({},{}) dpi {} scale {:.2}",
            if m.primary { " primary" } else { "" },
            m.bounds.w,
            m.bounds.h,
            m.bounds.x,
            m.bounds.y,
            m.dpi,
            m.scale()
        ));
        let t = Instant::now();
        let corner = super::Region::new(m.bounds.x, m.bounds.y, m.bounds.w.min(256), m.bounds.h.min(256));
        match super::grab_region(corner) {
            Some(img) if img.width() as i32 == corner.w && img.height() as i32 == corner.h => {
                let first = img.get_pixel(0, 0);
                let varied = img.pixels().any(|p| p != first);
                let all_black = img.pixels().all(|p| p.0[..3] == [0, 0, 0]);
                lines.push(format!(
                    "    grab {}x{} in {:?}: {}",
                    img.width(),
                    img.height(),
                    t.elapsed(),
                    if all_black { "all black (protected content or a locked screen?)" } else if varied { "ok" } else { "one colour (ok if the corner is empty)" }
                ));
            }
            Some(img) => {
                ok = false;
                lines.push(format!("    FAIL: grabbed {}x{}, asked {}x{}", img.width(), img.height(), corner.w, corner.h));
            }
            None => {
                ok = false;
                lines.push("    FAIL: grab failed".into());
            }
        }
    }
    match super::active_window_region() {
        Some(r) => {
            let t = Instant::now();
            let got = super::grab_region(r);
            lines.push(format!(
                "foreground window {}x{} at ({},{}): grab {} in {:?}",
                r.w,
                r.h,
                r.x,
                r.y,
                if got.is_some() { "ok" } else { "FAILED" },
                t.elapsed()
            ));
            if got.is_none() {
                ok = false;
            }
        }
        None => lines.push("foreground window: none usable (allowed)".into()),
    }
    match super::monitor_at_cursor() {
        Some(m) => lines.push(format!("cursor on a monitor of {}x{}", m.bounds.w, m.bounds.h)),
        None => {
            ok = false;
            lines.push("FAIL: no monitor under the cursor".into());
        }
    }
    lines.push(format!("total {:?}", started.elapsed()));
    let text = format!("shot selftest: {}\n{}\n", if ok { "PASS" } else { "FAIL" }, lines.join("\n"));
    println!("{text}");
    if let Some(path) = report {
        let _ = std::fs::write(path, &text);
    }
    if ok { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}
