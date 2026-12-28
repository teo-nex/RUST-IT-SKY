#[test]
fn boundaries() {
    assert_eq!(crate::shift::shift(-1000), -2999);
    assert_eq!(crate::shift::shift(0), 1);
    assert_eq!(crate::shift::shift(1000), 3001);
}
