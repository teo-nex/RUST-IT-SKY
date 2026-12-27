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

fn native(path: &Path, selector: &str) -> Result<Value> {
    ensure!(
        path.is_file() && path.metadata()?.len() <= 256 << 20,
        "expected <=256 MiB native file"
    );
    let bytes = fs::read(path)?;
    let image = Image::parse(&bytes).map_err(|e| anyhow::anyhow!("{e}"))?;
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
