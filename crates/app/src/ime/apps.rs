//! Which app is being typed into, and whether Typing may touch it: the foreground program
//! (cached per window), the apps that are never touched (games), full-screen apps, password
//! boxes, and the Vietnamese/English choice remembered per app.
//!
//! The rules are plain functions over names so they can be tested; the Windows lookups are in
//! `win` below.

use std::collections::BTreeMap;
use std::sync::Arc;

use parking_lot::{Mutex, RwLock};

use super::ImeOpts;
use super::send::AppProfile;

/// The window in front, as Typing sees it: looked up once per window and kept by the hook.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Foreground {
    pub hwnd: isize,
    /// File name of the program, lower case ("chrome.exe"); empty when it can't be read
    /// (an elevated app seen from a normal Arke).
    pub exe: String,
    /// Class of the top-level window.
    pub class: String,
    pub kind: AppKind,
    /// How this app takes a replacement.
    pub profile: AppProfile,
    /// A game of the built-in list, or on the user's list: Typing never touches it.
    pub blocked: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum AppKind {
    #[default]
    Normal,
    /// Address bars complete what is typed, which needs its own way of replacing a word.
    Browser,
    /// Console windows and terminals.
    Console,
}

/// The gating part of the Typing settings, as the hook thread reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Gate {
    /// The user's list of programs Typing never touches (file names or paths, any case).
    pub blacklist: Vec<String>,
    /// Leave full-screen apps alone (games), except the ones people type in.
    pub off_in_fullscreen: bool,
    /// Remember Vietnamese/English for each app.
    pub per_app: bool,
}

impl Default for Gate {
    fn default() -> Self {
        Gate { blacklist: Vec::new(), off_in_fullscreen: true, per_app: true }
    }
}

impl From<&ImeOpts> for Gate {
    fn from(o: &ImeOpts) -> Self {
        Gate { blacklist: o.blacklist.clone(), off_in_fullscreen: o.off_in_fullscreen, per_app: o.per_app }
    }
}

/// Games whose keys must never pass through Typing, windowed or not, whatever the user's list
/// says.
const GAMES: &[&str] = &[
    "League of Legends.exe",
    "VALORANT-Win64-Shipping.exe",
    "cs2.exe",
    "csgo.exe",
    "dota2.exe",
    "GTA5.exe",
    "FortniteClient-Win64-Shipping.exe",
    "r5apex.exe",
    "Overwatch.exe",
    "TslGame.exe",
    "RobloxPlayerBeta.exe",
    "Minecraft.Windows.exe",
    "GenshinImpact.exe",
    "eldenring.exe",
    "RocketLeague.exe",
    "Wow.exe",
    "osu!.exe",
    "PathOfExile.exe",
    "PathOfExileSteam.exe",
    "crossfire.exe",
    "fifa4zf.exe",
];

const BROWSERS: &[&str] = &[
    "chrome.exe",
    "msedge.exe",
    "firefox.exe",
    "brave.exe",
    "opera.exe",
    "opera_gx.exe",
    "vivaldi.exe",
    "browser.exe", // Cốc Cốc
    "coccoc.exe",
    "arc.exe",
    "zen.exe",
    "librewolf.exe",
    "waterfox.exe",
    "thorium.exe",
    "chromium.exe",
    "iexplore.exe",
];

const CONSOLE_EXES: &[&str] = &[
    "windowsterminal.exe",
    "conhost.exe",
    "openconsole.exe",
    "cmd.exe",
    "powershell.exe",
    "pwsh.exe",
    "wezterm-gui.exe",
    "alacritty.exe",
    "mintty.exe",
    "putty.exe",
];

const CONSOLE_CLASSES: &[&str] = &["ConsoleWindowClass", "CASCADIA_HOSTING_WINDOW_CLASS", "PseudoConsoleWindow"];

