//! Ported from Tinycast (owner's own project): snippets.go. Canned text, searched in the palette;
//! Enter pastes it into the app in use. {date} {time} {datetime} expand on paste.

use std::sync::Arc;

use parking_lot::RwLock;

use crate::item::{Action, Item, Provider};
use crate::text::{match_item, norm};
use crate::usage::Usage;

/// One canned text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snippet {
    /// Shown name.
    pub name: String,
    /// Short word that finds it first ("sig").
    pub keyword: String,
    /// The text, with {date} {time} {datetime} placeholders.
    pub text: String,
}

impl Snippet {
    /// Shorthand.
    pub fn new(name: &str, keyword: &str, text: &str) -> Self {
        Self { name: name.into(), keyword: keyword.into(), text: text.into() }
    }
}

/// What a new install gets.
pub fn default_snippets() -> Vec<Snippet> {
    vec![
        Snippet::new("Today's date", "date", "{date}"),
        Snippet::new("Current time", "time", "{time}"),
        Snippet::new("Email signature", "sig", "Best regards,\n<Your name>"),
    ]
}

/// A local wall clock reading.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalTime {
    /// Four digit year.
    pub year: i32,
    /// 1 to 12.
    pub month: u32,
    /// 1 to 31.
    pub day: u32,
    /// 0 to 23.
    pub hour: u32,
    /// 0 to 59.
    pub minute: u32,
}

impl Snippet {
    /// Fills in the placeholders and turns newlines into CRLF (Notepad and old Win32 apps want it).
    pub fn expand(&self, now: LocalTime) -> String {
        let date = format!("{:02}/{:02}/{:04}", now.day, now.month, now.year);
        let time = format!("{:02}:{:02}", now.hour, now.minute);
        self.text
            .replace("{datetime}", &format!("{date} {time}"))
            .replace("{date}", &date)
            .replace("{time}", &time)
            .replace("\r\n", "\n")
            .replace('\n', "\r\n")
    }

    fn to_item(&self, now: LocalTime) -> Item {
        let preview = self.text.replace("\r\n", "\n").replace('\n', " ⏎ ");
        let preview = if preview.chars().count() > 60 {
            format!("{}…", preview.chars().take(60).collect::<String>())
        } else {
            preview
        };
        let kind = if self.keyword.is_empty() {
            "Snippet".to_owned()
        } else {
            format!("{}  ·  Snippet", self.keyword)
        };
        let text = self.expand(now);
        let mut it = Item::new(
            &self.name,
            &kind,
            Action::Paste(text.clone()),
            &format!("{} snippet {preview}", self.keyword),
        );
        it.run_alt = Some(Action::Copy(text));
        it.group = "Snippets".into();
        it.action_label = "Paste".into();
        it.alt_label = "Copy only".into();
        it
    }
}

/// Searches the user's snippets by name, keyword and text.
pub struct SnippetProvider {
    snippets: RwLock<Vec<Snippet>>,
    now: Arc<dyn Fn() -> LocalTime + Send + Sync>,
    usage: Arc<Usage>,
}

impl SnippetProvider {
    /// Rows without a name or text are dropped. `now` supplies the local time for the placeholders.
    pub fn new(
        snippets: Vec<Snippet>,
        now: impl Fn() -> LocalTime + Send + Sync + 'static,
        usage: Arc<Usage>,
    ) -> Self {
        let me = Self { snippets: RwLock::default(), now: Arc::new(now), usage };
        me.set(snippets);
        me
    }

    /// Replaces the list (the settings changed). Rows without a name or text are dropped.
    pub fn set(&self, snippets: Vec<Snippet>) {
        *self.snippets.write() = snippets.into_iter().filter(|s| !s.name.is_empty() && !s.text.is_empty()).collect();
    }
}

impl Provider for SnippetProvider {
    fn id(&self) -> &'static str {
        "snippets"
    }

    fn search(&self, raw: &str) -> Vec<Item> {
        let q = norm(raw.trim());
        let now = (self.now)();
        let snippets = self.snippets.read();
        if q.is_empty() {
            // Nothing typed: the most used ("Frequent").
            let all: Vec<Item> = snippets.iter().map(|s| s.to_item(now)).collect();
            return self.usage.ranked(&all, 8);
        }
        snippets
            .iter()
            .filter_map(|s| {
                let mut it = s.to_item(now);
                let sc = match_item(&q, &it.key, &it.keywords);
                (sc > 0).then(|| {
                    it.score = sc + self.usage.bonus(&it.title);
                    it
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AT: LocalTime = LocalTime { year: 2026, month: 9, day: 5, hour: 7, minute: 3 };

    #[test]
    fn placeholders_and_crlf() {
        let s = Snippet::new("x", "x", "{date}|{time}|{datetime}");
        assert_eq!(s.expand(AT), "05/09/2026|07:03|05/09/2026 07:03");
        let s = Snippet::new("x", "x", "a\nb\r\nc");
        assert_eq!(s.expand(AT), "a\r\nb\r\nc");
    }

    #[test]
    fn exact_keyword_first() {
        let p = SnippetProvider::new(default_snippets(), || AT, Arc::new(Usage::in_memory()));
        let r = p.search("sig");
        assert_eq!(r[0].title, "Email signature");
        assert_eq!(r[0].kind, "sig  ·  Snippet");
        assert!(r[0].score >= 950);
        assert_eq!(r[0].run, Action::Paste("Best regards,\r\n<Your name>".into()));
        assert_eq!(r[0].run_alt, Some(Action::Copy("Best regards,\r\n<Your name>".into())));
        let r = p.search("today");
        assert_eq!(r[0].run, Action::Paste("05/09/2026".into()));
        assert!(p.search("").is_empty());
        assert!(p.search("zzqqxx").is_empty());
    }

    #[test]
    fn incomplete_rows_dropped() {
        let p = SnippetProvider::new(
            vec![Snippet::new("", "a", "t"), Snippet::new("n", "b", ""), Snippet::new("ok", "c", "t")],
            || AT,
            Arc::new(Usage::in_memory()),
        );
        assert_eq!(p.search("ok").len(), 1);
        assert!(p.search("b").is_empty());
    }
}
