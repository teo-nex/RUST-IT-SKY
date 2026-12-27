//! Optional static inputs. No worker calls, no execution of the target.
use crate::worker::sha;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use skyre_native::image::Image;
use std::{
    env, fs,
    path::{Component, Path, PathBuf},
    process::Command,
};

// Keep disassembler output intact. Explain conditional operands and bitfield
// aliases in the native translation input only, never infer runtime data.
pub(crate) fn annotate(asm: &mut String) {
    let mut hints = std::collections::BTreeSet::new();
    for line in asm.lines() {
        let mut words = line.split_whitespace().skip(1);
        match words.next() {
            Some("csel") => {
                hints.insert("CSEL dst,A,B,cond = if cond { A } else { B }. For signed gt choose A when lhs > rhs.");
            }
            Some("csneg") => {
                hints.insert("CSNEG dst,A,B,cond = if cond { A } else { -B }. Negate only on false. lt is signed less-than, pl means nonnegative result.");
            }
            Some("ubfm") => {
                hints.insert("UBFM on W registers with imms+1=immr is a 32-bit left shift by (32-immr), NOT a rotate.");
            }
            Some("movn") => {
                hints.insert("MOVN gives the bitwise complement of the shifted immediate.");
            }
            Some("subs") => {
                hints.insert("SUBS wzr,lhs,rhs compares lhs with rhs. MOVZ preserves flags.");
            }
            _ => {}
        }
    }
    for hint in hints {
        asm.push_str(hint);
        asm.push('\n');
    }
}

fn selected(image: &Image<'_>, selector: &str) -> Result<u64> {
    let addr = selector
        .strip_prefix("0x")
        .map(|s| u64::from_str_radix(s, 16))
        .transpose()?;
    let matches: Vec<_> = image
        .starts
        .iter()
        .copied()
        .filter(|a| {
            addr == Some(*a)
                || image
                    .names
                    .get(a)
                    .is_some_and(|s| *s == selector || s.strip_prefix('_') == Some(selector))
        })
        .collect();
    let [start] = matches.as_slice() else {
        bail!(
            "select exactly one known function by symbol or 0x address, found {}",
            matches.len()
        )
    };
    Ok(*start)
}

// A bounded projection over explicitly selected symbols. A missing edge is not
// evidence of independence (optimizations, callbacks and dispatch can hide it).
pub(crate) fn selection(
    path: &Path,
    selectors: &[String],
    assembly: bool,
) -> Result<(Value, std::collections::BTreeMap<String, String>)> {
    use std::collections::{BTreeMap, BTreeSet};
    ensure!(
        (1..=crate::MAX_JOBS).contains(&selectors.len())
            && path.is_file()
            && path.metadata()?.len() <= 256 << 20,
        "expected file <=256 MiB and 1..{} function names or addresses",
        crate::MAX_JOBS
    );
    let bytes = fs::read(path)?;
    let image = Image::parse(&bytes).map_err(|e| anyhow::anyhow!("{e}"))?;
    let mut names = BTreeMap::new();
    for sel in selectors {
        let at = selected(&image, sel)?;
        ensure!(names.insert(at, sel).is_none(), "duplicate selection");
        let length = image.ends[&at]
            .checked_sub(at)
            .context("invalid function extent")?;
        ensure!((1..=16384).contains(&length), "select a smaller function");
    }
    let mut functions = BTreeMap::new();
    let mut slices = BTreeMap::new();
    for (&at, &name) in &names {
        let mut deps = BTreeSet::new();
        let (mut indirect, mut other, mut instructions) = (0, 0, 0);
        let mut lines = String::new();
        image.walk(at, assembly, |row| {
            if assembly {
                use std::fmt::Write;
                let _ = writeln!(lines, "{:x} {}", row.at, row.asm);
            }
            instructions += 1;
            if let Some(edge) = row.edge {
                match edge.kind {
                    "call" => match edge.target.and_then(|to| names.get(&to)) {
                        Some(to) => {
                            deps.insert(*to);
                        }
                        None => other += 1,
                    },
                    "indirect-call" => indirect += 1,
                    _ => (),
                }
            }
        });
        ensure!(instructions > 0, "no decoded instructions");
        if assembly {
            if image.arch == "arm64" {
                annotate(&mut lines);
            }
            slices.insert(name.clone(), lines);
        }
        functions.insert(name,json!({"start":format!("{at:#x}"),"instructions":instructions,"direct_calls":deps,"unselected_calls":other,"indirect_calls":indirect}));
    }
    Ok((
        json!({"source":"SkyRe 54496abc","sha256":sha(&bytes),"architecture":image.arch,"functions":functions,
        "coverage":"partial","limits":"Selected direct call targets only. Tail calls, inlining and runtime dispatch are not reconstructed."}),
        slices,
    ))
}

