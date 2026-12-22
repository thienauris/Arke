//! `ram`: what Arke's memory reaches in a day's use, part by part (`{"cmd":"memory"}`): indexes
//! built, a folder window, a folder of large pictures browsed as thumbnails, other folders, the
//! Clip history full of screenshots, and the window closed again.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::DataExchange::*;
use windows_sys::Win32::System::Memory::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::input::{key, mouse, send, sleep};
use crate::{Out, appdata, log_text, procs, quit, start, Scenario};

const PICTURES: usize = 2000;
const W: u32 = 1920;
const H: u32 = 1080;

/// `count` pictures of `W` x `H`, each different, written by all cores.
fn pictures(dir: &Path, count: usize) {
    std::fs::create_dir_all(dir).expect("pictures");
    let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
    std::thread::scope(|s| {
        for c in 0..cores {
            s.spawn(move || {
                let mut row = vec![0u8; (W * 3) as usize];
                for i in (c..count).step_by(cores) {
                    let file = std::fs::File::create(dir.join(format!("photo {i:04}.png")))
                        .expect("picture");
                    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), W, H);
                    enc.set_color(png::ColorType::Rgb);
                    enc.set_compression(png::Compression::Fast);
                    let mut w = enc.write_header().expect("png");
                    let mut stream = w.stream_writer().expect("png");
                    for y in 0..H {
                        for x in 0..W {
                            let p = (x * 3) as usize;
                            row[p] = (x / 8 + i as u32 * 13) as u8;
                            row[p + 1] = (y / 4 + i as u32 * 7) as u8;
                            row[p + 2] = ((x + y) / 16 ^ i as u32) as u8;
                        }
                        std::io::Write::write_all(&mut stream, &row).expect("png");
                    }
                    stream.finish().expect("png");
                }
            });
        }
    });
}

/// Folders of small files, about `count` in all: the index's size on the owner's computer.
fn many_files(dir: &Path, count: usize) {
    let per = 500;
    let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
    std::thread::scope(|s| {
        for c in 0..cores {
            s.spawn(move || {
                for d in (c..count / per).step_by(cores) {
                    let sub = dir.join(format!("project {d:04}"));
                    let _ = std::fs::create_dir_all(&sub);
                    for f in 0..per {
                        let _ = std::fs::File::create(sub.join(format!("source file {f:03}.txt")));
                    }
                }
            });
        }
    });
}

/// One screenshot-sized picture on the clipboard, as a DIB.
fn clipboard_picture(n: u32) {
    let (w, h) = (W as i32, H as i32);
    let header = std::mem::size_of::<BITMAPINFOHEADER_>();
    let size = header + (W * H * 4) as usize;
    // SAFETY: a movable global block of `size` bytes, filled and handed to the clipboard, which
    // owns it from then on.
    unsafe {
        let mem = GlobalAlloc(GMEM_MOVEABLE, size);
        let p = GlobalLock(mem).cast::<u8>();
        let bih = BITMAPINFOHEADER_ {
            size: header as u32,
            width: w,
            height: h,
            planes: 1,
            bits: 32,
            compression: 0,
            image_size: 0,
            xppm: 0,
            yppm: 0,
            used: 0,
            important: 0,
        };
        std::ptr::write_unaligned(p.cast(), bih);
        let px = std::slice::from_raw_parts_mut(p.add(header), size - header);
        for (i, b) in px.iter_mut().enumerate() {
            *b = ((i as u32 / 4 % W / 6 + n * 31 + i as u32 / (W * 4 * 9)) & 0xFF) as u8;
        }
        GlobalUnlock(mem);
        for _ in 0..20 {
            if OpenClipboard(std::ptr::null_mut()) != 0 {
                EmptyClipboard();
                SetClipboardData(8, mem); // CF_DIB
                CloseClipboard();
                return;
            }
            sleep(50);
        }
    }
}

