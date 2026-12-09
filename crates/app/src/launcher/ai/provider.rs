//! What an AI provider must do. Gemini ([`super::gemini`]) is the only one so far.

use std::sync::atomic::AtomicBool;

/// A failure worth showing: the text is ready for the palette. It never holds the API key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AiError(pub(crate) String);

impl std::fmt::Display for AiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for AiError {}

/// A model that answers a prompt as a stream of text.
pub(crate) trait AiProvider: Send + Sync {
    /// Name shown in the answer title ("Gemini").
    fn name(&self) -> &'static str;

    /// Whether a key is set (so the palette can point to "api key" first).
    fn has_key(&self) -> bool;

    /// Sends the prompt and calls `on_chunk` with each piece of text as it arrives. Returns early
    /// (`Ok`) when `cancel` is set. Blocks: call from a background thread.
    fn stream(
        &self,
        system: &str,
        prompt: &str,
        cancel: &AtomicBool,
        on_chunk: &mut dyn FnMut(&str),
    ) -> Result<(), AiError>;
}
