pub fn save(v: &mut Vec<(u64, String, bool)>, id: u64, s: &str, new: bool) {
    let title = s.trim_matches(|c: char| {
        matches!(c, '\u{0009}'..='\u{000d}' | '\u{0020}' | '\u{00a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}')
    });

    if new {
        if !title.is_empty() && !v.iter().any(|item| item.0 == id) {
            v.push((id, title.to_owned(), false));
        }
    } else if let Some(index) = v.iter().position(|item| item.0 == id) {
        if title.is_empty() {
            v.remove(index);
        } else {
            v[index].1 = title.to_owned();
        }
    }
}
