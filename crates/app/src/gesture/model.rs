//! What Gestures keeps: shapes, actions, per-app rules and settings. The JSON is the Go
//! version's, so its file loads as is.
//! ported from GestureSign Go (owner's own project): `gesture.go`

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use parking_lot::Mutex;
use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Deserializer, Serialize};

use super::recognize::{circle_path, dirs_path, normalize};

/// `null` (what Go writes for an empty list) reads as the default.
fn null_default<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// A named shape, drawn once to record it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Gesture {
    pub id: String,
    pub name: String,
    /// Normalized template, see `recognize::normalize`.
    #[serde(deserialize_with = "null_default")]
    pub points: Vec<[f32; 2]>,
}

/// One step of an action, e.g. `{kind: "keys", arg: "ctrl+w"}`. Kinds are in `COMMAND_KINDS`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Command {
    pub kind: String,
    pub arg: String,
}

impl Command {
    /// A command of `kind` with `arg`.
    pub fn new(kind: &str, arg: &str) -> Self {
        Self { kind: kind.into(), arg: arg.into() }
    }
}

/// What drawing a gesture does, as commands run in order.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Action {
    pub name: String,
    /// `Gesture::id`.
    pub gesture: String,
    #[serde(deserialize_with = "null_default")]
    pub commands: Vec<Command>,
}

/// Actions for one program, by exe name ("chrome.exe"). `exe` "" is the global rule, used where
/// a program has no action of its own. `ignore`: gestures are off in that program. Imported
/// GestureSign rules can match by window title or class and by regex, with `exe` as the pattern.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppRule {
    /// Shown instead of `exe`, e.g. "Browsers(Chrome, Edge, Firefox, IE)".
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    pub exe: String,
    /// "" (exe), "title" or "class".
    #[serde(rename = "matchBy", skip_serializing_if = "String::is_empty")]
    pub match_by: String,
    /// `exe` is a case-insensitive regex found anywhere, as in GestureSign.
    #[serde(skip_serializing_if = "is_false")]
    pub regex: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub ignore: bool,
    #[serde(deserialize_with = "null_default")]
    pub actions: Vec<Action>,
}

/// The window under the mouse when a stroke starts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Target {
    /// Root window handle.
    pub hwnd: isize,
    /// Exe file name, e.g. "chrome.exe".
    pub exe: String,
    pub title: String,
    pub class: String,
}

static REGEX_CACHE: OnceLock<Mutex<HashMap<String, Option<Arc<Regex>>>>> = OnceLock::new();

/// Compiled pattern, kept; `None` when it doesn't compile.
fn cached_regex(pattern: &str) -> Option<Arc<Regex>> {
    let mut cache = REGEX_CACHE.get_or_init(Mutex::default).lock();
    if let Some(r) = cache.get(pattern) {
        return r.clone();
    }
    let re = RegexBuilder::new(pattern)
        .case_insensitive(true)
        .dot_matches_new_line(true)
        .build()
        .ok()
        .map(Arc::new);
    cache.insert(pattern.to_string(), re.clone());
    re
}

impl AppRule {
    /// What the list shows: the name, else the exe.
    pub fn label(&self) -> &str {
        if self.name.is_empty() { &self.exe } else { &self.name }
    }

    /// Whether this rule is for the window `t`.
    pub fn matches(&self, t: &Target) -> bool {
        let s = match self.match_by.as_str() {
            "title" => &t.title,
            "class" => &t.class,
            _ => &t.exe,
        };
        if !self.regex {
            return !self.exe.is_empty() && s.trim().to_lowercase() == self.exe.trim().to_lowercase();
        }
        cached_regex(&self.exe).is_some_and(|re| re.is_match(s))
    }
}

/// Whether any of the rules is for `t`.
pub fn is_ignored(rules: &[AppRule], t: &Target) -> bool {
    rules.iter().any(|r| r.matches(t))
}

/// The first version's direction gesture, read once to migrate.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OldGesture {
    #[serde(alias = "dirs", rename = "Dirs")]
    pub dirs: String,
    #[serde(alias = "name", rename = "Name")]
    pub name: String,
    #[serde(alias = "keys", rename = "Keys")]
    pub keys: String,
    #[serde(alias = "run", rename = "Run")]
    pub run: String,
}

