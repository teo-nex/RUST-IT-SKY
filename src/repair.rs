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
