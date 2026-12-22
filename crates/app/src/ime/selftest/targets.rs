//! The apps typed into: a Win32 EDIT and a RichEdit (in a host process of their own, so the IME
//! sees another program), Notepad, a Chromium page (Edge, else Chrome) with a plain input and an
//! input that completes inline like the address bar, and cmd in a classic console. Each can be
//! brought to the front, emptied and read back.
//!
//! And the places where IMEs usually break: the real address bars of Chrome, Edge and Firefox
//! (with typed history, so they complete inline), an input in a Firefox page, and cmd in
//! Windows Terminal. These are read through UI Automation.

use std::ffi::c_void;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::Console::{
    AttachConsole, CONSOLE_SCREEN_BUFFER_INFO, COORD, FreeConsole, GetConsoleScreenBufferInfo,
    ReadConsoleOutputCharacterW,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use windows::Win32::System::LibraryLoader::LoadLibraryW;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationTextPattern, IUIAutomationValuePattern,
    UIA_DocumentControlTypeId, UIA_EditControlTypeId, UIA_TextPatternId, UIA_ValuePatternId,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, CreateWindowExW, DispatchMessageW, EnumChildWindows, EnumWindows, GetClassNameW,
    GetClientRect, GetForegroundWindow, GetMessageW, GetWindowTextW, GetWindowThreadProcessId,
    IsWindowVisible, MSG, PostMessageW, SMTO_ABORTIFHUNG, SendMessageTimeoutW, SetCursorPos, SetForegroundWindow,
    TranslateMessage, WINDOW_EX_STYLE, WINDOW_STYLE, WM_CLOSE, WM_GETTEXT, WM_GETTEXTLENGTH, WM_SETTEXT,
    WS_OVERLAPPEDWINDOW, WS_VISIBLE,
};
use windows::core::{BOOL, PCWSTR, w};

use super::typist;

/// What kind of app a target is: how it is emptied and read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Edit,
    Rich,
    Notepad,
    /// The page's plain input (0) or its address-bar-like input (1).
    Web(u8),
    Console,
    /// A browser's own address bar, read through UI Automation.
    Bar,
    /// cmd in Windows Terminal, read through UI Automation.
    Terminal,
}

/// One place to type into.
#[derive(Clone, Debug)]
pub(crate) struct Target {
    pub(crate) name: &'static str,
    pub(crate) kind: Kind,
    /// Its accuracy decides the exit code (the Win32 controls).
    pub(crate) gate: bool,
    /// Must be 100% right at 120 ms (the address bars, Firefox, Windows Terminal).
    pub(crate) must_120: bool,
    /// The element read through UI Automation (`Bar`, `Terminal`).
    uia: Option<IUIAutomationElement>,
    /// The window brought to the front.
    top: isize,
    /// The control read with `WM_GETTEXT` (the top window itself for the others).
    ctl: isize,
    /// Words typed between two reads.
    pub(crate) batch: usize,
    /// How long the text must stand still to count as final.
    pub(crate) still_ms: u64,
}

/// The targets and the processes behind them.
pub(crate) struct Stage {
    pub(crate) targets: Vec<Target>,
    /// What could not be opened, for the report.
    pub(crate) missing: Vec<String>,
    /// What was seen while opening (is inline completion on), for the report.
    pub(crate) notes: Vec<String>,
    children: Vec<Child>,
    /// Windows whose process is ended at the close. Not process ids kept from the start: a
    /// launcher's id is free again minutes later and may then be anyone's (it was the runner's).
    kill: Vec<isize>,
    /// The Windows Terminal window: closed by typing `exit`, never killed. The terminal is one
    /// process for all its windows, and on a runner one of them holds the job itself.
    terminal: Option<isize>,
    console: bool,
}

fn hwnd(h: isize) -> HWND {
    HWND(h as *mut c_void)
}