/// Apps people type in while they cover the screen (F11, a presentation, zen mode): a
/// full-screen window of one of these is not a game.
const TYPED_IN_FULL_SCREEN: &[&str] = &[
    "arke.exe",
    "explorer.exe",
    "code.exe",
    "cursor.exe",
    "windsurf.exe",
    "devenv.exe",
    "idea64.exe",
    "sublime_text.exe",
    "notepad.exe",
    "notepad++.exe",
    "winword.exe",
    "excel.exe",
    "powerpnt.exe",
    "onenote.exe",
    "outlook.exe",
    "wps.exe",
    "soffice.bin",
    "obsidian.exe",
    "notion.exe",
    "slack.exe",
    "discord.exe",
    "telegram.exe",
    "zalo.exe",
    "ms-teams.exe",
    "teams.exe",
    "zoom.exe",
    "figma.exe",
    "mstsc.exe",
    "vmconnect.exe",
    "applicationframehost.exe",
];

fn listed(list: &[&str], exe: &str) -> bool {
    list.iter().any(|n| n.eq_ignore_ascii_case(exe))
}

/// How to treat a program, from its file name and its window's class.
pub(crate) fn kind_of(exe: &str, class: &str) -> AppKind {
    if listed(CONSOLE_CLASSES, class) || listed(CONSOLE_EXES, exe) {
        AppKind::Console
    } else if listed(BROWSERS, exe) {
        AppKind::Browser
    } else {
        AppKind::Normal
    }
}

/// `exe` is a built-in game or on the user's list. An entry may be a file name or a path; only
/// its file name counts.
pub(crate) fn is_blacklisted(list: &[String], exe: &str) -> bool {
    if exe.is_empty() {
        return false;
    }
    listed(GAMES, exe) || list.iter().any(|entry| {
        let name = entry.trim().rsplit(['\\', '/']).next().unwrap_or("");
        !name.is_empty() && name.eq_ignore_ascii_case(exe)
    })
}

/// A window that covers its screen is left alone unless people type in that app.
pub(crate) fn typed_in_full_screen(exe: &str, kind: AppKind) -> bool {
    kind != AppKind::Normal || listed(TYPED_IN_FULL_SCREEN, exe)
}

/// The whole decision of the 500 ms watch: should the keyboard hook be removed for this app?
/// `covers_screen` is a window over its whole monitor that isn't simply maximized;
/// `d3d_exclusive` is the system saying a Direct3D full-screen app is in front.
pub(crate) fn hook_off_for(gate: &Gate, app: &Foreground, covers_screen: bool, d3d_exclusive: bool) -> bool {
    if app.blocked {
        return true;
    }
    if !gate.off_in_fullscreen {
        return false;
    }
    let typed = typed_in_full_screen(&app.exe, app.kind);
    (d3d_exclusive || covers_screen) && !typed
}

static GATE: RwLock<Option<Arc<Gate>>> = RwLock::new(None);

pub(crate) fn gate() -> Arc<Gate> {
    GATE.read().clone().unwrap_or_default()
}

/// New settings. What is known about windows is looked up again (the list may have changed),
/// and the modes saved with the settings are taken for apps not switched since.
pub(crate) fn set_opts(opts: &ImeOpts) {
    *GATE.write() = Some(Arc::new(Gate::from(opts)));
    WEB_PASSWORDS_ON.store(opts.detect_web_passwords, std::sync::atomic::Ordering::Relaxed);
    if !opts.detect_web_passwords {
        clear_web_password();
    }
    CACHE.lock().clear();
    let mut modes = MODES.lock();
    for (exe, on) in &opts.app_modes {
        modes.entry(exe.to_ascii_lowercase()).or_insert(*on);
    }
}

// ---- Vietnamese/English per app ----

static MODES: Mutex<BTreeMap<String, bool>> = Mutex::new(BTreeMap::new());

/// The user switched to `vietnamese` while typing in `exe`.
pub(crate) fn remember(exe: &str, vietnamese: bool) {
    if !exe.is_empty() {
        MODES.lock().insert(exe.to_ascii_lowercase(), vietnamese);
    }
}

/// What was last chosen in `exe`; `None` when nothing was, or when the setting is off.
pub(crate) fn remembered(exe: &str) -> Option<bool> {
    if exe.is_empty() || !gate().per_app {
        return None;
    }
    MODES.lock().get(&exe.to_ascii_lowercase()).copied()
}

