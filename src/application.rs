//! Application inventory is local. Only a separate, budgeted run sends selected code.
use crate::{
    plan::{Job, Loaded, Plan},
    reverse::position,
    worker::sha,
};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap as Map, BTreeSet as Set},
    env, fs,
    path::{Component, Path, PathBuf},
    process::Command,
};

fn string(v: &Value) -> Result<&str> {
    v.as_str().context("missing REA string")
}

fn file(base: &Path, path: &str, cap: u64) -> Result<String> {
    let source = Path::new(path);
    ensure!(
        !path.is_empty()
            && source
                .components()
                .all(|c| matches!(c, Component::Normal(_)))
            && !path.split('/').any(|c| c.starts_with('.') || c.is_empty()),
        "invalid relative path"
    );
    let p = base.join(path);
    ensure!(
        p.canonicalize()? == p && p.is_file() && p.metadata()?.len() <= cap,
        "invalid file {path}"
    );
    let s = fs::read_to_string(p)?;
    ensure!(s.len() as u64 <= cap, "oversized file");
    Ok(s)
}

// Resolve only unambiguous relative module specifiers in the observed JS inventory.
// Never infer packages, aliases, runtime loads, cycles or missing files.
fn resolve(from: &str, spec: &str, files: &Set<String>) -> Option<String> {
    if !spec.starts_with("./") && !spec.starts_with("../") {
        return None;
    }
    let mut name = Path::new(from).parent()?.to_path_buf();
    for c in Path::new(spec).components() {
        match c {
            Component::Normal(s) => name.push(s),
            Component::CurDir => (),
            Component::ParentDir if name.pop() => (),
            _ => return None,
        }
    }
    let raw = name.to_str()?;
    if files.contains(raw) {
        return Some(raw.to_owned());
    }
    let candidates = [
        ".js",
        ".mjs",
        ".cjs",
        "/index.js",
        "/index.mjs",
        "/index.cjs",
    ]
    .map(|s| format!("{raw}{s}"));
    let mut found = candidates.into_iter().filter(|s| files.contains(s));
    let first = found.next()?;
    found.next().is_none().then_some(first)
}

struct Inventory {
    report: Value,
    code: Map<String, String>,
    functions: Map<String, Vec<Value>>,
    imports: Map<String, Set<String>>,
    reachable: Set<String>,
}
fn inventory(root: &Path, entry: &str, data: &Value) -> Result<Inventory> {
    let result = &data["normalized_result"];
    let g = &result["semantic_graph"];
    let nodes = g["nodes"].as_array().context("missing semantic graph")?;
    let mut code = Map::new();
    let mut functions: Map<String, Vec<Value>> = Map::new();
    let mut total = 0;
    for n in nodes.iter().filter(|n| n["kind"] == "module") {
        let id = &n["identity"];
        let name = string(&id["module_path"])?;
        let text = file(root, name, 8 << 20)?;
        total += text.len();
        ensure!(
            total <= 64 << 20 && sha(text.as_bytes()) == id["artifact_sha256"],
            "invalid or changed source: {name}"
        );
        ensure!(
            code.insert(name.to_owned(), text).is_none(),
            "duplicate module"
        );
    }
    let files: Set<String> = code.keys().cloned().collect();
    ensure!(files.contains(entry), "entry absent in REA analysis");
    for n in nodes
        .iter()
        .filter(|n| n["kind"] == "function" && n["label"].is_string())
    {
        let id = &n["identity"];
        let path = string(&id["module_path"])?;
        if files.contains(path) {
            functions
                .entry(format!("{path}#{}", string(&n["label"])?))
                .or_default()
                .push(json!({
                  "range":id["source_range"],"sha256":id["artifact_sha256"],"id":n["node_id"]
                }));
        }
    }
    let mut imports: Map<String, Set<String>> =
        files.iter().cloned().map(|p| (p, Set::new())).collect();
    let mut unknown = Set::new();
    for e in result["graph"]["edges"]
        .as_array()
        .context("no module edges")?
        .iter()
        .filter(|e| e["relation"] == "imports")
    {
        let from = e["evidence"]["location"]["value"]["source"]
            .as_str()
            .unwrap_or("<unknown>");
        let spec = e["properties"]["specifier"].as_str().unwrap_or("<dynamic>");
        if let (Some(row), Some(to)) = (imports.get_mut(from), resolve(from, spec, &files)) {
            row.insert(to);
        } else {
            unknown.insert((from.to_owned(), spec.to_owned()));
        }
    }
    let mut todo = vec![entry.to_owned()];
    let mut reachable = Set::new();
    while let Some(p) = todo.pop() {
        if reachable.insert(p.clone()) {
            todo.extend(imports[&p].iter().cloned())
        }
    }
    let mut done = Set::new();
    let mut layers = Vec::new();
    loop {
        let ready: Set<_> = reachable
            .difference(&done)
            .filter(|p| imports[*p].is_subset(&done))
            .cloned()
            .collect();
        if ready.is_empty() {
            break;
        }
        done.extend(ready.iter().cloned());
        layers.push(ready);
    }
    let blocked: Vec<_> = reachable.difference(&done).collect();
    let hashes: Map<_, _> = code.iter().map(|(p, s)| (p, sha(s.as_bytes()))).collect();
    let report = json!({"source":"REA","entry":entry,"evidence_id":data["evidence_id"],"artifact":result["root_artifact_sha256"],
        "statistics":result["statistics"],"coverage":g["coverage"]["status"],"truncated":g["coverage"]["truncated"],
        "omitted_nodes":g["coverage"]["omitted_nodes"], "unknowns":g["unknowns"].as_array().map(Vec::len),
        "sha256":hashes,"imports":imports,"unresolved_or_external":unknown,"reachable":reachable,
        "dependency_layers":layers,"cycles_or_blocked":blocked,"named_functions":functions,
        "limits":"Static relative imports within observed files only. Extension resolution is local inference. No dynamic behavior inferred."});
    Ok(Inventory {
        report,
        code,
        functions,
        imports,
        reachable,
    })
}