fn sleep(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

fn class_of(h: HWND) -> String {
    let mut buf = [0u16; 128];
    // SAFETY: the buffer and its length; a dead window gives 0.
    let n = unsafe { GetClassNameW(h, &mut buf) };
    String::from_utf16_lossy(&buf[..usize::try_from(n).unwrap_or(0)])
}

fn title_of(h: HWND) -> String {
    let mut buf = vec![0u16; 8192];
    // SAFETY: as above.
    let n = unsafe { GetWindowTextW(h, &mut buf) };
    String::from_utf16_lossy(&buf[..usize::try_from(n).unwrap_or(0)])
}

fn pid_of(h: HWND) -> u32 {
    let mut pid = 0u32;
    // SAFETY: a dead window leaves 0.
    unsafe { GetWindowThreadProcessId(h, Some(&raw mut pid)) };
    pid
}

unsafe extern "system" fn collect_cb(h: HWND, l: LPARAM) -> BOOL {
    // SAFETY: `l` is the Vec passed by `top_windows`/`child_windows`, alive for the whole call.
    let out = unsafe { &mut *(l.0 as *mut Vec<isize>) };
    out.push(h.0 as isize);
    BOOL(1)
}

/// Every visible top-level window.
fn top_windows() -> Vec<isize> {
    let mut all: Vec<isize> = Vec::new();
    // SAFETY: `all` outlives the synchronous enumeration.
    let _ = unsafe { EnumWindows(Some(collect_cb), LPARAM((&raw mut all) as isize)) };
    // SAFETY: handles just enumerated.
    all.retain(|&h| unsafe { IsWindowVisible(hwnd(h)) }.as_bool());
    all
}

fn child_windows(top: isize) -> Vec<isize> {
    let mut all: Vec<isize> = Vec::new();
    // SAFETY: `all` outlives the synchronous enumeration.
    let _ = unsafe { EnumChildWindows(Some(hwnd(top)), Some(collect_cb), LPARAM((&raw mut all) as isize)) };
    all
}

/// Waits for `find` to give something, asking every 200 ms.
fn wait_for<T>(secs: u64, mut find: impl FnMut() -> Option<T>) -> Option<T> {
    let end = Instant::now() + Duration::from_secs(secs);
    loop {
        if let Some(found) = find() {
            return Some(found);
        }
        if Instant::now() >= end {
            return None;
        }
        sleep(200);
    }
}

/// A message to a window of another process that may hang: `None` when it did not answer.
fn ask(h: isize, msg: u32, w: usize, l: isize) -> Option<usize> {
    let mut result = 0usize;
    // SAFETY: `result` is a local; pointers in `l` are buffers of the caller, alive for the call
    // (WM_GETTEXT and WM_SETTEXT are copied across processes by Windows).
    let sent = unsafe {
        SendMessageTimeoutW(hwnd(h), msg, WPARAM(w), LPARAM(l), SMTO_ABORTIFHUNG, 2000, Some(&raw mut result))
    };
    (sent.0 != 0).then_some(result)
}

fn control_text(h: isize) -> Option<String> {
    let len = ask(h, WM_GETTEXTLENGTH, 0, 0)?;
    let mut buf = vec![0u16; len + 16];
    let n = ask(h, WM_GETTEXT, buf.len(), buf.as_mut_ptr() as isize)?;
    Some(String::from_utf16_lossy(&buf[..n.min(buf.len())]))
}

/// The page publishes its fields in the window title: `<<a>><<b>><<focus>>`, spaces as `·`.
fn page_fields(title: &str) -> Option<[String; 3]> {
    let mut rest = &title[title.find("<<")?..];
    let mut out: [String; 3] = Default::default();
    for slot in &mut out {
        rest = rest.strip_prefix("<<")?;
        let end = rest.find(">>")?;
        *slot = rest[..end].replace('\u{b7}', " ");
        rest = &rest[end + 2..];
    }
    Some(out)
}

/// What cmd's input line holds: the cursor's row after the `>` prompt, up to the cursor.
fn console_line() -> Option<String> {
    let out = std::fs::OpenOptions::new().read(true).write(true).open("CONOUT$").ok()?;
    let handle = HANDLE(out.as_raw_handle());
    let mut info = CONSOLE_SCREEN_BUFFER_INFO::default();
    // SAFETY: the console's screen buffer, open above, and a local to fill.
    unsafe { GetConsoleScreenBufferInfo(handle, &raw mut info) }.ok()?;
    let at = info.dwCursorPosition;
    let mut buf = vec![0u16; usize::try_from(at.X).unwrap_or(0)];
    let mut read = 0u32;
    if !buf.is_empty() {
        // SAFETY: the buffer and its length; `read` is a local.
        unsafe { ReadConsoleOutputCharacterW(handle, &mut buf, COORD { X: 0, Y: at.Y }, &raw mut read) }.ok()?;
    }
    let line = String::from_utf16_lossy(&buf[..(read as usize).min(buf.len())]);
    Some(line.strip_prefix('>').unwrap_or(&line).to_string())
}

thread_local! {
    /// UI Automation for the thread that types (COM joined once, never left: the process ends).
    static UIA: Option<IUIAutomation> = {
        // SAFETY: plain COM start-up on this thread; a failure leaves `None`.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()
        }
    };
}

/// The first element under `top` (breadth first, web documents not entered) that `pick` takes.
fn find_element(
    top: isize,
    skip_documents: bool,
    pick: impl Fn(&IUIAutomationElement) -> bool,
) -> Option<IUIAutomationElement> {
    UIA.with(|uia| {
        let uia = uia.as_ref()?;
        // SAFETY: COM is initialised on this thread; every pointer is an interface just returned.
        unsafe {
            let walker = uia.RawViewWalker().ok()?;
            let root = uia.ElementFromHandle(hwnd(top)).ok()?;
            let mut queue = std::collections::VecDeque::from([root]);
            let mut seen = 0;
            while let Some(el) = queue.pop_front() {
                seen += 1;
                if seen > 6000 {
                    break;
                }
                if pick(&el) {
                    return Some(el);
                }
                if skip_documents && el.CurrentControlType().is_ok_and(|t| t == UIA_DocumentControlTypeId) {
                    continue;
                }
                let mut child = walker.GetFirstChildElement(&el).ok();
                while let Some(c) = child {
                    child = walker.GetNextSiblingElement(&c).ok();
                    queue.push_back(c);
                }
            }
            None
        }
    })
}

