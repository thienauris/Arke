//! System actions: lock, sleep, restart, shut down, sign out, empty the Recycle Bin, dark/light
//! mode. Ported from Tinycast (owner's own project) `native.go` and the system items of
//! `palette.go`. "Start with Windows" is the app's own setting and isn't here.

/// One system action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SysAction {
    /// Lock the PC.
    Lock,
    /// Suspend.
    Sleep,
    /// Restart (asks first).
    Restart,
    /// Shut down (asks first).
    Shutdown,
    /// Sign out (asks first).
    SignOut,
    /// Empty the Recycle Bin (Windows asks).
    EmptyRecycleBin,
    /// Switch between light and dark theme.
    ToggleDark,
    /// Open Night Light settings.
    NightLight,
}

impl SysAction {
    /// In the order Tinycast lists them.
    pub(crate) const ALL: &'static [Self] = &[
        Self::Lock,
        Self::Sleep,
        Self::Restart,
        Self::Shutdown,
        Self::SignOut,
        Self::EmptyRecycleBin,
        Self::ToggleDark,
        Self::NightLight,
    ];

    /// Stable id.
    pub(crate) const fn id(self) -> &'static str {
        match self {
            Self::Lock => "lock khoa may",
            Self::Sleep => "sleep ngu",
            Self::Restart => "restart",
            Self::Shutdown => "shutdown",
            Self::SignOut => "signout",
            Self::EmptyRecycleBin => "recyclebin",
            Self::ToggleDark => "darkmode",
            Self::NightLight => "nightlight",
        }
    }

    /// Shown title.
    pub(crate) const fn title(self) -> &'static str {
        match self {
            Self::Lock => "Lock",
            Self::Sleep => "Sleep",
            Self::Restart => "Restart",
            Self::Shutdown => "Shut down",
            Self::SignOut => "Sign out",
            Self::EmptyRecycleBin => "Empty Recycle Bin",
            Self::ToggleDark => "Toggle light / dark mode",
            Self::NightLight => "Night light",
        }
    }

    /// Search words.
    pub(crate) const fn keywords(self) -> &'static str {
        match self {
            Self::Lock => "lock khoa may",
            Self::Sleep => "sleep ngu",
            Self::Restart => "restart reboot khoi dong lai",
            Self::Shutdown => "shutdown power off tat may",
            Self::SignOut => "sign out log off dang xuat",
            Self::EmptyRecycleBin => "empty recycle bin trash don thung rac",
            Self::ToggleDark => "toggle dark mode light theme doi sang toi",
            Self::NightLight => "night light den ngu anh sang xanh blue light loc mat",
        }
    }

    /// The question asked before running, for the actions that lose work.
    pub(crate) const fn confirm(self) -> Option<&'static str> {
        match self {
            Self::Restart => Some("Restart this PC?"),
            Self::Shutdown => Some("Shut down this PC?"),
            Self::SignOut => Some("Sign out?"),
            _ => None,
        }
    }

    /// Arguments of `shutdown.exe` for the actions it does.
    pub(crate) const fn shutdown_args(self) -> Option<&'static [&'static str]> {
        match self {
            Self::Restart => Some(&["/r", "/t", "0"]),
            Self::Shutdown => Some(&["/s", "/t", "0"]),
            Self::SignOut => Some(&["/l"]),
            _ => None,
        }
    }
}

/// Pure: the light-theme value after a toggle. A missing or unreadable value counts as light, so
/// the first toggle goes dark.
pub(crate) const fn toggled_light(current: Option<u32>) -> u32 {
    match current {
        Some(1) | None => 0,
        Some(_) => 1,
    }
}

/// Runs the action. For the three that ask first, the caller confirms (see
/// [`SysAction::confirm`]) and calls this after "Yes". Never blocks the caller for long.
#[cfg(windows)]
pub(crate) fn run(action: SysAction) {
    if let Some(args) = action.shutdown_args() {
        shutdown(args);
        return;
    }
    match action {
        SysAction::Lock => sys::lock(),
        SysAction::Sleep => {
            // SetSuspendState blocks until the PC wakes up.
            std::thread::spawn(sys::sleep);
        }
        SysAction::EmptyRecycleBin => {
            // Windows asks for confirmation itself and the call waits for the answer.
            std::thread::spawn(sys::empty_recycle_bin);
        }
        SysAction::ToggleDark => sys::toggle_dark_mode(),
        SysAction::NightLight => open_target("ms-settings:nightlight"),
        SysAction::Restart | SysAction::Shutdown | SysAction::SignOut => {}
    }
}

/// `shutdown.exe` hidden.
#[cfg(windows)]
pub(crate) fn shutdown(args: &[&str]) {
    use std::os::windows::process::CommandExt;
    let spawned = std::process::Command::new("shutdown.exe")
        .args(args)
        .creation_flags(0x0800_0000)
        .spawn();
    if let Err(err) = spawned {
        log::warn!("shutdown.exe: {err}");
    }
}

/// Opens a file, folder, URL, `shell:` or `ms-settings:` target as Explorer would.
#[cfg(windows)]
pub(crate) fn open_target(target: &str) {
    let spawned = {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("cmd.exe")
            .raw_arg(format!("/d /c start \"\" \"{target}\""))
            .creation_flags(0x0800_0000)
            .spawn()
    };
    if let Err(err) = spawned {
        log::warn!("open {target}: {err}");
    }
}

