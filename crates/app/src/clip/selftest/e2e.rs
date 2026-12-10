//! The `e2e` part of `arke.exe --clip-selftest`: Clip as the resident Arke runs it, on a data
//! folder of its own that starts with a sample EdgeDrop history.
//!
//! It uses the real clipboard (the text that was on it is put back) and, for the paste check,
//! brings a small test window to the front for a second. With `ARKE_CLIP_SELFTEST_NOTEPAD=1`
//! (CI only: Notepad may hold the user's own tabs) it pastes into Notepad too. Nothing is
//! typed or brought forward while a game runs.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui::{App, AsyncApp};
use gpui_platform::application;

use crate::assets::Assets;
use crate::clip::app::{self, Clip};
use crate::clip::model::{self, ClipItem, ClipKind, ItemData};
use crate::clip::store::{ClipStore, dpapi};
use crate::clip::{clipboard, images, native};
use crate::settings::SettingsStore;

static PASSED: AtomicBool = AtomicBool::new(false);

const OLD_TEXT: &str = "Mục cũ của EdgeDrop";
const NEW_TEXT: &str = "Clip selftest chữ mới";

/// The report: one line per check.
struct Report {
    lines: Vec<String>,
    ok: bool,
}

impl Report {
    fn check(&mut self, pass: bool, what: impl std::fmt::Display) {
        self.ok &= pass;
        self.lines
            .push(format!("{}: {what}", if pass { "ok" } else { "FAIL" }));
    }

    fn skip(&mut self, what: impl std::fmt::Display) {
        self.lines.push(format!("skip: {what}"));
    }
}

/// An EdgeDrop data folder with a pinned note, a link, and settings that keep the test quiet.
fn seed_edgedrop(old: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(old)?;
    let mut store = ClipStore::open_with(old, Some(dpapi));
    store.add(ItemData::text("https://example.com/cu", None));
    let id = store.add(ItemData::text(OLD_TEXT, None));
    store.pin(&id, true);
    std::fs::write(
        old.join("settings.json"),
        r#"{"soundEffects":false,"hoverActivation":false,"suppressInFullscreen":false,"tutorialCompleted":true,"stickPosition":"left"}"#,
    )
}

