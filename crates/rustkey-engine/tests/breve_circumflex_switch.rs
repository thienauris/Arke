//! In Telex, a later `a` turns ă into â and a later `w` turns â back; the same
//! for ơ and ô with `o` and `w`, as VNI's 6, 7 and 8 already do.

use std::fs;

use rustkey_engine::{Engine, Key, ToneStyle};

fn rows(ac: &str) -> Vec<(String, String)> {
    let path = format!(
        "{}/tests/corpus/breve_circumflex_switch.tsv",
        env!("CARGO_MANIFEST_DIR")
    );
    let text = fs::read_to_string(&path).expect("switch corpus is readable");
    let rows: Vec<(String, String)> = text
        .lines()
        .filter(|line| !line.trim().is_empty() && !line.starts_with('#'))
        .filter_map(|line| {
            let mut fields = line.split('\t');
            (fields.next()? == ac).then(|| {
                (
                    fields.next().expect("keys column").to_string(),
                    fields.next().expect("expected column").to_string(),
                )
            })
        })
        .collect();
    assert!(!rows.is_empty(), "no corpus rows for {ac}");
    rows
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
    let failures: Vec<String> = rows(ac)
        .into_iter()
        .filter_map(|(keys, expected)| {
            let got = finish(&keys);
            (got != expected).then(|| format!("{keys}: expected {expected}, got {got}"))
        })
        .collect();
    assert!(failures.is_empty(), "{ac}:\n{}", failures.join("\n"));
}

#[test]
fn ac_001_a_turns_breve_into_circumflex() {
    check("AC-001");
}

#[test]
fn ac_002_w_turns_circumflex_into_breve() {
    check("AC-002");
}

#[test]
fn ac_003_o_turns_horn_into_circumflex() {
    check("AC-003");
}

#[test]
fn ac_004_w_turns_circumflex_into_horn() {
    check("AC-004");
}

#[test]
fn english_words_end_as_before() {
    check("KEEP");
}
