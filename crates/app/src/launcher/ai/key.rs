//! The Gemini API key, kept encrypted with Windows DPAPI (this user, this PC) in
//! `%APPDATA%\Arke\ai-key.bin`. Tinycast kept it as text in `settings.json`; here the file is
//! useless when copied elsewhere, and the key is never logged or put in an error message.
//!
//! Ported from Tinycast (owner's own project): `apikey.go`. The `GEMINI_API_KEY` environment
//! variable still wins over the saved key, as in Tinycast.

use std::path::PathBuf;

use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};
use windows::core::PCWSTR;

const ENV_VAR: &str = "GEMINI_API_KEY";
const FILE: &str = "ai-key.bin";

fn path() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join("Arke").join(FILE))
}

/// Whether the environment variable overrides the saved key (the key dialog says so, or a user
/// saves a key and still sees the old one used).
#[must_use]
pub(crate) fn env_overrides() -> bool {
    std::env::var_os(ENV_VAR).is_some_and(|v| !v.is_empty())
}

/// The key to use: the environment variable, else the saved one. Reads a file: background thread.
#[must_use]
pub(crate) fn load() -> Option<String> {
    if let Ok(k) = std::env::var(ENV_VAR) {
        let k = k.trim();
        if !k.is_empty() {
            return Some(k.to_owned());
        }
    }
    let path = path()?;
    if !path.exists() {
        import_from_tinycast(&path);
    }
    let bytes = std::fs::read(path).ok()?;
    let plain = unprotect(&bytes)?;
    let key = String::from_utf8(plain).ok()?;
    let key = key.trim();
    (!key.is_empty()).then(|| key.to_owned())
}

/// Whether a key is set (the variable or a saved file), without decrypting anything: cheap
/// enough for a search.
#[must_use]
pub(crate) fn is_set() -> bool {
    env_overrides() || path().is_some_and(|p| p.is_file())
}

/// Saves `key` (trimmed); an empty key removes the saved one (turns Gemini off). The error text
/// never holds the key.
pub(crate) fn save(key: &str) -> Result<(), String> {
    let key = key.trim();
    let path = path().ok_or_else(|| "the %APPDATA% folder was not found".to_owned())?;
    if key.is_empty() {
        return match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.to_string()),
        };
    }
    let sealed = protect(key.as_bytes()).ok_or_else(|| "Windows couldn't encrypt the key".to_owned())?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    // Written beside the target and renamed over it, so a crash never leaves half a key.
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, sealed).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
}

/// Where Tinycast kept its key: `Ai.ApiKey` in `%APPDATA%\TinycastWin\settings.json`.
fn tinycast_settings() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join("TinycastWin").join("settings.json"))
}

/// The key inside Tinycast's `settings.json` text (it may start with a BOM).
#[must_use]
fn tinycast_key(json: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(json.trim_start_matches('\u{feff}')).ok()?;
    let key = v.pointer("/Ai/ApiKey")?.as_str()?.trim();
    (!key.is_empty()).then(|| key.to_owned())
}

/// First run: takes over the key Tinycast has saved, so it need not be typed again. Tried once
/// (a marker file stays), so a key cleared later is not brought back. Tinycast's file is only
/// read, and the key is never logged.
fn import_from_tinycast(target: &std::path::Path) {
    let marker = target.with_extension("imported");
    if marker.exists() {
        return;
    }
    if let Some(key) = tinycast_settings()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|text| tinycast_key(&text))
    {
        match save(&key) {
            Ok(()) => log::info!("launcher: took over the Gemini key from Tinycast"),
            Err(err) => log::warn!("launcher: could not take over Tinycast's key: {err}"),
        }
    }
    if let Some(dir) = marker.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(marker, b"");
}

fn protect(data: &[u8]) -> Option<Vec<u8>> {
    transform(data, true)
}

fn unprotect(data: &[u8]) -> Option<Vec<u8>> {
    transform(data, false)
}

fn transform(data: &[u8], seal: bool) -> Option<Vec<u8>> {
    let input = CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(data.len()).ok()?,
        pbData: data.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: `input` points at `data`, which outlives the call and is only read; `output` is
    // filled by Windows with memory we free below.
    let done = unsafe {
        if seal {
            CryptProtectData(
                &raw const input,
                PCWSTR::null(),
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &raw mut output,
            )
        } else {
            CryptUnprotectData(
                &raw const input,
                None,
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &raw mut output,
            )
        }
    };
    done.ok()?;
    if output.pbData.is_null() {
        return None;
    }
    // SAFETY: Windows returned `cbData` bytes at `pbData`; copied out, then freed with LocalFree
    // as the API requires.
    let result = unsafe {
        let copy = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(output.pbData.cast())));
        copy
    };
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::{protect, tinycast_key, unprotect};

    #[test]
    fn the_tinycast_key_is_found() {
        assert_eq!(
            tinycast_key("\u{feff}{\"Hotkey\":\"Alt+Space\",\"Ai\":{\"ApiKey\":\" k1 \",\"Model\":\"m\"}}").as_deref(),
            Some("k1")
        );
        assert_eq!(tinycast_key("{\"Ai\":{\"ApiKey\":\"\"}}"), None);
        assert_eq!(tinycast_key("{}"), None);
        assert_eq!(tinycast_key("not json"), None);
    }

    #[test]
    fn dpapi_round_trips_and_hides_the_text() {
        let sealed = protect(b"AIza-secret-key").expect("protect");
        assert!(!sealed.windows(6).any(|w| w == b"secret"));
        assert_eq!(unprotect(&sealed).as_deref(), Some(&b"AIza-secret-key"[..]));
    }
}
