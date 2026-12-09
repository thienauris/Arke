//! Calculator, unit and currency conversion, emoji, snippets and quicklinks: ported from
//! Tinycast (owner's own project). The logic is `arke-launcher-tools`; this file only adapts its
//! providers to the launcher's [`Provider`] and runs the rows' actions.

use std::sync::{Arc, OnceLock};

use arke_launcher_tools as lt;
use arke_launcher_tools::host_win::{self, WinHost};
use gpui::App;

use super::{Item, Outcome, Provider};

/// Pastes go to the window that had the focus before the launcher opened.
fn host() -> &'static WinHost {
    static HOST: OnceLock<WinHost> = OnceLock::new();
    HOST.get_or_init(WinHost::new)
}

/// Called as the launcher opens, before it takes the focus.
pub(super) fn remember_foreground() {
    host().remember_foreground();
}

// A row's id carries what Enter and Ctrl+Enter do: "<enter>\u{1}<alt>", each "" or "c:text",
// "p:text", "o:target", "f:fill text".
const SEP: char = '\u{1}';

fn encode(action: &lt::Action) -> String {
    match action {
        lt::Action::None => String::new(),
        lt::Action::Copy(t) => format!("c:{t}"),
        lt::Action::Paste(t) => format!("p:{t}"),
        lt::Action::Open(t) => format!("o:{t}"),
    }
}

fn decode(s: &str) -> Option<lt::Action> {
    let (kind, text) = s.split_once(':')?;
    let text = text.to_owned();
    match kind {
        "c" => Some(lt::Action::Copy(text)),
        "p" => Some(lt::Action::Paste(text)),
        "o" => Some(lt::Action::Open(text)),
        _ => None,
    }
}

fn convert(it: lt::Item) -> Item {
    let enter = match &it.fill {
        Some(f) => format!("f:{f}"),
        None => encode(&it.run),
    };
    let alt = it.run_alt.as_ref().map(encode).unwrap_or_default();
    let icon = if it.glyph.is_empty() { super::Icon::None } else { super::Icon::Glyph(it.glyph) };
    Item {
        id: format!("{enter}{SEP}{alt}"),
        title: it.title,
        subtitle: it.kind,
        icon,
        group: it.group,
        action: it.action_label,
        alt_action: it.alt_label,
        score: it.score,
        ..Item::default()
    }
}

struct Adapter {
    name: &'static str,
    inner: Box<dyn lt::Provider>,
}

impl Provider for Adapter {
    fn name(&self) -> &'static str {
        self.name
    }

    fn search(&self, query: &str) -> Vec<Item> {
        self.inner.search(query).into_iter().map(convert).collect()
    }

    fn run(&self, item: &Item, _cx: &mut App) -> Outcome {
        let enter = item.id.split(SEP).next().unwrap_or_default();
        if let Some(fill) = enter.strip_prefix("f:") {
            return Outcome::Fill(fill.to_owned());
        }
        if let Some(action) = decode(enter) {
            host().execute(&action);
        }
        Outcome::Close
    }

    fn run_alt(&self, item: &Item, _cx: &mut App) -> Outcome {
        let alt = item.id.split(SEP).nth(1).unwrap_or_default();
        if let Some(action) = decode(alt) {
            host().execute(&action);
        }
        Outcome::Close
    }
}

/// The providers of this file, in the order their groups are listed.
pub(super) fn all() -> Vec<Arc<dyn Provider>> {
    let usage = Arc::new(
        arke_platform::paths::roaming_file("launcher_usage.json")
            .map_or_else(lt::Usage::in_memory, lt::Usage::load),
    );
    let rates = Arc::new(match arke_platform::paths::roaming_file("launcher_rates.json") {
        Some(cache) => lt::Rates::new(cache, host_win::http_get),
        None => lt::Rates::offline(),
    });
    let adapt = |name, inner: Box<dyn lt::Provider>| -> Arc<dyn Provider> {
        Arc::new(Adapter { name, inner })
    };
    vec![
        adapt("Máy tính", Box::new(lt::CalcProvider::new(rates))),
        adapt("Quicklinks", Box::new(lt::QuicklinkProvider::new(lt::default_quicklinks(), Arc::clone(&usage)))),
        adapt(
            "Snippets",
            Box::new(lt::SnippetProvider::new(lt::default_snippets(), host_win::local_time, Arc::clone(&usage))),
        ),
        adapt("Emoji", Box::new(lt::EmojiProvider::new(usage))),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_round_trips_actions() {
        let it = lt::Item {
            run: lt::Action::Paste("a:b\r\nc".into()),
            run_alt: Some(lt::Action::Copy("x".into())),
            ..lt::Item::default()
        };
        let row = convert(it);
        let mut parts = row.id.split(SEP);
        assert_eq!(decode(parts.next().unwrap_or("")), Some(lt::Action::Paste("a:b\r\nc".into())));
        assert_eq!(decode(parts.next().unwrap_or("")), Some(lt::Action::Copy("x".into())));
    }

    #[test]
    fn fill_rows_fill() {
        let row = convert(lt::Item { fill: Some("yt ".into()), ..lt::Item::default() });
        assert!(row.id.starts_with("f:yt "));
    }
}
