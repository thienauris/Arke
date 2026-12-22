//! Measures what a running Arke costs the machine, on a CI runner (`perf-probe.yml`).
//!
//! `perf-probe <arke.exe> <scenario> <out dir>`: writes the scenario's settings, starts Arke in
//! the background twice (first run: no index yet; second run: as on every later day) and writes
//! `metric<TAB>value` lines to `<out>/metrics.tsv`.
//!
//! Hook latency is the time `SendInput` takes: Windows calls every low-level hook, one after
//! another, before it returns. `calibration_*` shows that this holds on the runner (a hook of
//! our own that sleeps 5 ms), and `noarke_*` is the same measurement before Arke starts.

mod input;
mod procs;
mod ram;

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use input::{drag_latency, key, key_latency, mouse, mouse_latency, send, sleep, take_focus};
use procs::{Sampler, Snapshot};
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::MOUSEEVENTF_MOVE;

pub struct Out {
    file: PathBuf,
    text: String,
}

impl Out {
    pub fn put(&mut self, name: &str, value: impl std::fmt::Display) {
        println!("{name}\t{value}");
        let _ = writeln!(self.text, "{name}\t{value}");
        let _ = std::fs::write(&self.file, &self.text);
    }
}

fn report(out: &mut Out, name: &str, mut v: Vec<f64>) {
    out.put(&format!("{name}_n"), v.len());
    if v.is_empty() {
        return;
    }
    v.sort_by(f64::total_cmp);
    let at = |q: f64| v[((v.len() - 1) as f64 * q).round() as usize];
    let mean = v.iter().sum::<f64>() / v.len() as f64;
    out.put(&format!("{name}_mean_us"), format!("{mean:.1}"));
    out.put(&format!("{name}_p50_us"), format!("{:.1}", at(0.5)));
    out.put(&format!("{name}_p99_us"), format!("{:.1}", at(0.99)));
    out.put(&format!("{name}_p999_us"), format!("{:.1}", at(0.999)));
    out.put(&format!("{name}_max_us"), format!("{:.1}", at(1.0)));
    out.put(&format!("{name}_over8ms"), v.iter().filter(|x| **x > 8000.0).count());
}

// ---- load ----

struct Burn(Child);

impl Drop for Burn {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Every core busy, in a process of its own (`above`: above normal priority, as some games run).
fn burn(above: bool) -> Burn {
    let exe = std::env::current_exe().expect("own path");
    let arg = if above { "--burn-above" } else { "--burn" };
    let child = Command::new(exe).arg(arg).spawn().expect("burn");
    sleep(500);
    Burn(child)
}

fn run_burn(above: bool) {
    let class = if above { ABOVE_NORMAL_PRIORITY_CLASS } else { NORMAL_PRIORITY_CLASS };
    // SAFETY: this process's pseudo handle.
    unsafe { SetPriorityClass(GetCurrentProcess(), class) };
    let n = std::thread::available_parallelism().map_or(4, |n| n.get());
    let threads: Vec<_> = (0..n)
        .map(|i| {
            std::thread::spawn(move || {
                let mut x = i as u64 + 1;
                loop {
                    for _ in 0..1_000_000 {
                        x = std::hint::black_box(x.wrapping_mul(6_364_136_223_846_793_005) + 1);
                    }
                }
            })
        })
        .collect();
    for t in threads {
        let _: Result<(), _> = t.join();
    }
}

// ---- Arke ----

pub fn appdata(var: &str) -> PathBuf {
    PathBuf::from(std::env::var_os(var).expect("profile folders")).join("Arke")
}

pub struct Scenario {
    features: &'static str,
    search: bool,
    win_e: bool,
    prio: bool,
    ime_on: bool,
    gestures_on: bool,
}

fn scenario(name: &str) -> Scenario {
    let mut s = Scenario {
        features: "none",
        search: false,
        win_e: false,
        prio: false,
        ime_on: true,
        gestures_on: true,
    };
    match name.trim_end_matches("-2") {
        "base" => {}
        "search" => s.search = true,
        "launcher" => s.features = "launcher",
        "shot" => s.features = "shot",
        "clip" => s.features = "clip",
        "gestures" => s.features = "gesture",
        "gestures-off" => {
            s.features = "gesture";
            s.gestures_on = false;
        }
        "typing" => s.features = "ime",
        "typing-off" => {
            s.features = "ime";
            s.ime_on = false;
        }
        "phone" => s.features = "phone",
        "win-e" => s.win_e = true,
        "all" | "all-prio" | "ram" => {
            s.features = "launcher,shot,clip,gesture,ime,phone";
            s.search = true;
            s.win_e = true;
            s.prio = name.starts_with("all-prio");
        }
        other => panic!("unknown scenario {other}"),
    }
    s
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().expect("a folder")).expect("make the folder");
    std::fs::write(path, text).expect("write");
}

