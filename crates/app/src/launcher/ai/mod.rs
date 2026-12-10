//! Ask-AI mode of the launcher: type `?question`, the answer streams into the palette.
//!
//! Ported from Tinycast (owner's own project): `ai.go`, `apikey.go`, `wikiimage.go`.
//!
//! The palette (another module) only needs this surface:
//! * [`ask_text`]: is the typed text an ask (`?` prefix)? what is the question?
//! * [`ask`]: starts a question on a background thread; [`AiEvent`]s come back over a channel,
//!   the palette shows [`AiEvent::Text`] while `answerMode` is on. Dropping or cancelling the
//!   [`AskHandle`] (Esc, typing on) stops the request.
//! * [`key`]: the API key, kept encrypted with DPAPI (never written to the log or repo).
//! * [`provider::AiProvider`]: the trait a provider implements; Gemini is the one so far.

#![allow(
    dead_code,
    reason = "the palette that calls this lands in another branch"
)]

pub(crate) mod gemini;
pub(crate) mod key;
mod net;
pub(crate) mod provider;
pub(crate) mod wiki;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

pub(crate) use provider::{AiError, AiProvider};

/// The prefix that turns the palette into an AI question (Tinycast `askPrefix`).
pub(crate) const ASK_PREFIX: char = '?';

/// The question after the `?` prefix; `None` when the text is not an ask. `Some("")` is an ask
/// with nothing typed yet (the palette shows no results then, as Tinycast does).
#[must_use]
pub(crate) fn ask_text(raw: &str) -> Option<&str> {
    raw.strip_prefix(ASK_PREFIX).map(str::trim)
}

/// Style every answer is asked in (Tinycast `answerStyle`).
pub(crate) const ANSWER_STYLE: &str = "Answer briefly and to the point, in the language of the question. Plain text only, no markdown (no **, #, tables).";

/// What the palette is told while a question runs.
#[derive(Debug)]
pub(crate) enum AiEvent {
    /// All the text to show so far (replaces the earlier text).
    Text(String),
    /// The answer is complete; `image` is the Wikipedia picture when one was found a moment later.
    Done,
    /// The request failed: the message is ready to show (no key in it).
    Failed(String),
    /// An illustration for the answer (arrives after [`AiEvent::Done`]).
    Image(wiki::WikiImage),
}

/// One request.
pub(crate) struct AiRequest {
    /// System instruction.
    pub(crate) system: String,
    /// The user's text (question or the selected text).
    pub(crate) prompt: String,
    /// Look for a Wikipedia illustration (the model suggests the keywords in its answer).
    pub(crate) with_image: bool,
}

impl AiRequest {
    /// The `?question` request.
    #[must_use]
    pub(crate) fn question(question: &str, with_image: bool) -> Self {
        let mut system = ANSWER_STYLE.to_owned();
        if with_image {
            system.push('\n');
            system.push_str(wiki::IMG_INSTRUCTION);
        }
        Self {
            system,
            prompt: question.to_owned(),
            with_image,
        }
    }
}

/// Stops the request when cancelled or dropped.
pub(crate) struct AskHandle {
    cancel: Arc<AtomicBool>,
}

impl AskHandle {
    /// Stops the request; no more events are sent after the one in flight.
    pub(crate) fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl Drop for AskHandle {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// Runs `request` on a background thread, sending events to `events` (the receiver is polled by
/// the palette). Returns at once.
pub(crate) fn ask(
    provider: Arc<dyn AiProvider>,
    request: AiRequest,
    events: flume::Sender<AiEvent>,
) -> AskHandle {
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&cancel);
    let spawned = std::thread::Builder::new()
        .name("launcher-ai".into())
        .spawn(move || run(provider.as_ref(), &request, &events, &flag));
    if let Err(err) = spawned {
        log::warn!("launcher AI thread not started: {err}");
    }
    AskHandle { cancel }
}

fn run(
    provider: &dyn AiProvider,
    request: &AiRequest,
    events: &flume::Sender<AiEvent>,
    cancel: &AtomicBool,
) {
    let mut raw = String::new();
    let result = provider.stream(&request.system, &request.prompt, cancel, &mut |chunk| {
        raw.push_str(chunk);
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        // The "IMG: keywords" line only finds the image: never shown or copied.
        let shown = if request.with_image {
            wiki::split_img(&raw).0
        } else {
            raw.clone()
        };
        let _ = events.send(AiEvent::Text(shown));
    });
    if cancel.load(Ordering::Relaxed) {
        return;
    }
    match result {
        Err(err) => {
            let _ = events.send(AiEvent::Failed(err.to_string()));
        }
        Ok(()) => {
            let keywords = if request.with_image {
                wiki::split_img(&raw).1
            } else {
                None
            };
            let _ = events.send(AiEvent::Done);
            if let Some(keywords) = keywords {
                if let Some(image) = wiki::fetch(&keywords, cancel) {
                    if !cancel.load(Ordering::Relaxed) {
                        let _ = events.send(AiEvent::Image(image));
                    }
                }
            }
        }
    }
}

/// AI on the text selected in another app (Tinycast `QuickAction`).
pub(crate) struct QuickAction {
    /// Name shown in the palette.
    pub(crate) title: &'static str,
    /// Extra words that find it.
    pub(crate) keywords: &'static str,
    /// System instruction.
    pub(crate) instruction: &'static str,
    /// Enter pastes the result over the selection (else it is only copied).
    pub(crate) replaces: bool,
}

/// The built-in quick actions.
pub(crate) const QUICK_ACTIONS: &[QuickAction] = &[
    QuickAction {
        title: "Fix spelling and grammar",
        keywords: "fix grammar spelling sua loi",
        instruction: "Fix the spelling, grammar and punctuation of the text below. Keep its language, tone and meaning. Return only the corrected text, no explanation, no markdown.",
        replaces: true,
    },
    QuickAction {
        title: "Improve writing",
        keywords: "rewrite improve viet lai",
        instruction: "Rewrite the text below so it is clearer, more natural and better organised. Keep its language and meaning. Return only the new text, no explanation, no markdown.",
        replaces: true,
    },
    QuickAction {
        title: "Translate to English",
        keywords: "translate english dich anh",
        instruction: "Translate the text below into natural English. Return only the translation, no explanation, no markdown.",
        replaces: true,
    },
    QuickAction {
        title: "Translate to Vietnamese",
        keywords: "translate vietnamese dich viet",
        instruction: "Translate the text below into natural Vietnamese. Return only the translation, no explanation, no markdown.",
        replaces: true,
    },
    QuickAction {
        title: "Summarize",
        keywords: "summarize summary tom tat",
        instruction: "Summarize the text below in a few sentences, in the language of the text. Plain text only, no markdown.",
        replaces: false,
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ask_prefix_is_recognised() {
        assert_eq!(ask_text("? sao trời xanh "), Some("sao trời xanh"));
        assert_eq!(ask_text("?"), Some(""));
        assert_eq!(ask_text("nửa trái"), None);
        assert_eq!(ask_text(" ?x"), None);
    }

    #[test]
    fn question_asks_for_the_image_line_only_when_wanted() {
        assert!(AiRequest::question("a", true).system.contains("IMG:"));
        assert!(!AiRequest::question("a", false).system.contains("IMG:"));
    }
}