/// Files on the clipboard, as Explorer's Copy puts them (CF_HDROP).
fn clipboard_files(paths: &[PathBuf]) {
    use std::os::windows::ffi::OsStrExt;
    let mut names: Vec<u16> = Vec::new();
    for p in paths {
        names.extend(p.as_os_str().encode_wide());
        names.push(0);
    }
    names.push(0);
    let header = 20usize; // DROPFILES: pFiles, pt, fNC, fWide
    let size = header + names.len() * 2;
    // SAFETY: a movable global block of `size` bytes, filled and handed to the clipboard, which
    // owns it from then on.
    unsafe {
        let mem = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, size);
        let p = GlobalLock(mem).cast::<u8>();
        std::ptr::write_unaligned(p.cast::<u32>(), header as u32);
        std::ptr::write_unaligned(p.add(16).cast::<u32>(), 1);
        std::ptr::copy_nonoverlapping(names.as_ptr().cast::<u8>(), p.add(header), names.len() * 2);
        GlobalUnlock(mem);
        for _ in 0..20 {
            if OpenClipboard(std::ptr::null_mut()) != 0 {
                EmptyClipboard();
                SetClipboardData(15, mem); // CF_HDROP
                CloseClipboard();
                return;
            }
            sleep(50);
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct BITMAPINFOHEADER_ {
    size: u32,
    width: i32,
    height: i32,
    planes: u16,
    bits: u16,
    compression: u32,
    image_size: u32,
    xppm: i32,
    yppm: i32,
    used: u32,
    important: u32,
}

/// What Arke says its memory goes to now, with what its log line adds.
fn memory(out: &mut Out, arke: &Path, label: &str) {
    let mark = log_text().len();
    let reply = Command::new(arke)
        .arg("--api")
        .arg(r#"{"v":1,"cmd":"memory"}"#)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .unwrap_or_default();
    out.put(&format!("ram_{label}"), &reply);
    sleep(2000);
    let log = log_text();
    if let Some(line) = log.get(mark..).and_then(|l| l.lines().find(|l| l.contains("memory (asked)")))
    {
        out.put(&format!("ram_{label}_log"), line.split("memory (asked): ").nth(1).unwrap_or(line));
    }
}

fn chord(keys: &[u16]) {
    for &k in keys {
        send(&key(k, false));
        sleep(20);
    }
    for &k in keys.iter().rev() {
        send(&key(k, true));
        sleep(20);
    }
}

/// Clicks in the middle of Arke's window, so keys go to its list.
fn click_into(pid: u32) {
    if let Some((x, y)) = procs::app_window_center(pid) {
        // SAFETY: plain call.
        unsafe { SetCursorPos(x, y) };
        send(&mouse(0, 0, 0x0002));
        send(&mouse(0, 0, 0x0004));
        sleep(500);
    }
}

/// Search latency through the API, in ms: the median of 5 of each query.
fn search_latency(out: &mut Out, arke: &Path, label: &str) {
    for q in ["photo 1234", "source file 042", "report", "ext:png photo", "doc12"] {
        let mut ms: Vec<f64> = (0..5)
            .map(|_| {
                let ask = format!(r#"{{"v":1,"cmd":"search","query":"{q}","limit":50}}"#);
                let t = Instant::now();
                let _ = Command::new(arke).arg("--api").arg(ask).output();
                t.elapsed().as_secs_f64() * 1000.0
            })
            .collect();
        ms.sort_by(f64::total_cmp);
        out.put(&format!("search_{label}[{q}]_ms"), format!("{:.0}", ms[2]));
    }
    // What starting arke.exe --api costs by itself.
    let t = Instant::now();
    let _ = Command::new(arke).arg("--api").arg(r#"{"v":1,"cmd":"commands"}"#).output();
    out.put(&format!("search_{label}_api_alone_ms"), format!("{:.0}", t.elapsed().as_secs_f64() * 1000.0));
}

pub fn run(out: &mut Out, arke: &Path, s: &Scenario) {
    let t = Instant::now();
    let pics = PathBuf::from(r"D:\perf-images");
    pictures(&pics, PICTURES);
    out.put("ram_pictures_s", format!("{:.0}", t.elapsed().as_secs_f64()));
    let t = Instant::now();
    many_files(Path::new(r"D:\perf-many"), 650_000);
    out.put("ram_files_s", format!("{:.0}", t.elapsed().as_secs_f64()));

    // First run: the indexes are made.
    let begun = Instant::now();
    let mut child = start(arke, s, false);
    let content = appdata("LOCALAPPDATA").join("launcher-content.bin");
    while !(log_text().contains("global search index built") && content.exists())
        && begun.elapsed() < Duration::from_secs(1500)
    {
        sleep(2000);
    }
    sleep(20_000);
    out.put("ram_build_s", format!("{:.0}", begun.elapsed().as_secs_f64()));
    memory(out, arke, "built");
    quit(arke, &mut child);
    sleep(3000);

    // As on any later day: started at sign-in, then used.
    let mut child = start(arke, s, false);
    let pid = child.id();
    sleep(90_000);
    memory(out, arke, "started");
    search_latency(out, arke, "idle");

    let _ = Command::new(arke).arg(&pics).status();
    sleep(8000);
    click_into(pid);
    memory(out, arke, "window");
    // Extra large thumbnails, the whole folder scrolled through, then large ones back up.
    chord(&[0x11, 0x10, u16::from(b'1')]);
    sleep(3000);
    for _ in 0..70 {
        chord(&[0x22]); // Page Down
        sleep(500);
    }
    sleep(5000);
    memory(out, arke, "pictures_xl");
    chord(&[0x11, 0x10, u16::from(b'2')]);
    sleep(2000);
    for _ in 0..70 {
        chord(&[0x21]); // Page Up
        sleep(300);
    }
    sleep(5000);
    memory(out, arke, "pictures_large");
    search_latency(out, arke, "browsed");

    // Other folders, one after the other in the same tab.
    for dir in [r"C:\Windows\System32", r"C:\Windows\WinSxS", r"D:\perf-many\project 0001", r"C:\Program Files"] {
        let _ = Command::new(arke).arg(dir).status();
        sleep(4000);
    }
    memory(out, arke, "folders");

    // The Clip history fills with screenshots, and its panel shows them.
    for n in 0..40 {
        clipboard_picture(n);
        sleep(1200);
    }
    // And photos copied in Explorer, five at a time: Clip shows the files' pictures.
    for n in 0..8 {
        let files: Vec<PathBuf> =
            (0..5).map(|i| pics.join(format!("photo {:04}.png", 100 + n * 5 + i))).collect();
        clipboard_files(&files);
        sleep(1200);
    }
    sleep(3000);
    chord(&[0x12, u16::from(b'C')]);
    sleep(3000);
    for _ in 0..20 {
        chord(&[0x28]); // Down
        sleep(300);
    }
    chord(&[0x1B]);
    sleep(2000);
    memory(out, arke, "clip");

    // Ten minutes on: what stays.
    sleep(600_000);
    memory(out, arke, "ten_minutes");
    out.put("ram_windows_closed", procs::close_windows(pid));
    sleep(20_000);
    memory(out, arke, "closed");
    quit(arke, &mut child);
}
