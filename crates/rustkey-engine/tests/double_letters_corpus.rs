use std::fs;

use rustkey_engine::{Engine, Key, ToneStyle};

fn corpus(name: &str) -> String {
    let path = format!("{}/tests/corpus/{name}", env!("CARGO_MANIFEST_DIR"));
    fs::read_to_string(&path).unwrap_or_else(|err| panic!("{path}: {err}"))
}

fn data_lines(text: &str) -> impl Iterator<Item = &str> {
    text.lines()
        .filter(|line| !line.trim().is_empty() && !line.starts_with('#'))
}

// Types the keys, ending each word at a space, as the CLI and the shell do.
fn typed(keys: &str) -> String {
    let mut engine = Engine::new(ToneStyle::Old);
    let mut out = Vec::new();
    for word in keys.split(' ') {
        for ch in word.chars() {
            engine.press(Key::Char(ch));
        }
        let shown = engine.word().to_string();
        out.push(engine.end_word().unwrap_or(shown));
    }
    out.join(" ")
}

fn assert_rows(label: &str, rows: Vec<(String, String)>) {
    assert!(!rows.is_empty(), "no rows for {label}");
    let failures: Vec<String> = rows
        .into_iter()
        .filter_map(|(keys, expected)| {
            let got = typed(&keys);
            (got != expected).then(|| format!("{keys}: expected {expected}, got {got}"))
        })
        .collect();
    assert!(
        failures.is_empty(),
        "{label}: {} failed\n{}",
        failures.len(),
        failures.join("\n")
    );
}

fn ac_rows(ac: &str) -> Vec<(String, String)> {
    let text = corpus("double_letters.tsv");
    data_lines(&text)
        .filter_map(|line| {
            let mut fields = line.split('\t');
            (fields.next()? == ac).then(|| {
                (
                    fields.next().expect("keys column").to_string(),
                    fields.next().expect("expected column").to_string(),
                )
            })
        })
        .collect()
}

#[test]
fn ac_001_doubled_tone_keys_end_as_typed() {
    assert_rows("AC-001", ac_rows("AC-001"));
}

#[test]
fn ac_002_a_run_of_three_collapses_to_two() {
    assert_rows("AC-002", ac_rows("AC-002"));
}

#[test]
fn stop_final_rule_and_vietnamese_unchanged() {
    assert_rows("keep", ac_rows("keep"));
}

#[test]
fn ac_004_common_english_words_end_as_typed() {
    let text = corpus("english_common_words.tsv");
    let rows = data_lines(&text)
        .map(|word| (word.to_string(), word.to_string()))
        .collect();
    assert_rows("AC-004", rows);
}

#[test]
fn undoing_the_tone_on_as_or_of_gives_it() {
    let rows = [("ass", "as"), ("asss", "ass"), ("off", "of"), ("offf", "off"), ("less", "less"), ("pass", "pass")]
        .into_iter()
        .map(|(keys, expected)| (keys.to_string(), expected.to_string()))
        .collect();
    assert_rows("AC-001", rows);
}

#[test]
fn ac_005_goviet_english_restore_rows() {
    let text = corpus("goviet_english_restore.tsv");
    let rows = data_lines(&text)
        .map(|line| {
            let mut fields = line.split('\t');
            let keys = fields.next().expect("keys column").trim_end();
            let expected = fields.next().expect("expected column").trim_end();
            (keys.to_string(), expected.to_string())
        })
        .collect();
    assert_rows("AC-005", rows);
}

#[test]
fn escape_returns_every_typed_key() {
    let mut engine = Engine::new(ToneStyle::Old);
    for ch in "passs".chars() {
        engine.press(Key::Char(ch));
    }
    assert_eq!(engine.press(Key::Escape), "passs");
}