fn is_edit(el: &IUIAutomationElement) -> bool {
    // SAFETY: a property of a live element.
    unsafe { el.CurrentControlType() }.is_ok_and(|t| t == UIA_EditControlTypeId)
}

fn name_of(el: &IUIAutomationElement) -> String {
    // SAFETY: as above.
    unsafe { el.CurrentName() }.map(|b| b.to_string()).unwrap_or_default()
}

/// A browser's address bar: the edit named for addresses (Firefox also gives it an id). In
/// Chromium the page is not entered and the first edit outside it will do; Firefox shows its
/// own window as a document, so everything is searched and only the named edit is taken.
fn find_bar(top: isize, firefox: bool) -> Option<IUIAutomationElement> {
    let named = |el: &IUIAutomationElement| {
        // SAFETY: a property of a live element.
        let id = unsafe { el.CurrentAutomationId() }.map(|b| b.to_string()).unwrap_or_default();
        id == "urlbar-input" || (is_edit(el) && name_of(el).to_lowercase().contains("address"))
    };
    if firefox {
        return find_element(top, false, named);
    }
    find_element(top, true, named).or_else(|| find_element(top, true, is_edit))
}

/// The first elements of a window as UI Automation shows them, for a report of what is missing.
fn tree_sample(top: isize) -> String {
    let seen = std::cell::RefCell::new(Vec::new());
    let _ = find_element(top, false, |el| {
        let mut seen = seen.borrow_mut();
        // SAFETY: properties of a live element.
        let kind = unsafe { el.CurrentControlType() }.map_or(0, |t| t.0);
        // SAFETY: as above.
        let id = unsafe { el.CurrentAutomationId() }.map(|b| b.to_string()).unwrap_or_default();
        let interesting = seen.len() < 12 || kind == UIA_EditControlTypeId.0 || !id.is_empty();
        if interesting && seen.len() < 60 {
            let name: String = name_of(el).chars().take(24).collect();
            seen.push(format!("{kind}:{id}:{name}"));
        }
        false
    });
    seen.into_inner().join(" | ")
}

fn find_terminal(top: isize) -> Option<IUIAutomationElement> {
    find_element(top, true, |el| {
        // SAFETY: as above.
        unsafe { el.CurrentClassName() }.is_ok_and(|b| b.to_string() == "TermControl")
    })
}

fn value_of(el: &IUIAutomationElement) -> Option<String> {
    // SAFETY: COM calls on a live element; errors give `None`.
    unsafe {
        let pattern = el.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId).ok()?;
        pattern.CurrentValue().ok().map(|b| b.to_string())
    }
}

/// cmd's input line in Windows Terminal: the last line with text, after the `>` prompt. The
/// terminal gives lines without their trailing blanks, so a typed line gets its space back.
fn terminal_line(el: &IUIAutomationElement) -> Option<String> {
    // SAFETY: COM calls on a live element; errors give `None`.
    let text = unsafe {
        let pattern = el.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId).ok()?;
        pattern.DocumentRange().ok()?.GetText(-1).ok()?.to_string()
    };
    let line = text.lines().rev().map(str::trim_end).find(|l| !l.is_empty()).unwrap_or("");
    let typed = line.strip_prefix('>').unwrap_or(line);
    Some(if typed.is_empty() { String::new() } else { format!("{typed} ") })
}

/// Answers every request on a port of 127.0.0.1 with the test page: the sites the browsers
/// visit (`goviet.test` and the others are mapped to this machine).
fn serve_page() -> Option<u16> {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").ok()?;
    let port = listener.local_addr().ok()?.port();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            std::thread::spawn(move || {
                let mut request = [0u8; 4096];
                let _ = stream.read(&mut request);
                let body = include_str!("page.html");
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(body.as_bytes());
            });
        }
    });
    Some(port)
}

/// The sites typed into each address bar before the test, so the bar completes them inline.
/// `download` and `show`: English words a `w` turns Vietnamese while typed (`dow` → dơ),
/// completed inline from their first letters as in the owner's Thorium.
const SITES: [&str; 6] = ["goviet", "nguyen", "window", "vietnam", "download", "show"];

/// The window in front.
pub(crate) fn front() -> isize {
    // SAFETY: no arguments.
    unsafe { GetForegroundWindow() }.0 as isize
}

