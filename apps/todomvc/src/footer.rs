pub fn stats(v: &[(u64, String, bool)]) -> (String, bool, bool, bool) {
    let active = v.iter().filter(|todo| !todo.2).count();
    let completed = v.iter().any(|todo| todo.2);
    let plural = if active == 1 { "" } else { "s" };
    (
        format!("{active} item{plural} left"),
        completed,
        active == 0,
        !v.is_empty(),
    )
}
