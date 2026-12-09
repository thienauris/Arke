//! Custom shell commands: a named command run hidden, from the palette or its own hotkey, whose
//! output the palette can show. Ported from Tinycast (owner's own project) `commands.go`.

use serde::{Deserialize, Deserializer, Serialize};

/// The shell a command runs in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Shell {
    /// `cmd.exe`.
    Cmd,
    /// Windows PowerShell (the default).
    #[default]
    PowerShell,
}

impl Shell {
    /// `cmd` (any case) is cmd; anything else PowerShell, like Tinycast.
    pub(crate) fn from_name(name: &str) -> Self {
        if name.eq_ignore_ascii_case("cmd") {
            Self::Cmd
        } else {
            Self::PowerShell
        }
    }

    /// Lower-case name, as stored and searched.
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Cmd => "cmd",
            Self::PowerShell => "powershell",
        }
    }
}

impl<'de> Deserialize<'de> for Shell {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let text = String::deserialize(d)?;
        Ok(if text.eq_ignore_ascii_case("cmd") {
            Self::Cmd
        } else {
            Self::PowerShell
        })
    }
}

/// A named shell command.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct CustomCommand {
    /// Shown name.
    pub(crate) name: String,
    /// The command text.
    pub(crate) command: String,
    /// Which shell runs it.
    pub(crate) shell: Shell,
    /// Its own global key (`Ctrl+Alt+D`), empty for none.
    pub(crate) hotkey: String,
    /// Ask before running.
    pub(crate) confirm: bool,
    /// Show the output even when it succeeded quietly.
    pub(crate) show_output: bool,
}

/// The starter commands of Tinycast.
pub(crate) fn defaults() -> Vec<CustomCommand> {
    vec![
        CustomCommand {
            name: "Xoá cache DNS".into(),
            command: "ipconfig /flushdns".into(),
            shell: Shell::Cmd,
            show_output: true,
            ..CustomCommand::default()
        },
        CustomCommand {
            name: "Địa chỉ IP".into(),
            command: "Get-NetIPAddress -AddressFamily IPv4 | Where-Object IPAddress -notlike '127.*' | ForEach-Object { \"$($_.InterfaceAlias): $($_.IPAddress)\" }".into(),
            show_output: true,
            ..CustomCommand::default()
        },
        CustomCommand {
            name: "Khởi động lại Explorer".into(),
            command: "Stop-Process -Name explorer -Force".into(),
            confirm: true,
            ..CustomCommand::default()
        },
    ]
}

/// How a result looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    /// Exit code 0, nothing on stderr.
    Ok,
    /// Exit code 0 but stderr had text.
    Warning,
    /// Non-zero exit code.
    Failed,
}

/// What the palette shows after a run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Outcome {
    /// Ok, warning or failed.
    pub(crate) status: Status,
    /// First line: the command's name or what went wrong.
    pub(crate) head: String,
    /// The text under it, one palette row per line.
    pub(crate) body: String,
    /// `false` = done quietly: no need to open the palette.
    pub(crate) show: bool,
}

impl CustomCommand {
    /// Pure: how a finished run shows.
    pub(crate) fn describe(&self, code: i32, output: &str, err_out: &str) -> Outcome {
        if code != 0 {
            let body = [err_out, output, "(lệnh không in ra thông báo nào)"]
                .into_iter()
                .find(|s| !s.is_empty())
                .unwrap_or_default();
            return Outcome {
                status: Status::Failed,
                head: format!("\"{}\" lỗi (mã {code})", self.name),
                body: body.into(),
                show: true,
            };
        }
        if !err_out.is_empty() {
            let body = if output.is_empty() {
                err_out.to_owned()
            } else {
                format!("{err_out}\n{output}")
            };
            return Outcome {
                status: Status::Warning,
                head: format!("\"{}\" chạy xong nhưng có cảnh báo", self.name),
                body,
                show: true,
            };
        }
        Outcome {
            status: Status::Ok,
            head: self.name.clone(),
            body: if output.is_empty() {
                "(không có output)".into()
            } else {
                output.into()
            },
            show: self.show_output,
        }
    }
}

/// The text of one result as palette rows: at most 200 non-empty lines.
pub(crate) fn body_lines(body: &str) -> Vec<&str> {
    body.split('\n')
        .map(|l| l.trim_end_matches('\r'))
        .filter(|l| !l.is_empty())
        .take(200)
        .collect()
}

/// Pure: the PowerShell script, wrapped so the exit code comes only from `exit N`, terminating
/// errors or external programs, and progress output stays off stderr.
pub(crate) fn wrap_powershell(command: &str) -> String {
    format!(
        "$ProgressPreference='SilentlyContinue';[Console]::OutputEncoding=[Text.Encoding]::UTF8;& {{\n{command}\n}}; if ($LASTEXITCODE) {{ exit $LASTEXITCODE }}"
    )
}

