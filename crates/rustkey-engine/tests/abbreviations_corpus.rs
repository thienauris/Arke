use std::fs;

use rustkey_engine::{Engine, Key, ToneStyle};

struct Case {
    ac: String,
    keys: String,
    expected: String,
}

fn cases() -> Vec<Case> {
    let path = format!(
        "{}/tests/corpus/abbreviations.tsv",
        env!("CARGO_MANIFEST_DIR")
    );
    let text = fs::read_to_string(&path).expect("abbreviation corpus is readable");
    text.lines()
        .filter(|line| !line.trim().is_empty() && !line.starts_with('#'))
        .map(|line| {
            let mut fields = line.split('\t');
            Case {
                ac: fields.next().expect("ac column").to_string(),
                keys: fields.next().expect("keys column").to_string(),
                expected: fields.next().expect("expected column").to_string(),
            }
        })
        .collect()
}

fn finish(keys: &str) -> String {
    let mut engine = Engine::new(ToneStyle::Old);
    for ch in keys.chars() {
        engine.press(Key::Char(ch));
    }
    let shown = engine.word().to_string();
    engine.end_word().unwrap_or(shown)
}

fn check(ac: &str) {
    let corpus = cases();
    let rows: Vec<&Case> = corpus.iter().filter(|case| case.ac == ac).collect();
    assert!(!rows.is_empty(), "no corpus rows for {ac}");
    for case in rows {
        assert_eq!(
            finish(&case.keys),
            case.expected,
            "{ac}: after typing {}",
            case.keys
        );
    }
}

#[test]
fn ac_001_listed_shortcuts_expand() {
    check("AC-001");
}

#[test]
fn unlisted_words_stay() {
    check("REG-001");
}
