//! The command line, as FlameSharp had it: `arke.exe gui -c`, `screen -n 1 -p dir`, `full`,
//! `config`. [`parse`] turns the arguments into a [`Command`]; [`run`] is the short-lived
//! `arke.exe` process that checks them, then passes the work to the resident Arke through the
//! integration API (`{"cmd":"shot","args":[...]}`), starting one in the background if none runs.
//! The capture itself happens in the resident process, so `-r` and `-g` (print to this
//! console) cannot be honoured: they are refused.

use std::process::ExitCode;

use super::{Mode, CliRegion, Request};

/// First arguments that make `arke.exe` act as the Shot command line.
pub(crate) fn is_command(arg: &str) -> bool {
    matches!(
        arg,
        "gui" | "screen" | "full" | "scroll" | "config" | "-h" | "--help" | "-v" | "--version"
    )
}

const USAGE: &str = "Usage: arke [subcommand] [options]

Shot (screenshots):
  gui     Start a manual capture in GUI mode.
  screen  Capture a screenshot of the specified monitor.
  full    Capture screenshot of all monitors at the same time.
  scroll  Choose a region, scroll it and stitch one tall picture (-d, --window).
          --window: click the window or box to scroll instead of dragging.
  config  Open the Shot configuration.

Options (gui, screen, full):
  -p, --path <dir|file>   Save the capture there
  -d, --delay <ms>        Wait before capturing
  -c, --clipboard         Copy to the clipboard
      --pin               Pin the capture on the desktop (gui, screen)
      --region <region>   WxH+X+Y, all, or screenN (gui, screen)
  -s, --accept-on-select  Accept as soon as the region is selected (gui)
      --last-region       Start from the last region (gui)
  -n, --number <n>        Monitor number (screen)
";

/// A parsed command line.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Command {
    Help,
    Version,
    Capture(Request),
    /// `config`; the flag is `--check`.
    Config(bool),
}

/// Reads `args` (the first is the subcommand).
pub(crate) fn parse(args: &[String]) -> Result<Command, String> {
    let Some(sub) = args.first().map(String::as_str) else {
        return Err("no subcommand".into());
    };
    match sub {
        "-h" | "--help" => return Ok(Command::Help),
        "-v" | "--version" => return Ok(Command::Version),
        "gui" | "screen" | "full" => {}
        "scroll" => return parse_scroll(&args[1..]),
        "config" => return parse_config(&args[1..]),
        other => return Err(format!("'{other}' is not a valid argument.")),
    }
    let mut req = Request {
        mode: match sub {
            "screen" => Mode::Screen(None),
            "full" => Mode::Full,
            _ => Mode::Region,
        },
        ..Request::default()
    };
    let mut region_text = None;
    let mut number = None;
    let mut path = None;
    let mut delay = None;
    let mut it = args[1..].iter();
    while let Some(arg) = it.next() {
        let (name, inline) = match arg.split_once('=') {
            Some((n, v)) => (n, Some(v.to_owned())),
            None => (arg.as_str(), None),
        };
        let name = name.trim_start_matches('-');
        let mut value = |what: &str| {
            inline
                .clone()
                .or_else(|| it.next().cloned())
                .ok_or_else(|| format!("flag needs an argument: -{what}"))
        };
        match (name, sub) {
            ("p" | "path", _) => path = Some(value(name)?),
            ("d" | "delay", _) => delay = Some(value(name)?),
            ("c" | "clipboard", _) => req.clipboard = true,
            ("r" | "raw", _) => req.raw = true,
            ("region", "gui" | "screen") => region_text = Some(value(name)?),
            ("pin", "gui" | "screen") => req.pin = true,
            ("g" | "print-geometry", "gui") => req.geometry = true,
            ("s" | "accept-on-select", "gui") => req.accept_on_select = true,
            ("last-region", "gui") => req.last_region = true,
            ("n" | "number", "screen") => number = Some(value(name)?),
            _ => return Err(format!("flag provided but not defined: {arg}")),
        }
    }
    if req.raw || req.geometry {
        return Err("-r and -g print to this console, which the resident Arke cannot; \
                    use -p or -c"
            .into());
    }
    if let Some(p) = path {
        let abs = std::path::absolute(&p).map_err(|e| e.to_string())?;
        if !abs.exists() && !abs.parent().is_some_and(std::path::Path::exists) {
            return Err("Invalid path, must be an existing directory or a new file in an existing directory".into());
        }
        req.save = true;
        req.path = Some(abs);
    }
    if let Some(text) = region_text {
        req.region = Some(parse_region(&text).ok_or(
            "Invalid region, use 'WxH+X+Y' or 'all' or 'screen0/screen1/...'.",
        )?);
    }
    if let Some(n) = number {
        if let Ok(n) = n.trim().parse::<usize>() {
            req.mode = Mode::Screen(Some(n));
        }
    }
    let delay = delay.unwrap_or_default();
    let ms: i64 = if delay.trim().is_empty() {
        0
    } else {
        delay.trim().parse().unwrap_or(0)
    };
    if ms < 0 {
        return Err("Invalid delay, it must be a number greater than 0".into());
    }
    req.delay_ms = ms.unsigned_abs();
    if req.accept_on_select && !req.save && !req.clipboard && !req.pin {
        req.save = true;
    }
    if sub != "gui" && !(req.clipboard || req.pin || req.save) {
        req.save = true;
    }
    Ok(Command::Capture(req))
}

