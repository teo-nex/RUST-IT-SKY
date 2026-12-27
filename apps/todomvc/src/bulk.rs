pub fn set(v: &mut [(u64, String, bool)], id: Option<u64>, done: bool) {
    for (item_id, _, completed) in v {
        if id.is_none_or(|id| id == *item_id) {
            *completed = done;
        }
    }
}

pub fn clear(v: &mut Vec<(u64, String, bool)>) {
    v.retain(|(_, _, completed)| !completed);
}
