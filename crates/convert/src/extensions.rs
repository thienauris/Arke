// Ported from Atlas File Manager (https://github.com/neondeex/atlas-filemanager),
// crates/atlas-model/src/ext_model.rs and crates/atlas-core/src/ext/{registry.rs,runner} at
// af38de5. AGPL-3.0; copyright the Atlas authors.
// Changed for Arke: only declarative commands that opt into the Actions ring.

//! Commands added to the Actions side by `<extensions folder>/<name>/extension.toml`. A command is
//! a program with arguments, never a shell line: the template is split on spaces and placeholders
//! are filled per argument, and the program must be one the command lists in `requires`.

use super::{Outcome, Report};
use serde::Deserialize;
use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

#[derive(Deserialize)]
struct Manifest {
    id: String,
    name: String,
    #[serde(default)]
    tools: Vec<ToolSpec>,
    #[serde(default)]
    commands: Vec<Declared>,
}

#[derive(Deserialize)]
struct ToolSpec {
    name: String,
    path: String,
}

#[derive(Default, Deserialize)]
struct Accepts {
    #[serde(default)]
    extensions: Vec<String>,
    #[serde(default)]
    dirs: bool,
    #[serde(default)]
    any: bool,
}

impl Accepts {
    fn matches(&self, path: &Path, is_dir: bool) -> bool {
        if self.any {
            return true;
        }
        if is_dir {
            return self.dirs;
        }
        path.extension().is_some_and(|extension| {
            self.extensions
                .iter()
                .any(|accepted| extension.eq_ignore_ascii_case(accepted))
        })
    }
}

/// A value asked for before running, filled in where the template says `{prompt:NAME}`.
#[derive(Clone, Debug, Deserialize)]
pub struct Prompt {
    /// The placeholder's name.
    pub name: String,
    /// What the field is called.
    pub label: String,
    /// What it starts with.
    #[serde(default)]
    pub default: String,
}

const fn yes() -> bool {
    true
}

#[derive(Deserialize)]
struct Declared {
    id: String,
    title: String,
    #[serde(default)]
    accepts: Accepts,
    #[serde(default)]
    run: String,
    #[serde(default)]
    requires: Vec<String>,
    #[serde(default = "yes")]
    per_file: bool,
    #[serde(default)]
    prompts: Vec<Prompt>,
    #[serde(default)]
    ring: bool,
}

/// A command ready to run on the selection it was found for.
#[derive(Clone, Debug)]
pub struct ExtensionCommand {
    /// `extension id/command id`.
    pub id: String,
    /// What the wheel and the panel call it.
    pub title: String,
    /// The extension's name, shown as the engine.
    pub extension: String,
    /// Values to ask for first.
    pub prompts: Vec<Prompt>,
    run: String,
    per_file: bool,
    /// The programs it declared, found on this computer.
    tools: HashMap<String, PathBuf>,
}

fn on_path(name: &str) -> Option<PathBuf> {
    let file = if Path::new(name).extension().is_some() {
        name.to_owned()
    } else {
        format!("{name}{}", std::env::consts::EXE_SUFFIX)
    };
    std::env::split_paths(&std::env::var_os("PATH")?)
        .filter(|folder| folder.is_absolute())
        .map(|folder| folder.join(&file))
        .find(|path| path.is_file())
}

fn manifests(folder: &Path) -> Vec<(PathBuf, Manifest)> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut found: Vec<(PathBuf, Manifest)> = entries
        .flatten()
        .take(256)
        .filter_map(|entry| {
            let folder = entry.path();
            let text = std::fs::read_to_string(folder.join("extension.toml")).ok()?;
            // A manifest that does not read adds nothing, rather than hiding the others.
            let manifest = toml::from_str(&text).ok()?;
            Some((folder, manifest))
        })
        .collect();
    found.sort_by(|a, b| a.1.id.cmp(&b.1.id));
    found
}

