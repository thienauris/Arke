//! Ported from Tinycast (owner's own project): the rates half of units.go.
//!
//! Exchange rates per USD from open.er-api.com (free, no key, has VND). Fetched only when the user
//! converts money, saved to a file, reused for 12 hours; offline uses the old copy.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use parking_lot::Mutex;

/// Where the rates come from.
pub const RATES_URL: &str = "https://open.er-api.com/v6/latest/USD";

const FRESH_FOR: Duration = Duration::from_secs(12 * 3600);
/// Wait after a failed fetch before trying again.
const RETRY_AFTER: Duration = Duration::from_secs(60);

type Fetch = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;
type Notify = Arc<dyn Fn() + Send + Sync>;

#[derive(Default)]
struct State {
    current: Option<Arc<HashMap<String, f64>>>,
    /// When the source updated (shown), unix seconds.
    updated_at: i64,
    /// When this machine fetched (decides refetch).
    fetched_at: Option<SystemTime>,
    failed: bool,
    fetching: bool,
    /// When the last fetch failed: no new try for [`RETRY_AFTER`] (offline, every key press
    /// would otherwise start a request).
    failed_at: Option<std::time::Instant>,
    loaded_cache: bool,
    on_updated: Option<Notify>,
}

/// The currency table with a background refresh.
pub struct Rates {
    state: Arc<Mutex<State>>,
    cache: Option<PathBuf>,
    url: String,
    fetch: Option<Fetch>,
}

fn parse(text: &str) -> Option<(HashMap<String, f64>, i64)> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    if v.get("result")?.as_str()? != "success" {
        return None;
    }
    let rates = v
        .get("rates")?
        .as_object()?
        .iter()
        .filter_map(|(k, v)| Some((k.clone(), v.as_f64()?)))
        .collect();
    let time = v.get("time_last_update_unix").and_then(serde_json::Value::as_i64).unwrap_or(0);
    Some((rates, time))
}

impl Rates {
    /// `cache` is the file the last good answer is kept in; `fetch` GETs a URL's body as text
    /// (the host supplies it, e.g. over WinHTTP).
    pub fn new(
        cache: PathBuf,
        fetch: impl Fn(&str) -> Option<String> + Send + Sync + 'static,
    ) -> Self {
        Self {
            state: Arc::default(),
            cache: Some(cache),
            url: RATES_URL.to_owned(),
            fetch: Some(Arc::new(fetch)),
        }
    }

    /// No cache and no network: only [`Rates::load_json`] fills it. For tests.
    pub fn offline() -> Self {
        Self { state: Arc::default(), cache: None, url: RATES_URL.to_owned(), fetch: None }
    }

    /// Called from the fetching thread whenever new rates (or a failure) arrive, so the palette can
    /// search again.
    pub fn on_updated(&self, f: impl Fn() + Send + Sync + 'static) {
        self.state.lock().on_updated = Some(Arc::new(f));
    }

    /// Rates per USD, when they were updated at the source (unix seconds), and whether the last
    /// fetch failed.
    pub fn snapshot(&self) -> (Option<Arc<HashMap<String, f64>>>, i64, bool) {
        let s = self.state.lock();
        (s.current.clone(), s.updated_at, s.failed)
    }

    /// Takes a response body (what the API or the cache file holds). False when it is not one.
    pub fn load_json(&self, text: &str) -> bool {
        let Some((rates, time)) = parse(text) else {
            return false;
        };
        let mut s = self.state.lock();
        s.current = Some(Arc::new(rates));
        s.updated_at = time;
        s.fetched_at.get_or_insert_with(SystemTime::now);
        true
    }

