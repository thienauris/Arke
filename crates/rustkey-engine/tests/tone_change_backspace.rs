use rustkey_engine::{Engine, Key, ToneStyle};

fn type_keys(engine: &mut Engine, keys: &str) {
    for ch in keys.chars() {
        engine.press(Key::Char(ch));
    }
}

#[test]
fn a_changed_tone_deleted_with_its_vowel_leaves_no_stray_key_at_space() {
    let mut engine = Engine::new(ToneStyle::Old);
    type_keys(&mut engine, "tasf");
    assert_eq!(engine.word(), "tà");
    assert_eq!(engine.press(Key::Backspace), "t");
    assert_eq!(engine.end_word(), None);

    let mut engine = Engine::new(ToneStyle::New);
    type_keys(&mut engine, "hoasjf");
    assert_eq!(engine.word(), "hoà");
    assert_eq!(engine.press(Key::Backspace), "ho");
    assert_eq!(engine.end_word(), None);
}

#[test]
fn escape_after_deleting_a_changed_tone_returns_only_the_keys_left() {
    let mut engine = Engine::new(ToneStyle::Old);
    type_keys(&mut engine, "tasf");
    assert_eq!(engine.press(Key::Backspace), "t");
    assert_eq!(engine.press(Key::Escape), "t");
}