/// Everything Gestures keeps in `gestures.json`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub enabled: bool,
    /// right, middle, x1, x2.
    pub button: String,
    #[serde(rename = "showTrail")]
    pub show_trail: bool,
    /// `#rrggbb`.
    #[serde(rename = "trailColor")]
    pub trail_color: String,
    #[serde(rename = "trailWidth")]
    pub trail_width: i32,
    /// Percent.
    #[serde(rename = "trailOpacity")]
    pub trail_opacity: i32,
    /// Milliseconds; 0 = off.
    #[serde(rename = "initialTimeout")]
    pub initial_timeout: i32,
    /// E.g. games, videos.
    #[serde(rename = "ignoreFullScreen")]
    pub ignore_full_screen: bool,
    #[serde(deserialize_with = "null_default")]
    pub gestures: Vec<Gesture>,
    /// `apps[0]` is the global rule.
    #[serde(deserialize_with = "null_default")]
    pub apps: Vec<AppRule>,
    #[serde(rename = "gestures_v1", skip_serializing_if = "Vec::is_empty", deserialize_with = "null_default")]
    pub old: Vec<OldGesture>,
}

/// The mouse buttons that can draw.
pub const BUTTONS: [&str; 4] = ["right", "middle", "x1", "x2"];

/// Default shapes: id, name, directions.
pub const DEFAULT_SHAPES: [(&str, &str, &str); 8] = [
    ("left", "Left", "L"),
    ("right", "Right", "R"),
    ("up", "Up", "U"),
    ("down", "Down", "D"),
    ("down-right", "Down then right", "DR"),
    ("up-right", "Up then right", "UR"),
    ("up-down", "Up then down", "UD"),
    ("down-up", "Down then up", "DU"),
];

fn act(name: &str, gesture: &str, kind: &str, arg: &str) -> Action {
    Action { name: name.into(), gesture: gesture.into(), commands: vec![Command::new(kind, arg)] }
}

/// Keeps only U/D/L/R, upper case, without repeats.
pub fn norm_dirs(s: &str) -> String {
    let mut out = String::new();
    for c in s.to_uppercase().chars() {
        if "UDLR".contains(c) && !out.ends_with(c) {
            out.push(c);
        }
    }
    out
}

impl Config {
    /// The settings of a new install.
    pub fn default_config() -> Self {
        let mut gestures: Vec<Gesture> = DEFAULT_SHAPES
            .iter()
            .map(|(id, name, dirs)| Gesture {
                id: (*id).into(),
                name: (*name).into(),
                points: normalize(&dirs_path(dirs)).unwrap_or_default(),
            })
            .collect();
        gestures.push(Gesture {
            id: "circle".into(),
            name: "Circle".into(),
            points: normalize(&circle_path()).unwrap_or_default(),
        });
        Self {
            enabled: true,
            button: "right".into(),
            show_trail: true,
            trail_color: "#828fff".into(),
            trail_width: 9,
            trail_opacity: 80,
            initial_timeout: 0,
            // The owner plays full-screen games: the hook must stay out of them.
            ignore_full_screen: true,
            gestures,
            apps: vec![AppRule {
                actions: vec![
                    act("Back", "left", "keys", "alt+left"),
                    act("Forward", "right", "keys", "alt+right"),
                    act("Close tab", "down-right", "keys", "ctrl+w"),
                    act("Reopen closed tab", "up-right", "keys", "ctrl+shift+t"),
                    act("Minimize window", "down", "window", "minimize"),
                    act("Maximize / restore", "up", "window", "maximize"),
                    act("Notepad", "up-down", "run", "notepad"),
                ],
                ..AppRule::default()
            }],
            old: Vec::new(),
        }
    }