#[cfg(test)]
pub(crate) fn forget(exe: &str) {
    MODES.lock().remove(&exe.to_ascii_lowercase());
}

/// Takes the list as edited in Settings > Typing: apps removed there are forgotten.
pub(crate) fn replace_app_modes(modes: &BTreeMap<String, bool>) {
    *MODES.lock() = modes.iter().map(|(exe, on)| (exe.to_ascii_lowercase(), *on)).collect();
}

/// Everything remembered, in the shape of `ImeOpts::app_modes` (for saving).
pub(crate) fn app_modes() -> BTreeMap<String, bool> {
    MODES.lock().clone()
}

// ---- the foreground window ----

/// Per window: the process it belonged to when looked up (a handle can be reused), and the result.
static CACHE: Mutex<Vec<(isize, u32, Arc<Foreground>)>> = Mutex::new(Vec::new());
const CACHE_MAX: usize = 64;

/// Builds the record for a window from what Windows says about it.
pub(crate) fn describe(hwnd: isize, exe: &str, class: &str, gate: &Gate) -> Foreground {
    let exe = exe.to_ascii_lowercase();
    Foreground {
        hwnd,
        kind: kind_of(&exe, class),
        profile: AppProfile::for_exe(&exe),
        blocked: is_blacklisted(&gate.blacklist, &exe),
        exe,
        class: class.to_owned(),
    }
}

fn cached(hwnd: isize, pid: u32, make: impl FnOnce() -> Foreground) -> Arc<Foreground> {
    let mut cache = CACHE.lock();
    if let Some((_, _, info)) = cache.iter().find(|(h, p, _)| *h == hwnd && *p == pid) {
        return info.clone();
    }
    let info = Arc::new(make());
    if cache.len() >= CACHE_MAX {
        cache.clear();
    }
    cache.retain(|(h, _, _)| *h != hwnd);
    cache.push((hwnd, pid, info.clone()));
    info
}

// ---- password boxes of web pages ----
//
// A page's fields are not windows, so the style bit says nothing: UI Automation is asked whether
// the focused element is a password field. That call crosses into the browser and may take long,
// so a thread of its own makes it; the hook only leaves a request and reads the last answer.

/// The focused element of the browser in front is a password field, as last answered.
static WEB_PASSWORD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// "Detect password boxes in browsers" (`ImeOpts::detect_web_passwords`). Off: UI Automation is
/// never asked and its thread is not started, since asking can switch a browser's accessibility
/// mode on and slow it down.
static WEB_PASSWORDS_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether web pages' password boxes are looked for.
pub(crate) fn web_passwords_on() -> bool {
    WEB_PASSWORDS_ON.load(std::sync::atomic::Ordering::Relaxed)
}

/// The last answer; false when nothing is known (then Typing works as everywhere).
pub(crate) fn web_password() -> bool {
    WEB_PASSWORD.load(std::sync::atomic::Ordering::Relaxed)
}

/// Forget the answer: another window came to the front.
pub(crate) fn clear_web_password() {
    WEB_PASSWORD.store(false, std::sync::atomic::Ordering::Relaxed);
}

/// Requests wait for the focus to settle (a click or Tab moves it a moment later), and several
/// in a row are one question: the wait starts again at each.
fn web_password_worker(rx: std::sync::mpsc::Receiver<u32>, ask: impl Fn() -> Option<bool>) {
    while let Ok(mut wait) = rx.recv() {
        loop {
            match rx.recv_timeout(std::time::Duration::from_millis(u64::from(wait))) {
                Ok(next) => wait = next,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => break,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
            }
        }
        // Not sure is "no": better Vietnamese in a password than no Vietnamese in a search box.
        WEB_PASSWORD.store(ask().unwrap_or(false), std::sync::atomic::Ordering::Relaxed);
    }
}

#[cfg(windows)]
pub(crate) use win::{ask_web_password, focus, foreground_window, hook_off, info_of};

