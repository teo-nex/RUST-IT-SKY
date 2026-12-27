pub fn visible(v: &[(u64, String, bool)], hash: &str) -> Vec<u64> {
    let completed = match hash.split('/').nth(1) {
        Some("active") => Some(false),
        Some("completed") => Some(true),
        _ => None,
    };

    v.iter()
        .filter(|(_, _, done)| completed.is_none_or(|value| *done == value))
        .map(|(id, _, _)| *id)
        .collect()
}
