//! What the system knows about Arke's process: CPU, I/O, faults, memory, and each thread's CPU
//! and context switches by name. Sampled every 200 ms, so threads that end still count.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use windows_sys::Wdk::System::SystemInformation::NtQuerySystemInformation;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::Win32::System::Ioctl::{FSCTL_LOCK_VOLUME, FSCTL_UNLOCK_VOLUME};
use windows_sys::Win32::System::ProcessStatus::K32EmptyWorkingSet;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Copy, Default, Debug)]
pub struct Snapshot {
    pub cpu: f64,
    pub read: u64,
    pub write: u64,
    pub faults: u32,
    pub hard: u32,
    pub private: u64,
    pub working: u64,
    pub threads: u32,
}

#[derive(Clone, Default, Debug)]
pub struct State {
    pub main: Snapshot,
    /// CPU seconds and context switches by thread name, ended threads included.
    pub threads: BTreeMap<String, (f64, u64)>,
    pub children_cpu: f64,
    pub peak_private: u64,
}

pub struct Sampler {
    state: Arc<Mutex<Inner>>,
    stop: Arc<AtomicBool>,
    pid: u32,
}

#[derive(Default)]
struct Inner {
    main: Snapshot,
    peak_private: u64,
    seen: HashMap<(u32, i64), (String, f64, u64)>,
    children: HashMap<u32, f64>,
}

