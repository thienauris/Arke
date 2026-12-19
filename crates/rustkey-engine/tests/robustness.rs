use rustkey_engine::{Engine, Key, ToneStyle};

#[test]
fn passes_unknown_characters_through_unchanged() {
    for input in ["Xyz🙂\t", "HELLO", "123!?"] {
        let mut engine = Engine::new(ToneStyle::Old);
        let mut word = String::new();
        for ch in input.chars() {
            word = engine.press(Key::Char(ch));
        }
        assert_eq!(word, input);
    }
}

#[test]
fn a_tone_key_before_any_vowel_is_a_letter() {
    let mut engine = Engine::new(ToneStyle::Old);
    for ch in "sach".chars() {
        engine.press(Key::Char(ch));
    }
    assert_eq!(engine.word(), "sach");
    assert_eq!(engine.press(Key::Char('s')), "sách");
}
