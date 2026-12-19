use rustkey_engine::{Engine, InputMethod, Key, ToneStyle};
use std::fs;

struct Case {
    ac: String,
    setting: String,
    keys: String,
    expected: String,
}

fn cases() -> Vec<Case> {
    let path = format!("{}/tests/corpus/quick_telex_cases.tsv", env!("CARGO_MANIFEST_DIR"));
    let text = fs::read_to_string(&path).expect("quick telex corpus is readable");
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
    let method = if setting == "vni-quick" { InputMethod::Vni } else { InputMethod::Telex };
    let mut engine = Engine::with_method(ToneStyle::Old, method);
    engine.set_quick_telex(setting != "off");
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
fn ac_001_a_doubled_consonant_types_its_pair() {
    check("AC-001", false);
}

#[test]
fn ac_001_backspace_and_escape() {
    let mut engine = engine("quick");
    for ch in "ccos".chars() {
        engine.press(Key::Char(ch));
    }
    assert_eq!(engine.press(Key::Backspace), "ch");
    assert_eq!(engine.press(Key::Backspace), "c");
    assert_eq!(engine.press(Key::Backspace), "");

    for ch in "ccos".chars() {
        engine.press(Key::Char(ch));
    }
    assert_eq!(engine.press(Key::Escape), "ccos");

    // An undone pair's stranded tone goes with the Backspace that follows.
    for ch in "ggfg".chars() {
        engine.press(Key::Char(ch));
    }
    assert_eq!(engine.press(Key::Backspace), "g");
    assert_eq!(engine.press(Key::Backspace), "");
    assert_eq!(engine.raw(), "");

    // The setting outlives the word.
    for ch in "ttooi".chars() {
        engine.press(Key::Char(ch));
    }
    assert_eq!(engine.word(), "thôi");
}

#[test]
fn ac_002_english_words_come_back() {
    check("AC-002", true);
}

#[test]
fn ac_003_off_and_vni_are_unchanged() {
    check("AC-003", false);
}
