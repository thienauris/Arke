//! The session against Rustkey's own corpora (`crates/rustkey-engine/tests/corpus`): for every
//! row, the edits the session sends must leave the field showing exactly what the engine
//! renders, while typing and after the word ends. The vendored crate's own tests check the
//! engine against the corpora's expected column; these check that nothing is lost on the way
//! to the field.

use rustkey_engine::{Abbreviations, Engine, Key};

use super::*;

macro_rules! corpus {
    ($name:literal) => {
        include_str!(concat!("../../../../rustkey-engine/tests/corpus/", $name))
    };
}

/// Each corpus, and which column holds the keys.
const CORPORA: &[(&str, &str, usize)] = &[
    ("telex_cases", corpus!("telex_cases.tsv"), 2),
    ("auto_restore_cases", corpus!("auto_restore_cases.tsv"), 1),
    ("breve_circumflex_switch", corpus!("breve_circumflex_switch.tsv"), 1),
    ("circumflex_cases", corpus!("circumflex_cases.tsv"), 1),
    ("double_letters", corpus!("double_letters.tsv"), 1),
    ("english_common_words", corpus!("english_common_words.tsv"), 0),
    ("goviet_english_restore", corpus!("goviet_english_restore.tsv"), 0),
    ("horn_cases", corpus!("horn_cases.tsv"), 1),
    ("known_limitations", corpus!("known_limitations.tsv"), 0),
    ("stop_final_tones", corpus!("stop_final_tones.tsv"), 1),
    ("stroke_cases", corpus!("stroke_cases.tsv"), 1),
    ("undo_english", corpus!("undo_english.tsv"), 1),
    ("uppercase_cases", corpus!("uppercase_cases.tsv"), 1),
    ("word_end_cases", corpus!("word_end_cases.tsv"), 1),
    ("abbreviations", corpus!("abbreviations.tsv"), 1),
    ("quick_telex_cases", corpus!("quick_telex_cases.tsv"), 2),
    ("chat_words", corpus!("chat_words.tsv"), 2),
];

fn rows(text: &str) -> impl Iterator<Item = Vec<&str>> {
    text.lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .map(|l| l.split('\t').collect())
}

/// Every key sequence of the corpora made of letters only (plus digits when `digits`).
fn all_keys(digits: bool) -> Vec<(&'static str, &'static str)> {
    let mut out = Vec::new();
    for &(name, text, col) in CORPORA {
        for row in rows(text) {
            // Any column of letters from the keys column on is a fair key sequence.
            for (i, field) in row.iter().enumerate() {
                let field = field.trim();
                let ok = !field.is_empty()
                    && field.chars().all(|c| {
                        c.is_ascii_alphabetic() || (digits && c.is_ascii_digit())
                    });
                if ok && i >= col {
                    out.push((name, field));
                }
            }
        }
    }
    if digits {
        for row in rows(corpus!("vni_cases.tsv")) {
            if let Some(&keys) = row.get(2) {
                if !keys.is_empty() && keys.chars().all(|c| c.is_ascii_alphanumeric()) {
                    out.push(("vni_cases", keys));
                }
            }
        }
    }
    out
}

fn opts(method: Method, tone: Tone, quick: bool) -> Options {
    Options { method, tone, quick_telex: quick, ..Options::default() }
}

/// The engine driven directly: what it shows after the keys, and after the word ends.
fn direct(keys: &str, o: &Options, list: &Abbreviations) -> (String, String) {
    let mut engine = Engine::with_method(style(o.tone), method(o.method));
    engine.set_quick_telex(o.quick_telex);
    for ch in keys.chars() {
        engine.press(Key::Char(ch));
    }
    let shown = engine.word().to_owned();
    let ended = engine.end_word_with(list).unwrap_or_else(|| shown.clone());
    (shown, ended)
}

fn compare(o: &Options, digits: bool) -> usize {
    let list = shortcut_list(&o.abbreviations);
    let mut failures = Vec::new();
    let mut checked = 0;
    for (name, keys) in all_keys(digits) {
        let (shown, ended) = direct(keys, o, &list);
        let typed = simulate(&mut Session::new(o.clone()), keys);
        if typed != shown {
            failures.push(format!("{name}: {keys} shows {typed}, the engine {shown}"));
        }
        for end in [' ', '\n', ',', '\t'] {
            let got = simulate(&mut Session::new(o.clone()), &format!("{keys}{end}"));
            if got != format!("{ended}{end}") {
                failures.push(format!("{name}: {keys}{end:?} ends as {got}, the engine {ended}"));
            }
        }
        checked += 1;
    }
    assert!(failures.is_empty(), "{} of {checked}:\n{}", failures.len(), failures.join("\n"));
    checked
}