/// The ring commands under `folder` that take every one of `paths` (each with "is a folder") and
/// whose programs are all found: among `engines`, the extensions' own tools, or on `PATH`.
pub fn ring_commands(
    folder: &Path,
    paths: &[(PathBuf, bool)],
    engines: &[(String, PathBuf)],
) -> Vec<ExtensionCommand> {
    if paths.is_empty() {
        return Vec::new();
    }
    let manifests = manifests(folder);
    let mut known: HashMap<String, PathBuf> = engines.iter().cloned().collect();
    for (folder, manifest) in &manifests {
        for tool in &manifest.tools {
            let path = folder.join(&tool.path);
            if path.is_file() {
                known.entry(tool.name.clone()).or_insert(path);
            }
        }
    }
    let mut commands = Vec::new();
    for (_, manifest) in manifests {
        for command in manifest.commands {
            if !command.ring
                || command.run.trim().is_empty()
                || !paths
                    .iter()
                    .all(|(path, is_dir)| command.accepts.matches(path, *is_dir))
            {
                continue;
            }
            let tools: Option<HashMap<String, PathBuf>> = command
                .requires
                .iter()
                .map(|name| {
                    let path = known.get(name).cloned().or_else(|| on_path(name))?;
                    Some((name.clone(), path))
                })
                .collect();
            let Some(tools) = tools else {
                continue;
            };
            commands.push(ExtensionCommand {
                id: format!("{}/{}", manifest.id, command.id),
                title: command.title.trim_end_matches('…').to_owned(),
                extension: manifest.name.clone(),
                prompts: command.prompts,
                run: command.run,
                per_file: command.per_file,
                tools,
            });
        }
    }
    commands
}

fn substitute(token: &str, path: &Path, answers: &HashMap<String, String>) -> String {
    let dir = path
        .parent()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ext = path
        .extension()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut out = token
        .replace("{input}", &path.to_string_lossy())
        .replace("{dir}", &dir)
        .replace("{stem}", &stem)
        .replace("{ext}", &ext)
        .replace("{output}", &format!("{dir}/{stem}_out.{ext}"));
    for (name, value) in answers {
        out = out.replace(&format!("{{prompt:{name}}}"), value);
    }
    out
}

fn arguments(run: &str, inputs: &[PathBuf], answers: &HashMap<String, String>) -> Vec<String> {
    let primary = inputs.first().cloned().unwrap_or_default();
    let mut arguments = Vec::new();
    for token in run.split_whitespace() {
        if token == "{input}" && inputs.len() > 1 {
            arguments.extend(inputs.iter().map(|p| p.to_string_lossy().into_owned()));
        } else {
            arguments.push(substitute(token, &primary, answers));
        }
    }
    arguments
}