impl Sampler {
    pub fn start(pid: u32) -> Self {
        let state = Arc::new(Mutex::new(Inner::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let (s, f) = (state.clone(), stop.clone());
        std::thread::spawn(move || {
            while !f.load(Ordering::Relaxed) {
                sample(pid, &s);
                std::thread::sleep(Duration::from_millis(200));
            }
        });
        Self { state, stop, pid }
    }

    pub fn now(&self) -> State {
        sample(self.pid, &self.state);
        let inner = self.state.lock().unwrap();
        // The process's first thread is the UI thread.
        let first = inner.seen.keys().map(|k| k.1).min();
        let mut threads: BTreeMap<String, (f64, u64)> = BTreeMap::new();
        for (key, (name, cpu, switches)) in &inner.seen {
            let name = if Some(key.1) == first { "main (UI)".to_owned() } else { name.clone() };
            let row = threads.entry(name).or_default();
            row.0 += cpu;
            row.1 += switches;
        }
        State {
            main: inner.main,
            threads,
            children_cpu: inner.children.values().sum(),
            peak_private: inner.peak_private,
        }
    }
}

impl Drop for Sampler {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn sample(pid: u32, state: &Mutex<Inner>) {
    let mut buf: Vec<u64> = vec![0; 1 << 18];
    let mut need = 0u32;
    // SAFETY: the buffer is as long as said; 5 is SystemProcessInformation.
    let status = unsafe {
        NtQuerySystemInformation(5, buf.as_mut_ptr().cast(), (buf.len() * 8) as u32, &mut need)
    };
    if status != 0 {
        return;
    }
    let base = buf.as_ptr().cast::<u8>();
    let mut at = 0usize;
    let mut inner = state.lock().unwrap();
    loop {
        // SAFETY: the records are laid out as SYSTEM_PROCESS_INFORMATION on x64 (offsets below),
        // chained by the first field, all inside the buffer.
        unsafe {
            let p = base.add(at);
            let u32_at = |o: usize| p.add(o).cast::<u32>().read_unaligned();
            let i64_at = |o: usize| p.add(o).cast::<i64>().read_unaligned();
            let id = i64_at(80) as u32;
            let parent = i64_at(88) as u32;
            let cpu = (i64_at(40) + i64_at(48)) as f64 / 1e7;
            if id == pid {
                let n = u32_at(4);
                inner.main = Snapshot {
                    cpu,
                    faults: u32_at(128),
                    hard: u32_at(16),
                    working: i64_at(144) as u64,
                    private: i64_at(200) as u64,
                    read: i64_at(232) as u64,
                    write: i64_at(240) as u64,
                    threads: n,
                };
                inner.peak_private = inner.peak_private.max(i64_at(200) as u64);
                for i in 0..n as usize {
                    let t = 256 + i * 80;
                    let cpu = (i64_at(t) + i64_at(t + 8)) as f64 / 1e7;
                    let created = i64_at(t + 16);
                    let tid = i64_at(t + 48) as u32;
                    let switches = u64::from(u32_at(t + 64));
                    let row = inner
                        .seen
                        .entry((tid, created))
                        .or_insert_with(|| (String::new(), 0.0, 0));
                    if row.0.is_empty() || row.0 == "(no name)" {
                        row.0 = thread_name(tid);
                    }
                    row.1 = cpu;
                    row.2 = switches;
                }
            } else if parent == pid {
                inner.children.insert(id, cpu);
            }
            let next = u32_at(0) as usize;
            if next == 0 {
                break;
            }
            at += next;
        }
    }
}

fn thread_name(tid: u32) -> String {
    // SAFETY: the handle is closed here; the few bytes of the name are left to the process.
    unsafe {
        let h = OpenThread(THREAD_QUERY_LIMITED_INFORMATION, 0, tid);
        if h.is_null() {
            return "(no name)".into();
        }
        let mut raw: *mut u16 = std::ptr::null_mut();
        let mut name = String::new();
        if GetThreadDescription(h, &mut raw) >= 0 && !raw.is_null() {
            let mut len = 0usize;
            while *raw.add(len) != 0 {
                len += 1;
            }
            name = String::from_utf16_lossy(std::slice::from_raw_parts(raw, len));
        }
        CloseHandle(h);
        if name.is_empty() { "(no name)".into() } else { name }
    }
}

/// Takes the process's pages out of its working set, as Windows does when memory is short.
pub fn trim(pid: u32) {
    // SAFETY: the handle is closed here.
    unsafe {
        let h = OpenProcess(PROCESS_SET_QUOTA | PROCESS_QUERY_INFORMATION, 0, pid);
        if !h.is_null() {
            K32EmptyWorkingSet(h);
            CloseHandle(h);
        }
    }
}

/// Asks for a lock on the volume and gives it back at once if granted. Whether it was refused.
pub fn try_lock_volume(path: &str) -> String {
    let wide: Vec<u16> = path.encode_utf16().chain([0]).collect();
    let (from, to) = (std::ptr::null(), std::ptr::null_mut());
    // SAFETY: a volume handle closed here; the control codes take no buffers.
    unsafe {
        let h = CreateFileW(
            wide.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null(),
            OPEN_EXISTING,
            0,
            std::ptr::null_mut(),
        );
        if h == INVALID_HANDLE_VALUE {
            return format!("no volume ({})", GetLastError());
        }
        let mut n = 0u32;
        let none = std::ptr::null_mut();
        let ok = DeviceIoControl(h, FSCTL_LOCK_VOLUME, from, 0, to, 0, &mut n, none);
        if ok != 0 {
            DeviceIoControl(h, FSCTL_UNLOCK_VOLUME, from, 0, to, 0, &mut n, none);
        }
        CloseHandle(h);
        (ok == 0).to_string()
    }
}

struct Find(u32, usize);

unsafe extern "system" fn each(h: HWND, l: LPARAM) -> BOOL {
    // SAFETY: l is the Find of `close_windows`, alive for the whole enumeration.
    unsafe {
        let find = &mut *(l as *mut Find);
        let mut owner = 0u32;
        GetWindowThreadProcessId(h, &mut owner);
        let tool = GetWindowLongPtrW(h, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW != 0;
        if owner == find.0 && IsWindowVisible(h) != 0 && !tool {
            PostMessageW(h, WM_CLOSE, 0, 0);
            find.1 += 1;
        }
    }
    1
}

/// Closes the process's visible windows as Alt+F4 would; how many.
pub fn close_windows(pid: u32) -> usize {
    let mut find = Find(pid, 0);
    // SAFETY: the callback only uses `find` during the call.
    unsafe { EnumWindows(Some(each), (&raw mut find) as isize) };
    find.1
}

struct Seen(u32, Vec<(bool, i32, i32)>);

unsafe extern "system" fn note(h: HWND, l: LPARAM) -> BOOL {
    // SAFETY: l is the Seen of `visible_windows`, alive for the whole enumeration.
    unsafe {
        let seen = &mut *(l as *mut Seen);
        let mut owner = 0u32;
        GetWindowThreadProcessId(h, &mut owner);
        let mut r: RECT = std::mem::zeroed();
        GetWindowRect(h, &mut r);
        let (w, height) = (r.right - r.left, r.bottom - r.top);
        if owner == seen.0 && IsWindowVisible(h) != 0 && w > 60 && height > 30 {
            let tool = GetWindowLongPtrW(h, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW != 0;
            seen.1.push((tool, w, height));
        }
    }
    1
}

/// The process's visible windows of some size: tool window or not, width, height.
pub fn visible_windows(pid: u32) -> Vec<(bool, i32, i32)> {
    let mut seen = Seen(pid, Vec::new());
    // SAFETY: the callback only uses `seen` during the call.
    unsafe { EnumWindows(Some(note), (&raw mut seen) as isize) };
    seen.1
}

pub fn app_windows(pid: u32) -> usize {
    visible_windows(pid).iter().filter(|w| !w.0).count()
}

struct Center(u32, Option<(i32, i32)>);

unsafe extern "system" fn center_of(h: HWND, l: LPARAM) -> BOOL {
    // SAFETY: l is the Center of `app_window_center`, alive for the whole enumeration.
    unsafe {
        let found = &mut *(l as *mut Center);
        let mut owner = 0u32;
        GetWindowThreadProcessId(h, &mut owner);
        let tool = GetWindowLongPtrW(h, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW != 0;
        if owner == found.0 && IsWindowVisible(h) != 0 && !tool && found.1.is_none() {
            let mut r: RECT = std::mem::zeroed();
            GetWindowRect(h, &mut r);
            SetForegroundWindow(h);
            found.1 = Some(((r.left + r.right) / 2, (r.top + r.bottom) / 2 + 40));
        }
    }
    1
}

/// The middle of the process's first app window, brought to the front.
pub fn app_window_center(pid: u32) -> Option<(i32, i32)> {
    let mut found = Center(pid, None);
    // SAFETY: the callback only uses `found` during the call.
    unsafe { EnumWindows(Some(center_of), (&raw mut found) as isize) };
    found.1
}
