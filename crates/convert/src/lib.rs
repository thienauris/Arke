// Ported from Atlas File Manager (https://github.com/neondeex/atlas-filemanager),
// crates/atlas-core/src/convert/mod.rs at af38de5. AGPL-3.0; copyright the Atlas authors.
// Changed for Arke: no edition limits, std threads instead of rayon, `Job` for background
// runs, Windows media code in `media`.

//! Local conversion that never changes the source: catalog -> immutable [`Plan`] -> workers.
//! No UI here, and no engine or codec is bundled.
//!
//! A caller: [`Tools::discover`] (off the UI thread), [`targets`] for the selection,
//! [`Plan::build`], then [`spawn`] and read [`Job::events`]. Same-format actions are in
//! [`actions`] and run with [`spawn_action`].

pub mod actions;
mod books;
mod catalog;
mod contacts;
pub mod engines;
pub mod extensions;
mod flac;
mod job;
#[cfg(windows)]
mod media;
mod native;
mod office;
mod pages;
mod pcm;
mod process;
mod subtitles;
mod tools;
mod vector;

pub use catalog::{
    Backend, ConversionOption, FORMATS, Format, extension, locked_engines, native_options, options,
    route, targets, wheel_options,
};
pub use job::{Event, Job, spawn, spawn_action, spawn_command};
pub use tools::{SystemAudio, Tool, Tools};

use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

