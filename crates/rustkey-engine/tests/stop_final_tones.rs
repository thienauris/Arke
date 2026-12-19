//! Huyền, hỏi and ngã keys on a syllable ending in c, ch, p or t are typed as
//! plain characters, so the word never shows a tone Vietnamese can't spell.

use rustkey_engine::{Engine, InputMethod, Key, ToneStyle};
use std::fs;

struct Case {
    method: InputMethod,
    keys: String,
    screen: String,
    ended: String,
}

fn cases() -> Vec<Case> {
    let path = format!(
        "{}/tests/corpus/stop_final_tones.tsv",
        env!("CARGO_MANIFEST_DIR")
    );
    let text = fs::read_to_string(&path).expect("stop-final corpus is readable");
    text.lines()
        .filter(|line| !line.trim().is_empty() && !line.starts_with('#'))
        .map(|line| {
            let fields: Vec<&str> = line.split('\t').collect();
            Case {
                method: if fields[0] == "vni" {
                    InputMethod::Vni
                } else {
                    InputMethod::Telex
                },
                keys: fields[1].to_string(),
                screen: fields[2].to_string(),
                ended: fields[3].to_string(),
            }
        })
        .collect()
}

fn type_keys(case: &Case) -> (String, String) {
    let mut engine = Engine::with_method(ToneStyle::Old, case.method);
    let mut shown = String::new();
    for ch in case.keys.chars() {
        shown = engine.press(Key::Char(ch));
    }
    let ended = engine.end_word().unwrap_or_else(|| shown.clone());
    (shown, ended)
}

#[test]
fn ac_001_vni_refuses_the_tone_while_typing() {
    for case in cases()
        .iter()
        .filter(|case| case.method == InputMethod::Vni)
    {
        assert_eq!(
            type_keys(case).0,
            case.screen,
            "AC-001: typing {} in VNI",
            case.keys
        );
    }
}

#[test]
fn ac_002_telex_refuses_the_tone_while_typing() {
    for case in cases()
        .iter()
        .filter(|case| case.method == InputMethod::Telex)
    {
        assert_eq!(
            type_keys(case).0,
            case.screen,
            "AC-002: typing {} in Telex",
            case.keys
        );
    }
}

#[test]
fn word_end_is_unchanged() {
    for case in cases() {
        assert_eq!(
            type_keys(&case).1,
            case.ended,
            "{} at the word's end",
            case.keys
        );
    }
}
