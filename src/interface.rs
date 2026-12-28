//! Only direct, concrete public free functions cross the worker boundary.
//! Code generation is independent of function bodies. Acceptance never is.
use crate::{check::Files, plan::Loaded};
use anyhow::{Context, Result, bail, ensure};
use quote::ToTokens;
use syn::{FnArg, GenericArgument, Item, PathArguments, ReturnType, Type, Visibility};

pub(crate) fn supported(t: &Type) -> bool {
    match t {
        Type::Reference(r) => supported(&r.elem),
        Type::Slice(r) => supported(&r.elem),
        Type::Tuple(r) => r.elems.iter().all(supported),
        Type::Path(p)
            if p.qself.is_none()
                && p.path.segments.len() == 1
                && p.path.leading_colon.is_none() =>
        {
            let s = &p.path.segments[0];
            match &s.arguments {
                PathArguments::None => matches!(
                    s.ident.to_string().as_str(),
                    "i8" | "i16"
                        | "i32"
                        | "i64"
                        | "i128"
                        | "isize"
                        | "u8"
                        | "u16"
                        | "u32"
                        | "u64"
                        | "u128"
                        | "usize"
                        | "str"
                        | "String"
                        | "char"
                        | "bool"
                        | "f32"
                        | "f64"
                ),
                PathArguments::AngleBracketed(args) => {
                    matches!(
                        s.ident.to_string().as_str(),
                        "Vec" | "Option" | "Result" | "Box"
                    ) && args
                        .args
                        .iter()
                        .all(|arg| matches!(arg,GenericArgument::Type(t) if supported(t)))
                }
                _ => false,
            }
        }
        _ => false,
    }
}

fn describe(source: &str) -> Result<String> {
    let file = syn::parse_file(source)?;
    let mut signatures = vec![];
    for item in file.items {
        let Item::Fn(f) = item else { continue };
        if !matches!(f.vis, Visibility::Public(_)) {
            continue;
        }
        let mut sig = f.sig;
        ensure!(
            sig.abi.is_none()
                && sig.asyncness.is_none()
                && sig.unsafety.is_none()
                && sig.variadic.is_none()
                && sig.generics.params.is_empty()
                && sig.generics.where_clause.is_none()
                && !f
                    .attrs
                    .iter()
                    .any(|a| a.path().is_ident("cfg") || a.path().is_ident("cfg_attr")),
            "unsupported signature"
        );
        for (index, arg) in sig.inputs.iter_mut().enumerate() {
            let FnArg::Typed(a) = arg else {
                bail!("method")
            };
            ensure!(
                supported(&a.ty) && a.attrs.is_empty(),
                "unsupported argument type"
            );
            // Stable names avoid invalidating cached ports on local variable renames.
            let name = quote::format_ident!("arg{}", index);
            *a.pat = syn::parse_quote!(#name);
        }
        if let ReturnType::Type(_, ty) = &sig.output {
            ensure!(supported(ty), "unsupported return type")
        }
        signatures.push(format!("pub {}", sig.to_token_stream()));
    }
    ensure!(!signatures.is_empty(), "no public functions");
    signatures.sort();
    Ok(signatures.join("; "))
}

pub fn direct(plan: &Loaded, ids: &[String], deps: &Files) -> Result<(Files, String)> {
    let mut stubs = Files::new();
    let mut api = String::new();
    for id in external(plan, ids) {
        let sigs = describe(deps.get(id).context("missing dependency")?).with_context(|| {
            format!("{id}: --deps api supports only simple public functions, use --deps full")
        })?;
        api.push_str(&format!("crate::{id}: {sigs}\n"));
        let src = sigs
            .split("; ")
            .map(|s| format!("{s} {{ unimplemented!() }}\n"))
            .collect();
        stubs.insert(id.clone(), src);
    }
    Ok((stubs, api))
}

#[test]
fn api_identity() {
    let a = describe("pub fn f(data:&str)->Vec<(u64,String)>{ unreachable!() }").unwrap();
    let b = describe("fn helper(){} pub fn f(s:&str)->Vec<(u64,String)>{ vec![] }").unwrap();
    assert_eq!(a, b);
    assert!(!a.contains("helper") && !a.contains("unreachable"));
    assert_ne!(a, describe("pub fn f(s:&str)->i64 {0}").unwrap());
    for src in [
        "pub fn f<T>(x:T){}",
        "pub fn f(x:Label){}",
        "pub fn f()->impl Iterator { todo!() }",
        "#[cfg(test)] pub fn f(){}",
        "struct Foo;",
    ] {
        assert!(describe(src).is_err())
    }
}

/// Parse just the public contract of each cross-batch dependency. No executable
/// code from the API field is spliced into the scaffold.
pub fn declarations(plan: &Loaded, batches: &[Vec<String>]) -> Result<Files> {
    let mut out = Files::new();
    for batch in batches {
        for dep in external(plan, batch) {
            if out.contains_key(dep) {
                continue;
            }
            let api = plan.jobs[dep].api.split(';').next().unwrap().trim();
            let func = syn::parse_str::<syn::ForeignItemFn>(&format!("{api};"))
                .with_context(|| format!("{dep}: parallel needs a public function signature before ';', use --deps full"))?;
            ensure!(
                func.attrs.is_empty() && matches!(func.vis, Visibility::Public(_)),
                "{dep}: expected a plain public function"
            );
            let sig = func.sig;
            // Reuse the exact canonicalization used by --deps api.
            let normalized = describe(&quote::quote!(pub #sig { unimplemented!() }).to_string())
                .with_context(|| {
                    format!("{dep}: unsupported parallel signature, use --deps full")
                })?;
            out.insert(
                dep.clone(),
                format!("{normalized} {{ unimplemented!() }}\n"),
            );
        }
    }
    Ok(out)
}

fn external<'a>(plan: &'a Loaded, ids: &[String]) -> std::collections::BTreeSet<&'a String> {
    ids.iter()
        .flat_map(|id| &plan.jobs[id].deps)
        .filter(|id| !ids.contains(id))
        .collect()
}

pub fn declared_deps(plan: &Loaded, ids: &[String], declared: &Files) -> Files {
    external(plan, ids)
        .into_iter()
        .map(|id| (id.clone(), declared[id].clone()))
        .collect()
}

pub fn confirm(plan: &Loaded, ids: &[String], declared: &Files, actual: &Files) -> Result<()> {
    for id in external(plan, ids) {
        let expected = describe(&declared[id])?;
        let received = describe(&actual[id])?;
        ensure!(
            received.split("; ").any(|s| s == expected),
            "{id}: generated dependency differs from the declared signature"
        );
    }
    Ok(())
}