#[derive(Clone, Debug)]
pub struct Settings {
    pub quality: u8,
    /// Maximum image edge; None preserves the original dimensions.
    pub max_edge: Option<u32>,
    /// None saves beside each source.
    pub output_dir: Option<PathBuf>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            quality: 90,
            max_edge: None,
            output_dir: None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Command {
    pub source: PathBuf,
    pub target: &'static Format,
    pub backend: Backend,
}

#[derive(Clone, Debug)]
pub struct Plan {
    pub commands: Vec<Command>,
    pub settings: Settings,
    pub tools: Tools,
}

impl Plan {
    pub fn build_native(
        paths: &[PathBuf],
        extension: &str,
        settings: Settings,
        tools: Tools,
    ) -> Result<Self> {
        Self::build_wheel(paths, extension, settings, tools, &[])
    }
    /// Wheel plans: native routes, Opus and the provider-installed `extra` engines.
    pub fn build_wheel(
        paths: &[PathBuf],
        extension: &str,
        settings: Settings,
        tools: Tools,
        extra: &[Tool],
    ) -> Result<Self> {
        let tools = tools.native_and(extra);
        let target = FORMATS
            .iter()
            .find(|format| format.extension == extension)
            .context("Unknown output format")?;
        for source in paths {
            if catalog::extension(source) != extension
                && catalog::route(source, target, &tools).is_some_and(|backend| {
                    backend
                        .required_tools()
                        .iter()
                        .any(|tool| *tool != Tool::Opus && !extra.contains(tool))
                })
            {
                bail!("This route is not implemented by Arke or Windows; only the Opus encoder is enabled");
            }
        }
        Self::build(paths, extension, settings, tools)
    }
    pub fn build(
        paths: &[PathBuf],
        extension: &str,
        settings: Settings,
        tools: Tools,
    ) -> Result<Self> {
        let target = FORMATS
            .iter()
            .find(|f| f.extension == extension)
            .context("Unknown output format")?;
        if paths.is_empty() {
            bail!("Select at least one file");
        }
        let mut commands = Vec::with_capacity(paths.len());
        for source in paths {
            if !source.is_file() {
                bail!("Not a local file: {}", source.display());
            }
            if catalog::extension(source) == target.extension {
                continue;
            }
            let backend =
                catalog::route(source, target, &tools).context("Incompatible conversion")?;
            if !backend.available(&tools) {
                bail!("Install {} to convert this file", backend.name());
            }
            commands.push(Command {
                source: std::path::absolute(source)?,
                target,
                backend,
            });
        }
        if commands.is_empty() {
            bail!("These files already use the selected format");
        }
        if settings.output_dir.as_ref().is_some_and(|p| !p.is_dir()) {
            bail!("Output folder does not exist");
        }
        Ok(Self {
            commands,
            settings,
            tools,
        })
    }
}

#[derive(Clone, Debug)]
pub enum Outcome {
    Created { source: PathBuf, output: PathBuf },
    Failed { source: PathBuf, error: String },
    Cancelled { source: PathBuf },
}

#[derive(Clone, Debug, Default)]
pub struct Report {
    pub outcomes: Vec<Outcome>,
}

impl Report {
    pub fn outputs(&self) -> Vec<PathBuf> {
        self.outcomes
            .iter()
            .filter_map(|r| {
                if let Outcome::Created { output, .. } = r {
                    Some(output.clone())
                } else {
                    None
                }
            })
            .collect()
    }
    pub fn errors(&self) -> Vec<String> {
        self.outcomes
            .iter()
            .filter_map(|r| {
                if let Outcome::Failed { source, error } = r {
                    Some(format!("{}: {error}", source.display()))
                } else {
                    None
                }
            })
            .collect()
    }
    pub fn cancelled(&self) -> usize {
        self.outcomes
            .iter()
            .filter(|r| matches!(r, Outcome::Cancelled { .. }))
            .count()
    }
}

/// Two workers cap simultaneous decoders/processes and peak memory. Results keep input
/// order. Blocks until done: from a UI use [`spawn`].
pub fn execute(
    plan: &Plan,
    cancel: &Arc<AtomicBool>,
    progress: impl Fn(usize, usize, &Path) + Sync,
) -> Report {
    let done = AtomicUsize::new(0);
    let next = AtomicUsize::new(0);
    let total = plan.commands.len();
    let run = |command: &Command| {
        let outcome = if cancel.load(Ordering::Relaxed) {
            Outcome::Cancelled {
                source: command.source.clone(),
            }
        } else {
            match execute_one(command, plan, cancel) {
                Ok(output) => Outcome::Created {
                    source: command.source.clone(),
                    output,
                },
                Err(_) if cancel.load(Ordering::Relaxed) => Outcome::Cancelled {
                    source: command.source.clone(),
                },
                Err(error) => Outcome::Failed {
                    source: command.source.clone(),
                    error: format!("{error:#}"),
                },
            }
        };
        progress(
            done.fetch_add(1, Ordering::Relaxed) + 1,
            total,
            &command.source,
        );
        outcome
    };
    let finished = parking_lot::Mutex::new(Vec::with_capacity(total));
    let work = || {
        loop {
            let index = next.fetch_add(1, Ordering::Relaxed);
            let Some(command) = plan.commands.get(index) else {
                break;
            };
            let outcome = run(command);
            finished.lock().push((index, outcome));
        }
    };
    std::thread::scope(|scope| {
        // Without a second thread the caller's own does everything.
        let helper = (total > 1).then(|| std::thread::Builder::new().spawn_scoped(scope, work));
        work();
        drop(helper);
    });
    let mut finished = finished.into_inner();
    finished.sort_by_key(|(index, _)| *index);
    Report {
        outcomes: finished.into_iter().map(|(_, outcome)| outcome).collect(),
    }
}

fn execute_one(command: &Command, plan: &Plan, cancel: &AtomicBool) -> Result<PathBuf> {
    let parent = plan
        .settings
        .output_dir
        .as_deref()
        .or_else(|| command.source.parent())
        .context("Missing output directory")?;
    if command.backend == Backend::PdfPages {
        return pages::execute(command, plan, parent, cancel);
    }
    // Keep a path guard rather than an open file handle: system codecs can
    // require exclusive access to their destination. The guard still removes
    // every failed/cancelled temporary and publishes with noclobber atomically.
    let output = tempfile::Builder::new()
        .prefix(".arke-convert-")
        .suffix(&format!(".{}", command.target.extension))
        .tempfile_in(parent)?
        .into_temp_path();
    match command.backend {
        Backend::Image => native::image(command, &plan.settings, &output)?,
        Backend::Data => native::data(command, &output)?,
        Backend::Sheet => native::sheet(command, &output)?,
        Backend::Markdown => native::markdown(command, &output)?,
        Backend::Text => native::text(command, &output)?,
        Backend::OfficePackage => office::normalize(command, &output, cancel)?,
        Backend::Archive => native::archive(command, &output, cancel)?,
        Backend::Subtitles => subtitles::convert(command, &output)?,
        Backend::Pcm => pcm::convert(command, &output, cancel)?,
        Backend::Flac => flac::convert(command, &output, cancel)?,
        Backend::Vector => vector::convert(command, &plan.settings, &output)?,
        Backend::Contacts => contacts::convert(command, &output)?,
        Backend::Book => books::convert(command, &output)?,
        Backend::SystemPdfText => {
            let text = pages::recognize(&command.source, parent, cancel)?;
            native::extracted_document(&text, command.target.extension, &output)?;
        }
        Backend::SystemVideo => {
            #[cfg(target_os = "windows")]
            media::convert_video(
                &command.source,
                &output,
                plan.settings.quality,
                plan.settings.max_edge,
                cancel,
            )
            .map_err(anyhow::Error::msg)?;
            #[cfg(not(target_os = "windows"))]
            bail!("Windows video conversion is unavailable on this platform");
        }
        Backend::SystemAudio => {
            #[cfg(target_os = "windows")]
            {
                use media::{convert_audio, AudioTarget};
                let target = match command.target.extension {
                    "wav" | "aiff" | "au" | "flac" => AudioTarget::Wave,
                    "mp3" => AudioTarget::Mp3,
                    "aac" => AudioTarget::Aac,
                    "m4a" => AudioTarget::M4a,
                    _ => bail!("Unsupported Windows audio target"),
                };
                let bridge;
                let source = if ["aiff", "aifc", "au"]
                    .contains(&catalog::extension(&command.source).as_str())
                {
                    bridge = tempfile::Builder::new()
                        .prefix(".arke-pcm-")
                        .suffix(".wav")
                        .tempfile_in(parent)?
                        .into_temp_path();
                    let pcm = Command {
                        source: command.source.clone(),
                        target: FORMATS
                            .iter()
                            .find(|f| f.extension == "wav")
                            .context("Missing WAV format")?,
                        backend: Backend::Pcm,
                    };
                    pcm::convert(&pcm, &bridge, cancel)?;
                    bridge.as_ref()
                } else {
                    command.source.as_path()
                };
                if ["aiff", "au", "flac"].contains(&command.target.extension) {
                    let decoded = tempfile::Builder::new()
                        .prefix(".arke-decoded-")
                        .suffix(".wav")
                        .tempfile_in(parent)?
                        .into_temp_path();
                    convert_audio(source, &decoded, target, plan.settings.quality, cancel)
                        .map_err(anyhow::Error::msg)?;
                    let native = Command {
                        source: decoded.to_path_buf(),
                        target: command.target,
                        backend: if command.target.extension == "flac" {
                            Backend::Flac
                        } else {
                            Backend::Pcm
                        },
                    };
                    if native.backend == Backend::Flac {
                        flac::convert(&native, &output, cancel)?;
                    } else {
                        pcm::convert(&native, &output, cancel)?;
                    }
                } else {
                    convert_audio(source, &output, target, plan.settings.quality, cancel)
                        .map_err(anyhow::Error::msg)?;
                }
            }
            #[cfg(not(target_os = "windows"))]
            bail!("Windows audio conversion is unavailable on this platform");
        }
        Backend::External(tool) => process::convert(tool, command, plan, &output, cancel)?,
        Backend::PdfPages => bail!("Page export uses a directory"),
    }
    if cancel.load(Ordering::Relaxed) {
        bail!("Cancelled");
    }
    publish(output, |index| {
        output_name(&command.source, parent, command.target.extension, index)
    })
}

/// Flush a finished temporary and claim the first free `name(index)`.
pub(crate) fn publish(
    mut output: tempfile::TempPath,
    name: impl Fn(usize) -> PathBuf,
) -> Result<PathBuf> {
    if std::fs::metadata(&output)?.len() == 0 {
        bail!("The engine produced an empty file");
    }
    std::fs::File::options()
        .read(true)
        .write(true)
        .open(&output)?
        .sync_all()?;
    // persist_noclobber atomically claims a destination, including races with
    // other workers/applications. Never truncate an existing file or a symlink.
    for index in 0..10_000 {
        let destination = name(index);
        match output.persist_noclobber(&destination) {
            Ok(()) => return Ok(destination),
            Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {
                output = error.path;
            }
            Err(error) => return Err(error.error.into()),
        }
    }
    bail!("Too many files with the same output name")
}

fn output_name(source: &Path, parent: &Path, extension: &str, index: usize) -> PathBuf {
    let mut stem = source.file_stem().unwrap_or_default().to_os_string();
    if catalog::extension(source).starts_with("tar.") {
        stem = Path::new(&stem)
            .file_stem()
            .unwrap_or_default()
            .to_os_string();
    }
    if index > 0 {
        stem.push(format!(" ({index})"));
    }
    stem.push(format!(".{extension}"));
    parent.join(stem)
}

#[cfg(test)]
mod tests;
#[cfg(all(test, windows))]
mod windows_tests;
#[cfg(test)]
mod format_tests;