pub(super) fn run(dir: PathBuf) -> ExitCode {
    crate::crashlog::init();
    crate::platform::sys::refresh_ui_settings();
    rust_i18n::set_locale("vi");
    let mut report = Report {
        lines: Vec::new(),
        ok: true,
    };
    let Some(old) = model::edgedrop_dir().filter(|d| d.starts_with(&dir)) else {
        // Never seed or read the real one.
        report.check(false, "APPDATA does not point into the test folder");
        return finish(&dir, report);
    };
    if let Err(err) = seed_edgedrop(&old) {
        report.check(false, format!("sample EdgeDrop history: {err}"));
        return finish(&dir, report);
    }
    let old_index = std::fs::read(old.join("items.json")).unwrap_or_default();
    // What the user had on the clipboard, to put back.
    let had = match clipboard::capture(&dir.join("before")) {
        Ok(Some(ItemData::Text { text, .. })) => Some(text),
        _ => None,
    };
    let out = dir.clone();
    application()
        .with_assets(Assets)
        .with_quit_mode(gpui::QuitMode::Explicit)
        .run(move |cx: &mut App| {
            crate::platform::sys::sync_ui_settings(cx);
            let store = SettingsStore::init(None, cx);
            crate::commands::init(&store, cx);
            if !app::start(Rc::new(|_: &mut App| {}), cx) {
                report.check(false, "Clip started");
                finish(&out, report);
                cx.quit();
                return;
            }
            cx.spawn(async move |cx| {
                history(&mut report, &old, &old_index, cx).await;
                copies(&mut report, &out, cx).await;
                sorting(&mut report, cx);
                panel(&mut report, cx).await;
                paste(&mut report, &out, cx).await;
                match had {
                    Some(text) => {
                        let _ = clipboard::write_text(&text, None);
                    }
                    None => clipboard::clear(),
                }
                crate::crashlog::flush(Duration::from_millis(500));
                let log = crate::paths::log_file()
                    .and_then(|p| std::fs::read_to_string(p).ok())
                    .unwrap_or_default();
                let borrowed = log.lines().filter(|l| l.contains("already borrowed")).count();
                report.check(
                    borrowed == 0,
                    format!("log: {borrowed} lines with \"already borrowed\""),
                );
                finish(&out, report);
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
    if PASSED.load(Ordering::Relaxed) {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn finish(dir: &Path, report: Report) -> ExitCode {
    let text = format!(
        "clip e2e: {}\n{}\n",
        if report.ok { "PASS" } else { "FAIL" },
        report.lines.join("\n")
    );
    println!("{text}");
    if let Err(err) = std::fs::write(dir.join("report.txt"), &text) {
        eprintln!("clip selftest: {err}");
    }
    PASSED.store(report.ok, Ordering::Relaxed);
    if report.ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

async fn pause(ms: u64, cx: &mut AsyncApp) {
    cx.background_executor()
        .timer(Duration::from_millis(ms))
        .await;
}

fn store(cx: &mut AsyncApp) -> Rc<RefCell<ClipStore>> {
    cx.update(|cx| Rc::clone(&cx.global::<Clip>().store))
}

fn items(cx: &mut AsyncApp) -> Vec<ClipItem> {
    store(cx).borrow().items().to_vec()
}

fn text_of(item: &ClipItem) -> &str {
    match &item.data {
        ItemData::Text { text, .. } => text,
        _ => "",
    }
}

async fn history(report: &mut Report, old: &Path, old_index: &[u8], cx: &mut AsyncApp) {
    let all = items(cx);
    report.check(
        all.len() == 2 && all.iter().any(|i| text_of(i) == OLD_TEXT && i.pinned),
        format!("EdgeDrop history taken over: {} items, the pinned one still pinned", all.len()),
    );
    let new = model::data_dir().unwrap_or_default();
    let index = std::fs::read_to_string(new.join("items.json")).unwrap_or_default();
    report.check(
        index.contains("\"encrypted\": true") && !index.contains(OLD_TEXT),
        format!("history in {} is encrypted", new.display()),
    );
    report.check(
        std::fs::read(old.join("items.json")).unwrap_or_default() == old_index,
        "EdgeDrop's own files are left as they were",
    );
    // The watcher is listening before the first copy below.
    pause(500, cx).await;
}

/// Waits for the newest item to satisfy `wanted`.
async fn arrives(wanted: impl Fn(&ClipItem) -> bool, cx: &mut AsyncApp) -> Option<ClipItem> {
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(8) {
        if let Some(first) = items(cx).into_iter().next()
            && wanted(&first)
        {
            return Some(first);
        }
        pause(100, cx).await;
    }
    None
}

async fn copies(report: &mut Report, dir: &Path, cx: &mut AsyncApp) {
    let written = clipboard::write_text(NEW_TEXT, None);
    clipboard::count_as_foreign();
    let got = arrives(|i| text_of(i) == NEW_TEXT, cx).await;
    report.check(
        got.is_some_and(|i| i.kind == ClipKind::Text),
        format!("copied text is a new Text item (write: {written:?})"),
    );

    let pixels = image::RgbaImage::from_pixel(320, 200, image::Rgba([40, 120, 200, 255]));
    let written = clipboard::write_bitmap(&pixels);
    clipboard::count_as_foreign();
    let got = arrives(|i| i.kind == ClipKind::Image, cx).await;
    let thumb = got.as_ref().is_some_and(|i| {
        let pictures = model::images_dir(&model::data_dir().unwrap_or_default());
        i.data
            .image_refs()
            .first()
            .is_some_and(|r| (r.width, r.height) == (320, 200) && images::thumb_path(&pictures, &r.image_id).is_file())
    });
    report.check(
        thumb,
        format!("copied picture is a new Image item, 320×200 with a preview (write: {written:?})"),
    );

    let files: Vec<String> = ["mot.txt", "hai.pdf"]
        .iter()
        .map(|name| {
            let path = dir.join(name);
            let _ = std::fs::write(&path, name.as_bytes());
            path.to_string_lossy().into_owned()
        })
        .collect();
    let written = clipboard::write_files(&files);
    clipboard::count_as_foreign();
    let got = arrives(|i| i.kind == ClipKind::Files, cx).await;
    report.check(
        got.is_some_and(|i| i.data == ItemData::files(files.clone())),
        format!("copied files are a new Files item (write: {written:?})"),
    );
}

fn sorting(report: &mut Report, cx: &mut AsyncApp) {
    let store = store(cx);
    let mut store = store.borrow_mut();
    let found = store.search("selftest chữ", None).len();
    report.check(found == 1, format!("search by words: {found} item"));
    let pictures = store.search("", Some(ClipKind::Image)).len();
    let files = store.search("", Some(ClipKind::Files)).len();
    let texts = store.search("", Some(ClipKind::Text)).len();
    report.check(
        (texts, pictures, files) == (3, 1, 1),
        format!("filter by kind: {texts} text, {pictures} picture, {files} files"),
    );
    let picture = store.search("", Some(ClipKind::Image)).first().map(|i| i.id.clone());
    if let Some(id) = picture {
        store.remove(&id);
        report.check(store.get(&id).is_none(), "delete one item");
    }
    let text = store.search("selftest chữ", None).first().map(|i| i.id.clone());
    if let Some(id) = text {
        store.pin(&id, true);
        report.check(store.get(&id).is_some_and(|i| i.pinned), "pin an item");
    }
    store.clear_unpinned();
    let left = store.items();
    report.check(
        left.len() == 2 && left.iter().all(|i| i.pinned),
        format!("clear keeps the pinned ones: {} left", left.len()),
    );
    // The pinned group starts folded: something unpinned for the panel to draw.
    store.add(ItemData::text("còn lại", None));
}

fn open_now(cx: &mut AsyncApp) -> bool {
    cx.update(|cx| cx.global::<Clip>().edge.read(cx).is_open())
}

async fn panel(report: &mut Report, cx: &mut AsyncApp) {
    cx.update(|cx| {
        let view = cx.global::<Clip>().view.clone();
        view.update(cx, |view, cx| view.history_changed(cx));
    });
    let problem = cx.update(|cx| {
        cx.global::<Clip>()
            .edge
            .read(cx)
            .hotkey_problem()
            .map(str::to_owned)
    });
    // Another program holding Alt+C (EdgeDrop in Tinycast) would get the keys instead.
    let by_key = problem.is_none() && !keys::game_running();
    match &problem {
        Some(why) => report.skip(format!("Alt+C is not ours here: {why}")),
        None => report.check(true, "Alt+C registered"),
    }
    let toggle = |cx: &mut AsyncApp| {
        if by_key {
            keys::alt_c();
        } else {
            cx.update(|cx| {
                let edge = cx.global::<Clip>().edge.clone();
                edge.update(cx, |edge, cx| edge.toggle(cx));
            });
        }
    };
    let how = if by_key { "Alt+C" } else { "the controller" };
    let front = native::foreground();
    toggle(cx);
    pause(1200, cx).await;
    report.check(open_now(cx), format!("{how} opens the panel"));
    let (total, drawn) = cx.update(|cx| cx.global::<Clip>().view.read(cx).counts());
    report.check(
        total == 3 && drawn > 0,
        format!("the panel lists the history: {total} items, {drawn} cards drawn"),
    );
    let mine = cx.update(|cx| cx.global::<Clip>().edge.read(cx).hwnd());
    report.check(
        native::foreground() != mine,
        format!("the panel did not take the focus (in front before: {front:#x})"),
    );
    toggle(cx);
    pause(900, cx).await;
    report.check(!open_now(cx), format!("{how} closes it"));
}

async fn paste(report: &mut Report, dir: &Path, cx: &mut AsyncApp) {
    if keys::game_running() {
        report.skip("paste: a game is running, no window is brought forward");
        return;
    }
    let Some(item) = items(cx).into_iter().find(|i| text_of(i) == NEW_TEXT) else {
        report.check(false, "paste: the text item is there");
        return;
    };
    match keys::edit_window() {
        Some(window) => {
            if keys::bring_forward(window) {
                // The edge watch notes which window is in front.
                pause(500, cx).await;
                cx.update(|_| native::paste_into_previous(&item));
                pause(1200, cx).await;
                let typed = cx
                    .background_executor()
                    .spawn(async move { keys::window_text(window) })
                    .await;
                report.check(typed.contains(NEW_TEXT), format!("paste into a test window: {typed:?}"));
            } else {
                report.skip("paste: Windows did not let the test window come to the front");
            }
            keys::close(window);
        }
        None => report.check(false, "paste: the test window could be made"),
    }
    if std::env::var_os("ARKE_CLIP_SELFTEST_NOTEPAD").is_none() {
        report.skip("paste into Notepad: only with ARKE_CLIP_SELFTEST_NOTEPAD=1");
        return;
    }
    let file = dir.join("clip-notepad.txt");
    let _ = std::fs::write(&file, b"");
    let Ok(mut notepad) = std::process::Command::new("notepad.exe").arg(&file).spawn() else {
        report.check(false, "paste: Notepad starts");
        return;
    };
    let started = Instant::now();
    let mut window = None;
    while window.is_none() && started.elapsed() < Duration::from_secs(15) {
        pause(300, cx).await;
        window = keys::find_window("Notepad");
    }
    match window {
        Some(window) if keys::bring_forward(window) => {
            pause(1500, cx).await;
            cx.update(|_| native::paste_into_previous(&item));
            pause(1500, cx).await;
            keys::ctrl_s();
            pause(1500, cx).await;
            let saved = std::fs::read(&file).unwrap_or_default();
            let saved = String::from_utf8_lossy(&saved);
            report.check(saved.contains("Clip selftest"), format!("paste into Notepad: {saved:?}"));
        }
        Some(_) => report.check(false, "paste: Notepad came to the front"),
        None => report.check(false, "paste: Notepad's window appeared"),
    }
    let _ = notepad.kill();
}

/// Keys typed and the test windows.
#[cfg(windows)]
mod keys {
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput,
        VIRTUAL_KEY, VK_C, VK_CONTROL, VK_MENU, VK_S,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DispatchMessageW, FindWindowW, GetForegroundWindow, GetMessageW,
        GetWindowTextW, MSG, PostMessageW, SetForegroundWindow, TranslateMessage, WINDOW_STYLE,
        WM_CLOSE, WS_EX_TOPMOST, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
    };
    use windows::core::{PCWSTR, w};

    fn handle(hwnd: isize) -> HWND {
        HWND(hwnd as *mut _)
    }

    fn key(vk: VIRTUAL_KEY, up: bool) -> INPUT {
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: 0,
                    dwFlags: if up {
                        KEYEVENTF_KEYUP
                    } else {
                        KEYBD_EVENT_FLAGS(0)
                    },
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        }
    }

    fn send(keys: &[INPUT]) {
        // SAFETY: a slice of complete keyboard inputs and their size.
        unsafe { SendInput(keys, size_of::<INPUT>() as i32) };
    }

    fn chord(modifier: VIRTUAL_KEY, vk: VIRTUAL_KEY) {
        send(&[
            key(modifier, false),
            key(vk, false),
            key(vk, true),
            key(modifier, true),
        ]);
    }

    pub(super) fn alt_c() {
        chord(VK_MENU, VK_C);
    }

    pub(super) fn ctrl_s() {
        chord(VK_CONTROL, VK_S);
    }

    /// Whether League of Legends is running.
    pub(super) fn game_running() -> bool {
        // SAFETY: a snapshot of the process list, closed below.
        let Ok(snapshot) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
            return false;
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut found = false;
        // SAFETY: the snapshot is live and the entry has its size set.
        let mut more = unsafe { Process32FirstW(snapshot, &raw mut entry) }.is_ok();
        while more && !found {
            let name = String::from_utf16_lossy(&entry.szExeFile);
            found = name
                .trim_end_matches('\0')
                .eq_ignore_ascii_case("League of Legends.exe");
            // SAFETY: as above.
            more = unsafe { Process32NextW(snapshot, &raw mut entry) }.is_ok();
        }
        // SAFETY: closes the snapshot made above.
        let _ = unsafe { windows::Win32::Foundation::CloseHandle(snapshot) };
        found
    }

    /// A multiline text box as a window of its own, on its own thread.
    pub(super) fn edit_window() -> Option<isize> {
        const MULTILINE: u32 = 0x0004;
        let (tx, rx) = flume::bounded::<isize>(1);
        std::thread::spawn(move || {
            // SAFETY: a system window class and static strings.
            let made = unsafe {
                CreateWindowExW(
                    WS_EX_TOPMOST,
                    w!("EDIT"),
                    PCWSTR::null(),
                    WS_OVERLAPPEDWINDOW | WS_VISIBLE | WINDOW_STYLE(MULTILINE),
                    300,
                    300,
                    520,
                    240,
                    None,
                    None,
                    None,
                    None,
                )
            };
            let Ok(window) = made else { return };
            let _ = tx.send(window.0 as isize);
            let mut message = MSG::default();
            // SAFETY: `message` is a local; the loop ends with the process.
            while unsafe { GetMessageW(&raw mut message, None, 0, 0) }.0 > 0 {
                // SAFETY: a message just received.
                let _ = unsafe { TranslateMessage(&raw const message) };
                // SAFETY: as above.
                unsafe { DispatchMessageW(&raw const message) };
            }
        });
        rx.recv_timeout(std::time::Duration::from_secs(5)).ok()
    }

    pub(super) fn bring_forward(window: isize) -> bool {
        // A tap of Alt lets this process move the foreground.
        send(&[key(VK_MENU, false), key(VK_MENU, true)]);
        // SAFETY: only asks Windows to show a window in front.
        let _ = unsafe { SetForegroundWindow(handle(window)) };
        std::thread::sleep(std::time::Duration::from_millis(200));
        // SAFETY: no arguments.
        unsafe { GetForegroundWindow() }.0 as isize == window
    }

    pub(super) fn window_text(window: isize) -> String {
        let mut buffer = [0u16; 512];
        // SAFETY: the buffer and its length.
        let n = unsafe { GetWindowTextW(handle(window), &mut buffer) };
        String::from_utf16_lossy(&buffer[..usize::try_from(n).unwrap_or(0)])
    }

    pub(super) fn find_window(class: &str) -> Option<isize> {
        let class = arke_core::wide(std::ffi::OsStr::new(class));
        // SAFETY: a NUL-terminated string that outlives the call.
        unsafe { FindWindowW(PCWSTR(class.as_ptr()), PCWSTR::null()) }
            .ok()
            .map(|w| w.0 as isize)
    }

    pub(super) fn close(window: isize) {
        // SAFETY: only posts a message.
        let _ = unsafe { PostMessageW(Some(handle(window)), WM_CLOSE, WPARAM(0), LPARAM(0)) };
    }
}

#[cfg(not(windows))]
mod keys {
    pub(super) fn alt_c() {}
    pub(super) fn ctrl_s() {}
    pub(super) fn game_running() -> bool {
        false
    }
    pub(super) fn edit_window() -> Option<isize> {
        None
    }
    pub(super) fn bring_forward(_: isize) -> bool {
        false
    }
    pub(super) fn window_text(_: isize) -> String {
        String::new()
    }
    pub(super) fn find_window(_: &str) -> Option<isize> {
        None
    }
    pub(super) fn close(_: isize) {}
}
