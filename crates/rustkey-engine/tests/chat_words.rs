//! Chat words (`đc`, `ể`) keep their rendering at word end, in Telex and VNI.

use std::fs;

use rustkey_engine::{Engine, InputMethod, Key, ToneStyle};

fn rows(ac: &str) -> Vec<(InputMethod, String, String)> {
    let path = format!("{}/tests/corpus/chat_words.tsv", env!("CARGO_MANIFEST_DIR"));
    let text = fs::read_to_string(&path).expect("chat-words corpus is readable");
    let rows: Vec<_> = text
        .lines()
        .filter(|line| !line.trim().is_empty() && !line.starts_with('#'))
        .filter_map(|line| {
            let mut fields = line.split('\t');
            (fields.next()? == ac).then(|| {
                let method = match fields.next().expect("method column") {
                    "vni" => InputMethod::Vni,
                    _ => InputMethod::Telex,
                };
                (
                    method,
                    fields.next().expect("keys column").to_string(),
                    fields.next().expect("expected column").to_string(),
                )
            })
        })
        .collect();
    assert!(!rows.is_empty(), "no corpus rows for {ac}");
    rows
}

fn finish(method: InputMethod, keys: &str) -> String {
    let mut engine = Engine::with_method(ToneStyle::Old, method);
    for ch in keys.chars() {
        engine.press(Key::Char(ch));
    }
    let shown = engine.word().to_string();
    engine.end_word().unwrap_or(shown)
}

fn check(ac: &str) {
    let failures: Vec<String> = rows(ac)
        .into_iter()
        .filter_map(|(method, keys, expected)| {
            let got = finish(method, &keys);
            (got != expected).then(|| format!("{method:?} {keys}: expected {expected}, got {got}"))
        })
        .collect();
    assert!(failures.is_empty(), "{ac}:\n{}", failures.join("\n"));
}

#[test]
fn ac_001_telex_chat_words_keep_their_rendering() {
    check("AC-001");
}

#[test]
fn ac_002_vni_chat_words_keep_their_rendering() {
    check("AC-002");
}

#[test]
fn other_words_end_as_before() {
    check("KEEP");
}

#[test]
fn ac_003_the_list_is_clean() {
    let path = format!("{}/data/chat_words.txt", env!("CARGO_MANIFEST_DIR"));
    let text = fs::read_to_string(&path).expect("chat_words.txt is readable");
    let words: Vec<&str> = text.lines().collect();
    assert!(!words.is_empty(), "the list is empty");
    for word in &words {
        assert!(!word.trim().is_empty(), "blank line");
        assert_eq!(*word, word.to_lowercase(), "{word} is not lowercase");
        assert!(!word.is_ascii(), "{word} has no Vietnamese letter");
    }
    let mut sorted = words.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(words, sorted, "the list is not sorted and unique");
}