/// Brings `top` to the front; true when it is there.
fn bring_front(top: isize) -> bool {
    let target = hwnd(top);
    for attempt in 0..6 {
        if front() == top {
            return true;
        }
        // SAFETY: no arguments.
        let me = unsafe { GetCurrentThreadId() };
        // SAFETY: a dead window gives thread 0, skipped below.
        let other = unsafe { GetWindowThreadProcessId(GetForegroundWindow(), None) };
        // SAFETY: a failed attach is harmless and is undone below only when it succeeded.
        let attached = other != 0 && other != me && unsafe { AttachThreadInput(me, other, true) }.as_bool();
        if attempt >= 2 {
            // A tap of Alt lets this process move the foreground; Esc ends the menu mode it starts.
            typist::tap(typist::VK_MENU);
        }
        // SAFETY: only asks Windows to show a window in front.
        let _ = unsafe { BringWindowToTop(target) };
        // SAFETY: as above.
        let _ = unsafe { SetForegroundWindow(target) };
        if attached {
            // SAFETY: undoes the attach above.
            let _ = unsafe { AttachThreadInput(me, other, false) };
        }
        sleep(250);
        if attempt >= 2 && front() == top {
            typist::tap(typist::VK_ESCAPE);
            sleep(100);
        }
    }
    front() == top
}

impl Target {
    /// The top-level window, to check it is still in front.
    pub(crate) fn top(&self) -> isize {
        self.top
    }

    /// The text in the target now; `None` when it cannot be read (the window is gone).
    pub(crate) fn read(&self) -> Option<String> {
        match self.kind {
            Kind::Edit | Kind::Notepad => control_text(self.ctl),
            Kind::Rich => control_text(self.ctl).map(|t| t.replace('\r', "")),
            Kind::Web(field) => {
                let [a, b, _] = page_fields(&title_of(hwnd(self.top)))?;
                Some(if field == 0 { a } else { b })
            }
            Kind::Console => console_line(),
            Kind::Bar => value_of(self.uia.as_ref()?),
            Kind::Terminal => terminal_line(self.uia.as_ref()?),
        }
    }

    /// In front, with the keyboard in the right field.
    pub(crate) fn focus(&self) -> bool {
        if !bring_front(self.top) {
            return false;
        }
        if self.kind == Kind::Bar {
            // What a person presses to type an address.
            typist::ctrl(u16::from(b'L'));
            sleep(150);
            return true;
        }
        let Kind::Web(field) = self.kind else { return true };
        let want = if field == 0 { "a" } else { "b" };
        // In a full browser window (Firefox) the page says its field has the focus while the
        // keyboard is in the address bar: there the field is always clicked first.
        let mut click_first = self.must_120;
        for _ in 0..4 {
            if !click_first && page_fields(&title_of(hwnd(self.top))).is_some_and(|f| f[2] == want) {
                return true;
            }
            click_first = false;
            // A dropdown the address bar left open takes the click: Escape closes it first.
            typist::tap(typist::VK_ESCAPE);
            sleep(100);
            let mut client = RECT::default();
            let mut origin = POINT::default();
            // SAFETY: locals to fill; a dead window fails.
            let known = unsafe { GetClientRect(hwnd(self.top), &raw mut client) }.is_ok()
                // SAFETY: as above.
                && unsafe { ClientToScreen(hwnd(self.top), &raw mut origin) }.as_bool();
            if !known {
                return false;
            }
            let y = if field == 0 { client.bottom * 3 / 10 } else { client.bottom * 3 / 4 };
            // SAFETY: only moves the pointer.
            let _ = unsafe { SetCursorPos(origin.x + client.right / 2, origin.y + y) };
            sleep(60);
            typist::click();
            sleep(250);
        }
        page_fields(&title_of(hwnd(self.top))).is_some_and(|f| f[2] == want)
    }

    /// Empties the target (it must be in front); true when it reads empty after.
    pub(crate) fn clear(&self) -> bool {
        for _ in 0..3 {
            match self.kind {
                Kind::Edit | Kind::Rich | Kind::Notepad => {
                    let _ = ask(self.ctl, WM_SETTEXT, 0, w!("").as_ptr() as isize);
                }
                Kind::Web(_) => typist::tap(typist::VK_F8),
                Kind::Console | Kind::Terminal => typist::tap(typist::VK_ESCAPE),
                Kind::Bar => {
                    typist::ctrl(u16::from(b'L'));
                    typist::tap(typist::VK_DELETE);
                }
            }
            let end = Instant::now() + Duration::from_millis(800);
            while Instant::now() < end {
                if self.read().is_some_and(|t| t.is_empty()) {
                    return true;
                }
                sleep(25);
            }
            if self.kind == Kind::Notepad {
                typist::ctrl(u16::from(b'A'));
                typist::tap(typist::VK_DELETE);
            }
        }
        self.read().is_some_and(|t| t.is_empty())
    }
}

