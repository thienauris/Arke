// Ported from Atlas File Manager (https://github.com/neondeex/atlas-filemanager),
// crates/atlas-core/src/ext/tool_package.rs and extensions/conversion-{opus,pandoc} at af38de5.
// AGPL-3.0; copyright the Atlas authors.
// Changed for Arke: the two packages are built in, the caller downloads (no HTTP stack here),
// and only zip archives are unpacked.

//! Optional engines the converter can install on request: a pinned download, checked against its
//! size and SHA-256, unpacked aside and published with one rename.

use super::Tool;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

const MAX_EXPANDED: u64 = 2 * 1024 * 1024 * 1024;
const MAX_ENTRIES: usize = 100_000;
const MARKER: &str = ".arke-package-sha256";

/// One engine's pinned download.
#[derive(Debug)]
pub struct Package {
    /// The engine it provides.
    pub tool: Tool,
    /// Its version folder, under the engines folder.
    pub directory: &'static str,
    /// The program's file name.
    pub executable: &'static str,
    /// Where it is downloaded from.
    pub url: &'static str,
    /// SHA-256 of the download.
    pub sha256: &'static str,
    /// Exact size of the download.
    pub download_bytes: u64,
    /// Size of what is kept after unpacking.
    pub installed_bytes: u64,
    /// The folder inside the archive that is unpacked; empty for its top.
    root: &'static str,
    /// The only files kept; empty for all of `root`.
    files: &'static [&'static str],
    /// License name.
    pub license: &'static str,
    /// Where the license is.
    pub license_url: &'static str,
}

/// The engines that can be installed from the converter.
pub static PACKAGES: [Package; 2] = [
    Package {
        tool: Tool::Opus,
        directory: "opus/0.2",
        executable: "opusenc.exe",
        url: "https://archive.mozilla.org/pub/opus/win64/opus-tools-0.2-win64.zip",
        sha256: "84e643f1cc3fd26fc743ea7830392de765507f72846e24719804d3d07f1ad96f",
        download_bytes: 1_459_976,
        installed_bytes: 684_580,
        root: "",
        files: &["opusenc.exe", "opusenc.html", "LICENSE"],
        license: "BSD-2-Clause AND BSD-3-Clause",
        license_url: "https://opus-codec.org/license/",
    },
    Package {
        tool: Tool::Pandoc,
        directory: "pandoc/3.12.1",
        executable: "pandoc.exe",
        url: "https://github.com/jgm/pandoc/releases/download/3.12.1/pandoc-3.12.1-windows-x86_64.zip",
        sha256: "6ef431cb20b2c24a0371fc19200dc49d452be54b1b5c9239f3462841ef53e587",
        download_bytes: 42_154_914,
        installed_bytes: 236_017_543,
        root: "pandoc-3.12.1",
        files: &[],
        license: "GPL-2.0-or-later",
        license_url: "https://github.com/jgm/pandoc/blob/3.12.1/COPYING.md",
    },
];

/// The package providing `tool`, on the platforms the packages are built for.
pub fn package(tool: Tool) -> Option<&'static Package> {
    if !cfg!(all(windows, target_arch = "x86_64")) {
        return None;
    }
    PACKAGES.iter().find(|package| package.tool == tool)
}

/// Where engines are installed: `ARKE_TOOLS_DIR`, else drive D (`D:\Arke\engines`) so the system
/// drive does not fill up, else `%LOCALAPPDATA%\Arke\engines`.
pub fn directory() -> Option<PathBuf> {
    if let Some(chosen) = std::env::var_os("ARKE_TOOLS_DIR")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
    {
        return Some(chosen);
    }
    if cfg!(windows) && Path::new(r"D:\").is_dir() {
        return Some(PathBuf::from(r"D:\Arke\engines"));
    }
    std::env::var_os("LOCALAPPDATA").map(|base| PathBuf::from(base).join("Arke").join("engines"))
}

fn is_installed(destination: &Path, package: &Package) -> bool {
    std::fs::read_to_string(destination.join(MARKER)).is_ok_and(|hash| hash == package.sha256)
        && destination.join(package.executable).is_file()
}

/// The engines installed under `root`, as [`super::Tools::discover_with`] takes them.
pub fn installed(root: &Path) -> Vec<(String, PathBuf)> {
    PACKAGES
        .iter()
        .filter_map(|package| {
            let destination = root.join(package.directory);
            is_installed(&destination, package).then(|| {
                (
                    package.tool.executable().to_owned(),
                    destination.join(package.executable),
                )
            })
        })
        .collect()
}

/// How far an installation is.
#[derive(Clone, Copy, Debug)]
pub enum Progress {
    /// Bytes downloaded of the package's size.
    Download {
        /// So far.
        bytes: u64,
        /// In all.
        total: u64,
    },
    /// Checked and being unpacked.
    Extracting,
}

fn check(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Relaxed) {
        Err("Cancelled".to_owned())
    } else {
        Ok(())
    }
}

fn text(error: impl std::fmt::Display) -> String {
    error.to_string()
}

