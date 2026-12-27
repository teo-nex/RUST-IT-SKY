#[test]
fn extremes() {
    assert_eq!(crate::distance::distance(i32::MIN,i32::MAX),4294967295_i64);
    assert_eq!(crate::distance::distance(10, -5),15);
    assert_eq!(crate::distance::distance(-1, -1),0);
}