/// `arke.exe --ime-selftest-host <file>`: the EDIT and RichEdit windows, in a process of their
/// own. Writes their handles to `file` and lives until it is killed.
pub(crate) fn run_host(file: Option<String>) -> ExitCode {
    // SAFETY: a system library by name; without it the RichEdit class is missing and the window
    // below is not made.
    let _ = unsafe { LoadLibraryW(w!("Msftedit.dll")) };
    let make = |class: PCWSTR, y: i32| {
        // SAFETY: a system window class and static strings. 0x44: multiline, scrolling as it grows.
        let made = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class,
                PCWSTR::null(),
                WS_OVERLAPPEDWINDOW | WS_VISIBLE | WINDOW_STYLE(0x0044),
                60, y, 640, 200, None, None, None, None,
            )
        };
        made.map_or(0, |h| h.0 as isize)
    };
    let edit = make(w!("EDIT"), 40);
    let rich = make(w!("RICHEDIT50W"), 260);
    if let Some(file) = file {
        let _ = std::fs::write(file, format!("edit={edit}\nrich={rich}\nend\n"));
    }
    let mut message = MSG::default();
    // SAFETY: `message` is a local; the loop ends with the process.
    while unsafe { GetMessageW(&raw mut message, None, 0, 0) }.0 > 0 {
        // SAFETY: a message just received.
        let _ = unsafe { TranslateMessage(&raw const message) };
        // SAFETY: as above.
        unsafe { DispatchMessageW(&raw const message) };
    }
    ExitCode::SUCCESS
}

fn open_host(dir: &Path, stage: &mut Stage) {
    let Ok(exe) = std::env::current_exe() else {
        stage.missing.push("EDIT and RichEdit: no path of this exe".into());
        return;
    };
    // Under another name, so the IME does not take the windows for Arke's own.
    let copy = dir.join("ime-selftest-host.exe");
    let program = if std::fs::copy(&exe, &copy).is_ok() { copy } else { exe };
    let file = dir.join("host.txt");
    let _ = std::fs::remove_file(&file);
    match Command::new(&program).arg(super::HOST_ARG).arg(&file).spawn() {
        Ok(child) => stage.children.push(child),
        Err(err) => {
            stage.missing.push(format!("EDIT and RichEdit: the host did not start ({err})"));
            return;
        }
    }
    let text = wait_for(20, || std::fs::read_to_string(&file).ok().filter(|t| t.contains("end")));
    let handle = |key: &str| {
        text.as_deref()?
            .lines()
            .find_map(|l| l.strip_prefix(key)?.strip_prefix('=')?.parse::<isize>().ok())
            .filter(|&h| h != 0)
    };
    for (name, kind, key) in [("EDIT", Kind::Edit, "edit"), ("RichEdit", Kind::Rich, "rich")] {
        match handle(key) {
            Some(h) => stage.targets.push(Target { name, kind, gate: true, top: h, ctl: h, batch: 10, still_ms: 150, must_120: false, uia: None }),
            None => stage.missing.push(format!("{name}: the host made no window")),
        }
    }
}

fn open_notepad(stage: &mut Stage) {
    let before = top_windows();
    if let Err(err) = Command::new("notepad.exe").spawn() {
        stage.missing.push(format!("Notepad: did not start ({err})"));
        return;
    }
    let found = wait_for(20, || {
        top_windows().into_iter().find(|h| !before.contains(h) && class_of(hwnd(*h)) == "Notepad")
    });
    let Some(top) = found else {
        stage.missing.push("Notepad: no window in 20 s".into());
        return;
    };
    stage.kill.push(top);
    let ctl = wait_for(10, || {
        child_windows(top).into_iter().find(|&c| matches!(class_of(hwnd(c)).as_str(), "Edit" | "RichEditD2DPT"))
    });
    match ctl {
        Some(ctl) => stage.targets.push(Target {
            name: "Notepad",
            kind: Kind::Notepad,
            gate: false,
            top,
            ctl,
            batch: 10,
            still_ms: 200,
            must_120: false,
            uia: None,
        }),
        None => {
            let classes: Vec<String> = child_windows(top).into_iter().map(|c| class_of(hwnd(c))).collect();
            stage.missing.push(format!("Notepad: no text control among {classes:?}"));
        }
    }
}

fn browser_exe() -> Option<PathBuf> {
    let roots = ["ProgramFiles(x86)", "ProgramFiles", "LOCALAPPDATA"];
    let tails = [r"Microsoft\Edge\Application\msedge.exe", r"Google\Chrome\Application\chrome.exe"];
    tails
        .iter()
        .flat_map(|tail| roots.iter().map(move |root| (root, tail)))
        .filter_map(|(root, tail)| Some(PathBuf::from(std::env::var_os(root)?).join(tail)))
        .find(|p| p.is_file())
}