    /// Loads the cache the first time, and starts a background fetch when there are no rates or
    /// they are older than 12 hours. Cheap to call on every keystroke.
    pub fn ensure_fresh(&self) {
        // The cache file is read once, outside the lock (snapshot() is called on every key press).
        let first = {
            let mut s = self.state.lock();
            !std::mem::replace(&mut s.loaded_cache, true)
        };
        let cached = first
            .then(|| self.cache.as_ref())
            .flatten()
            .and_then(|path| {
                let (rates, time) = std::fs::read_to_string(path).ok().and_then(|t| parse(&t))?;
                let at = std::fs::metadata(path).and_then(|m| m.modified()).ok();
                Some((rates, time, at))
            });
        let mut s = self.state.lock();
        if let Some((rates, time, at)) = cached {
            s.current = Some(Arc::new(rates));
            s.updated_at = time;
            s.fetched_at = at;
        }
        // By fetch time, not source time: the source updates daily, going by it would refetch on
        // every keystroke.
        let fresh = s.current.is_some()
            && s.fetched_at.is_some_and(|t| t.elapsed().is_ok_and(|e| e < FRESH_FOR));
        let Some(fetch) = self.fetch.clone() else {
            return;
        };
        if fresh || s.fetching || s.failed_at.is_some_and(|t| t.elapsed() < RETRY_AFTER) {
            return;
        }
        s.fetching = true;
        drop(s);

        let state = Arc::clone(&self.state);
        let (url, cache) = (self.url.clone(), self.cache.clone());
        std::thread::spawn(move || {
            let body = fetch(&url);
            let parsed = body.as_deref().and_then(parse);
            let ok = parsed.is_some();
            if let (Some(text), true, Some(path)) = (&body, ok, &cache) {
                // Not being able to keep the copy only costs one more fetch next time.
                let _ = std::fs::write(path, text);
            }
            let cb = {
                let mut s = state.lock();
                s.fetching = false;
                s.failed = !ok;
                s.failed_at = (!ok).then(std::time::Instant::now);
                if let Some((rates, time)) = parsed {
                    s.current = Some(Arc::new(rates));
                    s.updated_at = time;
                    s.fetched_at = Some(SystemTime::now());
                }
                s.on_updated.clone()
            };
            if let Some(cb) = cb {
                cb();
            }
        });
    }
}

/// "dd/mm" of a unix time (UTC; the source only updates once a day).
pub(crate) fn day_month(unix: i64) -> String {
    // Howard Hinnant's civil_from_days.
    let z = unix.div_euclid(86400) + 719_468;
    
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    format!("{day:02}/{month:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    const BODY: &str = r#"{"result":"success","time_last_update_unix":1767225600,"rates":{"USD":1,"VND":25000.5}}"#;

    #[test]
    fn parses_and_rejects() {
        let r = Rates::offline();
        assert!(!r.load_json("{}"));
        assert!(!r.load_json(r#"{"result":"error"}"#));
        assert!(r.load_json(BODY));
        let (cur, at, failed) = r.snapshot();
        assert_eq!(cur.map(|c| c["VND"]), Some(25000.5));
        assert_eq!(at, 1767225600);
        assert!(!failed);
    }

    #[test]
    fn date() {
        assert_eq!(day_month(1767225600), "01/01");
        assert_eq!(day_month(0), "01/01");
        assert_eq!(day_month(1_772_000_000), "25/02");
    }

    #[test]
    fn fetches_in_background_then_uses_cache() {
        let dir = std::env::temp_dir().join(format!("arke-rates-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let cache = dir.join("rates.json");
        let _ = std::fs::remove_file(&cache);

        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let c2 = Arc::clone(&calls);
        let r = Rates::new(cache.clone(), move |_| {
            c2.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Some(BODY.to_owned())
        });
        let (tx, rx) = std::sync::mpsc::channel();
        let tx = Mutex::new(tx);
        r.on_updated(move || {
            let _ = tx.lock().send(());
        });
        r.ensure_fresh();
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(r.snapshot().0.is_some());
        assert!(cache.exists());

        // A second run starts from the cache and does not fetch again within 12 hours.
        let r2 = Rates::new(cache, |_| panic!("must not fetch"));
        r2.ensure_fresh();
        assert!(r2.snapshot().0.is_some());
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn failed_fetch_is_reported() {
        let r = Rates::new(std::env::temp_dir().join("arke-rates-none.json"), |_| None);
        let (tx, rx) = std::sync::mpsc::channel();
        let tx = Mutex::new(tx);
        r.on_updated(move || {
            let _ = tx.lock().send(());
        });
        let _ = std::fs::remove_file(std::env::temp_dir().join("arke-rates-none.json"));
        r.ensure_fresh();
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(r.snapshot().2);
    }

    #[test]
    fn a_failed_fetch_is_not_retried_at_once() {
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let c2 = Arc::clone(&calls);
        let r = Rates::new(std::env::temp_dir().join("arke-rates-backoff-none.json"), move |_| {
            c2.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            None
        });
        let _ = std::fs::remove_file(std::env::temp_dir().join("arke-rates-backoff-none.json"));
        let (tx, rx) = std::sync::mpsc::channel();
        let tx = Mutex::new(tx);
        r.on_updated(move || {
            let _ = tx.lock().send(());
        });
        r.ensure_fresh();
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
        for _ in 0..20 {
            r.ensure_fresh(); // key presses
        }
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    }
}
