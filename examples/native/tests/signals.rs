#[test]
fn matches_reference() {
    for x in (-1024_i32..=1024).chain([i32::MIN,i32::MAX]) {
        assert_eq!(crate::signals::scale(x), if x < 0 {0} else if x > 500 {1000} else {x * 2});
        assert_eq!(crate::signals::clip(x.into()), x.clamp(0,255) as u8);
    }
}
