//! Reading and writing `gestures.json`, and the one-time import of the Go version's file.
//! ported from GestureSign Go (owner's own project): `gesture.go`, `main.go`

use std::io;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use super::model::{Config, OldGesture};

/// `%APPDATA%\Arke\gesture\gestures.json` (the portable `data\gesture`); `ARKE_GESTURE_DIR`
/// overrides the folder (self-tests).
pub fn config_path() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("ARKE_GESTURE_DIR") {
        return Some(PathBuf::from(dir).join("gestures.json"));
    }
    crate::paths::roaming_file("gesture").map(|d| d.join("gestures.json"))
}

/// Where the Go version kept its file: `%APPDATA%\GestureSignGo\gestures.json`.
pub fn legacy_path() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("ARKE_GESTURE_LEGACY") {
        return Some(PathBuf::from(p));
    }
    crate::paths::roaming_root().map(|r| r.join("GestureSignGo").join("gestures.json"))
}

/// Parses a config file, migrating the first version's format.
pub fn read_config(path: &Path) -> Result<Config, String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    parse_config(&bytes)
}

/// Parses config JSON, migrating the first version's format.
pub fn parse_config(bytes: &[u8]) -> Result<Config, String> {
    let value: serde_json::Value = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    let mut c: Config = serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
    if !value.get("apps").is_some_and(serde_json::Value::is_array) {
        // First version: "gestures" held {dirs, name, keys, run}.
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct V1 {
            enabled: bool,
            gestures: Vec<OldGesture>,
        }
        let v1: V1 = serde_json::from_value(value).unwrap_or_default();
        c = Config::default_config();
        c.enabled = v1.enabled;
        c.old = v1.gestures;
        c.apps[0].actions.clear();
    }
    c.fix();
    Ok(c)
}

/// Settings from `path`: defaults when there is no file yet. A broken file is moved aside to
/// `.broken`, so saving defaults never destroys it; the second value says what happened.
pub fn load_from(path: &Path) -> (Config, Option<String>) {
    match read_config(path) {
        Ok(c) => (c, None),
        Err(_) if !path.exists() => (Config::default_config(), None),
        Err(e) => {
            let mut broken = path.as_os_str().to_owned();
            broken.push(".broken");
            let _ = std::fs::rename(path, &broken);
            (
                Config::default_config(),
                Some(format!("{} is damaged ({e}); renamed to .broken, using defaults", path.display())),
            )
        }
    }
}

/// Writes the settings: to a temporary file, then renamed, so a crash mid-write keeps the old file.
pub fn save_to(path: &Path, c: &Config) -> io::Result<()> {
    let json = serde_json::to_string_pretty(c).map_err(io::Error::other)?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    std::fs::write(&tmp, json)?;
    std::fs::rename(&tmp, path)
}

/// The first run takes the Go version's file if there is one (it is left where it is).
/// The import turns "ignore full screen" on: the hook must stay out of games.
pub fn load_with(path: &Path, legacy: Option<&Path>) -> (Config, Option<String>) {
    if !path.exists()
        && let Some(old) = legacy.filter(|p| p.is_file())
        && let Ok(mut c) = read_config(old)
    {
        c.ignore_full_screen = true;
        let err = save_to(path, &c).err().map(|e| format!("Could not save {}: {e}", path.display()));
        return (c, err);
    }
    load_from(path)
}

/// The settings on disk, with the first-run import. The message is for the user, when something
/// went wrong.
pub fn load() -> (Config, Option<String>) {
    match config_path() {
        Some(p) => load_with(&p, legacy_path().as_deref()),
        None => (Config::default_config(), Some("No %APPDATA% folder to keep settings in".into())),
    }
}

