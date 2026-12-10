//! Quick actions: AI on the text selected in the window that was in front before the palette.
//! Ported from Tinycast (owner's own project): `palette.go` (`runQuickAction`, `captureSelection`).

use std::time::Duration;

use gpui::{App, ClipboardItem};

use super::ai::QUICK_ACTIONS;
use super::ask::Answer;
use super::native;

/// Shown when the front window is a terminal.
pub(super) const TERMINAL_NOTE: &str = "This doesn't work in a terminal window, where Ctrl+C stops the running command instead of copying.\nPaste the text into an editor and try again there.";
const NO_SELECTION: &str = "Couldn't get the selected text.\nSelect some text in another app first, then open the launcher and choose this action.";

/// Does action `index` on `target`'s selection, then reopens the palette with the result. The
/// palette is already closed.
pub(super) fn run(index: usize, target: usize, cx: &mut App) {
    let Some(action) = QUICK_ACTIONS.get(index) else {
        return;
    };
    cx.spawn(async move |cx| {
        let timer = |ms| cx.background_executor().timer(Duration::from_millis(ms));
        native::focus(target);
        timer(120).await;
        let saved = cx.update(|cx| cx.read_from_clipboard().and_then(|c| c.text()));
        let seq = native::clipboard_sequence();
        native::send_ctrl(b'C');
        // The clipboard is trusted only when its sequence number changes: with nothing selected
        // Ctrl+C changes nothing, so an older copy is not taken by mistake.
        for _ in 0..12 {
            if native::clipboard_sequence() != seq {
                break;
            }
            timer(40).await;
        }
        let selected = if native::clipboard_sequence() == seq {
            None
        } else {
            let text = cx.update(|cx| cx.read_from_clipboard().and_then(|c| c.text()));
            if let Some(saved) = saved {
                // Give the clipboard back as it was.
                cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string(saved)));
            }
            text
        };
        cx.update(|cx| {
            let answer = match selected.filter(|s| !s.trim().is_empty()) {
                Some(text) => Answer::quick(action.title, action.instruction, &text, action.replaces.then_some(target)),
                None => Answer::notice(action.title.to_owned(), NO_SELECTION.to_owned()),
            };
            super::open_with_answer(answer, cx);
        });
    })
    .detach();
}
