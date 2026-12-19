use rustkey_engine::{Engine, Key, ToneStyle};
use std::fs;

struct Case {
    ac: String,
    style: String,
    keys: String,
    expected: String,
}

fn cases() -> Vec<Case> {
    let path = format!("{}/tests/corpus/telex_cases.tsv", env!("CARGO_MANIFEST_DIR"));
    let text = fs::read_to_string(&path).expect("telex corpus is readable");
    text.lines()
        .filter(|line| !line.trim().is_empty() && !line.starts_with('#'))
        .map(|line| {
            let mut fields = line.split('\t');
            Case {
                ac: fields.next().expect("ac column").to_string(),
                style: fields.next().expect("style column").to_string(),
                keys: fields.next().expect("keys column").to_string(),
                expected: fields.next().expect("expected column").to_string(),
            }
        })
        .collect()
}

fn check(ac: &str) {
    let corpus = cases();
    let rows: Vec<&Case> = corpus.iter().filter(|case| case.ac == ac).collect();
    assert!(!rows.is_empty(), "no corpus rows for {ac}");
    for case in rows {
        let style = if case.style == "new" {
            ToneStyle::New
        } else {
            ToneStyle::Old
        };
        let mut engine = Engine::new(style);
        for ch in case.keys.chars() {
            engine.press(Key::Char(ch));
        }
        assert_eq!(
            engine.word(),
            case.expected,
            "{ac}: typing {}",
            case.keys
        );
    }
}

#[test]
fn ac_001_vowel_modifiers() {
    check("AC-001");
}

#[test]
fn ac_002_d_stroke() {
    check("AC-002");
}

#[test]
fn ac_003_tone_keys() {
    check("AC-003");
}

#[test]
fn ac_004_repeated_key_undoes() {
    check("AC-004");
}

#[test]
fn ac_005_tone_after_letters() {
    check("AC-005");
}

#[test]
fn ac_006_tone_style() {
    check("AC-006");
}
