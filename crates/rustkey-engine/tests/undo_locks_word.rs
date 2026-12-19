//! A tone key pressed again to get its letter back (`ss`, `rr`, `jj`, VNI `a11`)
//! makes the rest of the word plain letters, until a Backspace.

use rustkey_engine::{Engine, InputMethod, Key, ToneStyle};

fn engine(method: InputMethod) -> Engine {
    Engine::with_method(ToneStyle::Old, method)
}

fn shown(engine: &mut Engine, keys: &str) -> String {
    let mut word = String::new();
    for ch in keys.chars() {
        word = engine.press(Key::Char(ch));
    }
    word
}

fn ended(method: InputMethod, keys: &str) -> String {
    let mut engine = engine(method);
    let word = shown(&mut engine, keys);
    engine.end_word().unwrap_or(word)
}

#[test]
fn keys_after_an_undo_stay_letters() {
    for (keys, screen) in [
        ("minissf", "minisf"),
        ("minissforum", "minisforum"),
        ("barrfor", "barfor"),
        ("majjsx", "majsx"),
    ] {
        let mut engine = engine(InputMethod::Telex);
        assert_eq!(shown(&mut engine, keys), screen, "{keys} on screen");
    }
    for (keys, word) in [("minissforum", "minisforum"), ("barrfor", "barfor"), ("majjsx", "majsx")] {
        assert_eq!(ended(InputMethod::Telex, keys), word, "{keys} at the word's end");
    }
}

#[test]
fn vni_keys_after_an_undo_stay_letters() {
    let mut engine = engine(InputMethod::Vni);
    assert_eq!(shown(&mut engine, "a115"), "a15");
    assert_eq!(ended(InputMethod::Vni, "a115"), "a15");
}

#[test]
fn backspace_lifts_the_lock() {
    let mut engine = engine(InputMethod::Telex);
    assert_eq!(shown(&mut engine, "minissf"), "minisf");
    engine.press(Key::Backspace);
    assert_eq!(shown(&mut engine, "f"), "minìs", "a tone key after Backspace sets the tone again");
}

#[test]
fn other_undos_keep_transforming() {
    // `ooo` gives back oo, which Vietnamese loanwords use before a tone.
    for (keys, word) in [("booongs", "boóng"), ("sooocs", "soóc")] {
        assert_eq!(ended(InputMethod::Telex, keys), word, "{keys}");
    }
}

#[test]
fn english_double_letters_still_end_as_typed() {
    for word in ["different", "successful", "address", "mass", "results", "officer", "carry"] {
        assert_eq!(ended(InputMethod::Telex, word), word);
    }
}
