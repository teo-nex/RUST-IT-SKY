//! Optional static inputs. No worker calls, no execution of the target.
use crate::worker::sha;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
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
        [kind, root, entry] if kind == "app" => crate::application::inspect(root, entry)?,
        [kind, root, source, symbol] if kind == "js" => {
            javascript(Path::new(root), source, symbol)?
        }
        _ => bail!("reverse app JS_ROOT ENTRY | reverse js APP_DIR RELATIVE_PATH FUNCTION"),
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
