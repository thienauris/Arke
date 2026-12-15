//! Importing and exporting gesture settings: GestureSign's own `.ges` backups, and JSON backups
//! of this app. ported from GestureSign Go (owner's own project)
//!
//! A `.ges` file is a zip of `Actions.gsa` (the app rules, JSON) and `Gestures.gest` (the
//! drawings, JSON), as GestureSign's Control Panel exports them.

use std::io::{Read, Seek};
use std::path::Path;

use serde_json::Value;

use super::model::{Action, AppRule, Command, Config, Gesture};
use super::recognize::normalize;

type Res<T> = Result<T, String>;

/// What `read_ges` returns: gestures, app rules (the global rule first) and notes on what
/// couldn't be carried over.
pub type GesContents = (Vec<Gesture>, Vec<AppRule>, Vec<String>);

/// Reads a `.ges` file from disk.
pub fn read_ges(path: &Path) -> Res<GesContents> {
    let f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    read_ges_from(f)
}

/// Turns a `.ges` into gestures and app rules. The notes list what couldn't be carried over.
pub fn read_ges_from<R: Read + Seek>(r: R) -> Res<GesContents> {
    let mut z = zip::ZipArchive::new(r).map_err(|e| format!("not a .ges file: {e}"))?;
    let mut read = |name: &str| -> Res<Value> {
        let idx = (0..z.len()).find(|&i| {
            z.by_index_raw(i)
                .map(|f| f.name().map(|n| n.eq_ignore_ascii_case(name)).unwrap_or(false))
                .unwrap_or(false)
        });
        let Some(i) = idx else {
            return Ok(Value::Null); // a backup may hold only one of the two
        };
        let f = z.by_index(i).map_err(|e| format!("{name}: {e}"))?;
        let mut b = Vec::new();
        f.take(32 << 20)
            .read_to_end(&mut b)
            .map_err(|e| format!("{name}: {e}"))?;
        let b = b.strip_prefix(&[0xEF, 0xBB, 0xBF][..]).unwrap_or(&b);
        serde_json::from_slice(b).map_err(|e| format!("{name}: {e}"))
    };
    let raw_apps = read("Actions.gsa")?;
    let raw_gestures = read("Gestures.gest")?;
    let raw_apps = arr(&raw_apps);
    let raw_gestures = arr(&raw_gestures);

    let mut notes = Vec::new();
    // GestureSign names gestures with random IDs; show them by the first action using them
    let mut display = std::collections::HashMap::<String, String>::new();
    for ra in raw_apps {
        for act in arr(get(ra, "Actions")) {
            let (g, n) = (s(act, "GestureName"), s(act, "Name"));
            if !g.is_empty() && !n.is_empty() {
                display.entry(g).or_insert(n);
            }
        }
    }
    let mut gs = Vec::new();
    for rg in raw_gestures {
        let id = s(rg, "Name");
        let patterns = arr(get(rg, "PointPatterns"));
        let Some(strokes) = patterns.first().map(|p| arr(get(p, "Points"))) else {
            continue;
        };
        if strokes.is_empty() {
            continue;
        }
        let shown = display.get(&id).cloned().unwrap_or_default();
        if strokes.len() > 1 {
            notes.push(format!(
                "multi-stroke gesture \u{201c}{shown}\u{201d} keeps only its first stroke"
            ));
        }
        let pts: Vec<[f32; 2]> = arr(&strokes[0])
            .iter()
            .filter_map(|p| {
                let (x, y) = p.as_str()?.split_once(',')?;
                Some([x.trim().parse().ok()?, y.trim().parse().ok()?])
            })
            .collect();
        if let Some(points) = normalize(&pts) {
            let name = if shown.is_empty() { id.clone() } else { shown };
            gs.push(Gesture { id, name, points });
        }
    }

    let mut apps: Vec<AppRule> = Vec::new();
    for ra in raw_apps {
        let using = int(ra, "MatchUsing");
        let ty = s(ra, "$type");
        let mut rule = AppRule {
            name: s(ra, "Name"),
            exe: s(ra, "MatchString"),
            regex: flag(ra, "IsRegEx"),
            ..Default::default()
        };
        match using {
            0 => rule.match_by = "class".into(),
            1 => rule.match_by = "title".into(),
            _ => {}
        }
        let global = ty.contains("GlobalApp") || using == 4;
        if global {
            rule = AppRule::default();
        }
        rule.ignore = ty.contains("IgnoredApp");
        for act in arr(get(ra, "Actions")) {
            let mut a = Action {
                name: s(act, "Name"),
                gesture: s(act, "GestureName"),
                commands: Vec::new(),
            };
            for c in arr(get(act, "Commands")) {
                let class = s(c, "PluginClass");
                let enabled = get(c, "IsEnabled").as_bool().unwrap_or(true);
                if class.is_empty() || !enabled {
                    continue;
                }
                match ges_command(&class, &s(c, "CommandSettings")) {
                    Some(cmds) => a.commands.extend(cmds),
                    None => {
                        let short = class.rsplit('.').next().unwrap_or(&class);
                        notes.push(format!(
                            "\u{201c}{}\u{201d}: could not convert command {short}",
                            a.name
                        ));
                    }
                }
            }
            if a.name.is_empty() && a.commands.is_empty() {
                continue; // GestureSign's empty "New Command" placeholder
            }
            if a.name.is_empty() {
                a.name = "Action".into();
            }
            rule.actions.push(a);
        }
        if global {
            rule.exe.clear();
            apps.insert(0, rule);
        } else if !rule.exe.is_empty() {
            apps.push(rule);
        }
    }
    if apps.first().is_none_or(|a| !a.exe.is_empty()) {
        apps.insert(0, AppRule::default());
    }
    Ok((gs, apps, notes))
}