fn open_browser(dir: &Path, stage: &mut Stage) {
    let Some(exe) = browser_exe() else {
        stage.missing.push("browser: neither Edge nor Chrome is installed".into());
        return;
    };
    let page = dir.join("ime-page.html");
    if std::fs::write(&page, include_str!("page.html")).is_err() {
        stage.missing.push("browser: the page could not be written".into());
        return;
    }
    let url = format!("file:///{}", page.to_string_lossy().replace('\\', "/").replace(' ', "%20"));
    let profile = dir.join("browser-profile");
    let spawned = Command::new(&exe)
        .arg(format!("--user-data-dir={}", profile.display()))
        .args([
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-sync",
            "--disable-extensions",
            "--disable-features=Translate,msEdgeSidebarV2",
            "--window-position=80,60",
            "--window-size=760,460",
        ])
        .arg(format!("--app={url}"))
        .spawn();
    match spawned {
        Ok(child) => {
            stage.children.push(child);
        }
        Err(err) => {
            stage.missing.push(format!("browser: {} did not start ({err})", exe.display()));
            return;
        }
    }
    let found = wait_for(45, || {
        top_windows().into_iter().find(|&h| page_fields(&title_of(hwnd(h))).is_some())
    });
    let Some(top) = found else {
        let chrome: Vec<String> = top_windows()
            .into_iter()
            .filter(|&h| class_of(hwnd(h)).starts_with("Chrome_"))
            .map(|h| title_of(hwnd(h)))
            .collect();
        stage.missing.push(format!("browser: the page's window did not appear in 45 s (browser windows: {chrome:?})"));
        return;
    };
    stage.kill.push(top);
    let name = exe.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
    let (plain, bar) = if name == "msedge" { ("Edge input", "Edge address-bar") } else { ("Chrome input", "Chrome address-bar") };
    for (name, field) in [(plain, 0), (bar, 1)] {
        stage.targets.push(Target { name, kind: Kind::Web(field), gate: false, top, ctl: top, batch: 8, still_ms: 350, must_120: false, uia: None });
    }
}

fn open_console(stage: &mut Stage) {
    let before = top_windows();
    // conhost by name: the classic console, whatever the default terminal is.
    match Command::new("conhost.exe").args(["cmd.exe", "/q", "/k", "prompt $G"]).spawn() {
        Ok(child) => {
            stage.children.push(child);
        }
        Err(err) => {
            stage.missing.push(format!("console: conhost did not start ({err})"));
            return;
        }
    }
    let found = wait_for(15, || {
        top_windows().into_iter().find(|h| !before.contains(h) && class_of(hwnd(*h)) == "ConsoleWindowClass")
    });
    let Some(top) = found else {
        stage.missing.push("console: no console window in 15 s".into());
        return;
    };
    // A console window answers with the process using it (cmd), which is what AttachConsole wants.
    let pid = pid_of(hwnd(top));
    stage.kill.push(top);
    // SAFETY: lets go of a console this process may hold; failing without one is fine.
    let _ = unsafe { FreeConsole() };
    // SAFETY: a process id; failure is reported.
    if let Err(err) = unsafe { AttachConsole(pid) } {
        stage.missing.push(format!("console: cannot attach to cmd's console ({err})"));
        return;
    }
    stage.console = true;
    if wait_for(5, || console_line().filter(String::is_empty)).is_none() {
        stage.missing.push(format!("console: the prompt is not readable (line {:?})", console_line()));
        return;
    }
    stage.targets.push(Target { name: "cmd (conhost)", kind: Kind::Console, gate: false, top, ctl: top, batch: 6, still_ms: 250, must_120: false, uia: None });
}

/// Chrome, Edge or Firefox as a person runs it, on the test page of a mapped site.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Browser {
    Chrome,
    Edge,
    Firefox,
}

fn installed(tails: &[&str]) -> Option<PathBuf> {
    let roots = ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"];
    tails
        .iter()
        .flat_map(|tail| roots.iter().map(move |root| (root, tail)))
        .filter_map(|(root, tail)| Some(PathBuf::from(std::env::var_os(root)?).join(tail)))
        .find(|p| p.is_file())
}

/// Visits the sites by typing their addresses (which is what makes a bar complete them), then
/// says whether the bar completes `g`.
fn seed_bar(target: &Target, port: u16) -> String {
    for site in SITES.iter().chain(&SITES[..1]) {
        if !target.focus() {
            return "the window did not come to the front".into();
        }
        if let Ok(strokes) = typist::strokes(&format!("{site}.test:{port}/")) {
            typist::type_strokes(&strokes, typist::BURST);
        }
        sleep(300);
        typist::tap(typist::VK_RETURN);
        sleep(1800);
    }
    if !(target.focus() && target.clear()) {
        return "the bar could not be emptied".into();
    }
    typist::tap(u16::from(b'G'));
    sleep(900);
    let shown = target.read().unwrap_or_default();
    let _ = target.clear();
    if shown.len() > 1 && shown.to_lowercase().starts_with('g') {
        format!("completes inline: after \"g\" it shows {shown:?}")
    } else {
        format!("does NOT complete inline here (after \"g\" it shows {shown:?}), so only the plain bar is tested")
    }
}