/// Installs `package` under `root`. `download` writes the URL into the file, telling its callback
/// the bytes so far and stopping when that returns false. Blocking: call it from a worker.
/// All or nothing: a failure or a cancel leaves no engine behind.
pub fn install(
    package: &Package,
    root: &Path,
    cancel: &AtomicBool,
    download: impl FnOnce(&str, &mut File, &mut dyn FnMut(u64) -> bool) -> Result<(), String>,
    mut progress: impl FnMut(Progress),
) -> Result<PathBuf, String> {
    check(cancel)?;
    let destination = root.join(package.directory);
    let executable = destination.join(package.executable);
    if destination.exists() {
        if is_installed(&destination, package) {
            return Ok(executable);
        }
        return Err(format!(
            "{} already exists; remove it and try again",
            destination.display()
        ));
    }
    let container = destination.parent().ok_or("Missing engines folder")?;
    std::fs::create_dir_all(container).map_err(text)?;
    let stage = tempfile::Builder::new()
        .prefix(".arke-package-")
        .tempdir_in(container)
        .map_err(text)?;
    let archive = stage.path().join("download");
    let payload = stage.path().join("payload");
    std::fs::create_dir(&payload).map_err(text)?;

    let total = package.download_bytes;
    progress(Progress::Download { bytes: 0, total });
    let mut file = File::create(&archive).map_err(text)?;
    let mut shown = 0;
    let fetched = download(package.url, &mut file, &mut |bytes| {
        if bytes > total || cancel.load(Ordering::Relaxed) {
            return false;
        }
        // About a hundred updates, not one per chunk.
        if bytes - shown >= total / 100 || bytes == total {
            shown = bytes;
            progress(Progress::Download { bytes, total });
        }
        true
    });
    check(cancel)?;
    fetched?;
    file.sync_all().map_err(text)?;
    drop(file);

    verify(&archive, package, cancel)?;
    progress(Progress::Extracting);
    let expanded = extract(
        &archive,
        &payload,
        Path::new(package.root),
        package.files,
        cancel,
    )?;
    if expanded != package.installed_bytes {
        return Err("Expanded package size changed".to_owned());
    }
    if !payload.join(package.executable).is_file() {
        return Err("Package program is missing".to_owned());
    }
    std::fs::write(payload.join(MARKER), package.sha256).map_err(text)?;
    check(cancel)?;
    // A same-volume rename publishes the whole package; the marker keeps a concurrent winner.
    if let Err(error) = std::fs::rename(&payload, &destination)
        && !is_installed(&destination, package)
    {
        return Err(format!("Publish package: {error}"));
    }
    Ok(executable)
}

/// The download's size and SHA-256 against the pinned ones.
fn verify(archive: &Path, package: &Package, cancel: &AtomicBool) -> Result<(), String> {
    let mut file = File::open(archive).map_err(text)?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0_u8; 64 * 1024];
    let mut bytes = 0_u64;
    loop {
        check(cancel)?;
        let count = file.read(&mut buffer).map_err(text)?;
        if count == 0 {
            break;
        }
        bytes += count as u64;
        hash.update(&buffer[..count]);
    }
    if bytes != package.download_bytes {
        return Err("Incomplete package download".to_owned());
    }
    let actual: String = hash
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    if actual != package.sha256 {
        return Err("Package SHA-256 mismatch".to_owned());
    }
    Ok(())
}

/// Plain relative names only: nothing that climbs out of the package or names a drive.
fn safe(name: &str) -> Result<PathBuf, String> {
    let path = Path::new(name);
    let plain = !name.is_empty()
        && !name.contains(['\\', ':'])
        && path
            .components()
            .all(|part| matches!(part, Component::Normal(_)));
    if plain {
        Ok(path.to_path_buf())
    } else {
        Err("Invalid package path".to_owned())
    }
}

/// Unpacks what is under `root` (only `files`, when given) and returns the bytes written.
fn extract(
    archive: &Path,
    output: &Path,
    root: &Path,
    files: &[&str],
    cancel: &AtomicBool,
) -> Result<u64, String> {
    let mut zip = zip::ZipArchive::new(File::open(archive).map_err(text)?).map_err(text)?;
    if zip.len() > MAX_ENTRIES {
        return Err("Too many package entries".to_owned());
    }
    let mut seen = HashSet::new();
    let mut bytes = 0_u64;
    let mut buffer = vec![0_u8; 64 * 1024];
    for index in 0..zip.len() {
        check(cancel)?;
        let mut entry = zip.by_index(index).map_err(text)?;
        if entry.is_symlink() {
            return Err("Package contains links".to_owned());
        }
        if entry.is_dir() {
            continue;
        }
        let name = entry.name().map_err(text)?.into_owned();
        let path = safe(&name)?;
        let Ok(path) = path.strip_prefix(root) else {
            continue;
        };
        if !files.is_empty() && !files.iter().any(|file| Path::new(file) == path) {
            continue;
        }
        if !seen.insert(path.to_string_lossy().to_ascii_lowercase()) || path == Path::new(MARKER) {
            return Err("Duplicate or reserved package entry".to_owned());
        }
        let target = output.join(path);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(text)?;
        }
        let mut file = File::options()
            .create_new(true)
            .write(true)
            .open(&target)
            .map_err(text)?;
        loop {
            check(cancel)?;
            let count = entry.read(&mut buffer).map_err(text)?;
            if count == 0 {
                break;
            }
            bytes += count as u64;
            if bytes > MAX_EXPANDED {
                return Err("Expanded package exceeds 2 GiB".to_owned());
            }
            file.write_all(&buffer[..count]).map_err(text)?;
        }
    }
    if files
        .iter()
        .any(|file| !seen.contains(&file.to_ascii_lowercase()))
    {
        return Err("A selected package file is missing".to_owned());
    }
    Ok(bytes)
}
