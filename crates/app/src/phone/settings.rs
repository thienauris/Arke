//! Phone settings, at `%APPDATA%\Arke\phone\settings.json`, and the Settings > Phone section.
//! ported from file-transfer-to-android (MIT, ctbot000)

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// The port tried first when none is set; any free port is taken if it is busy.
pub const DEFAULT_PORT: u16 = 8686;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PhoneOpts {
    /// `None`: [`DEFAULT_PORT`], or any free port when it is taken. `Some`: exactly this one.
    pub port: Option<u16>,
    /// Where files sent from the phone go; `None` is the user's Downloads folder.
    pub receive_dir: Option<PathBuf>,
    /// The phone may send files to the computer.
    pub allow_receive: bool,
    /// Shown on the phone's page; empty is the computer's name.
    pub computer_name: String,
    /// Start the server with Arke (off: it starts when the Phone page opens).
    pub start_with_arke: bool,
}

impl Default for PhoneOpts {
    fn default() -> Self {
        Self {
            port: None,
            receive_dir: None,
            allow_receive: true,
            computer_name: String::new(),
            start_with_arke: false,
        }
    }
}

impl PhoneOpts {
    /// The folder files from the phone are saved in.
    pub fn receive_dir(&self) -> PathBuf {
        self.receive_dir.clone().unwrap_or_else(default_receive_dir)
    }

    /// The name shown on the phone.
    pub fn computer_name(&self) -> String {
        let name = self.computer_name.trim();
        if !name.is_empty() {
            return name.to_owned();
        }
        std::env::var("COMPUTERNAME").unwrap_or_else(|_| "Computer".to_owned())
    }

    /// Reads the settings file; defaults when it is missing or broken.
    pub fn load() -> Self {
        path()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> std::io::Result<()> {
        let Some(path) = path() else {
            return Err(std::io::Error::other("no %APPDATA%"));
        };
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let json = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, json)?;
        std::fs::rename(&tmp, &path)
    }
}

/// `%APPDATA%\Arke\phone\settings.json`.
pub fn path() -> Option<PathBuf> {
    arke_platform::paths::roaming_file("phone").map(|d| d.join("settings.json"))
}

/// `%USERPROFILE%\Downloads`.
pub fn default_receive_dir() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .map(|h| PathBuf::from(h).join("Downloads"))
        .unwrap_or_else(std::env::temp_dir)
}
