use rustkey_engine::{Abbreviations, Engine, Key, ToneStyle};

fn finish(keys: &str, abbreviations: &Abbreviations) -> String {
    let mut engine = Engine::new(ToneStyle::Old);
    for ch in keys.chars() {
        engine.press(Key::Char(ch));
    }
    let shown = engine.word().to_string();
    engine.end_word_with(abbreviations).unwrap_or(shown)
}

fn refused_line(text: &str) -> usize {
    match Abbreviations::parse(text) {
        Ok(_) => panic!("accepted {text:?}"),
        Err(error) => error.line,
    }
}

#[test]
fn ac_001_parse_and_validate() {
    let list = Abbreviations::parse("# mine\n\nbc\tbáo cáo\nVN\tVIỆT NAM\nk9\tchín\n")
        .expect("valid text parses");
    assert_eq!(list.len(), 3);
    assert_eq!(list.expand("bc"), Some("báo cáo"));
    assert_eq!(list.expand("VN"), Some("VIỆT NAM"));
    assert_eq!(list.expand("vn"), None, "matching is case-sensitive");
    assert_eq!(list.expand("k9"), Some("chín"));
    assert!(Abbreviations::parse("").expect("empty text").is_empty());

    assert_eq!(refused_line("bc\tbáo cáo\nb c\tbad"), 2, "space in a shortcut");
    assert_eq!(refused_line("đc\tđược"), 1, "non-ASCII shortcut");
    assert_eq!(refused_line("\tnothing"), 1, "empty shortcut");
    assert_eq!(refused_line(&format!("{}\tlong", "a".repeat(33))), 1, "shortcut over 32");
    assert!(Abbreviations::parse(&format!("{}\tok", "a".repeat(32))).is_ok());
    assert_eq!(refused_line("bc\t"), 1, "empty expansion");
    assert_eq!(refused_line("bc"), 1, "no tab");
    assert_eq!(refused_line("bc\tbáo\tcáo"), 1, "tab in the expansion");
    assert_eq!(refused_line("bc\tbáo\u{0}cáo"), 1, "NUL in the expansion");
    assert_eq!(refused_line("ok\tfine\nbc\tbáo\u{1b}[2J"), 2, "an escape sequence in the expansion");
    assert!(
        Abbreviations::parse("bc\tbáo cáo\n \t \n").expect("a blank line with a tab is skipped").len() == 1
    );
    assert_eq!(refused_line(&format!("bc\t{}", "á".repeat(501))), 1, "expansion over 500 chars");
    assert!(Abbreviations::parse(&format!("bc\t{}", "á".repeat(500))).is_ok());
    assert_eq!(refused_line("bc\tbáo cáo\n# note\nbc\tbán chạy"), 3, "repeated shortcut");
    assert_eq!(refused_line("bc\tbáo cáo\r\nxx\t\r\n"), 2, "CRLF lines are read, the empty one refused");
    assert_eq!(
        Abbreviations::parse("bc\tbáo cáo\r\n").expect("CRLF").expand("bc"),
        Some("báo cáo")
    );
    assert_eq!(
        Abbreviations::parse("\u{feff}bc\tbáo cáo\n").expect("a leading BOM is skipped").expand("bc"),
        Some("báo cáo")
    );

    let builtin = Abbreviations::builtin();
    assert_eq!(builtin.expand("vn"), Some("Việt Nam"));
    let again = Abbreviations::parse(&builtin.to_tsv()).expect("to_tsv parses back");
    assert_eq!(again, builtin);
}

#[test]
fn ac_002_user_list_replaces_builtin() {
    let mine = Abbreviations::parse("bc\tbáo cáo\nck\tchuyển khoản\n").expect("valid");
    assert_eq!(finish("bc", &mine), "báo cáo");
    assert_eq!(finish("ck", &mine), "chuyển khoản", "the user's expansion wins");
    assert_eq!(finish("vn", &mine), "vn", "a built-in left out of the list doesn't expand");
    assert_eq!(finish("vieetj", &mine), "việt", "a word that isn't a shortcut is untouched");

    let empty = Abbreviations::parse("").expect("empty");
    assert_eq!(finish("vn", &empty), "vn");

    let mut engine = Engine::new(ToneStyle::Old);
    for ch in "vn".chars() {
        engine.press(Key::Char(ch));
    }
    assert_eq!(engine.end_word().as_deref(), Some("Việt Nam"), "no list set: the built-ins apply");
}
