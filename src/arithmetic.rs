//! Small, fail-closed translator for pure straight-line i32 leaf arithmetic.
//! It never sees the expected values. Unsupported inputs use the normal queue.
use crate::{check::Files, plan::Loaded};
use std::collections::BTreeMap;

fn immediate(s: &str) -> Option<u32> {
    let s = s.strip_prefix('#')?;
    if let Some(hex) = s.strip_prefix("0x") {
        u32::from_str_radix(hex, 16).ok()
    } else {
        s.parse().ok()
    }
}
fn reg(s: &str) -> Option<u8> {
    s.strip_prefix('w')?.parse::<u8>().ok().filter(|n| *n < 31)
}
// Negative literal receivers need parentheses, method arguments do not.
fn argument(v: String) -> String {
    if v.starts_with("(-") && v.ends_with("_i32)") {
        v[1..v.len() - 1].to_owned()
    } else {
        v
    }
}
fn translate(text: &str, x: &str) -> Option<String> {
    let (header, body) = text.split_once('\n')?;
    if !header.starts_with("arm64 ") || !header.ends_with(':') {
        return None;
    }
    let mut regs = BTreeMap::from([(0, x.to_owned())]);
    let mut flags = None;
    let mut next = None;
    let mut remaining = body;
    for _ in 0..32 {
        let (line, tail) = remaining.split_once('\n')?;
        remaining = tail;
        let (addr, args) = line.split_once(' ')?;
        let at = u64::from_str_radix(addr, 16).ok()?;
        if at % 4 != 0 || next.is_some_and(|n| n != at) {
            return None;
        }
        next = Some(at.checked_add(4)?);
        let tokens: Vec<_> = args
            .split(|c: char| c.is_whitespace() || c == ',')
            .filter(|s| !s.is_empty())
            .collect();
        let value = |s: &str| regs.get(&reg(s)?).cloned();
        let operand = |s: &str| {
            value(s).or_else(|| Some(format!("{}_i32", i32::try_from(immediate(s)?).ok()?)))
        };
        let dest = tokens.get(1)?;
        let expr = match tokens.as_slice() {
            ["ret", "x30"] => {
                let mut raw = body[..body.len() - remaining.len()].to_string();
                if !remaining.is_empty() {
                    crate::reverse::annotate(&mut raw);
                    if raw != body {
                        return None;
                    }
                }
                return regs.remove(&0);
            }
            ["subs", "wzr", a, b] => {
                flags = Some((value(a)?, operand(b)?));
                continue;
            }
            [op @ ("movz" | "movn"), _, n, "lsl", shift] => {
                let bits = u32::from(u16::try_from(immediate(n)?).ok()?);
                let shift = immediate(shift)?;
                if !matches!(shift, 0 | 16) {
                    return None;
                }
                let num = (bits << shift) as i32;
                let v = if *op == "movn" { !num } else { num };
                if v < 0 {
                    format!("({v}_i32)")
                } else {
                    format!("{v}_i32")
                }
            }
            [op @ ("add" | "sub"), _, a, b, rest @ ..] => {
                let method = if *op == "add" {
                    "wrapping_add"
                } else {
                    "wrapping_sub"
                };
                let rhs = match rest {
                    [] => argument(operand(b)?),
                    ["lsl", k] if immediate(k)? < 32 && reg(b).is_some() => {
                        format!("{}.wrapping_shl({})", value(b)?, immediate(k)?)
                    }
                    _ => return None,
                };
                format!("{}.{method}({rhs})", value(a)?)
            }
            ["madd", _, a, b, c] => format!(
                "{}.wrapping_mul({}).wrapping_add({})",
                value(a)?,
                argument(value(b)?),
                argument(value(c)?)
            ),
            ["ubfm", _, a, r, s] => {
                let r = immediate(r)?;
                if !(1..32).contains(&r) || immediate(s)? != r - 1 {
                    return None;
                }
                format!("{}.wrapping_shl({})", value(a)?, 32 - r)
            }
            [op @ ("csneg" | "csel"), _, a, b, cond] => {
                let (l, r) = flags.as_ref()?;
                let condition = match *cond {
                    "lt" => format!("{l} < {r}"),
                    "gt" => format!("{l} > {r}"),
                    "pl" => format!("{l}.wrapping_sub({r}) >= 0"),
                    _ => return None,
                };
                let yes = value(a)?;
                let no = value(b)?;
                if *op == "csel" && &yes == l && &no == r && matches!(*cond, "gt" | "lt") {
                    let method = if *cond == "gt" { "max" } else { "min" };
                    format!("{yes}.{method}({no})")
                } else {
                    let neg = if *op == "csneg" {
                        ".wrapping_neg()"
                    } else {
                        ""
                    };
                    format!("(if {condition} {{ {yes} }} else {{ {no}{neg} }})")
                }
            }
            _ => return None,
        };
        if expr.len() > 2048 {
            return None;
        }
        regs.insert(reg(dest)?, expr);
    }
    None
}

pub fn candidate(plan: &Loaded, ids: &[String]) -> Option<Files> {
    let [id] = ids else { return None };
    let j = &plan.jobs[id];
    if j.read.len() != 1 || !j.deps.is_empty() || !plan.holdout.contains_key(id) {
        return None;
    }
    let (sig, output) = j.api.split_once("->")?;
    let (name, arg) = sig.trim().strip_prefix("pub fn ")?.split_once('(')?;
    let (arg, t) = arg.strip_suffix(')')?.split_once(':')?;
    let arg = arg.trim();
    if t.trim() != "i32"
        || !crate::plan::module(name)
        || !crate::plan::module(arg)
        || output.trim().split(['.', ' ', ';', '\n']).next()? != "i32"
    {
        return None;
    }
    let rust = translate(plan.inputs[id].get("source0.txt")?, arg)?;
    Some(Files::from([(
        id.clone(),
        format!("pub fn {name}({arg}: i32) -> i32 {{ {rust} }}\n"),
    )]))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_incomplete_and_unknown_inputs() {
        for ops in [
            "100 ret x29",
            "100 movz w0, #3, lsl #0",
            "100 b 0x200\n104 ret x30",
            "100 ret x30\n104 ret x30",
            "100 sub w0, w9, w0\n104 ret x30",
            "100 ubfm w0, w0, #4, #6\n104 ret x30",
            "100 add w0, w0, #3\n10c ret x30",
        ] {
            assert!(translate(&format!("arm64 f:\n{ops}\n"), "x").is_none());
        }
    }
    #[test]
    fn shift_and_compare_are_exact() {
        assert_eq!(
            translate("arm64 mul:\n100 ubfm w0, w0, #29, #28\n104 ret x30\n", "x").unwrap(),
            "x.wrapping_shl(3)"
        );
        let mut op = String::from(
            "arm64 f:\n100 movz w8, #0x12, lsl #0\n104 subs wzr, w0, #18\n108 csel w0, w0, w8, gt\n10c ret x30\n",
        );
        crate::reverse::annotate(&mut op);
        assert_eq!(translate(&op, "n").unwrap(), "n.max(18_i32)");
    }
}
