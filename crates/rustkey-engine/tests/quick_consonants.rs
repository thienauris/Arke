use rustkey_engine::{Engine, InputMethod, Key, ToneStyle};
use std::fs;

struct Case {
    ac: String,
    setting: String,
    keys: String,
    expected: String,
}

fn cases() -> Vec<Case> {
    let path = format!("{}/tests/corpus/quick_consonants_cases.tsv", env!("CARGO_MANIFEST_DIR"));
    let text = fs::read_to_string(&path).expect("quick consonants corpus is readable");
    text.lines()
        .filter(|line| !line.trim().is_empty() && !line.starts_with('#'))
        .map(|line| {
            let mut fields = line.split('\t');
            Case {
                ac: fields.next().expect("ac column").to_string(),
                setting: fields.next().expect("setting column").to_string(),
                keys: fields.next().expect("keys column").to_string(),
                expected: fields.next().expect("expected column").to_string(),
            }
        })
        .collect()
}

fn engine(setting: &str) -> Engine {
    let method = if setting == "vni-cons" { InputMethod::Vni } else { InputMethod::Telex };
    let mut engine = Engine::with_method(ToneStyle::Old, method);
    engine.set_quick_consonants(setting != "off");
    engine.set_quick_telex(setting == "both");
    engine
}

fn check(ac: &str, end_word: bool) {
    let corpus = cases();
    let rows: Vec<&Case> = corpus.iter().filter(|case| case.ac == ac).collect();
    assert!(!rows.is_empty(), "no corpus rows for {ac}");
    for case in rows {
        let mut engine = engine(&case.setting);
        let mut shown = String::new();
        for ch in case.keys.chars() {
            shown = engine.press(Key::Char(ch));
        }
        let result = if end_word { engine.end_word().unwrap_or(shown) } else { shown };
        assert_eq!(result, case.expected, "{ac} ({}): typing {}", case.setting, case.keys);
    }
}

#[test]
fn ac_001_a_start_key_types_its_consonant() {
    check("AC-001", false);
}

#[test]
fn ac_002_an_end_key_types_its_consonant() {
    check("AC-002", false);
}

#[test]
fn ac_002_backspace_and_escape() {
    let mut engine = engine("cons");
    for ch in "ag".chars() {
        engine.press(Key::Char(ch));
    }
    assert_eq!(engine.press(Key::Backspace), "a");
    assert_eq!(engine.raw(), "a");

    engine.press(Key::Backspace);
    assert_eq!(engine.press(Key::Char('f')), "ph");
    assert_eq!(engine.press(Key::Backspace), "");
    assert_eq!(engine.raw(), "");

    for ch in "fag".chars() {
        engine.press(Key::Char(ch));
    }
    assert_eq!(engine.word(), "phang");
    assert_eq!(engine.press(Key::Escape), "fag");

    // A pair's Backspace takes its tone too, and an undone pair leaves none.
    for ch in "jf".chars() {
        engine.press(Key::Char(ch));
    }
    assert_eq!(engine.word(), "gì");
    assert_eq!(engine.press(Key::Backspace), "");
    assert_eq!(engine.raw(), "");
    for ch in "jfj".chars() {
        engine.press(Key::Char(ch));
    }
    assert_eq!(engine.press(Key::Backspace), "");
    assert_eq!(engine.raw(), "");
}

#[test]
fn ac_003_word_ends() {
    check("AC-003", true);
}

#[test]
fn ac_004_off_and_vni_are_unchanged() {
    check("AC-004", false);
}
