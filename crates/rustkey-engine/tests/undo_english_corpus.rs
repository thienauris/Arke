use std::fs;
use std::time::Instant;

use rustkey_engine::{Engine, Key, ToneStyle};

fn rows(ac: &str) -> Vec<(String, String)> {
    let path = format!("{}/tests/corpus/undo_english.tsv", env!("CARGO_MANIFEST_DIR"));
    let text = fs::read_to_string(&path).expect("undo corpus is readable");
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
fn ac_001_an_undo_ends_as_the_english_word() {
    check("AC-001");
}

#[test]
fn ac_001_a_cancelled_tone_keeps_the_screen() {
    check("SCREEN");
}

#[test]
fn real_double_letters_are_kept() {
    check("KEEP");
}

// A third vowel undoes the circumflex the second made: the word ends as the English
// word the screen showed, and keeps the keys typed when there is none.
#[test]
fn a_third_vowel_undoing_the_circumflex_ends_as_the_english_word() {
    check("TRIPLE");
}

#[test]
fn ac_002_undo_restore_within_budget() {
    assert_eq!(finish("worrk"), "work", "the timed path must be the undo restore");
    let count = 100_000;
    let start = Instant::now();
    for _ in 0..count {
        let mut engine = Engine::new(ToneStyle::Old);
        for ch in "worrk".chars() {
            engine.press(Key::Char(ch));
        }
        std::hint::black_box(engine.end_word());
    }
    let per_word_ms = start.elapsed().as_secs_f64() * 1000.0 / count as f64;
    assert!(per_word_ms < 1.0, "{per_word_ms:.4} ms per word end");
}

#[test]
fn escape_returns_the_keys_typed() {
    let mut engine = Engine::new(ToneStyle::Old);
    for ch in "worrk".chars() {
        engine.press(Key::Char(ch));
    }
    assert_eq!(engine.press(Key::Escape), "worrk");
}