/// Saves to `config_path()`.
pub fn save(c: &Config) -> Result<(), String> {
    let p = config_path().ok_or("No %APPDATA% folder to keep settings in")?;
    save_to(&p, c).map_err(|e| format!("Could not save {}: {e}", p.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gesture::model::{AppRule, Command};

    #[test]
    fn round_trip_and_missing_file() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("sub").join("gestures.json");
        let (mut c, err) = load_from(&p);
        assert!(err.is_none() && !c.gestures.is_empty() && c.apps.len() == 1);
        c.apps.push(AppRule { exe: "x.exe".into(), ..AppRule::default() });
        save_to(&p, &c).unwrap();
        assert!(!p.with_extension("json.tmp").exists());
        let (c2, err) = load_from(&p);
        assert!(err.is_none());
        assert_eq!((c2.apps.len(), c2.gestures[0].points.len()), (2, 32));
        assert_eq!(c2, c);
    }

    #[test]
    fn broken_file_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("gestures.json");
        std::fs::write(&p, "{nope").unwrap();
        let (c, err) = load_from(&p);
        assert!(err.is_some() && !c.gestures.is_empty());
        assert!(dir.path().join("gestures.json.broken").exists());
    }

    #[test]
    fn go_null_lists_and_json_names() {
        let c = parse_config(
            br##"{"enabled":true,"button":"x1","showTrail":false,"trailColor":"#000000","trailWidth":3,
            "trailOpacity":50,"initialTimeout":200,"ignoreFullScreen":false,
            "gestures":null,"apps":[{"exe":"","actions":null},{"exe":"a.exe","matchBy":"title","regex":true,"actions":[]}]}"##,
        )
        .unwrap();
        assert_eq!((c.button.as_str(), c.initial_timeout, c.apps.len()), ("x1", 200, 2));
        assert_eq!(c.apps[1].match_by, "title");
        let out = serde_json::to_string(&c).unwrap();
        assert!(out.contains("\"matchBy\":\"title\"") && out.contains("\"ignoreFullScreen\":false"));
        assert!(!out.contains("gestures_v1"));
    }

    #[test]
    fn first_version_file_migrates() {
        let c = parse_config(
            r#"{"enabled":false,"gestures":[
            {"dirs":"DR","name":"Close","keys":"ctrl+w","run":""},
            {"dirs":"LUR","name":"Calculator","keys":"","run":"calc"}]}"#
                .as_bytes(),
        )
        .unwrap();
        let acts = &c.apps[0].actions;
        assert!(!c.enabled && acts.len() == 2);
        assert_eq!(acts[0].gesture, "down-right");
        assert_eq!(acts[0].commands[0], Command::new("keys", "ctrl+w"));
        assert_eq!(c.gesture_name(&acts[1].gesture), "Calculator");
        assert_eq!(acts[1].commands[0], Command::new("run", "calc"));
        assert!(c.old.is_empty());
    }

    #[test]
    fn fix_adds_global_rule_and_defaults() {
        let c = parse_config(br#"{"apps":[{"exe":"a.exe"}]}"#).unwrap();
        assert_eq!(c.apps.len(), 2);
        assert!(c.apps[0].exe.is_empty());
        assert_eq!((c.button.as_str(), c.trail_width, c.trail_opacity), ("right", 9, 80));
    }

    #[test]
    fn imports_the_go_file_once() {
        let dir = tempfile::tempdir().unwrap();
        let legacy = dir.path().join("old.json");
        let mut old = Config::default_config();
        old.ignore_full_screen = false;
        old.apps[0].actions.truncate(1);
        save_to(&legacy, &old).unwrap();
        let p = dir.path().join("new").join("gestures.json");
        let (c, err) = load_with(&p, Some(&legacy));
        assert!(err.is_none() && c.ignore_full_screen && c.apps[0].actions.len() == 1);
        assert!(legacy.exists() && p.exists(), "the original stays, ours is written");
        // our file now wins over the original
        let mut mine = c.clone();
        mine.apps[0].actions.clear();
        save_to(&p, &mine).unwrap();
        assert!(load_with(&p, Some(&legacy)).0.apps[0].actions.is_empty());
        // no original: defaults
        let q = dir.path().join("none.json");
        assert_eq!(load_with(&q, None).0.apps[0].actions.len(), 7);
    }
}