fn run_one(
    command: &ExtensionCommand,
    inputs: &[PathBuf],
    answers: &HashMap<String, String>,
    cancel: &AtomicBool,
) -> Result<(), String> {
    let text = |error: std::io::Error| error.to_string();
    let arguments = arguments(&command.run, inputs, answers);
    let (program, rest) = arguments.split_first().ok_or("Empty command")?;
    let program = command
        .tools
        .get(program)
        .ok_or_else(|| format!("Extension command uses an undeclared tool: {program}"))?;
    // A file, not a pipe: a chatty program can't stall while nobody reads.
    let mut errors = tempfile::tempfile().map_err(text)?;
    let mut process = std::process::Command::new(program);
    process
        .args(rest)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(errors.try_clone().map_err(text)?));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // No console window.
        process.creation_flags(0x0800_0000);
    }
    let mut child = process.spawn().map_err(text)?;
    let status = loop {
        if cancel.load(Ordering::Relaxed) {
            // Already gone is as good.
            let _ = child.kill();
            let _ = child.wait();
            return Err("Cancelled".to_owned());
        }
        if let Some(status) = child.try_wait().map_err(text)? {
            break status;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    if status.success() {
        return Ok(());
    }
    let mut message = Vec::new();
    errors.seek(SeekFrom::Start(0)).map_err(text)?;
    errors
        .take(4096)
        .read_to_end(&mut message)
        .map_err(text)?;
    let message = String::from_utf8_lossy(&message).trim().to_owned();
    Err(if message.is_empty() {
        status.to_string()
    } else {
        message
    })
}

/// Runs `command` on `paths`, once per file or once for all of them. The report lists the
/// `{output}` files that appeared, and what failed.
pub fn run(
    command: &ExtensionCommand,
    paths: &[PathBuf],
    answers: &HashMap<String, String>,
    cancel: &AtomicBool,
    progress: impl Fn(usize, usize, &Path),
) -> Report {
    let batches: Vec<&[PathBuf]> = if command.per_file {
        paths.chunks(1).collect()
    } else {
        vec![paths]
    };
    let total = batches.len();
    let mut report = Report::default();
    for (index, batch) in batches.into_iter().enumerate() {
        let Some(source) = batch.first() else {
            continue;
        };
        if cancel.load(Ordering::Relaxed) {
            report.outcomes.push(Outcome::Cancelled {
                source: source.clone(),
            });
            continue;
        }
        let output = command
            .run
            .contains("{output}")
            .then(|| PathBuf::from(substitute("{output}", source, answers)))
            .filter(|output| !output.exists());
        match run_one(command, batch, answers, cancel) {
            Ok(()) => {
                if let Some(output) = output.filter(|output| output.is_file()) {
                    report.outcomes.push(Outcome::Created {
                        source: source.clone(),
                        output: output.components().collect(),
                    });
                }
            }
            Err(_) if cancel.load(Ordering::Relaxed) => {
                report.outcomes.push(Outcome::Cancelled {
                    source: source.clone(),
                });
            }
            Err(error) => report.outcomes.push(Outcome::Failed {
                source: source.clone(),
                error,
            }),
        }
        progress(index + 1, total, source);
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_commands_need_opt_in_matching_paths_and_found_tools() {
        let folder = tempfile::tempdir().unwrap();
        let extension = folder.path().join("img");
        std::fs::create_dir(&extension).unwrap();
        std::fs::write(
            extension.join("extension.toml"),
            r#"
id = "img"
name = "Img"

[[commands]]
id = "ring-png"
title = "Ring PNG"
ring = true
requires = ["x"]
accepts = { extensions = ["png"] }
run = "x {input}"

[[commands]]
id = "menu-only"
title = "Menu only"
accepts = { extensions = ["png"] }
run = "x {input}"

[[commands]]
id = "needs-tool"
title = "Needs tool"
ring = true
requires = ["definitely-not-installed-tool"]
accepts = { extensions = ["png"] }
run = "definitely-not-installed-tool {input}"
"#,
        )
        .unwrap();
        let engines = [("x".to_owned(), PathBuf::from("x.exe"))];
        let png = [(PathBuf::from("a.png"), false)];
        let ids: Vec<String> = ring_commands(folder.path(), &png, &engines)
            .into_iter()
            .map(|command| command.id)
            .collect();
        assert_eq!(ids, ["img/ring-png"]);
        let mixed = [
            (PathBuf::from("a.png"), false),
            (PathBuf::from("b.jpg"), false),
        ];
        assert!(ring_commands(folder.path(), &mixed, &engines).is_empty());
    }

    #[test]
    fn placeholders_stay_one_argument_each() {
        let answers = HashMap::from([("w".to_owned(), "64".to_owned())]);
        let arguments = arguments(
            "tool -resize {prompt:w} {input} {dir}/{stem}.png",
            &[PathBuf::from("a b/c d.jpg")],
            &answers,
        );
        assert_eq!(
            arguments,
            ["tool", "-resize", "64", "a b/c d.jpg", "a b/c d.png"]
        );
    }
}