/// A Yes/No box on top of everything; blocks, so call it off the UI thread.
#[cfg(windows)]
pub(crate) fn confirm(question: &str) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        IDOK, MB_ICONWARNING, MB_OKCANCEL, MB_SETFOREGROUND, MB_TOPMOST, MessageBoxW,
    };
    use windows::core::{HSTRING, PCWSTR};
    let text = HSTRING::from(question);
    let title = HSTRING::from("Arke");
    // SAFETY: both strings outlive the call; no owner window.
    let answer = unsafe {
        MessageBoxW(
            None,
            PCWSTR(text.as_ptr()),
            PCWSTR(title.as_ptr()),
            MB_OKCANCEL | MB_ICONWARNING | MB_TOPMOST | MB_SETFOREGROUND,
        )
    };
    answer == IDOK
}

/// A note box that doesn't wait for the caller to care; blocks, so call it off the UI thread.
#[cfg(windows)]
pub(crate) fn notify(text: &str) {
    use windows::Win32::UI::WindowsAndMessaging::{
        MB_ICONINFORMATION, MB_OK, MB_SETFOREGROUND, MB_TOPMOST, MessageBoxW,
    };
    use windows::core::{HSTRING, PCWSTR};
    let text = HSTRING::from(text);
    let title = HSTRING::from("Arke");
    // SAFETY: both strings outlive the call; no owner window.
    let _ = unsafe {
        MessageBoxW(
            None,
            PCWSTR(text.as_ptr()),
            PCWSTR(title.as_ptr()),
            MB_OK | MB_ICONINFORMATION | MB_TOPMOST | MB_SETFOREGROUND,
        )
    };
}

#[cfg(windows)]
mod sys {
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::System::Power::SetSuspendState;
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_DWORD, REG_VALUE_TYPE,
        RegCloseKey, RegCreateKeyExW, REG_OPTION_NON_VOLATILE, RegQueryValueExW, RegSetValueExW,
    };
    use windows::Win32::System::Shutdown::LockWorkStation;
    use windows::Win32::UI::Shell::SHEmptyRecycleBinW;
    use windows::Win32::UI::WindowsAndMessaging::{
        HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE,
    };
    use windows::core::{PCWSTR, w};

    pub(super) fn lock() {
        // SAFETY: no arguments.
        if let Err(err) = unsafe { LockWorkStation() } {
            log::warn!("lock: {err}");
        }
    }

    pub(super) fn sleep() {
        // SAFETY: plain call: sleep (not hibernate), no force, wake events stay on.
        let _ = unsafe { SetSuspendState(false, false, false) };
    }

    pub(super) fn empty_recycle_bin() {
        // Flags 0: Windows asks for confirmation.
        // SAFETY: no window, all drives.
        if let Err(err) = unsafe { SHEmptyRecycleBinW(None, PCWSTR::null(), 0) } {
            log::debug!("empty recycle bin: {err}");
        }
    }

    const PERSONALIZE: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");

    fn read_dword(key: HKEY, name: PCWSTR) -> Option<u32> {
        let mut kind = REG_VALUE_TYPE(0);
        let mut data = 0u32;
        let mut size = 4u32;
        // SAFETY: data is 4 writable bytes and size says so.
        let status = unsafe {
            RegQueryValueExW(
                key,
                name,
                None,
                Some(&raw mut kind),
                Some((&raw mut data).cast::<u8>()),
                Some(&raw mut size),
            )
        };
        (status.is_ok() && kind == REG_DWORD).then_some(data)
    }

    fn write_dword(key: HKEY, name: PCWSTR, value: u32) {
        // SAFETY: the key is open for writing; the slice is the four bytes of the value.
        let status = unsafe { RegSetValueExW(key, name, None, REG_DWORD, Some(&value.to_le_bytes())) };
        if status.is_err() {
            log::warn!("dark mode: could not write the theme value: {status:?}");
        }
    }

    pub(super) fn toggle_dark_mode() {
        let mut key = HKEY::default();
        // SAFETY: key is a valid out pointer; the subkey is a constant string.
        let opened = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                PERSONALIZE,
                None,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_QUERY_VALUE | KEY_SET_VALUE,
                None,
                &raw mut key,
                None,
            )
        };
        if opened.is_err() {
            log::warn!("dark mode: could not open the theme key: {opened:?}");
            return;
        }
        let light = super::toggled_light(read_dword(key, w!("AppsUseLightTheme")));
        write_dword(key, w!("AppsUseLightTheme"), light);
        write_dword(key, w!("SystemUsesLightTheme"), light);
        // SAFETY: the key was opened above.
        let _ = unsafe { RegCloseKey(key) };
        let mut result = 0usize;
        // SAFETY: lparam is a constant string that outlives the call; result is a valid out pointer.
        let _ = unsafe {
            SendMessageTimeoutW(
                HWND_BROADCAST,
                WM_SETTINGCHANGE,
                WPARAM(0),
                LPARAM(w!("ImmersiveColorSet").as_ptr() as isize),
                SMTO_ABORTIFHUNG,
                200,
                Some(&raw mut result),
            )
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_toggle_goes_dark_then_back() {
        assert_eq!(toggled_light(None), 0);
        assert_eq!(toggled_light(Some(1)), 0);
        assert_eq!(toggled_light(Some(0)), 1);
    }

    #[test]
    fn only_the_destructive_ones_ask() {
        for a in SysAction::ALL {
            assert_eq!(a.confirm().is_some(), a.shutdown_args().is_some(), "{a:?}");
        }
    }

    #[test]
    fn ids_are_unique() {
        let mut ids: Vec<_> = SysAction::ALL.iter().map(|a| a.id()).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), SysAction::ALL.len());
    }
}
