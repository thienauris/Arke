//! Gemini over server-sent events. Ported from Tinycast (owner's own project): `ai.go`.
//!
//! The key goes in the `x-goog-api-key` header, never in the URL, and no message or log line
//! holds it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::{Value, json};

use super::key;
use super::net::{LineSplitter, NetError, send};
use super::provider::{AiError, AiProvider};

const BASE_URL: &str = "https://generativelanguage.googleapis.com/v1beta";
/// The model Tinycast defaults to.
pub(crate) const DEFAULT_MODEL: &str = "gemini-flash-lite-latest";
/// 503 (overloaded) is usually brief: retry, waiting longer. Nothing was received yet, so retrying
/// is safe. 429 (quota) is NOT retried: Google wants ~30 s, retrying early only burns calls.
const RETRY_DELAYS: [Duration; 2] = [Duration::from_millis(1500), Duration::from_secs(4)];

/// Gemini, with the key from `GEMINI_API_KEY` or the one saved by [`key::save`].
pub(crate) struct Gemini {
    model: String,
}

impl Gemini {
    /// With the model Tinycast uses.
    #[must_use]
    pub(crate) fn new() -> Self {
        Self::with_model(DEFAULT_MODEL)
    }

    /// With another model.
    #[must_use]
    pub(crate) fn with_model(model: &str) -> Self {
        Self {
            model: model.to_owned(),
        }
    }
}

impl AiProvider for Gemini {
    fn name(&self) -> &'static str {
        "Gemini"
    }

    fn has_key(&self) -> bool {
        key::load().is_some()
    }

    fn stream(
        &self,
        system: &str,
        prompt: &str,
        cancel: &AtomicBool,
        on_chunk: &mut dyn FnMut(&str),
    ) -> Result<(), AiError> {
        let Some(api_key) = key::load() else {
            return Err(AiError(NO_KEY.to_owned()));
        };
        let body = request_body(system, prompt).to_string();
        let url = format!("{BASE_URL}/models/{}:streamGenerateContent?alt=sse", self.model);
        let key_header = format!("x-goog-api-key: {api_key}");
        let headers = [
            "Content-Type: application/json",
            "Accept: text/event-stream",
            key_header.as_str(),
        ];
        let mut attempt = 0;
        loop {
            let mut lines = LineSplitter::default();
            let mut finish = String::new();
            let result = send("POST", &url, &headers, Some(body.as_bytes()), cancel, &mut |chunk| {
                for line in lines.push(chunk) {
                    let Some(data) = line.strip_prefix("data:") else {
                        continue;
                    };
                    let data = data.trim();
                    if let Some(f) = finish_reason(data) {
                        finish = f;
                    }
                    let text = chunk_text(data);
                    if !text.is_empty() {
                        on_chunk(&text);
                    }
                }
            });
            match result {
                Ok(()) => {
                    if cancel.load(Ordering::Relaxed) {
                        return Ok(());
                    }
                    // A cut-off answer must not look finished: say why it stopped.
                    if let Some(note) = stop_note(&finish) {
                        on_chunk(&note);
                    }
                    return Ok(());
                }
                Err(NetError::Connect(why)) => {
                    return Err(AiError(format!("Couldn't connect to Gemini: {why}")));
                }
                Err(NetError::Status(429, raw)) => {
                    return Err(AiError(match retry_after(&raw) {
                        Some(s) => format!("Gemini's free quota is used up. Try again in {s} seconds."),
                        None => format!("Gemini's free quota is used up: {}", error_message(&raw)),
                    }));
                }
                Err(NetError::Status(status, raw)) => {
                    if status != 503 || attempt >= RETRY_DELAYS.len() {
                        return Err(AiError(format!(
                            "Gemini returned error {status}: {}",
                            error_message(&raw)
                        )));
                    }
                    if !wait(RETRY_DELAYS[attempt], cancel) {
                        return Ok(());
                    }
                    attempt += 1;
                }
            }
        }
    }
}

/// Sleeps `total` in short steps; `false` when cancelled meanwhile.
fn wait(total: Duration, cancel: &AtomicBool) -> bool {
    let step = Duration::from_millis(100);
    let mut left = total;
    while !left.is_zero() {
        if cancel.load(Ordering::Relaxed) {
            return false;
        }
        let now = step.min(left);
        std::thread::sleep(now);
        left -= now;
    }
    !cancel.load(Ordering::Relaxed)
}

/// The message when no key is set.
pub(crate) const NO_KEY: &str = "No Gemini API key yet.\nGet a free key at aistudio.google.com/apikey, then type \"api key\" in the launcher to paste it.";

/// The request body: system instruction plus the one user turn.
#[must_use]
pub(crate) fn request_body(system: &str, prompt: &str) -> Value {
    json!({
        "systemInstruction": { "parts": [{ "text": system }] },
        "contents": [{ "role": "user", "parts": [{ "text": prompt }] }],
    })
}

