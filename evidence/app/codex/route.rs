pub fn visible(v: &[(u64, String, bool)], hash: &str) -> Vec<u64> {
    v.iter()
        .filter(|t| match hash {
            "#/active" => !t.2,
            "#/completed" => t.2,
            _ => true,
        })
        .map(|t| t.0)
        .collect()
}