#[cfg(windows)]
mod win {
    use super::*;
    use std::mem::size_of;

    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::Shell::{QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState};
    use windows::Win32::UI::WindowsAndMessaging::{
        GUITHREADINFO, GWL_STYLE, GetForegroundWindow, GetGUIThreadInfo, GetWindowLongW,
        GetWindowThreadProcessId, IsZoomed,
    };

    use crate::gesture::hook::{class_name, exe_of, full_screen};

    /// Asks, in `wait_ms`, whether the focused element is a password field; the answer is read
    /// with [`web_password`]. Never blocks: it only leaves a note for the thread that asks.
    pub(crate) fn ask_web_password(wait_ms: u32) {
        if !web_passwords_on() {
            return;
        }
        use std::sync::OnceLock;
        use std::sync::mpsc::{Sender, channel};
        static ASK: OnceLock<Option<Sender<u32>>> = OnceLock::new();
        let tx = ASK.get_or_init(|| {
            let (tx, rx) = channel::<u32>();
            std::thread::Builder::new()
                .name("ime-uia".into())
                .spawn(move || {
                    crate::platform::sys::refuse_thread_throttling();
                    let uia = automation();
                    web_password_worker(rx, || focused_is_password(uia.as_ref()?));
                })
                .ok()
                .map(|_| tx)
        });
        if let Some(tx) = tx {
            let _ = tx.send(wait_ms);
        }
    }

    use windows::Win32::UI::Accessibility::IUIAutomation;

    /// UI Automation for this thread (which stays in COM for good).
    fn automation() -> Option<IUIAutomation> {
        use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
        use windows::Win32::UI::Accessibility::CUIAutomation;
        // SAFETY: COM is joined once on this thread, which never leaves it.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        // SAFETY: creates the system's automation object; COM is initialized above.
        unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }.ok()
    }

    /// `None` when the element can't be asked.
    fn focused_is_password(uia: &IUIAutomation) -> Option<bool> {
        // SAFETY: calls on a live automation object from the thread that made it.
        let element = unsafe { uia.GetFocusedElement() }.ok()?;
        // SAFETY: as above.
        unsafe { element.CurrentIsPassword() }.ok().map(|b| b.as_bool())
    }

    const ES_PASSWORD: u32 = 0x20;

    fn handle(hwnd: isize) -> HWND {
        HWND(hwnd as *mut _)
    }

    /// The window in front (0 when there is none, e.g. while the desktop switches).
    pub(crate) fn foreground_window() -> isize {
        // SAFETY: no arguments.
        unsafe { GetForegroundWindow() }.0 as isize
    }

    /// What is known about a top-level window; the process lookup runs once per window.
    pub(crate) fn info_of(hwnd: isize) -> Arc<Foreground> {
        if hwnd == 0 {
            return Arc::new(Foreground::default());
        }
        let mut pid = 0u32;
        // SAFETY: a window handle (stale ones just fail) and a valid out pointer.
        unsafe { GetWindowThreadProcessId(handle(hwnd), Some(&mut pid)) };
        cached(hwnd, pid, || describe(hwnd, &exe_of(handle(hwnd)), &class_name(handle(hwnd)), &gate()))
    }

    /// The control with the keyboard focus in the foreground window, and whether it is a
    /// password box (a Win32 edit with ES_PASSWORD; web pages and XAML can't be told this way).
    /// `None` when it can't be told (the lookup failed, or nothing has the focus yet).
    pub(crate) fn focus(fg: isize) -> Option<(isize, bool)> {
        if fg == 0 {
            return None;
        }
        // SAFETY: as above; no out pointer.
        let tid = unsafe { GetWindowThreadProcessId(handle(fg), None) };
        if tid == 0 {
            return None;
        }
        let mut gui = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        // SAFETY: the struct has its size set and outlives the call.
        if unsafe { GetGUIThreadInfo(tid, &mut gui) }.is_err() {
            return None;
        }
        let focus = gui.hwndFocus;
        if focus.0.is_null() {
            return None;
        }
        // SAFETY: reads a window's style; a stale handle gives 0.
        let style = unsafe { GetWindowLongW(focus, GWL_STYLE) } as u32;
        let password = style & ES_PASSWORD != 0 && class_name(focus).to_ascii_lowercase().contains("edit");
        Some((focus.0 as isize, password))
    }

    /// Should the keyboard hook be out while this window is in front? Called on the 500 ms watch.
    pub(crate) fn hook_off(fg: isize) -> bool {
        if fg == 0 {
            return false;
        }
        let gate = gate();
        let app = info_of(fg);
        if app.blocked {
            return true;
        }
        if !gate.off_in_fullscreen {
            return false;
        }
        let h = handle(fg);
        // A maximized window also covers its monitor when the taskbar hides itself.
        // SAFETY: reads a window's state.
        let covers = full_screen(h) && !unsafe { IsZoomed(h) }.as_bool();
        // SAFETY: no arguments.
        let d3d = unsafe { SHQueryUserNotificationState() }.is_ok_and(|s| s == QUNS_RUNNING_D3D_FULL_SCREEN);
        hook_off_for(&gate, &app, covers, d3d)
    }
}