#[test]
fn telex_fields_show_what_the_engine_renders() {
    for tone in [Tone::Old, Tone::New] {
        for quick in [false, true] {
            let checked = compare(&opts(Method::Telex, tone, quick), false);
            assert!(checked > 1200, "only {checked} rows");
        }
    }
}

#[test]
fn vni_fields_show_what_the_engine_renders() {
    for tone in [Tone::Old, Tone::New] {
        let checked = compare(&opts(Method::Vni, tone, false), true);
        assert!(checked > 1200, "only {checked} rows");
    }
}

#[test]
fn fields_show_what_the_engine_renders_with_shortcuts() {
    let mut o = opts(Method::Telex, Tone::Old, false);
    o.abbreviations = builtin_shortcuts();
    assert!(o.abbreviations.len() >= 10);
    compare(&o, false);
}

#[test]
fn telex_corpus_expected_column() {
    for row in rows(corpus!("telex_cases.tsv")) {
        let tone = if row[1] == "new" { Tone::New } else { Tone::Old };
        let got = simulate(&mut Session::new(opts(Method::Telex, tone, false)), row[2]);
        assert_eq!(got, row[3], "{}: typing {}", row[0], row[2]);
    }
}

#[test]
fn common_english_words_end_as_typed() {
    let mut failures = Vec::new();
    for row in rows(corpus!("english_common_words.tsv")) {
        let word = row[0].trim();
        let got = simulate(&mut Session::new(Options::default()), &format!("{word} "));
        if got != format!("{word} ") {
            failures.push(format!("{word} -> {got}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn telex(keys: &str) -> String {
    simulate(&mut Session::new(Options::default()), keys)
}

#[test]
fn sentences() {
    assert_eq!(telex("vieejt nam"), "việt nam");
    assert_eq!(telex("Tieengs Vieejt, raats ddepj."), "Tiếng Việt, rất đẹp.");
    assert_eq!(telex("VIEETJ NAM"), "VIỆT NAM");
    assert_eq!(telex("toi text cho ban\n"), "toi text cho ban\n");
    assert_eq!(telex("dduwowngf 123 "), "đường 123 ");
}

/// `w` makes ơ/ư/ă inside these words while they are typed (`dow` → dơ); the word ends as the
/// keys typed, every letter once (the owner saw `dowwnload` in Thorium's address bar).
#[test]
fn english_words_with_a_w_end_as_typed() {
    for word in [
        "download", "window", "show", "power", "follow", "awesome", "away", "new", "www", "two",
    ] {
        assert_eq!(telex(&format!("{word} ")), format!("{word} "), "{word} then Space");
        assert_eq!(telex(&format!("{word}.")), format!("{word}."), "{word} then a full stop");
    }
    assert_eq!(telex("download window show "), "download window show ");
    // `w` pressed again takes its ơ off (the habit UniKey teaches, or a key that repeated): the
    // field shows `download` while typing, and that is what stays, not the keys `dowwnload`.
    assert_eq!(telex("dowwnload "), "download ");
    assert_eq!(telex("showw "), "show ");
    assert_eq!(telex("towwn."), "town.");
    assert_eq!(telex("www "), "www ");
    // `tơn` is a Vietnamese syllable (Viet74K), so `town` keeps it, as Rustkey decides; `towwn`
    // or Escape types the English word.
    assert_eq!(telex("town "), "tơn ");
    // While typing, the field holds what the engine renders: one letter per key at most.
    let mut session = Session::new(Options::default());
    let outs: Vec<Output> = "download".chars().map(|c| session.key(KeyIn::Char(c))).collect();
    assert_eq!(outs[2], Output { backspaces: 1, insert: "ơ".into(), passthrough: false });
    assert!(outs.iter().enumerate().all(|(i, o)| i == 2 || *o == Output::pass()), "{outs:?}");
    assert_eq!(session.word(), "dơnload");
    let end = session.key(KeyIn::Space);
    assert_eq!(end, Output { backspaces: 6, insert: "ownload".into(), passthrough: true });
}

#[test]
fn telex_w_words_stay_vietnamese() {
    assert_eq!(telex("dduowcj "), "được ");
    assert_eq!(telex("nguowif "), "người ");
    assert_eq!(telex("ddaays "), "đấy ");
    assert_eq!(telex("thuowr "), "thuở ");
    assert_eq!(telex("uw "), "ư ");
}

#[test]
fn backspace_and_escape_inside_a_word() {
    assert_eq!(telex("tas\u{8}af"), "tà");
    assert_eq!(telex("vieejt\u{1b}"), "vieejt");
    assert_eq!(telex("vieejt\u{8}\u{8}\u{8}\u{8}"), "");
    // Escape with nothing transformed is the app's own key: nothing is sent.
    let mut s = Session::new(Options::default());
    simulate(&mut s, "abc");
    assert_eq!(s.key(KeyIn::Escape), Output::pass());
    // With the option off it only ends the word.
    let mut s = Session::new(Options { escape_restores: false, ..Options::default() });
    assert_eq!(simulate(&mut s, "vieejt\u{1b}"), "việt");
    assert!(!s.in_word());
}

#[test]
fn the_edit_is_the_smallest_one() {
    let mut s = Session::new(Options::default());
    for ch in "vie".chars() {
        assert_eq!(s.key(KeyIn::Char(ch)), Output::pass(), "{ch} is typed by the app");
    }
    let out = s.key(KeyIn::Char('e'));
    assert_eq!(out, Output { backspaces: 1, insert: "ê".into(), passthrough: false });
    assert_eq!(s.key(KeyIn::Char('t')), Output::pass());
    let out = s.key(KeyIn::Char('j'));
    assert_eq!(out, Output { backspaces: 2, insert: "ệt".into(), passthrough: false });
    assert_eq!(s.word(), "việt");
    assert_eq!(s.raw_keys().as_deref(), Some("vieetj"));
}

#[test]
fn an_english_word_is_restored_before_the_key_that_ends_it() {
    let mut s = Session::new(Options::default());
    let shown = simulate(&mut s, "text");
    assert_ne!(shown, "text");
    let out = s.key(KeyIn::Space);
    assert!(out.passthrough && !out.is_plain(), "restore, then the Space itself: {out:?}");
    assert!(!s.in_word());
    // Off: the word stays as rendered.
    let mut s = Session::new(Options { restore_english: false, ..Options::default() });
    assert_eq!(simulate(&mut s, "text "), format!("{shown} "));
}

#[test]
fn caret_moves_drop_the_word() {
    let mut s = Session::new(Options::default());
    simulate(&mut s, "vie");
    assert_eq!(s.key(KeyIn::Other), Output::pass());
    assert!(!s.in_word());
    // The next `e` starts a word of its own: no circumflex reaches back.
    assert_eq!(s.key(KeyIn::Char('e')), Output::pass());
    simulate(&mut s, "vie");
    s.reset();
    assert_eq!(s.key(KeyIn::Char('e')), Output::pass());
}

#[test]
fn digits_end_a_telex_word_and_mark_a_vni_one() {
    assert_eq!(telex("a1 "), "a1 ");
    let mut s = Session::new(opts(Method::Vni, Tone::Old, false));
    assert_eq!(simulate(&mut s, "vie65t nam "), "việt nam ");
}

#[test]
fn shortcuts_expand_at_the_end_of_a_word() {
    let o = Options { abbreviations: builtin_shortcuts(), ..Options::default() };
    let typed = |keys: &str| simulate(&mut Session::new(o.clone()), keys);
    assert_eq!(typed("vn "), "Việt Nam ");
    assert_eq!(typed("ko\n"), "không\n");
    assert_eq!(typed("vn, "), "Việt Nam, ");
    // After a dot the shortcut waits for Space: `vn.com` is a name.
    assert_eq!(typed("vn. "), "Việt Nam. ");
    assert_eq!(typed("vn.com "), "vn.com ");
    assert_eq!(typed("google.vn "), "google.vn ");
    // None without a list.
    assert_eq!(telex("vn "), "vn ");
}

#[test]
fn shortcut_pairs_the_engine_refuses_are_left_out() {
    let pairs = vec![
        ("ok".to_owned(), "được".to_owned()),
        ("a b".to_owned(), "x".to_owned()),
        ("ok".to_owned(), "again".to_owned()),
        ("e".to_owned(), String::new()),
    ];
    assert_eq!(shortcut_list(&pairs).len(), 1);
    assert!(shortcut_error("a b", "x").is_some());
    assert!(shortcut_error("ab", "x").is_none());
}
