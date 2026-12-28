//! Conservative repairs of single, compiler-identified local bindings.
//! Keep the body byte-for-byte, require recompilation and every contract.
use crate::check::Files;
use serde_json::Value;
use syn::{Expr, Pat, Stmt};

fn annotate(line: &str) -> Option<String> {
    let Stmt::Local(local) = syn::parse_str::<Stmt>(line).ok()? else {
        return None;
    };
    let Pat::Ident(binding) = local.pat else {
        return None;
    };
    let Expr::Closure(closure) = *local.init?.expr else {
        return None;
    };
    if closure.inputs.len() != 1 {
        return None;
    }
    let Pat::Type(input) = closure.inputs.first()? else {
        return None;
    };
    let syn::Type::Reference(r) = input.ty.as_ref() else {
        return None;
    };
    if r.mutability.is_some()
        || !matches!(r.elem.as_ref(),syn::Type::Path(t) if t.path.is_ident("str"))
    {
        return None;
    }
    let Expr::MethodCall(call) = closure.body.as_ref() else {
        return None;
    };
    let Pat::Ident(arg) = input.pat.as_ref() else {
        return None;
    };
    if !matches!(call.receiver.as_ref(),Expr::Path(p) if p.path.is_ident(&arg.ident))
        || !matches!(
            call.method.to_string().as_str(),
            "trim"
                | "trim_start"
                | "trim_end"
                | "trim_matches"
                | "trim_start_matches"
                | "trim_end_matches"
        )
    {
        return None;
    }
    let head = format!("let {}", binding.ident);
    let tail = line.trim_start().strip_prefix(&head)?;
    if !tail.trim_start().starts_with('=') {
        return None;
    }
    Some(format!("{head}: fn(&str) -> &str{tail}"))
}

pub fn lifetime(diagnostics: &str, owned: &mut Files) -> Vec<String> {
    let mut fixes = vec![];
    for diag in diagnostics
        .lines()
        .filter_map(|s| serde_json::from_str::<Value>(s).ok())
    {
        if diag["level"] != "error" || diag["message"] != "lifetime may not live long enough" {
            continue;
        }
        for span in diag["spans"].as_array().into_iter().flatten() {
            if span["is_primary"] != true
                || !span["expansion"].is_null()
                || span["line_start"] != span["line_end"]
            {
                continue;
            }
            let Some(name) = span["file_name"]
                .as_str()
                .and_then(|s| s.strip_suffix(".rs"))
            else {
                continue;
            };
            let Some(src) = owned.get_mut(name) else {
                continue;
            };
            let Some(n) = span["line_start"].as_u64().and_then(|n| n.checked_sub(1)) else {
                continue;
            };
            let mut lines = src.split('\n').map(String::from).collect::<Vec<_>>();
            let Some(line) = lines.get_mut(n as usize) else {
                continue;
            };
            if let Some(replacement) = annotate(line) {
                *line = replacement;
                *src = lines.join("\n");
                fixes.push(format!("{name}.rs:{} str closure lifetime", n + 1));
            }
        }
    }
    fixes
}

#[test]
fn restrict_annotation() {
    assert!(annotate("let strip = |s: &str| s.trim();").is_some());
    for line in [
        "let n = |s: &str| s.len();",
        "let trim = |s: &str| external.trim();",
        "let trim = |s: &mut str| s.trim();",
        "let x = |s: &str| s.trim(); foo();",
    ] {
        assert!(annotate(line).is_none());
    }
}

#[test]
fn diagnose_then_recompile() {
    let mut owned = Files::from([(
        "a".into(),
        "pub fn run(s:&str)->&str{\nlet strip = |s: &str| s.trim();\nstrip(s)\n}".into(),
    )]);
    let mut files = Files::from([
        ("lib.rs".into(), "pub mod a;".into()),
        ("a.rs".into(), owned["a"].clone()),
    ]);
    let (_, fixes) = crate::check::polish(&files, &mut owned).unwrap();
    assert_eq!(fixes.len(), 1);
    files.insert("a.rs".into(), owned["a"].clone());
    assert!(crate::check::lint(&files).unwrap().is_empty());
}

// Only local Vec annotations with concrete tuple elements. Keep the explicit type,
// including borrowed string lifetimes, rather than relying on numeric inference.
fn name_items(src: &str, start: usize, end: usize) -> Option<(usize, String)> {
    let line = src.get(..start)?.rfind('\n').map_or(0, |p| p + 1);
    let name = src
        .get(line..start)?
        .trim()
        .strip_prefix("let mut ")?
        .strip_suffix(':')?;
    if name.is_empty() || !name.bytes().all(|c| c.is_ascii_lowercase()) {
        return None;
    }
    let alias = format!("{}{}Item", name[..1].to_uppercase(), &name[1..]);
    if src.contains(&alias) {
        return None;
    }
    let ty = src
        .get(start..end)?
        .strip_prefix("Vec<")?
        .strip_suffix('>')?;
    let parsed = syn::parse_str::<syn::Type>(ty).ok()?;
    if !matches!(parsed, syn::Type::Tuple(_))
        || !crate::interface::supported(&parsed)
        || ty.contains(['\n', '\'', '/'])
        || ty.replace("&str", "").contains('&')
    {
        return None;
    }
    let (param, lifetime) = if ty.contains("&str") {
        ("<'a>", "<'_>")
    } else {
        ("", "")
    };
    let body = ty.replace("&str", "&'a str");
    Some((
        line,
        format!("type {alias}{param} = {body};\nlet mut {name}: Vec<{alias}{lifetime}>"),
    ))
}

