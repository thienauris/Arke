//! `arke.exe --shot-selftest [report-file]`: checks Shot's configuration, keys and command line in this process, with no
//! window, no focus and no resident Arke. It reads and writes a temporary `flameshot.ini` (never
//! the owner's), then prints the result, writes it to the report file when one is named and exits
//! 0 (pass) or 1 (fail). The Print-key probe only tells; it fails nothing.

use std::process::ExitCode;

use super::config::{self, Config};

pub(crate) const ARG: &str = "--shot-selftest-daemon";

/// A file as FlameSharp (or Flameshot) leaves it.
const SAMPLE: &str = "[General]\r\nbuttons=0, 1, 2, 10, 11\r\nuiColor=#ff8800\r\ncontrastOpacity=100\r\n\
savePath=\"C:\\\\nowhere\"\r\nsaveAsFileExtension=jpg\r\ncopyOnDoubleClick=false\r\n\
userColors=picker, #800000, red, #00ff00\r\n\r\n[Shortcuts]\r\nTYPE_PENCIL=Ctrl+P\r\nTYPE_EXIT=\r\n\
TAKE_SCREENSHOT=Print\r\n";

pub(crate) fn run(report: Option<String>) -> ExitCode {
    let mut lines = Vec::new();
    let mut ok = true;
    let mut check = |name: &str, pass: bool, detail: String| {
        ok &= pass;
        lines.push(format!("{}: {name}{}", if pass { "PASS" } else { "FAIL" }, detail));
    };

    let dir = std::env::temp_dir().join(format!("arke-shot-selftest-{}", std::process::id()));
    let path = dir.join("flameshot.ini");
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(&path, SAMPLE);

    let mut c = Config::load(&path);
    check("reads buttons", c.buttons() == [0, 1, 2, 10, 11], format!(" {:?}", c.buttons()));
    check("reads colour", c.color("uiColor", "#000000") == "#ff8800", String::new());
    check("reads opacity", c.opacity() == 100, String::new());
    check("reads the extension", c.save_ext() == "jpg", String::new());
    check("reads a flag", !c.flag("copyOnDoubleClick", true), String::new());
    check("a flag not stored takes its default", c.flag("saveLastRegion", true), String::new());
    check(
        "palette keeps picker and colours, drops what is not one",
        c.user_colors() == ["picker", "#800000", "red", "#00ff00"],
        format!(" {:?}", c.user_colors()),
    );
    check("reads a shortcut", c.shortcut("TYPE_PENCIL") == "Ctrl+P", String::new());
    check("an emptied shortcut stays empty", c.shortcut("TYPE_EXIT").is_empty(), String::new());
    check("a shortcut not stored is the default", c.shortcut("TYPE_UNDO") == "Ctrl+Z", String::new());
    check("Print and Ctrl+Print", c.shortcut("TAKE_SCREENSHOT") == "Print" && c.shortcut("TAKE_REGION_SCREENSHOT") == "Ctrl+Print", String::new());
    check("a conflict is found", c.holder("Ctrl+Z", "TYPE_PENCIL") == Some("TYPE_UNDO"), String::new());

    // Writing, then reading again, keeps everything (and the groups).
    c.set_flag("antialiasingPinZoom", false);
    c.set_int("jpegQuality", 90);
    c.set_button(20, true);
    c.set_button(1, false);
    c.set_shortcut("TYPE_ARROW", "Ctrl+Alt+A");
    c.set("filenamePattern", "%Y%m%d_%H%M%S");
    let again = Config::load(&path);
    check("saved and read again", again == c, String::new());
    check("button toggled", again.buttons() == [0, 2, 10, 11, 20], format!(" {:?}", again.buttons()));
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    check(
        "file keeps [General] then [Shortcuts], CRLF",
        text.starts_with("[General]\r\n") && text.contains("[Shortcuts]\r\n"),
        String::new(),
    );
    let mut r = again.clone();
    r.reset_options();
    check(
        "reset keeps the shortcuts only",
        r.get("uiColor").is_none() && r.shortcut("TYPE_ARROW") == "Ctrl+Alt+A",
        String::new(),
    );
    let mut r = Config::load(&path);
    r.reset_shortcut("TYPE_ARROW");
    check("one shortcut back to default", r.shortcut("TYPE_ARROW") == "A", String::new());

    // Colours.
    check(
        "colours",
        config::parse_color("#f80") == Some([255, 136, 0, 255])
            && config::parse_color("#11223344") == Some([0x11, 0x22, 0x33, 0x44])
            && config::parse_color("nope").is_none()
            && config::hex([1, 2, 255, 0]) == "#0102ff",
        String::new(),
    );

    // Keys: GPUI's names to Qt's text and to the app's chord.
    check(
        "key text",
        config::shortcut_text((true, false, true, false), "z").as_deref() == Some("Ctrl+Shift+Z")
            && config::shortcut_text((false, false, false, false), "enter").as_deref() == Some("Return")
            && config::shortcut_text((false, true, false, false), "f5").as_deref() == Some("Alt+F5")
            && config::shortcut_text((true, false, false, false), "print").as_deref() == Some("Ctrl+Print")
            && config::shortcut_text((false, false, false, false), "shift").is_none(),
        String::new(),
    );
    check(
        "global chord",
        config::to_chord("Ctrl+Print").as_deref() == Some("ctrl-print")
            && crate::platform::hotkey::Chord::parse("print").is_some(),
        String::new(),
    );

    // File names.
    let t = 1_709_644_029; // 2024-03-05 13:07:09 (a Tuesday, ISO week 10)
    check(
        "file name pattern",
        config::strftime("%Y-%m-%d_%H-%M-%S %a %b %j %V %u %I", t) == "2024-03-05_13-07-09 Tue Mar 065 10 2 01"
            && config::strftime("%V %u %j", 1_609_459_200) == "53 5 001"
            && config::strftime("%V", 1_735_534_800) == "01"
            && config::parsed_pattern("a:b?%F%", t) == "a-b_2024-03-05",
        format!(" {}", config::strftime("%F_%H-%M", t)),
    );

    // Pausing the global keys while a shortcut is recorded.
    static CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    super::keys::set_pause_hook(|_| {
        CALLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    });
    super::keys::pause(true);
    super::keys::pause(true);
    let held = super::keys::paused();
    super::keys::pause(false);
    check(
        "pause hook runs once per change",
        held && !super::keys::paused() && CALLS.load(std::sync::atomic::Ordering::SeqCst) == 2,
        String::new(),
    );

    // Only reported: whether another program holds Print on this machine.
    lines.push(format!(
        "INFO: Print held by another program: {}",
        super::keys::print_taken_by_other()
    ));

    let _ = std::fs::remove_dir_all(&dir);
    // Keys, command line and the hooks into the capture part (`daemon_check.rs`).
    let (daemon_lines, daemon_ok) = super::daemon_check::run();
    lines.extend(daemon_lines);
    ok &= daemon_ok;
    let text = lines.join("\n");
    println!("{text}\n{}", if ok { "shot selftest: PASS" } else { "shot selftest: FAIL" });
    if let Some(report) = report {
        let _ = std::fs::write(report, format!("{text}\n"));
    }
    if ok { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}
