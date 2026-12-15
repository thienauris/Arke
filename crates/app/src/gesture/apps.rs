//! The installed apps Gestures offers for "Open app", from the Launcher's own app catalog (Start
//! menu shortcuts, programs and Store apps, with their icons): this module only keeps one
//! catalog for Gestures and turns a choice into a command the way the Go version did.
//! ported from GestureSign Go (owner's own project): `edit.go` (the app choice for run/storeapp).

use std::path::PathBuf;
use std::sync::OnceLock;

use super::model::Command;
use crate::launcher::apps::{AppChoice, AppsProvider};

fn provider() -> &'static AppsProvider {
    static PROVIDER: OnceLock<AppsProvider> = OnceLock::new();
    PROVIDER.get_or_init(AppsProvider::new)
}

/// Starts (or refreshes) the scan in the background; call when a picker is about to be used.
pub(crate) fn warm() {
    provider().refresh_if_stale();
}

/// The apps matching `query` (all by name when empty).
pub(crate) fn choices(query: &str) -> Vec<AppChoice> {
    provider().choices(query)
}

/// How many apps are known now (the pickers refresh while it grows).
pub(crate) fn count() -> usize {
    provider().len()
}

/// The command that opens a chosen app: `run` for a shortcut or program path, `storeapp` for an
/// AppUserModelID (what the Go version saved).
pub(crate) fn command_for(app: &AppChoice) -> Command {
    let is_path = app.id.contains('\\') || app.id.contains('/');
    Command::new(if is_path { "run" } else { "storeapp" }, &app.id)
}

/// A `run` command's program, without the quotes the Browse button puts round a path.
fn unquoted(arg: &str) -> &str {
    arg.trim().trim_matches('"')
}

/// What a command opens, as the app it is: its name and icon, when it is `storeapp`, or a `run`
/// of a Start menu shortcut or a program in the catalog. `None` for anything else.
pub(crate) fn app_of(cmd: &Command) -> Option<AppChoice> {
    let id = match cmd.kind.as_str() {
        "storeapp" => cmd.arg.trim(),
        "run" => unquoted(&cmd.arg),
        _ => return None,
    };
    if id.is_empty() {
        return None;
    }
    if let Some(app) = provider().find(id) {
        return Some(app);
    }
    // A shortcut or program picked with Browse (or before the scan ends): the file name will do,
    // and the icon is made in the background.
    let lower = id.to_ascii_lowercase();
    let is_lnk = lower.ends_with(".lnk");
    let is_exe = lower.ends_with(".exe") && (id.contains('\\') || id.contains('/'));
    if is_exe {
        let title = std::path::Path::new(id)
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        return Some(AppChoice { title, id: id.to_owned(), icon: provider().icon_for(id) });
    }
    if cmd.kind == "storeapp" || is_lnk {
        let title = if is_lnk {
            std::path::Path::new(id)
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default()
        } else {
            id.rsplit(|c: char| c == '!' || c == '.').next().unwrap_or(id).to_owned()
        };
        return Some(AppChoice { title, id: id.to_owned(), icon: provider().icon_for(id) });
    }
    None
}

/// The icon file of an app, when loaded.
pub(crate) fn icon_of(app: &AppChoice) -> Option<PathBuf> {
    app.icon.clone()
}

/// Whether the first apps of the list have their icons (the pictures wait for it).
pub(crate) fn icons_ready() -> bool {
    let all = choices("");
    !all.is_empty() && all.iter().take(14).all(|a| a.icon.is_some())
}

/// The system's Open file box (off the UI thread: it blocks), for a program or shortcut.
/// `patterns` as in `*.exe;*.lnk`. `Ok(None)` is a cancel.
#[cfg(windows)]
pub(crate) fn pick_file(
    owner: Option<arke_platform::types::WindowRef>,
    title: &str,
    filter: &str,
    patterns: &str,
) -> Result<Option<PathBuf>, String> {
    let req = arke_platform::types::PickRequest {
        title: title.into(),
        filter_name: filter.into(),
        patterns: patterns.into(),
        folder: None,
    };
    arke_platform::windows::picker::pick(&req, owner).map_err(|e| e.to_string())
}

#[cfg(not(windows))]
pub(crate) fn pick_file(
    _: Option<arke_platform::types::WindowRef>,
    _: &str,
    _: &str,
    _: &str,
) -> Result<Option<PathBuf>, String> {
    Ok(None)
}
