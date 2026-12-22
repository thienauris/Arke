//! The ask-AI source of the palette: `?question` (or any text, as the last row) asks Gemini and
//! the answer streams into the palette, replacing the list (Tinycast's `answerMode`).
//!
//! Ported from Tinycast (owner's own project): `palette.go` (`askItem`, `runAI`, `answerView`),
//! `ai.go`, `apikey.go`, `wikiimage.go`. The model side is in [`super::ai`].

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{App, ClipboardItem, IntoElement, Rgba, div, img, prelude::*, px, rgba};

use super::ai::gemini::Gemini;
use super::ai::{self, AiEvent, AiProvider, AiRequest, AskHandle, QUICK_ACTIONS, key};
use super::native;
use super::{Icon, Item, Outcome, Provider};

const ASK: &str = "ask:";
const QUICK: &str = "quick:";
const KEY_SET: &str = "key-set";
const KEY_CLEAR: &str = "key-clear";
/// Segoe Fluent Icons: Chat bubbles.
const GLYPH_ASK: &str = "\u{E8BD}";
/// Segoe Fluent Icons: Permissions (key).
const GLYPH_KEY: &str = "\u{E8D7}";

fn argb(v: u32) -> Rgba {
    rgba((v << 8) | (v >> 24))
}

/// The provider the palette plugs in ([`super::providers::all`]).
pub(super) struct AskProvider;

impl AskProvider {
    fn ask_item(question: &str, score: i32) -> Item {
        Item {
            id: format!("{ASK}{question}"),
            title: format!("Ask Gemini: {question}"),
            subtitle: "AI".to_owned(),
            icon: Icon::Glyph(GLYPH_ASK.to_owned()),
            action: "Ask Gemini".to_owned(),
            score,
            ..Item::default()
        }
    }
}

impl Provider for AskProvider {
    fn name(&self) -> &'static str {
        "AI"
    }

    fn search(&self, query: &str) -> Vec<Item> {
        let typed = query.trim();
        if typed.is_empty() {
            return Vec::new();
        }
        if let Some(question) = ai::ask_text(typed) {
            // "?" alone: nothing to ask yet, no other results either (the others check the prefix).
            return if question.is_empty() {
                Vec::new()
            } else {
                vec![Self::ask_item(question, 1000)]
            };
        }
        let mut items = Vec::new();
        let lower = typed.to_lowercase();
        if lower.contains("api key") || lower.contains("apikey") || lower.starts_with("gemini") {
            items.push(Item {
                id: KEY_SET.to_owned(),
                title: "Save Gemini API key from clipboard".to_owned(),
                subtitle: "AI".to_owned(),
                icon: Icon::Glyph(GLYPH_KEY.to_owned()),
                action: "Copy the key first, then press Enter".to_owned(),
                score: 500,
                ..Item::default()
            });
            if key::is_set() {
                items.push(Item {
                    id: KEY_CLEAR.to_owned(),
                    title: "Remove saved Gemini API key".to_owned(),
                    subtitle: "AI".to_owned(),
                    icon: Icon::Glyph(GLYPH_KEY.to_owned()),
                    action: "Remove key".to_owned(),
                    score: 499,
                    ..Item::default()
                });
            }
        }
        if typed.chars().count() >= 2 {
            let words: Vec<&str> = lower.split_whitespace().collect();
            for (n, action) in QUICK_ACTIONS.iter().enumerate() {
                let hay = format!("ai {} {}", action.title.to_lowercase(), action.keywords);
                if words.iter().all(|w| hay.contains(w)) {
                    items.push(Item {
                        id: format!("{QUICK}{n}"),
                        title: action.title.to_owned(),
                        subtitle: "AI  ·  selected text".to_owned(),
                        icon: Icon::Glyph(GLYPH_ASK.to_owned()),
                        action: "Run on selected text".to_owned(),
                        score: 800,
                        ..Item::default()
                    });
                }
            }
        }
        // Always last: ask the AI exactly what was typed.
        items.push(Self::ask_item(typed, -1000));
        items
    }

    fn exclusive_prefix(&self) -> Option<char> {
        Some(ai::ASK_PREFIX)
    }

    fn run(&self, item: &Item, cx: &mut App) -> Outcome {
        if let Some(n) = item.id.strip_prefix(QUICK).and_then(|n| n.parse().ok()) {
            return Outcome::Quick(n);
        }
        match item.id.as_str() {
            KEY_SET => {
                let text = cx
                    .read_from_clipboard()
                    .and_then(|c| c.text())
                    .unwrap_or_default();
                let text = text.trim();
                let message = if text.is_empty() || text.contains(char::is_whitespace) {
                    "There is no API key on the clipboard.\nGet a free key at aistudio.google.com/apikey, copy it, then choose this command again.".to_owned()
                } else {
                    match key::save(text) {
                        Ok(()) if key::env_overrides() => "Key saved.\nNote: this PC sets the GEMINI_API_KEY variable, so Arke keeps using that instead of the key you just saved.".to_owned(),
                        Ok(()) => "Gemini API key saved (encrypted by Windows, only this account can read it).\nType ? and your question to ask.".to_owned(),
                        Err(err) => format!("Couldn't save the key: {err}"),
                    }
                };
                Outcome::Notice("Gemini API key".to_owned(), message)
            }
            KEY_CLEAR => {
                let message = match key::save("") {
                    Ok(()) => "Saved key removed. Gemini is off until you add a new one.".to_owned(),
                    Err(err) => format!("Couldn't remove the key: {err}"),
                };
                Outcome::Notice("Gemini API key".to_owned(), message)
            }
            id => Outcome::Ask(id.strip_prefix(ASK).unwrap_or_default().to_owned()),
        }
    }
}