    /// Fills what an older or hand-edited file lacks, and migrates the first version's gestures.
    pub fn fix(&mut self) {
        let d = Self::default_config();
        if self.button.is_empty() {
            self.button = d.button;
            self.show_trail = true;
        }
        if self.trail_color.is_empty() {
            self.trail_color = d.trail_color;
        }
        if self.trail_width <= 0 {
            self.trail_width = d.trail_width;
        }
        if self.trail_opacity <= 0 {
            self.trail_opacity = d.trail_opacity;
        }
        if self.apps.is_empty() || !self.apps[0].exe.is_empty() {
            self.apps.insert(0, AppRule::default());
        }
        for (i, o) in std::mem::take(&mut self.old).into_iter().enumerate() {
            let dirs = norm_dirs(&o.dirs);
            let id = if let Some((id, _, _)) = DEFAULT_SHAPES.iter().find(|s| s.2 == dirs) {
                (*id).to_string()
            } else {
                let Some(points) = normalize(&dirs_path(&dirs)) else { continue };
                let g = Gesture { id: format!("v1-{i}"), name: o.name.clone(), points };
                let id = g.id.clone();
                self.gestures.push(g);
                id
            };
            let mut commands = Vec::new();
            if !o.keys.is_empty() {
                commands.push(Command::new("keys", &o.keys));
            }
            if !o.run.is_empty() {
                commands.push(Command::new("run", &o.run));
            }
            self.apps[0].actions.push(Action { name: o.name, gesture: id, commands });
        }
    }

    /// The name of gesture `id`, "" when there is none.
    pub fn gesture_name(&self, id: &str) -> &str {
        self.gestures.iter().find(|g| g.id == id).map_or("", |g| g.name.as_str())
    }

    /// The program's own action for gesture `id`, else the global one. `None` when the program is
    /// ignored.
    pub fn action_for(&self, t: &Target, id: &str) -> Option<&Action> {
        for (i, r) in self.apps.iter().enumerate().rev() {
            // global (index 0) last
            if i > 0 && !r.matches(t) {
                continue;
            }
            if r.ignore {
                return None;
            }
            if let Some(a) = r.actions.iter().find(|a| a.gesture == id) {
                return Some(a);
            }
        }
        None
    }

    /// The rules turning gestures off, without their actions, for the hook.
    pub fn ignored_rules(&self) -> Vec<AppRule> {
        self.apps
            .iter()
            .skip(1)
            .filter(|r| r.ignore)
            .map(|r| AppRule { actions: Vec::new(), ..r.clone() })
            .collect()
    }
}

const VK_NAMES: &[(&str, u16)] = &[
    ("ctrl", 0x11), ("control", 0x11), ("shift", 0x10), ("alt", 0x12), ("win", 0x5B),
    ("enter", 0x0D), ("esc", 0x1B), ("escape", 0x1B), ("tab", 0x09), ("space", 0x20), ("backspace", 0x08),
    ("delete", 0x2E), ("del", 0x2E), ("insert", 0x2D), ("home", 0x24), ("end", 0x23), ("pageup", 0x21), ("pagedown", 0x22),
    ("left", 0x25), ("up", 0x26), ("right", 0x27), ("down", 0x28), ("printscreen", 0x2C), ("apps", 0x5D),
    ("browserback", 0xA6), ("browserforward", 0xA7), ("browserrefresh", 0xA8),
    ("volumemute", 0xAD), ("volumedown", 0xAE), ("volumeup", 0xAF),
    ("medianext", 0xB0), ("mediaprev", 0xB1), ("mediastop", 0xB2), ("playpause", 0xB3),
    ("-", 0xBD), ("=", 0xBB), (",", 0xBC), (".", 0xBE), ("/", 0xBF), (";", 0xBA),
    ("[", 0xDB), ("]", 0xDD), ("'", 0xDE), ("`", 0xC0), ("\\", 0xDC),
];

/// Turns "ctrl+shift+t" into virtual-key codes, pressed in that order.
pub fn parse_keys(s: &str) -> Result<Vec<u16>, String> {
    let lower = s.replace(' ', "").to_lowercase();
    let mut vks = Vec::new();
    for k in lower.split('+') {
        if let Some((_, vk)) = VK_NAMES.iter().find(|(n, _)| *n == k) {
            vks.push(*vk);
        } else if k.len() == 1 && k.as_bytes()[0].is_ascii_alphanumeric() {
            vks.push(u16::from(k.as_bytes()[0].to_ascii_uppercase()));
        } else if let Some(n) = vk_code(k) {
            vks.push(n);
        } else if let Some(n) = fkey(k) {
            vks.push(0x6F + n);
        } else {
            return Err(format!("unknown key \"{k}\""));
        }
    }
    Ok(vks)
}

