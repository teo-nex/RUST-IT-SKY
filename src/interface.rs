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
    let direct = ids
        .iter()
        .flat_map(|id| &plan.jobs[id].deps)
        .filter(|id| !ids.contains(id))
        .collect::<std::collections::BTreeSet<_>>();
    for id in direct {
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