#[cfg(not(windows))]
mod other {
    use super::*;
    pub(crate) fn foreground_window() -> isize {
        0
    }
    pub(crate) fn info_of(_: isize) -> Arc<Foreground> {
        Arc::new(Foreground::default())
    }
    pub(crate) fn focus(_: isize) -> Option<(isize, bool)> {
        None
    }
    pub(crate) fn hook_off(_: isize) -> bool {
        false
    }
    pub(crate) fn ask_web_password(_: u32) {}
}
#[cfg(not(windows))]
pub(crate) use other::{ask_web_password, focus, foreground_window, hook_off, info_of};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_by_exe_and_class() {
        assert_eq!(kind_of("chrome.exe", "Chrome_WidgetWin_1"), AppKind::Browser);
        assert_eq!(kind_of("MSEDGE.EXE", ""), AppKind::Browser);
        for exe in ["thorium.exe", "Thorium.exe", "vivaldi.exe", "opera.exe"] {
            assert_eq!(kind_of(exe, "Chrome_WidgetWin_1"), AppKind::Browser, "{exe}");
        }
        assert_eq!(kind_of("firefox.exe", "MozillaWindowClass"), AppKind::Browser);
        assert_eq!(kind_of("WindowsTerminal.exe", "CASCADIA_HOSTING_WINDOW_CLASS"), AppKind::Console);
        // A console window belongs to whatever runs in it.
        assert_eq!(kind_of("python.exe", "ConsoleWindowClass"), AppKind::Console);
        assert_eq!(kind_of("notepad.exe", "Notepad"), AppKind::Normal);
        assert_eq!(kind_of("", ""), AppKind::Normal);
    }

    #[test]
    fn league_is_blocked_with_an_empty_list() {
        let g = Gate::from(&ImeOpts::default());
        assert!(g.off_in_fullscreen && g.per_app && g.blacklist.is_empty());
        assert!(is_blacklisted(&g.blacklist, "league of legends.exe"));
        assert!(is_blacklisted(&g.blacklist, "League of Legends.exe"));
        // The client (chat, friends) is not the game.
        assert!(!is_blacklisted(&g.blacklist, "LeagueClientUx.exe"));
        assert!(!is_blacklisted(&g.blacklist, "chrome.exe"));
        assert!(!is_blacklisted(&g.blacklist, ""));
    }

    #[test]
    fn blacklist_entries_may_be_paths() {
        let list = vec![r"C:\Games\My Game\Game.exe".to_owned(), "  other.exe ".to_owned(), String::new()];
        assert!(is_blacklisted(&list, "game.exe"));
        assert!(is_blacklisted(&list, "OTHER.EXE"));
        assert!(!is_blacklisted(&list, "my game"));
        assert!(!is_blacklisted(&list, ""));
    }

    #[test]
    fn describe_lowers_the_name_and_marks_blocked() {
        let g = Gate::default();
        let a = describe(7, "League of Legends.exe", "RiotWindowClass", &g);
        assert_eq!((a.hwnd, a.exe.as_str(), a.kind, a.blocked), (7, "league of legends.exe", AppKind::Normal, true));
        let b = describe(8, "Chrome.exe", "Chrome_WidgetWin_1", &g);
        assert_eq!((b.kind, b.blocked), (AppKind::Browser, false));
        assert_eq!(b.profile, AppProfile::for_exe("chrome.exe"));
    }

    #[test]
    fn hook_comes_off_for_games_not_for_typing_apps() {
        let g = Gate::default();
        let app = |exe: &str, class: &str| describe(1, exe, class, &g);
        // The game: always, windowed too.
        assert!(hook_off_for(&g, &app("League of Legends.exe", ""), false, false));
        // An unknown program over the whole screen is taken for a game.
        assert!(hook_off_for(&g, &app("somegame.exe", ""), true, false));
        assert!(hook_off_for(&g, &app("somegame.exe", ""), false, true));
        assert!(!hook_off_for(&g, &app("somegame.exe", ""), false, false));
        // F11 in a browser, an editor's zen mode, a terminal: still typed in.
        assert!(!hook_off_for(&g, &app("chrome.exe", ""), true, false));
        assert!(!hook_off_for(&g, &app("Code.exe", ""), true, false));
        assert!(!hook_off_for(&g, &app("WindowsTerminal.exe", ""), true, false));
        assert!(!hook_off_for(&g, &app("POWERPNT.EXE", ""), true, true));
        // What the self-test types into, in a window.
        for exe in ["ime-selftest-host.exe", "notepad.exe", "msedge.exe", "cmd.exe", "conhost.exe"] {
            assert!(!hook_off_for(&g, &app(exe, ""), false, false), "{exe}");
        }
        // The setting off: only the lists count.
        let loose = Gate { off_in_fullscreen: false, ..Gate::default() };
        assert!(!hook_off_for(&loose, &app("somegame.exe", ""), true, true));
        assert!(hook_off_for(&loose, &app("cs2.exe", ""), false, false));
    }

    #[test]
    fn cache_is_per_window_and_process() {
        let mut calls = 0;
        let mut look = |hwnd, pid| {
            cached(hwnd, pid, || {
                calls += 1;
                Foreground { hwnd, ..Default::default() }
            })
        };
        let h = 0x7fff_0001;
        look(h, 1);
        look(h, 1);
        look(h, 2); // the handle now belongs to another process
        look(h, 2);
        assert_eq!(calls, 2);
    }

    #[test]
    fn web_password_requests_in_a_row_are_one_question() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        use std::sync::mpsc::channel;
        static ASKED: AtomicUsize = AtomicUsize::new(0);
        static UNSURE: AtomicBool = AtomicBool::new(false);
        clear_web_password();
        let (tx, rx) = channel::<u32>();
        let (done_tx, done_rx) = channel::<()>();
        let worker = std::thread::spawn(move || {
            web_password_worker(rx, || {
                ASKED.fetch_add(1, Ordering::Relaxed);
                let _ = done_tx.send(());
                // A password field, or an element that can't be asked.
                (!UNSURE.load(Ordering::Relaxed)).then_some(true)
            })
        });
        for _ in 0..5 {
            tx.send(200).unwrap();
        }
        done_rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
        // The answer is stored right after the question returns.
        for _ in 0..500 {
            if web_password() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(web_password());
        assert_eq!(ASKED.load(Ordering::Relaxed), 1);
        // Not sure is "no".
        UNSURE.store(true, Ordering::Relaxed);
        tx.send(0).unwrap();
        done_rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
        drop(tx);
        worker.join().unwrap();
        assert!(!web_password());
        assert_eq!(ASKED.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn modes_are_remembered_by_lower_case_name() {
        remember("Apps-Test-One.EXE", true);
        remember("apps-test-two.exe", false);
        remember("", true);
        assert_eq!(remembered("apps-test-one.exe"), Some(true));
        assert_eq!(remembered("APPS-TEST-TWO.exe"), Some(false));
        assert_eq!(remembered("apps-test-three.exe"), None);
        assert_eq!(remembered(""), None);
        let all = app_modes();
        assert_eq!(all.get("apps-test-one.exe"), Some(&true));
        assert!(!all.contains_key(""));
    }
}
