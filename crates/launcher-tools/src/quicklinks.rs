//! Ported from Tinycast (owner's own project): the quicklinks of search.go and palette.go.
//! Keyword -> URL or folder. `{query}` is what is typed after the keyword.

use std::sync::Arc;

use parking_lot::RwLock;

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};

use crate::item::{Action, Item, Provider};
use crate::text::{match_item, norm};
use crate::usage::Usage;

/// One link.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Quicklink {
    /// What to type ("yt").
    pub keyword: String,
    /// Shown name.
    pub name: String,
    /// URL, folder or `shell:` target; may hold `{query}` and `%ENV%` variables.
    pub url: String,
}

impl Quicklink {
    /// Shorthand.
    pub fn new(keyword: &str, name: &str, url: &str) -> Self {
        Self { keyword: keyword.into(), name: name.into(), url: url.into() }
    }

    /// The target wants something typed after the keyword.
    pub fn takes_query(&self) -> bool {
        self.url.contains("{query}")
    }

    /// The target to open for `query`; web links get it percent-encoded (%20 for spaces).
    pub fn expand(&self, query: &str) -> String {
        let u = expand_win_env(&self.url, |n| std::env::var(n).ok());
        let lower = u.to_lowercase();
        let query = if lower.starts_with("http://") || lower.starts_with("https://") {
            escape_data(query)
        } else {
            query.to_owned()
        };
        u.replace("{query}", &query)
    }
}

// Like Go's url.QueryEscape then "+" -> "%20": everything but letters, digits and -_.~
const DATA: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.').remove(b'~');

fn escape_data(s: &str) -> String {
    utf8_percent_encode(s, DATA).to_string()
}

/// Expands %VAR% like Environment.ExpandEnvironmentVariables; unknown names stay.
fn expand_win_env(s: &str, lookup: impl Fn(&str) -> Option<String>) -> String {
    let parts: Vec<&str> = s.split('%').collect();
    if parts.len() < 3 {
        return s.to_owned();
    }
    let mut out = String::from(parts[0]);
    let mut i = 1;
    while i < parts.len() {
        if i < parts.len() - 1 {
            if let Some(v) = lookup(parts[i]) {
                out.push_str(&v);
                out.push_str(parts[i + 1]);
                i += 2;
                continue;
            }
        }
        out.push('%');
        out.push_str(parts[i]);
        i += 1;
    }
    out
}

/// "yt  mèo con" -> ("yt", "mèo con"); no space -> None.
pub fn split_quicklink(raw: &str) -> Option<(&str, &str)> {
    let s = raw.trim_start_matches([' ', '\t']);
    let sp = s.find(' ')?;
    (sp > 0).then(|| (&s[..sp], s[sp + 1..].trim()))
}

/// What a new install gets.
pub fn default_quicklinks() -> Vec<Quicklink> {
    vec![
        Quicklink::new("g", "Google", "https://www.google.com/search?q={query}"),
        Quicklink::new("yt", "YouTube", "https://www.youtube.com/results?search_query={query}"),
        Quicklink::new("gh", "GitHub", "https://github.com/search?q={query}"),
        Quicklink::new("w", "Wikipedia", "https://en.wikipedia.org/w/index.php?search={query}"),
        Quicklink::new("map", "Google Maps", "https://www.google.com/maps/search/{query}"),
        Quicklink::new("dich", "Google Translate", "https://translate.google.com/?sl=auto&tl=vi&text={query}"),
        Quicklink::new("dl", "Downloads folder", r"%USERPROFILE%\Downloads"),
    ]
}

/// "yt mèo" opens the YouTube search first; the links themselves are found by name or keyword.
pub struct QuicklinkProvider {
    links: RwLock<Vec<Quicklink>>,
    usage: Arc<Usage>,
}

impl QuicklinkProvider {
    /// Links without a keyword or target are dropped.
    pub fn new(links: Vec<Quicklink>, usage: Arc<Usage>) -> Self {
        let me = Self { links: RwLock::default(), usage };
        me.set(links);
        me
    }