/// `scroll [--window] [-d <ms>]`: what to do with the picture is chosen in its editor.
fn parse_scroll(args: &[String]) -> Result<Command, String> {
    let bad = || "Invalid delay, it must be a number greater than 0".to_owned();
    let (mode, args) = match args {
        [first, rest @ ..] if matches!(first.as_str(), "-w" | "--window") => (Mode::ScrollWindow, rest),
        _ => (Mode::Scroll, args),
    };
    let delay_ms = match args {
        [] => 0,
        [flag, ms] if matches!(flag.as_str(), "-d" | "--delay") => ms.trim().parse().map_err(|_| bad())?,
        _ => return Err("scroll only takes --window and -d <ms>".into()),
    };
    Ok(Command::Capture(Request { mode, delay_ms, ..Request::default() }))
}

fn parse_config(args: &[String]) -> Result<Command, String> {
    match args {
        [] => Ok(Command::Config(false)),
        [one] if one.trim_start_matches('-') == "check" => Ok(Command::Config(true)),
        _ => Err("changing settings from the command line is not available in Shot; \
                  use the Configuration window"
            .into()),
    }
}

/// `WxH+X+Y` (separators `x , . space +`), `all`, `screenN`.
pub(crate) fn parse_region(text: &str) -> Option<CliRegion> {
    if text == "all" {
        return Some(CliRegion::All);
    }
    if let Some(n) = text.strip_prefix("screen").and_then(|n| n.parse().ok()) {
        return Some(CliRegion::Screen(n));
    }
    let b = text.as_bytes();
    let mut nums: Vec<i32> = Vec::new();
    let mut i = 0;
    while i < b.len() && nums.len() < 4 {
        let neg = b[i] == b'-' && b.get(i + 1).is_some_and(u8::is_ascii_digit);
        if neg || b[i].is_ascii_digit() {
            let start = i;
            i += 1;
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
            nums.push(text[start..i].parse().ok()?);
        } else {
            i += 1;
        }
    }
    let [w, h, x, y] = nums[..] else {
        return None;
    };
    Some(CliRegion::Rect {
        x: x.min(x + w),
        y: y.min(y + h),
        w: w.abs(),
        h: h.abs(),
    })
}

/// The arguments for `req` in the form [`parse`] reads back (what the process forwards).
pub(crate) fn to_args(req: &Request) -> Vec<String> {
    let mut out = vec![
        match req.mode {
            Mode::Screen(_) => "screen",
            Mode::Full => "full",
            Mode::Scroll | Mode::ScrollWindow => "scroll",
            _ => "gui",
        }
        .to_owned(),
    ];
    if req.mode == Mode::ScrollWindow {
        out.push("--window".into());
    }
    if let Mode::Screen(Some(n)) = req.mode {
        out.extend(["-n".into(), n.to_string()]);
    }
    if let Some(p) = &req.path {
        out.extend(["-p".into(), p.to_string_lossy().into_owned()]);
    }
    if req.clipboard {
        out.push("-c".into());
    }
    if req.pin {
        out.push("--pin".into());
    }
    if req.accept_on_select {
        out.push("-s".into());
    }
    if req.last_region {
        out.push("--last-region".into());
    }
    match req.region {
        Some(CliRegion::Rect { x, y, w, h }) => out.extend(["--region".into(), format!("{w}x{h}+{x}+{y}")]),
        Some(CliRegion::All) => out.extend(["--region".into(), "all".into()]),
        Some(CliRegion::Screen(n)) => out.extend(["--region".into(), format!("screen{n}")]),
        None => {}
    }
    if req.delay_ms > 0 {
        out.extend(["-d".into(), req.delay_ms.to_string()]);
    }
    out
}

