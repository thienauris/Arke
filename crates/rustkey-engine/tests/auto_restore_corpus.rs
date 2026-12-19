use std::fs;

use rustkey_engine::{Engine, Key, ToneStyle};

struct Case {
    ac: String,
    keys: String,
    expected: String,
}

fn cases() -> Vec<Case> {
    let path = format!(
        "{}/tests/corpus/auto_restore_cases.tsv",
        env!("CARGO_MANIFEST_DIR")
    );
    let text = fs::read_to_string(&path).expect("auto-restore corpus is readable");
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
fn ac_001_known_english_words() {
    check("AC-001");
}

#[test]
fn ac_002_invalid_vietnamese_syllables() {
    check("AC-002");
}

#[test]
fn ac_003_vietnamese_words_stay() {
    check("AC-003");
}

#[test]
fn ac_001_uy_takes_a_t_or_p_final() {
    check("UYT");
}

#[test]
fn ac_004_unchanged_words_pass() {
    let corpus = cases();
    let rows: Vec<&Case> = corpus.iter().filter(|case| case.ac == "AC-004").collect();
    assert!(!rows.is_empty(), "no corpus rows for AC-004");
    for case in rows {
        let mut engine = Engine::new(ToneStyle::Old);
        for ch in case.keys.chars() {
            engine.press(Key::Char(ch));
        }
        assert_eq!(engine.word(), case.expected, "AC-004: typing {}", case.keys);
        assert!(
            engine.end_word().is_none(),
            "AC-004: {} asked for a replacement",
            case.keys
        );
    }
}

#[test]
fn syl_001_a_rendering_that_is_no_real_syllable_comes_back_as_typed() {
    check("SYL-001");
}
