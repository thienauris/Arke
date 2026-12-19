#[test]
fn reports_its_version() {
    assert!(!rustkey_engine::VERSION.is_empty());
}
