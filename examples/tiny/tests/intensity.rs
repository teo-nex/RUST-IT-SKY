#[test]
fn composed() {
    for (a,b,y) in [(0,0,0),(9,-4,13),(0,256,255),(i32::MAX,i32::MIN,255)] {
        assert_eq!(crate::intensity::intensity(a,b), y);
    }
}
