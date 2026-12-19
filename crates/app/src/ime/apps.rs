//! The app in front: its program name, how it takes a replacement, whether Vietnamese typing
//! is allowed there (blacklist, full screen), and the mode each app was last switched to.
//!
//! Stub: filled in by the hook work (branch `hd/ime-hook`).

use super::ImeOpts;
use super::send::AppProfile;

/// The app in front, looked up once per foreground change and kept by the hook.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Foreground {
    /// Program file name in lower case (`chrome.exe`); empty when unknown.
    pub exe: String,
    pub profile: AppProfile,
    /// The window covers its whole monitor (a game): typing is left alone when
    /// `off_in_fullscreen` is on.
    pub fullscreen: bool,
}

impl Foreground {
    /// Vietnamese typing may touch this app's keys.
    pub(crate) fn allowed(&self, opts: &ImeOpts) -> bool {
        !(self.fullscreen && opts.off_in_fullscreen)
            && !opts.blacklist.iter().any(|b| b.eq_ignore_ascii_case(&self.exe))
    }
}

/// Looks at the window in front now.
pub(crate) fn foreground() -> Foreground {
    Foreground::default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_screen_and_blacklisted_apps_are_left_alone() {
        let mut opts = ImeOpts::default();
        let mut fg = Foreground { exe: "league of legends.exe".into(), ..Default::default() };
        assert!(fg.allowed(&opts));
        fg.fullscreen = true;
        assert!(!fg.allowed(&opts));
        opts.off_in_fullscreen = false;
        assert!(fg.allowed(&opts));
        opts.blacklist.push("League of Legends.exe".into());
        assert!(!fg.allowed(&opts));
    }
}