// Apply multipart suggestions as one replacement only. Ignore unfamiliar variants.
fn simplify_option(diag: &Value, src: &str) -> Option<(usize, usize, String)> {
    for child in diag["children"].as_array()? {
        let [a, b] = child["spans"].as_array()?.as_slice() else {
            continue;
        };
        if [a, b].iter().any(|x| {
            x["suggestion_applicability"] != "MachineApplicable"
                || x["file_name"] != diag["spans"][0]["file_name"]
                || !x["expansion"].is_null()
        }) {
            continue;
        }
        let start = a["byte_start"].as_u64()? as usize;
        let end = b["byte_end"].as_u64()? as usize;
        let Some(method) = a["suggested_replacement"].as_str() else {
            continue;
        };
        if b["suggested_replacement"] != ""
            || !matches!(
                (src.get(start..end)?, method),
                ("map_or(true, ", "is_none_or") | ("map_or(false, ", "is_some_and")
            )
        {
            continue;
        }
        return Some((start, end, format!("{method}(")));
    }
    None
}

pub fn finish(files: &Files, diagnostics: &[Value]) -> (Files, Vec<String>) {
    let mut edits = vec![];
    for diag in diagnostics {
        let span = &diag["spans"][0];
        let Some(id) = span["file_name"]
            .as_str()
            .and_then(|s| s.strip_suffix(".rs"))
        else {
            continue;
        };
        if id == "lib" || id.starts_with("accept_") || !span["expansion"].is_null() {
            continue;
        }
        let Some(src) = files.get(&format!("{id}.rs")) else {
            continue;
        };
        let Some(code) = diag["code"]["code"].as_str() else {
            continue;
        };
        let patch = match code {
            "clippy::type_complexity" => {
                let (Some(start), Some(end)) =
                    (span["byte_start"].as_u64(), span["byte_end"].as_u64())
                else {
                    continue;
                };
                name_items(src, start as usize, end as usize)
                    .map(|(pos, text)| (pos, end as usize, text))
            }
            "clippy::unnecessary_map_or" => simplify_option(diag, src),
            _ => None,
        };
        if let Some((a, b, text)) = patch {
            edits.push((id, a, b, text, code));
        }
    }
    let mut files_changed = Files::new();
    let mut fixes = vec![];
    let mut last = None;
    edits.sort_unstable();
    for (id, a, b, text, code) in edits.into_iter().rev() {
        if last.is_some_and(|(file, limit)| file == id && b > limit) {
            continue;
        }
        let src = files_changed
            .entry(id.to_owned())
            .or_insert_with(|| files[&format!("{id}.rs")].clone());
        src.replace_range(a..b, &text);
        fixes.push(format!("{id}.rs {code}"));
        last = Some((id, a));
    }
    (files_changed, fixes)
}

#[test]
fn lint_rewrites_are_rechecked() {
    let mut files=Files::from([("lib.rs".into(),"pub mod jobs;".into()),("jobs.rs".into(),
        "pub fn empty(s: Option<i32>)->bool {\n    let mut history: Vec<(&str, Option<(i64, i64, i64)>)> = Vec::new();\n    if s.is_some(){history.push((\"item\", None));}\n    s.map_or(true, |v| v>1)\n}".into())]);
    let (warnings, fixes) = crate::check::finalize(&mut files).unwrap();
    assert_eq!(fixes.len(), 2, "{warnings:?}");
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(files["jobs.rs"].contains("type HistoryItem<'a>"));
    assert!(files["jobs.rs"].contains(".is_none_or("));
    assert!(crate::check::finalize(&mut files).unwrap().1.is_empty());
}

// x % 0 panics, but is_multiple_of(0) returns a boolean. Keep Clippy's
// recommendation as a warning when we cannot rule out a zero divisor.
pub fn nonzero_divisor(replacement: &str) -> bool {
    fn positive(e: &Expr) -> bool {
        matches!(e,Expr::Lit(v) if matches!(&v.lit,syn::Lit::Int(n) if n.base10_parse::<u128>().is_ok_and(|v|v>0)))
    }
    let Ok(Expr::MethodCall(call)) = syn::parse_str::<Expr>(replacement) else {
        return false;
    };
    if call.method != "is_multiple_of" || call.args.len() != 1 {
        return false;
    }
    let rhs = &call.args[0];
    positive(rhs)
        || matches!(rhs,Expr::Binary(b) if matches!(b.op,syn::BinOp::BitOr(_)) && (positive(&b.left) || positive(&b.right)))
}

#[test]
fn no_zero_divisor_rewrite() {
    for arg in ["x", "0", "0usize", "x | 0", "x + 1", "x & 1"] {
        assert!(!nonzero_divisor(&format!("v.is_multiple_of({arg})")));
    }
    for arg in ["2", "1u32", "x | 1"] {
        assert!(nonzero_divisor(&format!("v.is_multiple_of({arg})")));
    }
}