fn settings(s: &Scenario, docs: &Path) {
    let roaming = appdata("APPDATA");
    let docs = docs.to_string_lossy().replace('\\', "\\\\");
    write(
        &roaming.join("settings.json"),
        &format!(
            r#"{{"global_search":{},"open_folders_in_arke":{},"win_e_opens_arke":{},"launcher":{{"content_folders":["{docs}"]}}}}"#,
            s.search, s.win_e, s.win_e
        ),
    );
    write(
        &roaming.join("ime").join("settings.json"),
        &format!(r#"{{"enabled":{},"vietnamese":true}}"#, s.ime_on),
    );
    // The default look, no shapes and no actions: a stroke is drawn, then matches nothing.
    write(
        &roaming.join("gesture").join("gestures.json"),
        &format!(
            r##"{{"enabled":{},"button":"right","showTrail":true,"trailColor":"#c2410c","trailWidth":9,"trailOpacity":80,"initialTimeout":0,"ignoreFullScreen":true,"gestures":[],"apps":[]}}"##,
            s.gestures_on
        ),
    );
}

/// About 60 MB of text: the content index then has the owner's size (it keeps two copies).
fn corpus(dir: &Path) {
    std::fs::create_dir_all(dir).expect("corpus");
    let words = [
        "bao", "cao", "tháng", "doanh", "thu", "khách", "hàng", "số", "liệu", "Report", "invoice",
        "2026",
    ];
    let mut seed = 7u32;
    for f in 0..1500 {
        let mut text = String::with_capacity(44_000);
        while text.len() < 40_000 {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            text.push_str(words[(seed >> 16) as usize % words.len()]);
            text.push(if seed >> 28 == 0 { '\n' } else { ' ' });
        }
        std::fs::write(dir.join(format!("doc{f}.txt")), text).expect("corpus file");
    }
}

pub fn start(arke: &Path, s: &Scenario, window: bool) -> Child {
    let mut c = Command::new(arke);
    if !window {
        c.arg("--background");
    }
    c.env("ARKE_PERF_FEATURES", s.features)
        .env("ARKE_PERF_INJECTED", "1")
        .env("ARKE_NO_FOLDER_HANDLER", "1");
    if s.prio {
        c.env("ARKE_PERF_HOOK_PRIO", "1");
    }
    if s.win_e {
        c.env("ARKE_WIN_E_HOOK", "1");
    }
    c.spawn().expect("start arke")
}

pub fn log_text() -> String {
    let bytes = std::fs::read(appdata("LOCALAPPDATA").join("arke.log")).unwrap_or_default();
    String::from_utf8_lossy(&bytes).into_owned()
}

/// The log's lines after its first `mark` bytes; all of it when it was started afresh.
fn log_after(mark: usize) -> String {
    let log = log_text();
    log.get(mark..).map_or_else(|| log.clone(), str::to_owned)
}

pub fn quit(arke: &Path, child: &mut Child) {
    let _ = Command::new(arke).arg("--quit").status();
    for _ in 0..50 {
        if child.try_wait().ok().flatten().is_some() {
            return;
        }
        sleep(200);
    }
    println!("note: Arke did not quit, killed");
    let _ = child.kill();
    let _ = child.wait();
}

fn mb(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / 1e6)
}

