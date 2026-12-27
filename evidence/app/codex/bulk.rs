pub fn set(v: &mut [(u64, String, bool)], id: Option<u64>, done: bool) {
    for item in v {
        if id.is_none_or(|i| i == item.0) {
            item.2 = done;
        }
    }
}
pub fn clear(v: &mut Vec<(u64, String, bool)>) {
    v.retain(|t| !t.2);
}