fn provider() -> Arc<dyn AiProvider> {
    Arc::new(Gemini::new())
}

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// The answer shown in place of the list.
pub(super) struct Answer {
    /// Which answer this is: events of an older one are dropped.
    pub(super) id: u64,
    title: String,
    text: String,
    done: bool,
    /// Picture file (a temp file) with the article it came from and the caption.
    image: Option<(PathBuf, String, String)>,
    /// Window to paste the result into on Enter (quick actions that replace the selection).
    replace: Option<usize>,
    /// Events not yet taken by the view (a quick action opens its window after starting).
    pub(super) events: Option<flume::Receiver<AiEvent>>,
    /// Dropping it stops the request.
    _handle: Option<AskHandle>,
}

impl Answer {
    /// Starts asking; the receiver gets the events for [`Answer::apply`].
    pub(super) fn start(question: &str) -> (Self, flume::Receiver<AiEvent>) {
        let title = format!("{}  ·  {question}", provider().name());
        Self::run(title, AiRequest::question(question, true), None)
    }

    /// A quick action on `selection`; Enter pastes the result over it in window `replace`.
    pub(super) fn quick(
        title: &str,
        instruction: &str,
        selection: &str,
        replace: Option<usize>,
    ) -> Self {
        let short: String = selection.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(60).collect();
        let request = AiRequest {
            system: instruction.to_owned(),
            prompt: selection.to_owned(),
            with_image: false,
        };
        let (mut answer, events) = Self::run(format!("{title}  ·  {short}"), request, replace);
        answer.events = Some(events);
        answer
    }

    fn run(title: String, request: AiRequest, replace: Option<usize>) -> (Self, flume::Receiver<AiEvent>) {
        let (tx, rx) = flume::unbounded();
        let handle = ai::ask(provider(), request, tx);
        let answer = Self {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            title,
            text: "Asking Gemini…".to_owned(),
            done: false,
            image: None,
            replace,
            events: None,
            _handle: Some(handle),
        };
        (answer, rx)
    }

    /// A message with nothing running.
    pub(super) fn notice(title: String, text: String) -> Self {
        Self {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            title,
            text,
            done: true,
            image: None,
            replace: None,
            events: None,
            _handle: None,
        }
    }

    /// Takes in one event. `true` when the view should repaint.
    pub(super) fn apply(&mut self, event: AiEvent) -> bool {
        match event {
            AiEvent::Text(text) => self.text = text,
            AiEvent::Done => self.done = true,
            AiEvent::Failed(message) => {
                self.text = message;
                self.done = true;
            }
            AiEvent::Image(image) => {
                let caption = image.caption();
                let ext = if image.bytes.starts_with(b"\x89PNG") { "png" } else { "jpg" };
                let path = std::env::temp_dir().join(format!("arke-launcher-answer-{}.{ext}", self.id));
                if std::fs::write(&path, &image.bytes).is_err() {
                    return false;
                }
                self.image = Some((path, image.page_url, caption));
            }
        }
        true
    }

    /// Enter: copies the answer, or pastes it over the selection for a replacing quick action
    /// (`copy_only`, Ctrl+Enter, copies). `false` while it is still arriving.
    pub(super) fn enter(&self, copy_only: bool, cx: &mut App) -> bool {
        if !self.done || self.text.trim().is_empty() {
            return false;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(self.text.trim().to_owned()));
        if let (Some(target), false) = (self.replace, copy_only) {
            std::thread::spawn(move || native::paste_into(target));
        }
        true
    }

    /// Footer hint.
    pub(super) fn hint(&self) -> &'static str {
        match (self.done, self.replace) {
            (false, _) => "Esc to cancel",
            (true, Some(_)) => "Enter: replace selection  ·  Ctrl+Enter: copy only  ·  Esc: discard",
            (true, None) => "Enter: copy  ·  Esc: close",
        }
    }

    /// The panel that takes the list's place.
    pub(super) fn render(&self) -> gpui::AnyElement {
        let page = self.image.as_ref().map(|(_, page, _)| page.clone());
        div()
            .size_full()
            .px(px(22.))
            .py(px(12.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex_none()
                    .truncate()
                    .text_size(px(12.))
                    .text_color(argb(0x8CFFFFFF))
                    .child(self.title.clone()),
            )
            .child(
                div()
                    .id("launcher-answer")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .text_size(px(15.))
                    .child(self.text.clone()),
            )
            .when_some(self.image.clone(), |d, (path, _, caption)| {
                d.child(
                    div()
                        .id("launcher-answer-image")
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .cursor_pointer()
                        .child(img(crate::path_image::source(path, px(240.))).h(px(120.)).max_w(px(240.)))
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(argb(0x80FFFFFF))
                                .child(caption),
                        )
                        .on_click(move |_, _, cx| {
                            if let Some(url) = &page {
                                cx.open_url(url);
                            }
                        }),
                )
            })
            .into_any_element()
    }
}

impl Drop for Answer {
    fn drop(&mut self) {
        if let Some((path, ..)) = &self.image {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn question_mark_asks_and_alone_asks_nothing() {
        let p = AskProvider;
        assert!(p.search("?").is_empty());
        let items = p.search("? sao trời xanh");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "Ask Gemini: sao trời xanh");
    }

    #[test]
    fn plain_text_gets_an_ask_row_last() {
        let items = AskProvider.search("nửa trái");
        assert_eq!(items.last().map(|i| i.score), Some(-1000));
        assert!(AskProvider.search("  ").is_empty());
    }

    #[test]
    fn api_key_commands_are_found() {
        let items = AskProvider.search("api key");
        assert!(items.iter().any(|i| i.id == KEY_SET));
    }
}