fn open_real_browser(dir: &Path, stage: &mut Stage, which: Browser, port: u16) {
    let (label, bar_name, exe) = match which {
        Browser::Chrome => ("Chrome", "Chrome address bar", installed(&[r"Google\Chrome\Application\chrome.exe"])),
        Browser::Edge => ("Edge", "Edge address bar", installed(&[r"Microsoft\Edge\Application\msedge.exe"])),
        Browser::Firefox => ("Firefox", "Firefox address bar", installed(&[r"Mozilla Firefox\firefox.exe"])),
    };
    let Some(exe) = exe else {
        stage.missing.push(format!("{bar_name}: {label} is not installed"));
        return;
    };
    let profile = dir.join(format!("{}-profile", label.to_lowercase()));
    let _ = std::fs::create_dir_all(&profile);
    let url = format!("http://{}.test:{port}/", SITES[0]);
    let before = top_windows();
    let mut command = Command::new(&exe);
    if which == Browser::Firefox {
        let sites: Vec<String> = SITES.iter().map(|s| format!("{s}.test")).collect();
        let prefs = [
            ("network.dns.localDomains", format!("\"{}\"", sites.join(","))),
            ("browser.shell.checkDefaultBrowser", "false".into()),
            ("browser.aboutwelcome.enabled", "false".into()),
            ("browser.startup.homepage_override.mstone", "\"ignore\"".into()),
            ("startup.homepage_welcome_url", "\"\"".into()),
            ("startup.homepage_welcome_url.additional", "\"\"".into()),
            ("datareporting.policy.dataSubmissionEnabled", "false".into()),
            ("datareporting.policy.firstRunURL", "\"\"".into()),
            ("toolkit.telemetry.reportingpolicy.firstRun", "false".into()),
            ("browser.tabs.warnOnClose", "false".into()),
            ("browser.sessionstore.resume_from_crash", "false".into()),
            ("browser.urlbar.autoFill", "true".into()),
            ("browser.urlbar.suggest.searches", "false".into()),
            ("browser.urlbar.suggest.quicksuggest.sponsored", "false".into()),
            ("app.update.auto", "false".into()),
            ("accessibility.force_disabled", "0".into()),
            // The first-run "Welcome to Firefox / terms of use" dialog covers the window.
            ("termsofuse.bypassNotification", "true".into()),
            ("termsofuse.acceptedVersion", "99".into()),
            ("termsofuse.acceptedDate", "\"1765000000000\"".into()),
            ("browser.preonboarding.enabled", "false".into()),
            ("trailhead.firstrun.didSeeAboutWelcome", "true".into()),
        ];
        let text: String = prefs.iter().map(|(k, v)| format!("user_pref(\"{k}\", {v});\n")).collect();
        let _ = std::fs::write(profile.join("user.js"), text);
        // The same by policy, on a CI runner only (it writes next to Firefox itself).
        if std::env::var_os("CI").is_some()
            && let Some(folder) = exe.parent()
        {
            let _ = std::fs::create_dir_all(folder.join("distribution"));
            let _ = std::fs::write(
                folder.join("distribution").join("policies.json"),
                r#"{"policies":{"SkipTermsOfUse":true,"DontCheckDefaultBrowser":true,"OverrideFirstRunPage":"","OverridePostUpdatePage":"","UserMessaging":{"SkipOnboarding":true}}}"#,
            );
        }
        command.arg("-profile").arg(&profile).args(["-no-remote", "-new-instance", "-width", "820", "-height", "520"]).arg(&url);
    } else {
        command
            .arg(format!("--user-data-dir={}", profile.display()))
            .args([
                "--no-first-run",
                "--no-default-browser-check",
                "--disable-sync",
                "--disable-extensions",
                "--disable-search-engine-choice-screen",
                "--force-renderer-accessibility",
                "--host-resolver-rules=MAP *.test 127.0.0.1",
                "--disable-features=Translate,msEdgeSidebarV2",
                "--window-position=120,40",
                "--window-size=820,520",
            ])
            .arg(&url);
    }
    match command.spawn() {
        Ok(child) => {
            stage.children.push(child);
        }
        Err(err) => {
            stage.missing.push(format!("{bar_name}: {} did not start ({err})", exe.display()));
            return;
        }
    }
    let found = wait_for(60, || {
        top_windows().into_iter().find(|&h| !before.contains(&h) && page_fields(&title_of(hwnd(h))).is_some())
    });
    let Some(top) = found else {
        let new: Vec<String> = top_windows().into_iter().filter(|h| !before.contains(h)).map(|h| title_of(hwnd(h))).collect();
        stage.missing.push(format!("{bar_name}: the page's window did not appear in 60 s (new windows: {new:?})"));
        return;
    };
    stage.kill.push(top);
    sleep(1500);
    if which == Browser::Firefox {
        stage.targets.push(Target {
            name: "Firefox input",
            kind: Kind::Web(0),
            gate: false,
            must_120: true,
            uia: None,
            top,
            ctl: top,
            batch: 8,
            still_ms: 350,
        });
    }
    let Some(element) = wait_for(20, || find_bar(top, which == Browser::Firefox)) else {
        stage.missing.push(format!("{bar_name}: UI Automation shows no address bar (it shows: {})", tree_sample(top)));
        return;
    };
    let bar = Target {
        name: bar_name,
        kind: Kind::Bar,
        gate: false,
        must_120: true,
        uia: Some(element.clone()),
        top,
        ctl: top,
        batch: 1,
        still_ms: 400,
    };
    stage.notes.push(format!("{bar_name} (UIA name {:?}) {}", name_of(&element), seed_bar(&bar, port)));
    // Before the page's input, which shares the window.
    let at = stage.targets.iter().position(|t| t.name == "Firefox input").unwrap_or(stage.targets.len());
    stage.targets.insert(at, bar);
}