/// Pure: standard base64 of the script as UTF-16LE, for `-EncodedCommand`: no worries about
/// quotes, `$` or Vietnamese in the command.
pub(crate) fn encode_powershell(script: &str) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let bytes: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(TABLE[((n >> (18 - 6 * i)) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// The raw argument string for `cmd.exe`: `/s` strips exactly the outer quotes, keeping quotes
/// inside the command. `chcp 65001` only helps external programs; cmd builtins still print "d"
/// for "đ", so use PowerShell for Vietnamese output.
pub(crate) fn cmd_args(command: &str) -> String {
    format!("/d /s /c \"chcp 65001>nul & {command}\"")
}

/// What a run produced.
#[derive(Clone, Debug)]
pub(crate) struct RunResult {
    /// Exit code (-1 when it could not start).
    pub(crate) code: i32,
    /// Trimmed stdout.
    pub(crate) output: String,
    /// Trimmed stderr, or why it did not start.
    pub(crate) err_out: String,
}

/// Runs the command hidden and waits (call off the UI thread). No timeout: a command that never
/// ends (a server) only holds the thread that waits for it.
#[cfg(windows)]
pub(crate) fn exec(command: &CustomCommand) -> RunResult {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut cmd;
    match command.shell {
        Shell::Cmd => {
            cmd = Command::new("cmd.exe");
            cmd.raw_arg(cmd_args(&command.command));
        }
        Shell::PowerShell => {
            cmd = Command::new("powershell.exe");
            cmd.args([
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-EncodedCommand",
                &encode_powershell(&wrap_powershell(&command.command)),
            ]);
        }
    }
    cmd.creation_flags(CREATE_NO_WINDOW);
    match cmd.output() {
        Ok(out) => RunResult {
            code: out.status.code().unwrap_or(-1),
            output: String::from_utf8_lossy(&out.stdout).trim().to_owned(),
            err_out: String::from_utf8_lossy(&out.stderr).trim().to_owned(),
        },
        Err(err) => RunResult {
            code: -1,
            output: String::new(),
            err_out: format!("Không chạy được: {err}"),
        },
    }
}

/// Runs the command on a thread of its own; `done` gets how the result shows.
#[cfg(windows)]
pub(crate) fn spawn(command: CustomCommand, done: impl FnOnce(Outcome) + Send + 'static) {
    let spawned = std::thread::Builder::new()
        .name("launcher-command".into())
        .spawn(move || {
            let r = exec(&command);
            done(command.describe(r.code, &r.output, &r.err_out));
        });
    if let Err(err) = spawned {
        log::warn!("custom command: could not start its thread: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cmd(show: bool) -> CustomCommand {
        CustomCommand {
            name: "Thử".into(),
            command: "x".into(),
            show_output: show,
            ..CustomCommand::default()
        }
    }

    #[test]
    fn success_is_quiet_unless_output_is_wanted() {
        let quiet = cmd(false).describe(0, "ok", "");
        assert_eq!((quiet.status, quiet.show), (Status::Ok, false));
        let shown = cmd(true).describe(0, "", "");
        assert_eq!(shown.body, "(không có output)");
        assert!(shown.show);
    }

    #[test]
    fn failure_shows_stderr_first() {
        let r = cmd(false).describe(2, "out", "boom");
        assert_eq!(r.status, Status::Failed);
        assert_eq!(r.head, "\"Thử\" lỗi (mã 2)");
        assert_eq!(r.body, "boom");
        assert_eq!(cmd(false).describe(1, "", "").body, "(lệnh không in ra thông báo nào)");
    }

    #[test]
    fn warning_keeps_both_streams() {
        let r = cmd(false).describe(0, "out", "warn");
        assert_eq!(r.status, Status::Warning);
        assert_eq!(r.body, "warn\nout");
        assert!(r.show);
    }

    #[test]
    fn base64_matches_known_values() {
        // "A" in UTF-16LE is 41 00 → "QQA="; "hi" is 68 00 69 00 → "aABpAA=="
        assert_eq!(encode_powershell("A"), "QQA=");
        assert_eq!(encode_powershell("hi"), "aABpAA==");
        assert_eq!(encode_powershell("abc"), "YQBiAGMA");
    }

    #[test]
    fn cmd_keeps_inner_quotes() {
        assert_eq!(cmd_args("echo \"a\""), "/d /s /c \"chcp 65001>nul & echo \"a\"\"");
    }

    #[test]
    fn output_rows_skip_blank_lines_and_cap() {
        assert_eq!(body_lines("a\r\n\r\nb"), vec!["a", "b"]);
        let long = "x\n".repeat(500);
        assert_eq!(body_lines(&long).len(), 200);
    }

    #[test]
    fn reads_tinycast_settings() {
        let c: CustomCommand = serde_json::from_str(r#"{"name":"n","command":"c","shell":"CMD"}"#).unwrap();
        assert_eq!(c.shell, Shell::Cmd);
        let d: CustomCommand = serde_json::from_str(r#"{"name":"n","command":"c"}"#).unwrap();
        assert_eq!(d.shell, Shell::PowerShell);
    }
}
