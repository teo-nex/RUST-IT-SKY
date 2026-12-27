pub fn stats(v: &[(u64, String, bool)]) -> (String, bool, bool, bool) {
    let count = v.iter().filter(|t| !t.2).count();
    let suffix = if count == 1 { "" } else { "s" };
    (
        format!("{count} item{suffix} left"),
        count < v.len(),
        count == 0,
        !v.is_empty(),
    )
}