fn open_terminal(stage: &mut Stage) {
    let before = top_windows();
    match Command::new("wt.exe").args(["-w", "new", "nt", "cmd.exe", "/q", "/k", "prompt $G"]).spawn() {
        Ok(child) => stage.children.push(child),
        Err(err) => {
            stage.missing.push(format!("Windows Terminal: wt.exe did not start, it is not installed here ({err})"));
            return;
        }
    }
    let found = wait_for(30, || {
        top_windows()
            .into_iter()
            .find(|h| !before.contains(h) && class_of(hwnd(*h)) == "CASCADIA_HOSTING_WINDOW_CLASS")
    });
    let Some(top) = found else {
        stage.missing.push("Windows Terminal: no window in 30 s".into());
        return;
    };
    stage.terminal = Some(top);
    let Some(element) = wait_for(15, || find_terminal(top)) else {
        stage.missing.push("Windows Terminal: UI Automation shows no terminal control".into());
        return;
    };
    sleep(1500);
    stage.targets.push(Target {
        name: "cmd (Windows Terminal)",
        kind: Kind::Terminal,
        gate: false,
        must_120: true,
        uia: Some(element),
        top,
        ctl: top,
        batch: 6,
        still_ms: 350,
    });
}

impl Stage {
    /// Opens every target that can be opened here. Files go into `dir`.
    pub(crate) fn open(dir: &Path) -> Self {
        let mut stage = Self { targets: Vec::new(), missing: Vec::new(), notes: Vec::new(), children: Vec::new(), kill: Vec::new(), terminal: None, console: false };
        open_host(dir, &mut stage);
        open_notepad(&mut stage);
        open_browser(dir, &mut stage);
        open_console(&mut stage);
        match serve_page() {
            Some(port) => {
                for which in [Browser::Chrome, Browser::Edge, Browser::Firefox] {
                    open_real_browser(dir, &mut stage, which, port);
                }
            }
            None => stage.missing.push("address bars: no local port for the test sites".into()),
        }
        open_terminal(&mut stage);
        sleep(500);
        stage
    }

    /// Ends every process started for the test.
    pub(crate) fn close(&mut self) {
        if self.console {
            // SAFETY: lets go of cmd's console.
            let _ = unsafe { FreeConsole() };
            self.console = false;
        }
        if let Some(top) = self.terminal.take() {
            if bring_front(top) {
                typist::tap(typist::VK_ESCAPE);
                if let Ok(strokes) = typist::strokes("exit") {
                    typist::type_strokes(&strokes, typist::BURST);
                }
                typist::tap(typist::VK_RETURN);
                sleep(500);
            }
            // SAFETY: only posts a message; a closed window makes it fail.
            let _ = unsafe { PostMessageW(Some(hwnd(top)), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        }
        let pids: Vec<u32> = self.kill.drain(..).map(|h| pid_of(hwnd(h))).collect();
        for pid in pids.into_iter().filter(|&p| p != 0 && p != std::process::id()) {
            let _ = Command::new("taskkill").args(["/F", "/T", "/PID", &pid.to_string()]).output();
        }
        for mut child in self.children.drain(..) {
            let _ = child.kill();
            let _ = child.wait();
        }
        self.targets.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::page_fields;

    #[test]
    fn the_page_title_gives_both_fields_and_the_focus() {
        let got = page_fields("<<g\u{f5}\u{b7}vi\u{1ec7}t\u{b7}>><<>><<a>> - Microsoft Edge");
        assert_eq!(got, Some(["g\u{f5} vi\u{1ec7}t ".to_string(), String::new(), "a".to_string()]));
        assert_eq!(page_fields("ime-page.html"), None);
        assert_eq!(page_fields("<<a>><<b"), None);
    }
}
