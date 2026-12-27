pub fn save(v: &mut Vec<(u64, String, bool)>, id: u64, s: &str, new: bool) {
    let title = s.trim_matches(|c: char| c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}'));
    if new {
        if !title.is_empty() && !v.iter().any(|t| t.0 == id) {
            v.push((id, title.to_owned(), false));
        }
    } else if let Some(i) = v.iter().position(|t| t.0 == id) {
        if title.is_empty() {
            v.remove(i);
        } else {
            title.clone_into(&mut v[i].1);
        }
    }
}