fn delta(out: &mut Out, name: &str, a: &Snapshot, b: &Snapshot, secs: f64) {
    let cpu = b.cpu - a.cpu;
    out.put(&format!("{name}_cpu_s"), format!("{cpu:.2}"));
    out.put(&format!("{name}_cpu_pct_core"), format!("{:.2}", cpu / secs * 100.0));
    out.put(&format!("{name}_read_mb"), mb(b.read - a.read));
    out.put(&format!("{name}_write_mb"), mb(b.write - a.write));
    out.put(&format!("{name}_page_faults"), b.faults.saturating_sub(a.faults));
    out.put(&format!("{name}_hard_faults"), b.hard.saturating_sub(a.hard));
}

type Threads = BTreeMap<String, (f64, u64)>;

fn threads(out: &mut Out, name: &str, before: &Threads, after: &Threads, secs: f64) {
    let mut rows: Vec<(&String, f64, f64)> = after
        .iter()
        .map(|(n, (cpu, switches))| {
            let (cpu0, switches0) = before.get(n).copied().unwrap_or_default();
            (n, cpu - cpu0, switches.saturating_sub(switches0) as f64 / secs)
        })
        .collect();
    let total: f64 = rows.iter().map(|r| r.2).sum();
    out.put(&format!("{name}_ctx_per_s"), format!("{total:.0}"));
    rows.sort_by(|a, b| b.1.total_cmp(&a.1).then(b.2.total_cmp(&a.2)));
    for (n, cpu, rate) in rows.iter().filter(|r| r.1 >= 0.015 || r.2 > 3.0).take(16) {
        out.put(&format!("{name}_thread[{n}]"), format!("{cpu:.2} s, {rate:.0} switches/s"));
    }
}

/// Mouse and typing under one condition; what was typed.
fn latencies(out: &mut Out, name: &str, secs: u64) -> String {
    let front = take_focus();
    out.put(&format!("{name}_focus"), front);
    report(out, &format!("{name}_mouse"), mouse_latency(secs));
    let (v, text) = key_latency(secs);
    report(out, &format!("{name}_key"), v);
    text
}

/// First run: no index of any kind yet. Latency is measured while they are made.
fn first_run(out: &mut Out, arke: &Path, s: &Scenario) {
    let begun = Instant::now();
    let mut child = start(arke, s, false);
    let sampler = Sampler::start(child.id());
    sleep(6000);
    {
        let _load = burn(false);
        latencies(out, "building_busy", 10);
    }
    out.put("building_was_running", !log_text().contains("global search index built"));
    let content = appdata("LOCALAPPDATA").join("launcher-content.bin");
    let deadline = begun + Duration::from_secs(900);
    loop {
        let built = !s.search || log_text().contains("global search index built");
        let read = !s.features.contains("launcher") || content.exists();
        let long_enough = begun.elapsed() > Duration::from_secs(50);
        if (built && read && long_enough) || Instant::now() > deadline {
            break;
        }
        sleep(1000);
    }
    sleep(3000);
    let secs = begun.elapsed().as_secs_f64();
    out.put("cold_wall_s", format!("{secs:.0}"));
    let state = sampler.now();
    delta(out, "cold", &Snapshot::default(), &state.main, secs);
    threads(out, "cold", &Threads::new(), &state.threads, secs);
    for line in log_text().lines() {
        if line.contains("index built") || line.contains("rebuilding") {
            out.put("cold_log", line);
        }
    }
    quit(arke, &mut child);
}