// ---- loose JSON access: Json.NET writes PascalCase, and a wrong type shouldn't sink the file ----

fn get<'a>(v: &'a Value, key: &str) -> &'a Value {
    static NULL: Value = Value::Null;
    match v.as_object() {
        Some(o) => o
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v)
            .unwrap_or(&NULL),
        None => &NULL,
    }
}
fn arr(v: &Value) -> &[Value] {
    v.as_array().map(|a| a.as_slice()).unwrap_or(&[])
}
fn s(v: &Value, key: &str) -> String {
    get(v, key).as_str().unwrap_or("").to_string()
}
fn int(v: &Value, key: &str) -> i64 {
    let x = get(v, key);
    x.as_i64().or_else(|| x.as_f64().map(|f| f as i64)).unwrap_or(0)
}
fn flag(v: &Value, key: &str) -> bool {
    get(v, key).as_bool().unwrap_or(false)
}

fn cmd(kind: &str, arg: impl Into<String>) -> Command {
    Command { kind: kind.into(), arg: arg.into() }
}

/// Converts one GestureSign command; `None` when it can't be done here.
pub fn ges_command(class: &str, settings: &str) -> Option<Vec<Command>> {
    let plugin = class.rsplit('.').next().unwrap_or(class);
    // missing or mistyped fields keep their zero, as in GestureSign
    let st = if settings.trim_start().starts_with('{') {
        serde_json::from_str::<Value>(settings).unwrap_or(Value::Null)
    } else {
        Value::Null
    };
    let one = |kind: &str, arg: String| Some(vec![cmd(kind, arg)]);
    match plugin {
        "HotKeyPlugin" => {
            let codes: Vec<i64> = arr(get(&st, "KeyCode")).iter().filter_map(|v| v.as_i64()).collect();
            one(
                "keys",
                hotkey_string(flag(&st, "Windows"), flag(&st, "Control"), flag(&st, "Shift"), flag(&st, "Alt"), &codes),
            )
        }
        "KeyDownKeyUpPlugin" => {
            let kind = if flag(&st, "IsKeyDown") { "keydown" } else { "keyup" };
            let codes: Vec<i64> = arr(get(&st, "KeyCode")).iter().filter_map(|v| v.as_i64()).collect();
            one(kind, hotkey_string(false, false, false, false, &codes))
        }
        "SendKeystrokes" => Some(send_keys_commands(settings)),
        "MouseActionsPlugin" => {
            let ma = int(&st, "MouseAction");
            let (btn, act) = (ma & 0xff, ma & !0xff);
            let scroll = int(&st, "ScrollAmount");
            match (act, btn) {
                (256, 1) => one("mouse", "left".into()),
                (256, 2) => one("mouse", "right".into()),
                (256, 4) => one("mouse", "middle".into()),
                (512, 1) => one("mouse", "double".into()),
                (4096, _) if scroll >= 0 => Some(repeat(cmd("mouse", "wheelup"), scroll)),
                (4096, _) => Some(repeat(cmd("mouse", "wheeldown"), -scroll)),
                _ => None, // presses, moves and X buttons aren't commands here
            }
        }
        "RunCommandPlugin" => one("run", s(&st, "Command").trim().replace("\r\n", " & ")),
        "OpenFilePlugin" => {
            let mut arg = format!("\"{}\"", s(&st, "Path"));
            let vars = s(&st, "Variables");
            if !vars.is_empty() {
                arg.push(' ');
                arg.push_str(&vars);
            }
            one("run", arg)
        }
        "LaunchApp" => one("storeapp", s(&st, "Key")),
        "ActivateWindowPlugin" => {
            let c = s(&st, "Caption");
            if c.is_empty() { None } else { one("activate", c) }
        }
        "ScreenBrightnessPlugin" => {
            let sign = if int(&st, "Method") == 1 { "-" } else { "+" };
            one("brightness", format!("{sign}{}", int(&st, "Percent").max(1)))
        }
        "VolumePlugin" => {
            let p = int(&st, "Percent").max(1);
            match int(&st, "Method") {
                0 => one("volume", format!("+{p}")),
                1 => one("volume", format!("-{p}")),
                _ => one("volume", "mute".into()),
            }
        }
        "SendMessagePlugin" => {
            let hk = get(&st, "HotKey");
            if flag(&st, "IsSpecificWindow") || !hk.is_null() {
                return None;
            }
            let msg = get(&st, "Message").as_u64().unwrap_or(0);
            one("message", format!("{msg} {} {}", raw_int(get(&st, "WParam")), raw_int(get(&st, "LParam"))))
        }
        "Delay" => {
            let mut t = int(&st, "Timeout");
            if t == 0 {
                // legacy: a bare number
                t = settings.trim().parse().unwrap_or(0);
            }
            one("delay", t.clamp(0, 60000).to_string())
        }
        "TouchKeyboard" => one("touchkb", String::new()),
        "DefaultBrowser" => one("browser", String::new()),
        "Minimize" => one("window", "minimize".into()),
        "MaximizeRestore" => one("window", "maximize".into()),
        "NextApplication" => one("window", "next".into()),
        "PreviousApplication" => one("window", "prev".into()),
        "ToggleWindowTopmost" => one("window", "topmost".into()),
        // GestureSign turns gestures off until toggled back; here it is a timed pause
        "ToggleDisableGestures" | "TemporarilyDisable" => one("pause", "300".into()),
        _ => None,
    }
}