/// `arke.exe gui -c ...` as its own short process: checks, forwards, exits 0 or 1.
pub(crate) fn run(args: &[String]) -> ExitCode {
    crate::bench_index::console::attach();
    let say = |text: &str, code: u8| {
        if code == 0 {
            crate::bench_index::console::stdout(text);
        } else {
            crate::bench_index::console::stderr(text);
        }
        ExitCode::from(code)
    };
    match parse(args) {
        Ok(Command::Help) => say(USAGE, 0),
        Ok(Command::Version) => say("Shot (Arke), from FlameSharp\nBased on Flameshot (GPL-3.0)\n", 0),
        Ok(Command::Config(true)) => say("No errors detected.\n", 0),
        Ok(Command::Config(false)) => forward(&["config".to_owned()], &say),
        Ok(Command::Capture(req)) => forward(&to_args(&req), &say),
        Err(err) => say(&format!("arke: error: {err}\nSee arke --help.\n"), 1),
    }
}

fn forward(args: &[String], say: &dyn Fn(&str, u8) -> ExitCode) -> ExitCode {
    let json = serde_json::json!({ "v": crate::api::VERSION, "cmd": "shot", "args": args });
    if crate::api_host::forward(&json.to_string()) {
        ExitCode::SUCCESS
    } else {
        say("arke: error: Arke did not take the request.\n", 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Result<Command, String> {
        parse(&s.split_whitespace().map(str::to_owned).collect::<Vec<_>>())
    }

    #[test]
    fn gui_clipboard() {
        let Ok(Command::Capture(r)) = p("gui -c") else { panic!() };
        assert!(r.clipboard && !r.save && r.mode == Mode::Region);
    }

    #[test]
    fn screen_saves_by_default() {
        let Ok(Command::Capture(r)) = p("screen -n 1 -d 500") else { panic!() };
        assert!(r.save && r.mode == Mode::Screen(Some(1)) && r.delay_ms == 500);
        let Ok(Command::Capture(r)) = p("full") else { panic!() };
        assert!(r.save && r.mode == Mode::Full);
    }

    #[test]
    fn scroll_command() {
        let Ok(Command::Capture(r)) = p("scroll -d 300") else { panic!() };
        assert!(r.mode == Mode::Scroll && r.delay_ms == 300 && !r.save);
        assert_eq!(parse(&to_args(&r)), Ok(Command::Capture(r)));
        assert!(p("scroll -c").is_err());
        assert!(is_command("scroll"));
    }

    #[test]
    fn accept_on_select_saves() {
        let Ok(Command::Capture(r)) = p("gui -s") else { panic!() };
        assert!(r.accept_on_select && r.save);
    }

    #[test]
    fn regions() {
        assert_eq!(parse_region("100x200+10+20"), Some(CliRegion::Rect { x: 10, y: 20, w: 100, h: 200 }));
        assert_eq!(parse_region("100x200-10+20"), Some(CliRegion::Rect { x: -10, y: 20, w: 100, h: 200 }));
        assert_eq!(parse_region("all"), Some(CliRegion::All));
        assert_eq!(parse_region("screen2"), Some(CliRegion::Screen(2)));
        assert_eq!(parse_region("nope"), None);
    }

    #[test]
    fn errors() {
        assert!(p("gui -d -5").is_err());
        assert!(p("gui --bogus").is_err());
        assert!(p("gui -r").is_err());
        assert!(p("zzz").is_err());
        assert!(p("gui --region").is_err());
        assert_eq!(p("-h"), Ok(Command::Help));
    }

    #[test]
    fn forwarded_args_read_back() {
        let Ok(Command::Capture(r)) = p("gui -c --pin --region 10x20+1+2 -d 300") else { panic!() };
        assert_eq!(parse(&to_args(&r)), Ok(Command::Capture(r)));
    }
}