/// Second run: as on any later start.
fn later_run(out: &mut Out, arke: &Path, s: &Scenario, profile: &Path) {
    let log_start = log_text().len();
    let begun = Instant::now();
    let mut child = start(arke, s, false);
    let sampler = Sampler::start(child.id());
    sleep(60_000);
    let state = sampler.now();
    let secs = begun.elapsed().as_secs_f64();
    delta(out, "start60", &Snapshot::default(), &state.main, secs);
    threads(out, "start60", &Threads::new(), &state.threads, secs);
    out.put("start60_children_cpu_s", format!("{:.2}", state.children_cpu));
    out.put("start60_peak_private_mb", mb(state.peak_private));
    sleep(15_000);

    let (a, t) = (sampler.now(), Instant::now());
    sleep(30_000);
    let (b, secs) = (sampler.now(), t.elapsed().as_secs_f64());
    delta(out, "idle30", &a.main, &b.main, secs);
    threads(out, "idle30", &a.threads, &b.threads, secs);
    out.put("idle_private_mb", mb(b.main.private));
    out.put("idle_working_set_mb", mb(b.main.working));
    out.put("idle_threads", b.main.threads);

    let (a, t) = (sampler.now(), Instant::now());
    let typed = latencies(out, "idle", 15);
    let (b, secs) = (sampler.now(), t.elapsed().as_secs_f64());
    out.put("idle_typed", format!("{:?}", typed.chars().take(40).collect::<String>()));
    delta(out, "input", &a.main, &b.main, secs);
    threads(out, "input", &a.threads, &b.threads, secs);
    {
        let _load = burn(false);
        latencies(out, "busy", 15);
    }
    {
        let _load = burn(true);
        latencies(out, "busy_above", 6);
    }
    take_focus();
    report(out, "drag", drag_latency(12));

    // The first events after Windows took Arke's pages out of its working set.
    take_focus();
    let mut first = Vec::new();
    for _ in 0..10 {
        procs::trim(child.id());
        sleep(1200);
        first.push(send(&mouse(2, 0, MOUSEEVENTF_MOVE)));
        first.push(send(&key(u16::from(b'A'), false)));
        send(&key(u16::from(b'A'), true));
    }
    report(out, "after_trim", first);

    churn(out, &sampler, profile);

    lock_run(out, arke, s, &sampler);
    quit(arke, &mut child);
    let log = log_after(log_start);
    for (metric, needle) in [
        ("log_slow_key", "ms in the hook"),
        ("log_hook_lost", "had stopped hearing keys"),
        ("log_borrowed", "already borrowed"),
        ("log_slow_poll", "clip: slow poll"),
        ("log_win_e_late", "reached it"),
    ] {
        out.put(metric, log.matches(needle).count());
    }
}