fn repeat(c: Command, n: i64) -> Vec<Command> {
    vec![c; n.max(1) as usize]
}

/// An IntPtr as Json.NET writes it: a number, or `{"value": n}`.
fn raw_int(v: &Value) -> i64 {
    if let Some(n) = v.as_i64() {
        return n;
    }
    v.as_object()
        .and_then(|o| o.values().next())
        .and_then(|x| x.as_i64())
        .unwrap_or(0)
}

const VK_NAMES: &[(&str, u16)] = &[
    ("ctrl", 0x11), ("control", 0x11), ("shift", 0x10), ("alt", 0x12), ("win", 0x5B),
    ("enter", 0x0D), ("esc", 0x1B), ("escape", 0x1B), ("tab", 0x09), ("space", 0x20), ("backspace", 0x08),
    ("delete", 0x2E), ("del", 0x2E), ("insert", 0x2D), ("home", 0x24), ("end", 0x23), ("pageup", 0x21), ("pagedown", 0x22),
    ("left", 0x25), ("up", 0x26), ("right", 0x27), ("down", 0x28), ("printscreen", 0x2C), ("apps", 0x5D),
    ("browserback", 0xA6), ("browserforward", 0xA7), ("browserrefresh", 0xA8),
    ("volumemute", 0xAD), ("volumedown", 0xAE), ("volumeup", 0xAF),
    ("medianext", 0xB0), ("mediaprev", 0xB1), ("mediastop", 0xB2), ("playpause", 0xB3),
    ("-", 0xBD), ("=", 0xBB), (",", 0xBC), (".", 0xBE), ("/", 0xBF), (";", 0xBA), ("[", 0xDB), ("]", 0xDD),
    ("'", 0xDE), ("`", 0xC0), ("\\", 0xDC),
];