fn native(path: &Path, selector: &str) -> Result<Value> {
    ensure!(
        path.is_file() && path.metadata()?.len() <= 256 << 20,
        "expected <=256 MiB native file"
    );
    let bytes = fs::read(path)?;
    let image = Image::parse(&bytes).map_err(|e| anyhow::anyhow!("{e}"))?;
    let start = &selected(&image, selector)?;
    let end = image.ends[start];
    ensure!(
        end > *start && end - start <= 16384,
        "select a smaller function"
    );
    let mut lines = String::new();
    image.walk(*start, true, |r| {
        use std::fmt::Write;
        let _ = writeln!(lines, "{:x} {}", r.at, r.asm);
    });
    ensure!(!lines.is_empty(), "no decoded instructions");
    Ok(
        json!({"source":"SkyRe 54496abc","sha256":sha(bytes.as_slice()),"architecture":image.arch,"symbol":image.names.get(start),"start":format!("{start:#x}"),"end_exclusive":format!("{end:#x}"),"assembly":lines,"limits":"Static function extent only. Calls, signedness and runtime behavior require independent tests."}),
    )
}
pub(crate) fn position(s: &str, point: &Value) -> Result<usize> {
    let line = point["line"].as_u64().context("line")? as usize;
    let col = point["column"].as_u64().context("column")? as usize;
    ensure!(line > 0, "invalid source location");
    let mut offset = 0;
    for (n, row) in s.split_inclusive('\n').enumerate() {
        if n + 1 == line {
            let mut units = 0;
            for (i, c) in row.char_indices() {
                if col == units {
                    return Ok(offset + i);
                }
                units += c.len_utf16();
            }
            if units == col {
                return Ok(offset + row.len());
            }
            break;
        }
        offset += row.len();
    }
    bail!("REA source range out of bounds")
}
fn javascript(root: &Path, source: &str, symbol: &str) -> Result<Value> {
    let root = root.canonicalize()?;
    let path = root.join(source);
    ensure!(
        Path::new(source)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
            && path.canonicalize()? == path
            && path.is_file()
            && path.metadata()?.len() <= 8 << 20,
        "expected exact source under application directory"
    );
    let text = fs::read_to_string(path)?;
    let rea = PathBuf::from(env::var_os("HOME").context("HOME")?).join(".local/bin/rea");
    let result = Command::new(rea)
        .arg("analyze-javascript-application")
        .arg(root)
        .args([
            "--source-path",
            source,
            "--format",
            "json",
            "--full-output",
            "--analysis-timeout-ms",
            "30000",
            "--max-semantic-nodes",
            "20000",
        ])
        .env_remove("OMNIROUTE_API_KEY")
        .output()?;
    let envelope: Value = serde_json::from_slice(&result.stdout).context("REA output")?;
    ensure!(
        result.status.success() && envelope["ok"] == true,
        "REA: {}",
        envelope["error"]["code"]
    );
    let data = &envelope["data"];
    let graph = &data["normalized_result"]["semantic_graph"];
    let matches: Vec<_> = graph["nodes"]
        .as_array()
        .context("semantic graph")?
        .iter()
        .filter(|n| {
            n["kind"] == "function"
                && n["identity"]["module_path"] == source
                && n["label"] == symbol
        })
        .collect();
    let [node] = matches.as_slice() else {
        bail!("expected one REA function, found {}", matches.len())
    };
    ensure!(
        node["identity"]["artifact_sha256"] == sha(&text),
        "REA input mismatch"
    );
    let range = &node["identity"]["source_range"];
    let start = position(&text, &range["start"])?;
    let end = position(&text, &range["end"])?;
    let slice = text.get(start..end).context("source span")?;
    ensure!(
        !slice.is_empty() && slice.len() <= 64000,
        "empty or oversized function"
    );
    Ok(
        json!({"source":"REA","evidence_id":data["evidence_id"],"node_id":node["node_id"],"sha256":sha(&text),"range":range,"function":slice,"coverage":graph["coverage"]["status"],"truncated":graph["coverage"]["truncated"],"limits":"Static selection. Other modules and runtime behavior are unknown."}),
    )
}
pub fn extract(args: &[String]) -> Result<()> {
    let output = match args {
        [kind, path, selectors @ ..] if kind == "calls" => {
            selection(Path::new(path), selectors, false)?.0
        }
        [kind, root, entry] if kind == "app" => crate::application::inspect(root, entry)?,
        [kind, path, symbol] if kind == "native" => native(Path::new(path), symbol)?,
        [kind, root, source, symbol] if kind == "js" => {
            javascript(Path::new(root), source, symbol)?
        }
        _ => bail!(
            "reverse native FILE SYMBOL_OR_0xADDR | reverse js APP_DIR RELATIVE_PATH FUNCTION"
        ),
    };
    println!("{output}");
    Ok(())
}
#[test]
fn utf16_positions() {
    assert_eq!(
        position("x\n😄ok", &json!({"line":2,"column":2})).unwrap(),
        6
    );
    assert!(position("😄", &json!({"line":1,"column":1})).is_err());
}