/// The numbers `0..LOCK_FILES` for which search finds `{stem}{n}.txt`.
fn found(arke: &Path, stem: &str) -> usize {
    let ask = format!(r#"{{"v":1,"cmd":"search","query":"{stem}","limit":200}}"#);
    let Ok(answer) = Command::new(arke).arg("--api").arg(ask).output() else {
        return usize::MAX;
    };
    let text = String::from_utf8_lossy(&answer.stdout).into_owned();
    (0..LOCK_FILES).filter(|n| text.contains(&format!("{stem}{n:02}.txt"))).count()
}

const LOCK_FILES: usize = 60;

/// Something asks for D: 31 times and does not get it (what the owner's log shows), while files
/// on it are made, renamed and deleted: what search knows after, and what that cost Arke.
fn lock_run(out: &mut Out, arke: &Path, s: &Scenario, sampler: &Sampler) {
    if !s.search {
        return;
    }
    let dir = Path::new(r"D:\perf-lock");
    let _ = std::fs::create_dir_all(dir);
    let at = |stem: &str, n: usize| dir.join(format!("{stem}{n:02}.txt"));
    for n in 0..LOCK_FILES {
        let _ = std::fs::write(at("qzold", n), b"x");
        let _ = std::fs::write(at("qzgone", n), b"x");
    }
    let t = Instant::now();
    while (found(arke, "qzold"), found(arke, "qzgone")) != (LOCK_FILES, LOCK_FILES) {
        if t.elapsed() > Duration::from_secs(120) {
            break;
        }
        sleep(1000);
    }
    out.put("lock_d_before_found", format!("{} {}", found(arke, "qzold"), found(arke, "qzgone")));
    sleep(5000);

    // An open file: the lock is refused for certain.
    let _held = std::fs::File::create(dir.join("held.bin"));
    let mark = log_text().len();
    let (a, t) = (sampler.now(), Instant::now());
    let changes = std::thread::spawn(|| {
        let dir = Path::new(r"D:\perf-lock");
        let at = |stem: &str, n: usize| dir.join(format!("{stem}{n:02}.txt"));
        let mut failed = 0;
        for n in 0..LOCK_FILES {
            failed += usize::from(std::fs::rename(at("qzold", n), at("qznew", n)).is_err());
            failed += usize::from(std::fs::remove_file(at("qzgone", n)).is_err());
            failed += usize::from(std::fs::write(at("qzadd", n), b"y").is_err());
            sleep(40);
        }
        failed
    });
    let refused = (0..31)
        .filter(|_| {
            sleep(60);
            procs::try_lock_volume(r"\\.\D:") == "true"
        })
        .count();
    out.put("lock_d_refused", refused);
    out.put("lock_d_changes_failed", changes.join().unwrap_or(usize::MAX));
    let right = (LOCK_FILES, LOCK_FILES, 0, 0);
    let mut now;
    loop {
        now = (
            found(arke, "qznew"),
            found(arke, "qzadd"),
            found(arke, "qzold"),
            found(arke, "qzgone"),
        );
        if now == right || t.elapsed() > Duration::from_secs(180) {
            break;
        }
        sleep(1000);
    }
    out.put("lock_d_right_after_s", format!("{:.1} ({})", t.elapsed().as_secs_f64(), now == right));
    out.put("lock_d_new_add_old_gone", format!("{now:?} wanted {right:?}"));
    // The whole of what it costs, a rebuild started at once included.
    if let Some(rest) = Duration::from_secs(120).checked_sub(t.elapsed()) {
        std::thread::sleep(rest);
    }
    let (b, secs) = (sampler.now(), t.elapsed().as_secs_f64());
    delta(out, "lock_d", &a.main, &b.main, secs);
    threads(out, "lock_d", &a.threads, &b.threads, secs);
    let log = log_after(mark);
    out.put("lock_d_rebuild_lines", log.matches("rebuilding").count());
    out.put("lock_d_log_lines", log.lines().count());
    for line in log.lines().filter(|l| l.contains("global search")).take(12) {
        out.put("lock_d_log", line);
    }
}

/// Presses `modifier`+`vk` once.
fn chord(modifier: u16, vk: u16) {
    for (k, up) in [(modifier, false), (vk, false), (vk, true), (modifier, true)] {
        send(&key(k, up));
        sleep(30);
    }
}

/// A panel of Arke's, by its key, with no Explorer window open: does it show, and go again?
fn panel(out: &mut Out, name: &str, pid: u32, vk: u16) {
    take_focus();
    let before = procs::visible_windows(pid);
    chord(0x12, vk);
    sleep(1500);
    let shown = procs::visible_windows(pid);
    chord(0x12, vk);
    sleep(300);
    // Where the key only opens: Escape closes.
    if procs::visible_windows(pid).len() > before.len() {
        send(&key(0x1B, false));
        send(&key(0x1B, true));
    }
    sleep(1500);
    let after = procs::visible_windows(pid);
    out.put(
        &format!("{name}_panel_after_close"),
        format!("{} -> {} -> {} windows {shown:?}", before.len(), shown.len(), after.len()),
    );
}

/// Another program writes many files at once (an installer, an update) and deletes them.
fn churn(out: &mut Out, sampler: &Sampler, profile: &Path) {
    let (a, t) = (sampler.now(), Instant::now());
    let mark = log_text().len();
    let dir = profile.join("perf-churn");
    for d in 0..200 {
        let sub = dir.join(format!("folder{d}"));
        std::fs::create_dir_all(&sub).expect("churn");
        for f in 0..150 {
            let name = format!("a fairly long file name of an installer {f}.dat");
            let _ = std::fs::write(sub.join(name), b"x");
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    out.put("churn_files_s", format!("{:.1}", t.elapsed().as_secs_f64()));
    sleep(10_000);
    let (b, secs) = (sampler.now(), t.elapsed().as_secs_f64());
    delta(out, "churn", &a.main, &b.main, secs);
    threads(out, "churn", &a.threads, &b.threads, secs);
    out.put("churn_lost_lines", log_after(mark).matches("lost events").count());
}

/// With a window that is then closed: does Arke go back to its low-memory background state?
fn window_run(out: &mut Out, arke: &Path, s: &Scenario) {
    let mark = log_text().len();
    let mut child = start(arke, s, true);
    let sampler = Sampler::start(child.id());
    sleep(15_000);
    out.put("window_private_mb", mb(sampler.now().main.private));
    latencies(out, "winopen", 10);
    out.put("window_closed", procs::close_windows(child.id()));
    sleep(15_000);
    out.put("window_closed_private_mb", mb(sampler.now().main.private));
    out.put("window_still_running", child.try_wait().ok().flatten().is_none());
    let log = log_after(mark);
    out.put("window_closed_freed_caches", log.contains("no window open: freed caches"));
    out.put("window_closed_freed_gpu", log.contains("GPU memory released"));
    let (a, t) = (sampler.now(), Instant::now());
    sleep(20_000);
    let (b, secs) = (sampler.now(), t.elapsed().as_secs_f64());
    delta(out, "winclosed_idle", &a.main, &b.main, secs);
    let typed = latencies(out, "winclosed", 15);
    out.put("winclosed_typed", format!("{:?}", typed.chars().take(40).collect::<String>()));
    {
        let _load = burn(false);
        latencies(out, "winclosed_busy", 15);
    }
    take_focus();
    report(out, "winclosed_drag", drag_latency(12));
    if s.features.contains("launcher") {
        panel(out, "launcher", child.id(), 0x20);
    }
    if s.features.contains("clip") {
        panel(out, "clip", child.id(), u16::from(b'C'));
    }

    // Explorer again, from the process that stayed, and closed again.
    for round in 1..=2 {
        let t = Instant::now();
        let opened = start(arke, s, true).wait();
        while procs::app_windows(child.id()) == 0 && t.elapsed() < Duration::from_secs(20) {
            sleep(20);
        }
        out.put(
            &format!("reopen{round}"),
            format!("{:.2} s, {} windows, {opened:?}", t.elapsed().as_secs_f64(), procs::app_windows(child.id())),
        );
        sleep(8000);
        out.put(&format!("reopen{round}_private_mb"), mb(sampler.now().main.private));
        procs::close_windows(child.id());
        sleep(12_000);
        out.put(&format!("reopen{round}_closed_private_mb"), mb(sampler.now().main.private));
    }
    let log = log_after(mark);
    out.put("closed_freed_caches_times", log.matches("no window open: freed caches").count());
    out.put("closed_freed_gpu_times", log.matches("GPU memory released").count());
    out.put("closed_still_running", child.try_wait().ok().flatten().is_none());
    out.put("closed_errors", log.matches(" ERROR ").count() + log.matches("[ERROR]").count());
    quit(arke, &mut child);
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("--burn") => return run_burn(false),
        Some("--burn-above") => return run_burn(true),
        _ => {}
    }
    let arke = PathBuf::from(&args[1]);
    let s = scenario(&args[2]);
    let dir = PathBuf::from(&args[3]);
    std::fs::create_dir_all(&dir).expect("out folder");
    let mut out = Out { file: dir.join("metrics.tsv"), text: String::new() };
    let out = &mut out;

    // The sender stands for the raw input thread: nothing of ours may delay it.
    // SAFETY: this process's and thread's pseudo handles.
    unsafe {
        SetPriorityClass(GetCurrentProcess(), HIGH_PRIORITY_CLASS);
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
    }
    let profile = PathBuf::from(std::env::var_os("USERPROFILE").expect("profile"));
    let docs = profile.join("perf-docs");
    corpus(&docs);
    settings(&s, &docs);
    out.put("cores", std::thread::available_parallelism().map_or(0, |n| n.get()));
    if args[2] == "ram" {
        ram::run(out, &arke, &s);
        let _ = std::fs::copy(appdata("LOCALAPPDATA").join("arke.log"), dir.join("arke.log"));
        out.put("done", 1);
        std::process::exit(0);
    }
    input::open_window();

    let (empty, slow) = input::calibrate();
    report(out, "calibration_empty_hook", empty);
    report(out, "calibration_5ms_hook", slow);
    latencies(out, "noarke_idle", 5);
    {
        let _load = burn(false);
        latencies(out, "noarke_busy", 5);
    }

    first_run(out, &arke, &s);
    sleep(3000);
    later_run(out, &arke, &s, &profile);
    sleep(2000);
    window_run(out, &arke, &s);
    let _ = std::fs::copy(appdata("LOCALAPPDATA").join("arke.log"), dir.join("arke.log"));
    out.put("done", 1);
    // Ends the window's thread too.
    std::process::exit(0);
}