/// The name `parse_keys` reads back for a virtual-key code.
pub fn key_name(vk: i64) -> String {
    let c = u8::try_from(vk).ok().map(char::from);
    match vk {
        0x30..=0x39 | 0x41..=0x5A => return c.unwrap().to_ascii_lowercase().to_string(),
        0x70..=0x87 => return format!("f{}", vk - 0x6F),
        0x60..=0x69 => return format!("vk{vk}"), // numpad digits
        _ => {}
    }
    let mut best: Option<&str> = None;
    for &(name, v) in VK_NAMES {
        if i64::from(v) == vk
            && best.is_none_or(|b| name.len() < b.len() || name.len() == b.len() && name < b)
        {
            best = Some(name);
        }
    }
    best.map(str::to_string).unwrap_or_else(|| format!("vk{vk}"))
}

fn hotkey_string(win: bool, ctrl: bool, shift: bool, alt: bool, codes: &[i64]) -> String {
    let mut parts: Vec<String> = Vec::new();
    for (on, name) in [(ctrl, "ctrl"), (shift, "shift"), (alt, "alt"), (win, "win")] {
        if on {
            parts.push(name.into());
        }
    }
    parts.extend(codes.iter().map(|&vk| key_name(vk)));
    parts.join("+")
}

/// .NET SendKeys `{NAME}` codes this app has keys for.
fn send_keys_name(k: &str) -> Option<&'static str> {
    Some(match k {
        "ENTER" => "enter", "TAB" => "tab", "ESC" | "ESCAPE" => "esc",
        "BACKSPACE" | "BS" | "BKSP" => "backspace", "DELETE" | "DEL" => "delete",
        "INSERT" | "INS" => "insert", "HOME" => "home", "END" => "end",
        "PGUP" => "pageup", "PGDN" => "pagedown", "LEFT" => "left", "RIGHT" => "right",
        "UP" => "up", "DOWN" => "down", "PRTSC" => "printscreen",
        _ => return None,
    })
}

/// "f1".."f24" → n, else 0.
fn fkey(k: &str) -> u32 {
    match k.strip_prefix('f').and_then(|n| n.parse::<u32>().ok()) {
        Some(n) if (1..=24).contains(&n) && n.to_string() == k[1..] => n,
        _ => 0,
    }
}

#[derive(Default)]
struct Keys {
    out: Vec<Command>,
    text: String,
    mods: Vec<&'static str>,
}

impl Keys {
    fn flush(&mut self) {
        if !self.text.is_empty() {
            self.out.push(cmd("text", std::mem::take(&mut self.text)));
        }
    }
    fn key(&mut self, k: &str, n: usize) {
        self.flush();
        let mut parts: Vec<&str> = self.mods.clone();
        parts.push(k);
        for _ in 0..n.max(1) {
            self.out.push(cmd("keys", parts.join("+")));
        }
        self.mods.clear();
    }
}

