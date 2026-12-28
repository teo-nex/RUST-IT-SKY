#[test]
fn unicode_scalars() {
    assert_eq!(crate::length::length(""), 0);
    assert_eq!(crate::length::length("🦀星"), 2);
    assert_eq!(crate::length::length("e\u{301}"), 2);
}