/// `n` for "vk<n>", a raw virtual-key code (1-254).
pub fn vk_code(k: &str) -> Option<u16> {
    let n: u16 = k.strip_prefix("vk")?.parse().ok()?;
    (1..=254).contains(&n).then_some(n)
}

/// `n` for "f1".."f24".
fn fkey(k: &str) -> Option<u16> {
    let rest = k.strip_prefix('f')?;
    let n: u16 = rest.parse().ok()?;
    ((1..=24).contains(&n) && n.to_string() == rest).then_some(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exe(s: &str) -> Target {
        Target { exe: s.into(), ..Target::default() }
    }

    #[test]
    fn parses_keys() {
        let ok: [(&str, &[u16]); 6] = [
            ("ctrl+w", &[0x11, u16::from(b'W')]),
            ("Ctrl+Shift+T", &[0x11, 0x10, u16::from(b'T')]),
            ("alt + left", &[0x12, 0x25]),
            ("f5", &[0x74]),
            ("win+d", &[0x5B, u16::from(b'D')]),
            ("f24", &[0x87]),
        ];
        for (input, want) in ok {
            assert_eq!(parse_keys(input).as_deref(), Ok(want), "{input}");
        }
        assert_eq!(parse_keys("vk7"), Ok(vec![7]));
        for bad in ["ctrl+", "f0", "f25", "f05", "hyper+x", "", "vk0", "vk255"] {
            assert!(parse_keys(bad).is_err(), "{bad} should fail");
        }
    }

    #[test]
    fn action_for_prefers_the_app_then_global() {
        let mut c = Config::default_config();
        c.apps.push(AppRule {
            exe: "chrome.exe".into(),
            actions: vec![Action { name: "Chrome back".into(), gesture: "left".into(), commands: vec![] }],
            ..AppRule::default()
        });
        c.apps.push(AppRule { exe: "game.exe".into(), ignore: true, ..AppRule::default() });
        assert_eq!(c.action_for(&exe("Chrome.exe"), "left").map(|a| a.name.as_str()), Some("Chrome back"));
        let a = c.action_for(&exe("chrome.exe"), "right").unwrap();
        assert_eq!((a.gesture.as_str(), a.commands[0].arg.as_str()), ("right", "alt+right"));
        assert!(c.action_for(&exe("game.exe"), "left").is_none());
        let ig = c.ignored_rules();
        assert!(is_ignored(&ig, &exe("game.exe")) && !is_ignored(&ig, &exe("chrome.exe")));
    }

    #[test]
    fn rules_match_by_regex_title_and_class() {
        let browsers = AppRule { exe: "MicrosoftEdge|firefox|chrome".into(), regex: true, ..AppRule::default() };
        let title = AppRule { exe: "Untitled - Notepad".into(), match_by: "title".into(), ..AppRule::default() };
        let class = AppRule { exe: "Notepad".into(), match_by: "class".into(), ..AppRule::default() };
        let bad = AppRule { exe: "(".into(), regex: true, ..AppRule::default() };
        let titled = Target { exe: "notepad.exe".into(), title: "untitled - notepad".into(), class: "Notepad".into(), hwnd: 0 };
        assert!(browsers.matches(&exe("chrome.exe")) && browsers.matches(&exe("FIREFOX.EXE")));
        assert!(!browsers.matches(&exe("notepad.exe")));
        assert!(title.matches(&titled) && !title.matches(&exe("Untitled - Notepad")));
        assert!(class.matches(&titled));
        assert!(!bad.matches(&exe("(")), "a bad regex matches nothing");
        assert!(!AppRule::default().matches(&exe("")), "the global rule matches by order, not by exe");
    }

    #[test]
    fn defaults_are_english_and_safe_for_games() {
        let c = Config::default_config();
        assert!(c.ignore_full_screen && c.enabled);
        assert_eq!(c.gestures.len(), 9);
        assert!(c.gestures.iter().all(|g| g.points.len() == 32 && g.name.is_ascii()));
        assert!(c.apps[0].actions.iter().all(|a| a.name.is_ascii() && !c.gesture_name(&a.gesture).is_empty()));
    }
}