    /// Replaces the list (the settings changed). Links without a keyword or target are dropped.
    pub fn set(&self, links: Vec<Quicklink>) {
        *self.links.write() = links.into_iter().filter(|l| !l.keyword.is_empty() && !l.url.is_empty()).collect();
    }

    fn catalog_item(l: &Quicklink) -> Item {
        let mut it = Item::new(&l.name, "Quicklink", Action::Open(l.expand("")), &format!("{} quicklink", l.keyword));
        it.group = "Quicklinks".into();
        it.action_label = "Open link".into();
        if l.takes_query() {
            // Wanting a query with nothing typed: fill "yt " instead of opening an empty page.
            it.fill = Some(format!("{} ", l.keyword));
        }
        it
    }
}

impl Provider for QuicklinkProvider {
    fn id(&self) -> &'static str {
        "quicklinks"
    }

    fn search(&self, raw: &str) -> Vec<Item> {
        let q = norm(raw.trim());
        let links = self.links.read();
        if q.is_empty() {
            // Nothing typed: the most used ("Frequent").
            let all: Vec<Item> = links.iter().map(Self::catalog_item).collect();
            return self.usage.ranked(&all, 8);
        }
        let mut res = Vec::new();
        // "yt mèo" -> the quicklink with {query} and keyword "yt" first
        if let Some((kw, sq)) = split_quicklink(raw).filter(|(_, sq)| !sq.is_empty()) {
            for l in links.iter().filter(|l| l.takes_query() && l.keyword.eq_ignore_ascii_case(kw)) {
                let mut it = Item::new(&format!("{}: {sq}", l.name), "Quicklink", Action::Open(l.expand(sq)), "");
                it.tracked = false;
                it.group = "Quicklinks".into();
                it.action_label = "Open link".into();
                it.score = 9_000;
                res.push(it);
            }
        }
        for l in links.iter() {
            let mut it = Self::catalog_item(l);
            let sc = match_item(&q, &it.key, &it.keywords);
            if sc > 0 {
                it.score = sc + self.usage.bonus(&it.title);
                res.push(it);
            }
        }
        res
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expand_escapes_web_queries_only() {
        let yt = Quicklink::new("yt", "YouTube", "https://www.youtube.com/results?search_query={query}");
        assert_eq!(yt.expand("mèo & chó"), "https://www.youtube.com/results?search_query=m%C3%A8o%20%26%20ch%C3%B3");
        assert_eq!(Quicklink::new("d", "D", r"C:\x\{query}").expand("a b"), r"C:\x\a b");
        assert_eq!(yt.expand("a-b_c.d~e"), "https://www.youtube.com/results?search_query=a-b_c.d~e");
    }

    #[test]
    fn env_expansion() {
        let look = |n: &str| (n == "WINDIR").then(|| r"C:\Windows".to_owned());
        assert_eq!(expand_win_env(r"%WINDIR%\x", look), r"C:\Windows\x");
        assert_eq!(expand_win_env(r"%NOPE%\x", look), r"%NOPE%\x");
        assert_eq!(expand_win_env("100%", look), "100%");
        assert_eq!(expand_win_env(r"a%WINDIR%b%WINDIR%c", look), r"aC:\Windowsb" .to_owned() + r"C:\Windowsc");
    }

    #[test]
    fn split() {
        assert_eq!(split_quicklink("  yt   mèo con "), Some(("yt", "mèo con")));
        assert_eq!(split_quicklink("yt"), None);
    }

    #[test]
    fn provider_rows() {
        let p = QuicklinkProvider::new(default_quicklinks(), Arc::new(Usage::in_memory()));
        let r = p.search("yt mèo con");
        assert_eq!(r[0].title, "YouTube: mèo con");
        assert!(!r[0].tracked);
        assert_eq!(
            r[0].run,
            Action::Open("https://www.youtube.com/results?search_query=m%C3%A8o%20con".into())
        );
        // The bare keyword finds the link and asks for the query
        let r = p.search("yt");
        assert_eq!(r[0].title, "YouTube");
        assert_eq!(r[0].fill.as_deref(), Some("yt "));
        // A folder link has nothing to fill
        let r = p.search("downloads");
        assert_eq!(r[0].title, "Downloads folder");
        assert!(r[0].fill.is_none());
    }
}