/// Converts a .NET SendKeys string (`^c{ENTER}hello`) into keys and text commands.
pub fn send_keys_commands(src: &str) -> Vec<Command> {
    if let Some(rest) = src.strip_prefix("{SendInput}") {
        return vec![cmd("text", rest)];
    }
    let mut k = Keys::default();
    let rs: Vec<char> = src.chars().collect();
    let mut i = 0;
    while i < rs.len() {
        let r = rs[i];
        match r {
            '^' | '+' | '%' => {
                k.flush();
                k.mods.push(match r { '^' => "ctrl", '+' => "shift", _ => "alt" });
            }
            '~' => k.key("enter", 1),
            '{' => {
                let mut end = rs[i + 1..].iter().position(|&c| c == '}');
                if end == Some(0) && rs.get(i + 2) == Some(&'}') {
                    end = Some(1); // "{}}"
                }
                let Some(end) = end else {
                    k.text.push(r);
                    i += 1;
                    continue;
                };
                let body: String = rs[i + 1..i + 1 + end].iter().collect();
                i += end + 1;
                let (name, count) = body.split_once(' ').unwrap_or((&body, ""));
                let n: usize = count.parse().unwrap_or(0);
                let up = name.to_uppercase();
                if let Some(key) = send_keys_name(&up) {
                    k.key(key, n);
                } else if up.chars().count() > 1 && up.starts_with('F') && fkey(&up.to_lowercase()) > 0 {
                    k.key(&up.to_lowercase(), n);
                } else if !k.mods.is_empty() && name.chars().count() == 1 {
                    k.key(&name.to_lowercase(), n);
                } else {
                    // a literal character such as {+} or {%}
                    for _ in 0..n.max(1) {
                        k.text.push_str(name);
                    }
                }
            }
            _ => {
                if k.mods.is_empty() {
                    k.text.push(r);
                } else {
                    k.key(&r.to_lowercase().collect::<String>(), 1);
                }
            }
        }
        i += 1;
    }
    k.flush();
    k.out
}

// ---- JSON backups and merging ----

/// The config as pretty JSON, for an export file.
pub fn export_json(cfg: &Config) -> Res<String> {
    serde_json::to_string_pretty(cfg).map_err(|e| e.to_string())
}

/// Writes an export file.
pub fn write_export(path: &Path, cfg: &Config) -> Res<()> {
    std::fs::write(path, export_json(cfg)?).map_err(|e| e.to_string())
}

/// Reads an import file: a `.ges` from GestureSign (its gestures and apps, with the options of
/// `current`) or a JSON backup of this app. Returns the config and notes on what was skipped.
pub fn read_import(path: &Path, current: &Config) -> Res<(Config, Vec<String>)> {
    let is_ges = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("ges"));
    if !is_ges {
        let b = std::fs::read(path).map_err(|e| e.to_string())?;
        let b = b.strip_prefix(&[0xEF, 0xBB, 0xBF][..]).unwrap_or(&b);
        // parse_config migrates the first version's format and runs fix()
        return Ok((super::config::parse_config(b)?, Vec::new()));
    }
    let (gestures, apps, notes) = read_ges(path)?;
    let mut c = current.clone();
    c.gestures = gestures;
    c.apps = apps;
    c.fix();
    Ok((c, notes))
}

/// Name proposed in the Export dialog.
pub const EXPORT_NAME: &str = "Gestures-backup.json";

fn request(title: &str, filter: &str, patterns: &str) -> arke_platform::types::PickRequest {
    arke_platform::types::PickRequest {
        title: title.into(),
        filter_name: filter.into(),
        patterns: patterns.into(),
        folder: None,
    }
}

