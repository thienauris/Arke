//! The illustration of a quick answer: the lead image of the Wikipedia article matching the
//! keywords Gemini wrote at the end of its answer. Free, no key. Ported from Tinycast (owner's
//! own project): `wikiimage.go`.

use std::sync::atomic::AtomicBool;

use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::Value;

use super::net::send;

/// The marker line the model ends its answer with.
pub(crate) const IMG_MARKER: &str = "IMG:";

/// Added to the system instruction: the model suggests the keywords inside its answer, no extra call.
pub(crate) const IMG_INSTRUCTION: &str = "After the answer, add exactly one last line of its own starting with \"IMG:\". Only when the question asks about ONE specific thing that can be seen (an object, a natural phenomenon, a place, an animal, a person, a building…) write \"IMG: <the English name of exactly that thing, as a Wikipedia article title>\". In every other case (writing, greetings, translation, maths, programming, advice, opinions, general questions) write \"IMG: -\".";

/// A found picture.
#[derive(Debug)]
pub(crate) struct WikiImage {
    /// Encoded image bytes (JPEG/PNG...), ready for the image decoder.
    pub(crate) bytes: Vec<u8>,
    /// The article, opened when the image is clicked.
    pub(crate) page_url: String,
    /// Article title.
    pub(crate) title: String,
}

impl WikiImage {
    /// Text under the picture.
    #[must_use]
    pub(crate) fn caption(&self) -> String {
        format!("Image: {}  ·  Wikipedia  ·  click to open", self.title)
    }
}

/// Takes the `IMG: …` line out of what shows, wherever it is (a "stopped" note may follow it).
/// A trailing partial line that could be the start of `IMG:` ("I", "IM"…) is hidden too, so the
/// text does not flash while streaming. Returns `(text to show, keywords)`.
#[must_use]
pub(crate) fn split_img(raw: &str) -> (String, Option<String>) {
    let mut lines: Vec<&str> = raw.split('\n').collect();
    if let Some(last) = lines.last() {
        let tail = last.trim();
        if !tail.is_empty() && tail.len() < IMG_MARKER.len() && IMG_MARKER.starts_with(&tail.to_ascii_uppercase()) {
            lines.pop();
        }
    }
    let mut keywords = None;
    for i in (0..lines.len()).rev() {
        let line = lines[i].trim();
        let is_marker = line
            .get(..IMG_MARKER.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(IMG_MARKER));
        if is_marker {
            let value = line[IMG_MARKER.len()..]
                .trim()
                .trim_matches(|c| matches!(c, '"' | '<' | '>' | '.'));
            if !value.is_empty() && value != "-" {
                keywords = Some(value.to_owned());
            }
            lines.remove(i);
            break;
        }
    }
    let shown = lines.join("\n");
    (shown.trim_end_matches([' ', '\t', '\r', '\n']).to_owned(), keywords)
}

fn search_url(keywords: &str) -> String {
    format!(
        "https://en.wikipedia.org/w/api.php?action=query&format=json&formatversion=2&generator=search&gsrnamespace=0&gsrlimit=5&prop=pageimages|info&piprop=thumbnail&pithumbsize=640&inprop=url&gsrsearch={}",
        utf8_percent_encode(keywords, NON_ALPHANUMERIC)
    )
}

/// The best-ranked search result that HAS an image: `(thumbnail url, page url, title)`.
#[must_use]
pub(crate) fn pick(js: &[u8]) -> Option<(String, String, String)> {
    let v: Value = serde_json::from_slice(js).ok()?;
    let pages = v.pointer("/query/pages")?.as_array()?;
    pages
        .iter()
        .filter_map(|p| {
            let thumb = p.pointer("/thumbnail/source")?.as_str().filter(|s| !s.is_empty())?;
            let index = p.get("index").and_then(Value::as_i64).unwrap_or(i64::MAX);
            let page = p.get("fullurl").and_then(Value::as_str).unwrap_or_default();
            let title = p.get("title").and_then(Value::as_str).unwrap_or_default();
            Some((index, thumb.to_owned(), page.to_owned(), title.to_owned()))
        })
        .min_by_key(|(index, ..)| *index)
        .map(|(_, thumb, page, title)| (thumb, page, title))
}

fn get(url: &str, cancel: &AtomicBool) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    // Wikimedia wants a descriptive User-Agent (net.rs sets one).
    send("GET", url, &[], None, cancel, &mut |c| out.extend_from_slice(c)).ok()?;
    Some(out)
}

/// Searches and downloads the picture. `None` when there is none or the network fails: the
/// picture is extra, not an error.
#[must_use]
pub(crate) fn fetch(keywords: &str, cancel: &AtomicBool) -> Option<WikiImage> {
    let js = get(&search_url(keywords), cancel)?;
    let (thumb, page_url, title) = pick(&js)?;
    let bytes = get(&thumb, cancel)?;
    (!bytes.is_empty()).then_some(WikiImage { bytes, page_url, title })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_img_line_never_shows() {
        let (shown, kw) = split_img("Tháp Eiffel cao 330 m.\nIMG: Eiffel Tower");
        assert_eq!(shown, "Tháp Eiffel cao 330 m.");
        assert_eq!(kw.as_deref(), Some("Eiffel Tower"));
        let (shown, kw) = split_img("Xin chào\nIMG: -");
        assert_eq!((shown.as_str(), kw), ("Xin chào", None));
        let (_, kw) = split_img("a\nimg: \"<Cat>\".\n\n[Gemini dừng]");
        assert_eq!(kw.as_deref(), Some("Cat"));
    }

    #[test]
    fn a_partial_marker_is_hidden_while_streaming() {
        assert_eq!(split_img("Trả lời\nIM").0, "Trả lời");
        assert_eq!(split_img("Trả lời\nI").0, "Trả lời");
        assert_eq!(split_img("Trả lời\nIs it").0, "Trả lời\nIs it");
    }

    #[test]
    fn the_best_ranked_result_with_an_image_wins() {
        let js = br#"{"query":{"pages":[
            {"index":1,"title":"A","fullurl":"u1"},
            {"index":3,"title":"C","fullurl":"u3","thumbnail":{"source":"t3"}},
            {"index":2,"title":"B","fullurl":"u2","thumbnail":{"source":"t2"}}]}}"#;
        assert_eq!(pick(js), Some(("t2".into(), "u2".into(), "B".into())));
        assert_eq!(pick(b"{}"), None);
    }
}
