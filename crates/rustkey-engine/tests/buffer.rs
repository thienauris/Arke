use rustkey_engine::{Engine, Key, ToneStyle};

fn type_keys(engine: &mut Engine, keys: &str) {
    for ch in keys.chars() {
        engine.press(Key::Char(ch));
    }
}

#[test]
fn space_and_enter_end_the_word() {
    let mut engine = Engine::new(ToneStyle::Old);
    type_keys(&mut engine, "vieejt");
    assert_eq!(engine.word(), "việt");

    assert_eq!(engine.press(Key::Space), "");
    assert_eq!(engine.word(), "");

    engine.press(Key::Char('v'));
    assert_eq!(engine.word(), "v");

    assert_eq!(engine.press(Key::Enter), "");
    assert_eq!(engine.word(), "");

    engine.press(Key::Char('a'));
    assert_eq!(engine.word(), "a");
}

#[test]
fn escape_restores_the_raw_keys() {
    let mut engine = Engine::new(ToneStyle::Old);
    type_keys(&mut engine, "vieejt");
    assert_eq!(engine.word(), "việt");

    assert_eq!(engine.press(Key::Escape), "vieejt");
    assert_eq!(engine.word(), "");

    engine.press(Key::Char('v'));
    assert_eq!(engine.word(), "v");
}

#[test]
fn backspace_recomputes_the_word() {
    let mut engine = Engine::new(ToneStyle::Old);
    type_keys(&mut engine, "vieejt");
    assert_eq!(engine.word(), "việt");

    assert_eq!(engine.press(Key::Backspace), "việ");
    assert_eq!(engine.press(Key::Backspace), "vi");
}

#[test]
fn backspace_removes_a_whole_accented_letter() {
    let mut engine = Engine::new(ToneStyle::Old);
    type_keys(&mut engine, "vieejt");
    assert_eq!(engine.word(), "việt");

    assert_eq!(engine.press(Key::Backspace), "việ");
    assert_eq!(engine.press(Key::Backspace), "vi");
    assert_eq!(engine.press(Key::Backspace), "v");
    assert_eq!(engine.press(Key::Backspace), "");
}

#[test]
fn backspace_keeps_a_tone_on_an_earlier_vowel() {
    let mut engine = Engine::new(ToneStyle::Old);
    type_keys(&mut engine, "hoaf");
    assert_eq!(engine.word(), "hòa");

    assert_eq!(engine.press(Key::Backspace), "hò");
    assert_eq!(engine.press(Key::Backspace), "h");
    assert_eq!(engine.press(Key::Backspace), "");
}

#[test]
fn backspace_removes_composed_letters_whole() {
    let mut engine = Engine::new(ToneStyle::Old);
    type_keys(&mut engine, "aa");
    assert_eq!(engine.word(), "â");
    assert_eq!(engine.press(Key::Backspace), "");

    let mut engine = Engine::new(ToneStyle::Old);
    type_keys(&mut engine, "dd");
    assert_eq!(engine.word(), "đ");
    assert_eq!(engine.press(Key::Backspace), "");

    let mut engine = Engine::new(ToneStyle::Old);
    type_keys(&mut engine, "tooi");
    assert_eq!(engine.word(), "tôi");
    assert_eq!(engine.press(Key::Backspace), "tô");
    assert_eq!(engine.press(Key::Backspace), "t");
    assert_eq!(engine.press(Key::Backspace), "");
}

#[test]
fn backspace_after_a_consumed_key() {
    let mut engine = Engine::new(ToneStyle::Old);
    type_keys(&mut engine, "ass");
    assert_eq!(engine.word(), "as");
    assert_eq!(engine.press(Key::Backspace), "a");
    assert_eq!(engine.press(Key::Backspace), "");

    let mut engine = Engine::new(ToneStyle::Old);
    type_keys(&mut engine, "qus");
    assert_eq!(engine.word(), "qu");
    assert_eq!(engine.press(Key::Backspace), "q");
    assert_eq!(engine.press(Key::Backspace), "");
}

#[test]
fn backspace_keeps_a_pending_tone_after_a_consonant() {
    let mut engine = Engine::new(ToneStyle::Old);
    type_keys(&mut engine, "quns");
    assert_eq!(engine.word(), "qun");

    // The tone was typed but has no target yet; deleting the n must not drop it.
    assert_eq!(engine.press(Key::Backspace), "qu");
    assert_eq!(engine.press(Key::Char('a')), "quá");
    assert_eq!(engine.press(Key::Escape), "qusa");
}

#[test]
fn escape_after_backspace_returns_every_typed_key() {
    let mut engine = Engine::new(ToneStyle::Old);
    type_keys(&mut engine, "aaab");
    assert_eq!(engine.word(), "aab");
    assert_eq!(engine.press(Key::Backspace), "aa");
    assert_eq!(engine.press(Key::Escape), "aaa");

    let mut engine = Engine::new(ToneStyle::Old);
    type_keys(&mut engine, "assts");
    // The undo (`ss`) leaves the last s a letter.
    assert_eq!(engine.word(), "asts");
    assert_eq!(engine.press(Key::Backspace), "ast");
    assert_eq!(engine.press(Key::Escape), "asst");
}

#[test]
fn backspace_after_a_non_ascii_key_does_not_panic() {
    let mut engine = Engine::new(ToneStyle::Old);
    assert_eq!(engine.press(Key::Char('🙂')), "🙂");
    assert_eq!(engine.press(Key::Backspace), "");

    let mut engine = Engine::new(ToneStyle::Old);
    assert_eq!(engine.press(Key::Char('é')), "é");
    assert_eq!(engine.press(Key::Backspace), "");
}

#[test]
fn escape_returns_the_keys_left_after_backspaces() {
    let mut engine = Engine::new(ToneStyle::Old);
    type_keys(&mut engine, "vieejt");
    assert_eq!(engine.press(Key::Backspace), "việ");
    assert_eq!(engine.press(Key::Backspace), "vi");
    assert_eq!(engine.press(Key::Escape), "vi");
    assert_eq!(engine.word(), "");
}
