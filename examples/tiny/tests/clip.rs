#[test]
fn bounds() {
    for x in [-1,0,1,128,255,256,999] {
        assert_eq!(crate::clip::clip(x), x.clamp(0,255) as u8);
    }
}
