//! Calculator, unit and currency conversion, emoji, snippets and quicklinks: ported from
//! Tinycast (owner's own project). The logic is `arke-launcher-tools`; this file only adapts its
//! providers to the launcher's [`Provider`] and runs the rows' actions.

use std::sync::atomic::{AtomicBool, Ordering};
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
    let tracked = if it.tracked { "t" } else { "" };
    // Every glyph of this file is an emoji: drawn with the emoji font, not the icon font.
    let icon = if it.glyph.is_empty() { super::Icon::None } else { super::Icon::Emoji(it.glyph) };
    Item {
        id: format!("{enter}{SEP}{alt}{SEP}{tracked}"),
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
    inner: Arc<dyn lt::Provider>,
    /// Off while the source is turned off in Settings > Launcher.
    on: Arc<AtomicBool>,
    usage: Arc<lt::Usage>,
}

impl Provider for Adapter {
    fn name(&self) -> &'static str {
        self.name
    }

    fn search(&self, query: &str) -> Vec<Item> {
        if !self.on.load(Ordering::Relaxed) {
            return Vec::new();
        }
        self.inner.search(query).into_iter().map(convert).collect()
    }

    fn run(&self, item: &Item, _cx: &mut App) -> Outcome {
        let mut parts = item.id.split(SEP);
        let enter = parts.next().unwrap_or_default();
        if let Some(fill) = enter.strip_prefix("f:") {
            return Outcome::Fill(fill.to_owned());
        }
        if let Some(action) = decode(enter) {
            host().execute(&action);
        }
        if parts.nth(1) == Some("t") {
            self.usage.hit_title(&item.title);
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

/// What `sync` updates when the settings change.
struct Live {
    links: Arc<lt::QuicklinkProvider>,
    snippets: Arc<lt::SnippetProvider>,
    /// Quicklinks, snippets, emoji, units (the calculator): the names of `SOURCES`.
    on: [Arc<AtomicBool>; 4],
}

static LIVE: OnceLock<Live> = OnceLock::new();

/// Takes the lists and which sources are on from the settings; called at start and on every change.
pub(super) fn sync(s: &super::settings::LauncherSettings) {
    let Some(live) = LIVE.get() else {
        return;
    };
    live.links.set(
        s.quicklinks
            .iter()
            .map(|l| lt::Quicklink::new(&l.keyword, &l.name, &l.url))
            .collect(),
    );
    live.snippets.set(
        s.snippets
            .iter()
            .map(|x| lt::Snippet::new(&x.name, &x.keyword, &x.text))
            .collect(),
    );
    for (flag, source) in live.on.iter().zip(["quicklinks", "snippets", "emoji", "units"]) {
        flag.store(s.enabled && s.source_on(source), Ordering::Relaxed);
    }
}

/// The providers of this file, in the order their groups are listed. Empty lists until `sync`.
pub(super) fn all() -> Vec<Arc<dyn Provider>> {
    // The usage file the Tinycast import writes (beside settings.json).
    let usage = Arc::new(
        arke_platform::paths::roaming_file(super::import::USAGE_FILE)
            .map_or_else(lt::Usage::in_memory, lt::Usage::load),
    );
    let rates = Arc::new(match arke_platform::paths::roaming_file("launcher-rates.json") {
        Some(cache) => lt::Rates::new(cache, host_win::http_get),
        None => lt::Rates::offline(),
    });
    let links = Arc::new(lt::QuicklinkProvider::new(Vec::new(), Arc::clone(&usage)));
    let snippets = Arc::new(lt::SnippetProvider::new(Vec::new(), host_win::local_time, Arc::clone(&usage)));
    let on = [(); 4].map(|()| Arc::new(AtomicBool::new(true)));
    let adapt = |name, inner: Arc<dyn lt::Provider>, on: &Arc<AtomicBool>| -> Arc<dyn Provider> {
        Arc::new(Adapter { name, inner, on: Arc::clone(on), usage: Arc::clone(&usage) })
    };
    let list = vec![
        adapt("Máy tính", Arc::new(lt::CalcProvider::new(rates)), &on[3]),
        adapt("Quicklinks", Arc::clone(&links) as Arc<dyn lt::Provider>, &on[0]),
        adapt("Snippets", Arc::clone(&snippets) as Arc<dyn lt::Provider>, &on[1]),
        adapt("Emoji", Arc::new(lt::EmojiProvider::new(Arc::clone(&usage))), &on[2]),
    ];
    // The first call wins; a second `all` would only be a test building its own list.
    let _ = LIVE.set(Live { links, snippets, on });
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_round_trips_actions() {
        let it = lt::Item {
            tracked: true,
            run: lt::Action::Paste("a:b\r\nc".into()),
            run_alt: Some(lt::Action::Copy("x".into())),
            ..lt::Item::default()
        };
        let row = convert(it);
        let mut parts = row.id.split(SEP);
        assert_eq!(decode(parts.next().unwrap_or("")), Some(lt::Action::Paste("a:b\r\nc".into())));
        assert_eq!(decode(parts.next().unwrap_or("")), Some(lt::Action::Copy("x".into())));
        assert_eq!(parts.next(), Some("t"));
    }

    #[test]
    fn fill_rows_fill() {
        let row = convert(lt::Item { fill: Some("yt ".into()), ..lt::Item::default() });
        assert!(row.id.starts_with("f:yt "));
    }
}
