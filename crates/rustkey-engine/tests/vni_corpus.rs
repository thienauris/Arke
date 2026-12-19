use rustkey_engine::{Engine, InputMethod, Key, ToneStyle};
use std::fs;
use std::time::Instant;

struct Case {
    ac: String,
    style: String,
    keys: String,
    expected: String,
}

fn cases() -> Vec<Case> {
    let path = format!("{}/tests/corpus/vni_cases.tsv", env!("CARGO_MANIFEST_DIR"));
    let text = fs::read_to_string(&path).expect("vni corpus is readable");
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

fn engine(style: &str) -> Engine {
    let style = if style == "new" { ToneStyle::New } else { ToneStyle::Old };
    Engine::with_method(style, InputMethod::Vni)
}

// While typing, or what the word becomes once it ends.
fn check(ac: &str, at_end: bool) {
    let corpus = cases();
    let rows: Vec<&Case> = corpus.iter().filter(|case| case.ac == ac).collect();
    assert!(!rows.is_empty(), "no corpus rows for {ac}");
    for case in rows {
        let mut engine = engine(&case.style);
        for ch in case.keys.chars() {
            engine.press(Key::Char(ch));
        }
        let shown = if at_end {
            let rendered = engine.word().to_string();
            engine.end_word().unwrap_or(rendered)
        } else {
            engine.word().to_string()
        };
        assert_eq!(shown, case.expected, "{ac}: typing {}", case.keys);
    }
}

#[test]
fn ac_001_vni_marks() {
    check("AC-001", false);
}

#[test]
fn ac_002_late_marks() {
    check("AC-002", false);
}

#[test]
fn ac_003_repeat_undoes() {
    check("AC-003", false);
}

#[test]
fn ac_004_zero_clears_the_tone() {
    check("AC-004", false);
}

#[test]
fn ac_005_plain_digits() {
    check("AC-005", false);
}

#[test]
fn ac_006_telex_keys_are_letters() {
    check("AC-006", false);
}

#[test]
fn ac_007_word_end() {
    check("AC-007", true);
}

// The digits that cleared or undid a tone leave with the letter Backspace
// deletes, so the word end doesn't bring them back.
#[test]
fn ac_007_backspace_takes_its_digits() {
    for (keys, expected) in [("ba10", "b"), ("test11", "test"), ("win10", "wi"), ("a66", "a"), ("d99", "d"), ("uo7n7", "uon"), ("thuo7ng7", "thuong"), ("a866", "a"), ("a6106", "a")] {
        let mut engine = Engine::with_method(ToneStyle::Old, InputMethod::Vni);
        for ch in keys.chars() {
            engine.press(Key::Char(ch));
        }
        let shown = engine.press(Key::Backspace);
        let ended = engine.end_word().unwrap_or(shown);
        assert_eq!(ended, expected, "AC-007: typing {keys}, Backspace, Space");

        let mut engine = Engine::with_method(ToneStyle::Old, InputMethod::Vni);
        for ch in keys.chars() {
            engine.press(Key::Char(ch));
        }
        engine.press(Key::Backspace);
        let restored = engine.press(Key::Escape);
        assert_eq!(restored, expected, "AC-007: typing {keys}, Backspace, Escape");
    }
}

#[test]
fn ac_010_vni_keys_within_budget() {
    let mut engine = Engine::with_method(ToneStyle::Old, InputMethod::Vni);
    let keys: Vec<char> = "duong792".chars().collect();
    let count = 100_000;
    let start = Instant::now();
    for i in 0..count {
        if i % keys.len() == 0 {
            engine.end_word();
        }
        engine.press(Key::Char(keys[i % keys.len()]));
    }
    let per_key_ms = start.elapsed().as_secs_f64() * 1000.0 / count as f64;
    assert!(per_key_ms < 1.0, "{per_key_ms:.4} ms per key");
    // The measured keys did the work, not a pass-through.
    engine.end_word();
    for &key in &keys {
        engine.press(Key::Char(key));
    }
    assert_eq!(engine.word(), "đường");
}

// VNI keys hold digits, so they are never an English word: a rendering
// Vietnamese doesn't use keeps it.
#[test]
fn syl_001_vni_keeps_its_rendering() {
    check("SYL-001", true);
}