fn analyze(root: &str, entry: &str) -> Result<Inventory> {
    let root = Path::new(root).canonicalize()?;
    ensure!(root.is_dir(), "expected JS source directory");
    let rea = PathBuf::from(env::var_os("HOME").context("HOME")?).join(".local/bin/rea");
    let output = Command::new(rea)
        .arg("analyze-javascript-application")
        .arg(root.as_os_str())
        .args([
            "--format",
            "json",
            "--full-output",
            "--analysis-timeout-ms",
            "30000",
            "--max-semantic-nodes",
            "40000",
        ])
        .env_remove("OMNIROUTE_API_KEY")
        .output()?;
    ensure!(
        output.status.success() && output.stdout.len() <= 128 << 20,
        "REA application analysis failed or output too large"
    );
    let envelope: Value = serde_json::from_slice(&output.stdout)?;
    ensure!(envelope["ok"] == true, "REA error");
    inventory(&root, entry, &envelope["data"])
}

pub fn inspect(root: &str, entry: &str) -> Result<Value> {
    Ok(analyze(root, entry)?.report)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Recipe {
    context: Option<usize>,
    jobs: Vec<Part>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Part {
    id: String,
    api: String,
    sources: Vec<String>,
    #[serde(default)]
    deps: Set<String>,
}

impl Inventory {
    fn select(&self, selector: &str) -> Result<&str> {
        let (path, label) = selector
            .split_once('#')
            .map_or((selector, None), |(a, b)| (a, Some(b)));
        ensure!(
            self.reachable.contains(path),
            "not statically reachable: {path}"
        );
        let text = &self.code[path];
        if label.is_none() {
            return Ok(text);
        }
        let nodes = self.functions.get(selector).context("unknown function")?;
        ensure!(nodes.len() == 1, "ambiguous function: {selector}");
        let n = &nodes[0];
        ensure!(
            n["sha256"] == self.report["sha256"][path],
            "invalid function identity"
        );
        let range = &n["range"];
        let start = position(text, &range["start"])?;
        let end = position(text, &range["end"])?;
        text.get(start..end)
            .filter(|s| !s.trim().is_empty())
            .context("bad function range")
    }
    fn materialize(&self, recipe: &Recipe, contracts: &Path, out: &Path) -> Result<()> {
        ensure!(
            self.report["truncated"] == false && self.report["statistics"]["parse_failures"] == 0,
            "incomplete parse"
        );
        ensure!(
            out.symlink_metadata()
                .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound),
            "use a new output directory"
        );
        let stage = tempfile::tempdir_in(out.parent().context("output parent")?)?;
        let root = stage.path().canonicalize()?;
        for dir in ["tests", "holdout", "inputs"] {
            fs::create_dir(root.join(dir))?;
        }
        let mut owners = Map::new();
        ensure!((1..=4096).contains(&recipe.jobs.len()), "invalid job count");
        for j in &recipe.jobs {
            ensure!(
                crate::plan::module(&j.id) && (1..=32).contains(&j.sources.len()),
                "invalid job"
            );
            for s in &j.sources {
                if !s.contains('#') {
                    ensure!(
                        owners.insert(s.clone(), j.id.clone()).is_none(),
                        "duplicate module owner"
                    );
                }
            }
        }
        let mut jobs = vec![];
        let mut total = 0;
        for j in &recipe.jobs {
            let mut read = vec![];
            let mut deps = j.deps.clone();
            for (i, s) in j.sources.iter().enumerate() {
                let text = self.select(s)?;
                let name = format!("inputs/{}_{i}.txt", j.id);
                total += text.len();
                ensure!(
                    text.len() <= 192000 && total <= 128 << 20,
                    "reduce selected source"
                );
                fs::write(root.join(&name), text)?;
                read.push(name);
                if let Some(paths) = self.imports.get(s) {
                    for d in paths {
                        if let Some(owner) = owners.get(d)
                            && owner != &j.id
                        {
                            deps.insert(owner.clone());
                        }
                    }
                }
            }
            for dir in ["tests", "holdout"] {
                let name = format!("{dir}/{}.rs", j.id);
                if dir == "tests" || contracts.join(&name).try_exists()? {
                    fs::write(root.join(&name), file(contracts, &name, 512000)?)?;
                }
            }
            jobs.push(Job {
                id: j.id.clone(),
                api: j.api.clone(),
                read,
                deps: deps.into_iter().collect(),
                context: recipe.context.unwrap_or(24000),
                attempt: 0,
            });
        }
        fs::write(
            root.join("swarm.json"),
            serde_json::to_string_pretty(&Plan { jobs })?,
        )?;
        fs::write(
            root.join("analysis.json"),
            serde_json::to_string_pretty(&self.report)?,
        )?;
        let plan = Loaded::load(&root)?;
        fs::rename(&root, out)?;
        println!(
            "{}",
            json!({"jobs":plan.jobs.len(),"width":plan.width,"model_calls":0,"path":out})
        );
        Ok(())
    }
}

pub fn prepare(args: &[String]) -> Result<()> {
    let (base, entry, recipe, output) = match args {
        [cmd, base, entry, recipe, output] if cmd == "prepare" => {
            (base, Some(entry), recipe, output)
        }
        [cmd, base, recipe, output] if cmd == "prepare-native" => (base, None, recipe, output),
        _ => anyhow::bail!(
            "prepare JS_ROOT ENTRY RECIPE.json NEW_DIR | prepare-native BINARY RECIPE.json NEW_DIR"
        ),
    };
    let spec = Path::new(recipe).canonicalize()?;
    let parent = spec.parent().context("recipe directory")?;
    let r: Recipe = serde_json::from_str(&file(
        parent,
        spec.file_name()
            .and_then(|n| n.to_str())
            .context("recipe")?,
        2_000_000,
    )?)?;
    let out = env::current_dir()?.join(output);
    ensure!(
        !out.parent()
            .context("output parent")?
            .canonicalize()?
            .starts_with(Path::new(base).canonicalize()?),
        "output must be outside source"
    );
    let inv = if let Some(entry) = entry {
        analyze(base, entry)?
    } else {
        let selectors: Vec<_> = r
            .jobs
            .iter()
            .flat_map(|j| j.sources.iter().cloned())
            .collect();
        ensure!(
            selectors.iter().all(|s| !s.contains('#')),
            "native selectors cannot contain #"
        );
        let (mut report, mut code) = crate::reverse::selection(Path::new(base), &selectors, true)?;
        let mut imports = Map::new();
        for (symbol, lines) in &mut code {
            imports.insert(
                symbol.clone(),
                serde_json::from_value(report["functions"][symbol]["direct_calls"].clone())?,
            );
            *lines = format!(
                "{} {symbol}:\n{lines}",
                report["architecture"].as_str().context("architecture")?
            );
        }
        report["truncated"] = json!(false);
        report["statistics"] = json!({"parse_failures":0,"selected_symbols":selectors.len()});
        Inventory {
            report,
            code,
            imports,
            functions: Map::new(),
            reachable: selectors.into_iter().collect(),
        }
    };
    inv.materialize(&r, parent, &out)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Adapter {
    files: Set<String>,
    modules: Set<String>,
}
/// Assemble a new directory only. Never invoke cargo, build scripts or the new application.
fn assemble_into(run: &Path, adapter: &Path, out: &Path) -> Result<()> {
    ensure!(
        out.symlink_metadata()
            .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound),
        "output already exists"
    );
    let base = adapter.parent().context("missing adapter parent")?;
    let spec: Adapter = serde_json::from_str(&file(
        base,
        adapter
            .file_name()
            .and_then(|f| f.to_str())
            .context("filename")?,
        1 << 20,
    )?)?;
    ensure!(
        spec.files.contains("Cargo.toml")
            && spec.files.contains("src/main.rs")
            && spec.files.len() <= 1024,
        "adapter must include Cargo.toml and src/main.rs"
    );
    let report: Value = serde_json::from_str(&file(run, "report.json", 32 << 20)?)?;
    let s = &report["summary"];
    ensure!(
        s["integrated"] == true
            && s["passed"] == s["total"]
            && s["total"] == spec.modules.len()
            && !spec.modules.is_empty()
            && s["model"] == crate::sky::MODEL,
        "incomplete or incompatible Sky results"
    );
    let dir = run.join("candidate");
    ensure!(
        dir.canonicalize()? == dir && dir.is_dir(),
        "invalid candidate"
    );
    let stage = tempfile::tempdir_in(out.parent().context("output parent")?)?;
    let mut total = 0usize;
    let mut write = |name: &str, text: &str| -> Result<()> {
        total += text.len();
        ensure!(total <= 128 << 20, "adapter too large");
        let p = stage.path().join(name);
        ensure!(!p.try_exists()?, "file conflict: {name}");
        fs::create_dir_all(p.parent().context("file parent")?)?;
        fs::write(p, text)?;
        Ok(())
    };
    for name in &spec.files {
        write(name, &file(base, name, 8 << 20)?)?;
    }
    for id in &spec.modules {
        ensure!(crate::plan::module(id), "invalid module name");
        let name = format!("{id}.rs");
        let body = file(&dir, &name, 2 << 20)?;
        ensure!(
            report["candidate_sha256"][&name] == sha(body.as_bytes()),
            "candidate hash mismatch: {id}"
        );
        write(&format!("src/{name}"), &body)?;
    }
    fs::rename(stage.path(), out)?;
    Ok(())
}
pub fn assemble(args: &[String]) -> Result<()> {
    let [run, adapter, output] = args else {
        anyhow::bail!("assemble RUN_DIR ADAPTER.json NEW_DIR")
    };
    assemble_into(
        &Path::new(run).canonicalize()?,
        &Path::new(adapter).canonicalize()?,
        &env::current_dir()?.join(output),
    )?;
    println!("{}", json!({"path":output,"model_calls":0,"built":false}));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn imports_require_unique_inventory_match() {
        let files = ["lib.js", "folder/a.js", "lib.mjs", "widgets/index.js"]
            .map(String::from)
            .into();
        assert_eq!(
            resolve("folder/a.js", "../widgets", &files).as_deref(),
            Some("widgets/index.js")
        );
        assert_eq!(
            resolve("folder/a.js", "../lib.js", &files).as_deref(),
            Some("lib.js")
        );
        for spec in ["../../lib.js", "../lib", "package", "/lib.js"] {
            assert_eq!(resolve("folder/a.js", spec, &files), None);
        }
    }
    #[test]
    fn changed_input_and_cycles_are_explicit() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().canonicalize()?;
        let names = ["a.js", "b.js"];
        for p in names {
            fs::write(root.join(p), "foo")?;
        }
        let data = json!({"normalized_result":{
            "semantic_graph":{"nodes":names.map(|p|json!({"kind":"module","identity":{"module_path":p,"artifact_sha256":sha(b"foo")}}))},
            "graph":{"edges":names.map(|p| json!({"relation":"imports","properties":{"specifier":if p=="a.js" {"./b"}else{"./a"}},
              "evidence":{"location":{"value":{"source":p}}}}))}
        }});
        let graph = inventory(&root, "a.js", &data)?;
        assert_eq!(graph.report["cycles_or_blocked"], json!(names));
        assert!(graph.select("b.js#missing").is_err());
        fs::write(root.join("a.js"), "different")?;
        assert!(inventory(&root, "a.js", &data).is_err());
        Ok(())
    }
    #[test]
    fn staging_is_atomic_and_checks_hashes() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let out = root.join("out");
        let adapter = root.join("adapter.json");
        fs::create_dir(root.join("candidate"))?;
        fs::create_dir(root.join("src"))?;
        fs::write(root.join("Cargo.toml"), "[package]")?;
        fs::write(root.join("src/main.rs"), "fn main(){}")?;
        fs::write(
            &adapter,
            r#"{"files":["Cargo.toml","src/main.rs"],"modules":["abc"]}"#,
        )?;
        let report = json!({"summary":{"passed":1,"total":1,"model":crate::sky::MODEL,"integrated":true},"candidate_sha256":{"abc.rs":sha(b"ok")}});
        fs::write(root.join("report.json"), report.to_string())?;
        fs::write(root.join("candidate/abc.rs"), "tampered")?;
        assert!(assemble_into(&root, &adapter, &out).is_err());
        assert!(!out.exists());
        fs::write(root.join("candidate/abc.rs"), "ok")?;
        assemble_into(&root, &adapter, &out)?;
        assert_eq!(fs::read_to_string(out.join("src/abc.rs"))?, "ok");
        assert!(assemble_into(&root, &adapter, &out).is_err());
        assert!(file(&root, "../other.rs", 200).is_err());
        Ok(())
    }
}