/// `candidates[0].finishReason` of one event, when it has one.
#[must_use]
pub(crate) fn finish_reason(js: &str) -> Option<String> {
    let v: Value = serde_json::from_str(js).ok()?;
    let r = v.pointer("/candidates/0/finishReason")?.as_str()?;
    (!r.is_empty()).then(|| r.to_owned())
}

/// The text of one event (`candidates[0].content.parts[*].text`).
#[must_use]
pub(crate) fn chunk_text(js: &str) -> String {
    let Ok(v) = serde_json::from_str::<Value>(js) else {
        return String::new();
    };
    v.pointer("/candidates/0/content/parts")
        .and_then(Value::as_array)
        .map(|parts| {
            parts
                .iter()
                .filter_map(|p| p.get("text").and_then(Value::as_str))
                .collect::<String>()
        })
        .unwrap_or_default()
}

/// A note for the end when Gemini did not stop normally (`STOP`).
#[must_use]
pub(crate) fn stop_note(finish: &str) -> Option<String> {
    let note = match finish {
        "STOP" => return None,
        "" => "The connection dropped, so the answer may be incomplete".to_owned(),
        "MAX_TOKENS" => "Gemini stopped because the answer was too long".to_owned(),
        "SAFETY" | "PROHIBITED_CONTENT" | "BLOCKLIST" | "SPII" => {
            "Gemini stopped because of its safety filter".to_owned()
        }
        other => format!("Gemini stopped early: {other}"),
    };
    Some(format!("\n\n[{note}]"))
}

/// The seconds Google asks to wait on 429 (`error.details[].retryDelay` = "31s").
#[must_use]
pub(crate) fn retry_after(body: &[u8]) -> Option<u64> {
    let v: Value = serde_json::from_slice(body).ok()?;
    let delay = v
        .pointer("/error/details")?
        .as_array()?
        .iter()
        .find_map(|d| d.get("retryDelay").and_then(Value::as_str))?;
    let secs: f64 = delay.trim_end_matches('s').parse().ok()?;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a few seconds")]
    Some(secs.ceil().max(0.0) as u64)
}

/// A readable message from Google's error body (`{"error":{"message":…}}`), else the raw body.
#[must_use]
pub(crate) fn error_message(body: &[u8]) -> String {
    if let Ok(v) = serde_json::from_slice::<Value>(body) {
        if let Some(m) = v.pointer("/error/message").and_then(Value::as_str) {
            return m.to_owned();
        }
    }
    let text = String::from_utf8_lossy(body);
    if text.chars().count() > 300 {
        let cut: String = text.chars().take(300).collect();
        format!("{cut}…")
    } else {
        text.into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunk_text_joins_the_parts() {
        let js = r#"{"candidates":[{"content":{"parts":[{"text":"Xin "},{"text":"chào"}]}}]}"#;
        assert_eq!(chunk_text(js), "Xin chào");
        assert_eq!(chunk_text("not json"), "");
        assert_eq!(chunk_text(r#"{"candidates":[]}"#), "");
    }

    #[test]
    fn finish_reason_is_read() {
        assert_eq!(
            finish_reason(r#"{"candidates":[{"finishReason":"STOP"}]}"#).as_deref(),
            Some("STOP")
        );
        assert_eq!(finish_reason(r#"{"candidates":[{}]}"#), None);
    }

    #[test]
    fn a_cut_off_answer_says_why() {
        assert_eq!(stop_note("STOP"), None);
        assert!(stop_note("").is_some_and(|n| n.contains("connection dropped")));
        assert!(stop_note("MAX_TOKENS").is_some_and(|n| n.contains("too long")));
        assert!(stop_note("SAFETY").is_some_and(|n| n.contains("safety filter")));
        assert!(stop_note("OTHER").is_some_and(|n| n.contains("OTHER")));
    }

    #[test]
    fn retry_delay_rounds_up() {
        let body = br#"{"error":{"details":[{"@type":"x"},{"retryDelay":"30.2s"}]}}"#;
        assert_eq!(retry_after(body), Some(31));
        assert_eq!(retry_after(b"{}"), None);
    }

    #[test]
    fn error_message_prefers_googles_text() {
        assert_eq!(error_message(br#"{"error":{"message":"bad key"}}"#), "bad key");
        assert_eq!(error_message(b"plain"), "plain");
        assert_eq!(error_message("x".repeat(400).as_bytes()).chars().count(), 301);
    }

    #[test]
    fn the_body_carries_system_and_prompt() {
        let b = request_body("sys", "hỏi");
        assert_eq!(b["systemInstruction"]["parts"][0]["text"], "sys");
        assert_eq!(b["contents"][0]["parts"][0]["text"], "hỏi");
    }
}