/// Shows the "Import" file dialog (a `.ges` from GestureSign or a JSON backup). Blocks until it
/// closes: call it from a background thread (`crate::explorer::spawn_thread`), never the UI
/// thread. `owner`: `crate::shell::window_ref(window)`. `Ok(None)` is a cancel.
#[cfg(windows)]
pub fn pick_import(owner: Option<arke_platform::types::WindowRef>) -> Res<Option<std::path::PathBuf>> {
    let req = request("Import gestures", "GestureSign (*.ges) or JSON", "*.ges;*.json");
    arke_platform::windows::picker::pick(&req, owner).map_err(|e| e.to_string())
}

/// Shows the "Export" Save dialog, proposing `Gestures-backup.json`. Same rules as `pick_import`.
/// The chosen path is for `write_export`.
#[cfg(windows)]
pub fn pick_export_path(owner: Option<arke_platform::types::WindowRef>) -> Res<Option<std::path::PathBuf>> {
    let req = request("Export gestures", "JSON", "*.json");
    arke_platform::windows::picker::pick_save(&req, owner, EXPORT_NAME).map_err(|e| e.to_string())
}

/// Adds `src`'s gestures and actions to `dst`. Clashing gesture IDs get new ones; rules that
/// match the same way are joined. `dst`'s options are kept.
pub fn merge_config(dst: &Config, src: &Config) -> Config {
    let mut dst = dst.clone();
    let mut ids: std::collections::HashSet<String> =
        dst.gestures.iter().map(|g| g.id.clone()).collect();
    let mut rename = std::collections::HashMap::<String, String>::new();
    for g in &src.gestures {
        let mut g = g.clone();
        if ids.contains(&g.id) {
            let base = g.id.clone();
            let mut id = base.clone();
            let mut n = 2;
            while ids.contains(&id) {
                id = format!("{base}-{n}");
                n += 1;
            }
            rename.insert(base, id.clone());
            g.id = id;
        }
        ids.insert(g.id.clone());
        dst.gestures.push(g);
    }
    for (i, r) in src.apps.iter().enumerate() {
        let mut acts = r.actions.clone();
        for a in &mut acts {
            if let Some(id) = rename.get(&a.gesture) {
                a.gesture = id.clone();
            }
        }
        let found = if i > 0 {
            dst.apps.iter().position(|d| {
                !d.exe.is_empty()
                    && d.exe.eq_ignore_ascii_case(&r.exe)
                    && d.match_by == r.match_by
                    && d.regex == r.regex
            })
        } else {
            Some(0)
        };
        match found {
            Some(k) if k < dst.apps.len() => {
                let d = &mut dst.apps[k];
                d.actions.extend(acts);
                d.ignore = d.ignore || r.ignore;
            }
            _ => {
                let mut r = r.clone();
                r.actions = acts;
                dst.apps.push(r);
            }
        }
    }
    dst
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, Write};

    // A trimmed copy of a GestureSign export, in its own format.
    const SAMPLE_ACTIONS: &str = r#"[{"$type":"GestureSign.Common.Applications.GlobalApp, GestureSign.Common","Name":"(Global Actions)","MatchUsing":4,"Actions":[
 {"Name":"Close Window","GestureName":"za8sjx","Commands":[{"CommandSettings":"{\"Windows\":false,\"Control\":false,\"Shift\":false,\"Alt\":true,\"KeyCode\":[115],\"SendByKeybdEvent\":false}","Name":"Close Apps","PluginClass":"GestureSign.CorePlugins.HotKey.HotKeyPlugin","PluginFilename":"GestureSign.CorePlugins.dll","IsEnabled":true}]},
 {"Name":"Decrease volume","GestureName":"h8uev9","Commands":[{"CommandSettings":"{\"Method\":1,\"Percent\":10}","PluginClass":"GestureSign.CorePlugins.Volume.VolumePlugin","IsEnabled":true}]},
 {"Name":"Next Window","GestureName":"8elmuj","Commands":[{"CommandSettings":"","PluginClass":"GestureSign.CorePlugins.NextApplication","IsEnabled":true}]},
 {"Name":"Select","GestureName":"8elmuj","Commands":[
   {"CommandSettings":"{\"MouseAction\":257,\"ActionLocation\":2,\"MovePoint\":\"0, 0\",\"ScrollAmount\":0}","PluginClass":"GestureSign.CorePlugins.MouseActions.MouseActionsPlugin","IsEnabled":true},
   {"CommandSettings":"{\"WaitType\":0,\"Timeout\":10}","PluginClass":"GestureSign.CorePlugins.Delay.Delay","IsEnabled":true},
   {"CommandSettings":"^c{ENTER}","PluginClass":"GestureSign.CorePlugins.SendKeystrokes.SendKeystrokes","IsEnabled":true},
   {"CommandSettings":"","PluginClass":"Some.Other.Plugin","IsEnabled":true},
   {"CommandSettings":"","PluginClass":"GestureSign.CorePlugins.Minimize","IsEnabled":false}]}]},
{"$type":"GestureSign.Common.Applications.UserApp, GestureSign.Common","Name":"Browsers(Chrome, Edge, Firefox, IE)","MatchUsing":2,"MatchString":"MicrosoftEdge|firefox|chrome|iexplore|msedge|browser","IsRegEx":true,"Group":"Internet","Actions":[
 {"Name":"Close Tab","GestureName":"za8sjx","Commands":[{"CommandSettings":"{\"Windows\":false,\"Control\":true,\"Shift\":false,\"Alt\":false,\"KeyCode\":[87]}","PluginClass":"GestureSign.CorePlugins.HotKey.HotKeyPlugin","IsEnabled":true}]},
 {"Commands":[{"Name":"New Command"}]}]},
{"$type":"GestureSign.Common.Applications.IgnoredApp, GestureSign.Common","Name":"Game","MatchUsing":2,"MatchString":"game.exe","IsRegEx":false,"Actions":[]}]"#;

    const SAMPLE_GESTURES: &str = r#"[{"Name":"za8sjx","PointPatterns":[{"Points":[["972, 416","972, 439","972, 461","972, 482","972, 502","972, 526","971, 547","987, 559","1013, 559","1033, 559","1053, 559","1076, 559"]]}]},
{"Name":"h8uev9","PointPatterns":[{"Points":[["990, 426","990, 449","990, 471","990, 497","990, 529","989, 556"]]}]},
{"Name":"8elmuj","PointPatterns":[{"Points":[["948, 528","967, 510","981, 495","1002, 474","1025, 451","1048, 427","1077, 401","1091, 386"]]}]}]"#;

    fn ges_zip() -> Vec<u8> {
        let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let o = zip::write::SimpleFileOptions::default();
        z.start_file("Actions.gsa", o).unwrap();
        z.write_all(SAMPLE_ACTIONS.as_bytes()).unwrap();
        z.start_file("Gestures.gest", o).unwrap();
        z.write_all(b"\xef\xbb\xbf").unwrap(); // GestureSign writes a BOM
        z.write_all(SAMPLE_GESTURES.as_bytes()).unwrap();
        z.finish().unwrap().into_inner()
    }

    fn c(kind: &str, arg: &str) -> Command {
        cmd(kind, arg)
    }

    #[test]
    fn reads_ges() {
        let (gs, apps, notes) = read_ges_from(Cursor::new(ges_zip())).unwrap();
        assert_eq!(gs.len(), 3);
        assert_eq!(gs[0].id, "za8sjx");
        assert_eq!(gs[0].name, "Close Window");
        assert_eq!(apps.len(), 3);
        assert!(apps[0].exe.is_empty());
        assert_eq!(apps[0].actions.len(), 4);
        for a in &apps[0].actions {
            let want = match a.name.as_str() {
                "Close Window" => vec![c("keys", "alt+f4")],
                "Decrease volume" => vec![c("volume", "-10")],
                "Next Window" => vec![c("window", "next")],
                "Select" => vec![c("mouse", "left"), c("delay", "10"), c("keys", "ctrl+c"), c("keys", "enter")],
                n => panic!("unexpected action {n}"),
            };
            assert_eq!(a.commands, want, "{}", a.name);
        }
        let br = &apps[1];
        assert_eq!(br.name, "Browsers(Chrome, Edge, Firefox, IE)");
        assert!(br.regex);
        assert_eq!(br.actions.len(), 1);
        assert_eq!(br.actions[0].commands[0], c("keys", "ctrl+w"));
        assert!(apps[2].ignore);
        assert_eq!(apps[2].exe, "game.exe");
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(read_ges_from(Cursor::new(b"nope".to_vec())).is_err());
    }

    #[test]
    fn send_keys() {
        let cases: Vec<(&str, Vec<Command>)> = vec![
            ("hello", vec![c("text", "hello")]),
            ("^c", vec![c("keys", "ctrl+c")]),
            ("^+{TAB}", vec![c("keys", "ctrl+shift+tab")]),
            ("%{F4}", vec![c("keys", "alt+f4")]),
            ("ab{ENTER}cd~", vec![c("text", "ab"), c("keys", "enter"), c("text", "cd"), c("keys", "enter")]),
            ("{LEFT 2}", vec![c("keys", "left"), c("keys", "left")]),
            ("{+}1", vec![c("text", "+1")]),
            ("{SendInput}a^b", vec![c("text", "a^b")]),
        ];
        for (input, want) in cases {
            assert_eq!(send_keys_commands(input), want, "{input:?}");
        }
    }

    #[test]
    fn key_names() {
        assert_eq!(key_name(115), "f4");
        assert_eq!(key_name(87), "w");
        assert_eq!(key_name(9), "tab");
        assert_eq!(key_name(36), "home");
        assert_eq!(key_name(0x60), "vk96");
        assert_eq!(key_name(0x2C), "printscreen");
        assert_eq!(key_name(0x11), "ctrl");
        assert_eq!(key_name(0x7), "vk7");
        // every name comes back through parse_keys
        for vk in [115, 87, 9, 36, 179, 0x60, 0x2C] {
            let got = super::super::config::parse_keys(&key_name(vk)).unwrap();
            assert_eq!(got, vec![vk as u16], "vk {vk}");
        }
    }

    #[test]
    fn merges() {
        let (gs, apps, _) = read_ges_from(Cursor::new(ges_zip())).unwrap();
        let base = Config::default_config();
        let mut imp = base.clone();
        imp.gestures = gs;
        imp.apps = apps;
        let mut cur = base.clone();
        cur.trail_width = 17;
        let n_gest = cur.gestures.len();
        let n_act = cur.apps[0].actions.len();
        let m = merge_config(&cur, &imp);
        assert_eq!(m.gestures.len(), n_gest + 3);
        assert_eq!(m.apps.len(), 3);
        assert_eq!(m.apps[0].actions.len(), n_act + 4);
        assert_eq!(m.trail_width, 17);
        // the same file again joins the same rules and renames the clashing gesture IDs
        let m2 = merge_config(&m, &imp);
        assert_eq!(m2.apps.len(), 3);
        assert_eq!(m2.apps[1].actions.len(), 2);
        assert!(m2.gestures.iter().any(|g| g.id == "za8sjx-2"));
        assert!(m2.apps[1].actions.iter().any(|a| a.gesture == "za8sjx-2"));
    }

    #[test]
    fn read_import_files() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("GestureSign.ges");
        std::fs::write(&p, ges_zip()).unwrap();
        let mut cur = Config::default_config();
        cur.trail_width = 17;
        let (c1, _) = read_import(&p, &cur).unwrap();
        assert_eq!(c1.gestures.len(), 3);
        assert_eq!(c1.trail_width, 17);
        // JSON export round trip
        let j = dir.path().join("backup.json");
        write_export(&j, &c1).unwrap();
        let (c2, notes) = read_import(&j, &cur).unwrap();
        assert!(notes.is_empty());
        assert_eq!(c2.gestures.len(), 3);
        assert!(c2.apps[1].regex);
        std::fs::write(&p, "not a zip").unwrap();
        assert!(read_import(&p, &cur).is_err());
    }
}
