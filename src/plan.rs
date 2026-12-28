use crate::check::{Files, MANIFEST};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Component, Path},
};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub jobs: Vec<Job>,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Job {
    pub id: String,
    pub read: Vec<String>,
    pub api: String,
    #[serde(default)]
    pub deps: Vec<String>,
    #[serde(default)]
    pub attempt: u32,
    #[serde(default = "limit")]
    pub context: usize,
}
fn limit() -> usize {
    24000
}
pub struct Loaded {
    pub jobs: BTreeMap<String, Job>,
    pub inputs: BTreeMap<String, Files>,
    pub holdout: BTreeMap<String, String>,
    pub ancestors: BTreeMap<String, BTreeSet<String>>,
    pub width: usize,
}
pub(crate) fn module(id: &str) -> bool {
    !id.is_empty() && id.len()<=48 && id.as_bytes()[0].is_ascii_lowercase()
    && id.bytes().all(|c|c.is_ascii_lowercase()||c.is_ascii_digit()||c==b'_')
    && !id.starts_with("accept_")
    && !"lib self super crate type mod ref move match use pub true false static let as async await break const continue dyn else enum extern fn for if impl in loop mut return struct trait unsafe where while abstract become box do final macro override priv try typeof unsized virtual yield".split_whitespace().any(|w|w==id)
}
fn input(root: &Path, name: &str, max: usize) -> Result<String> {
    let p = root.join(name);
    ensure!(
        !name.is_empty()
            && Path::new(name)
                .components()
                .all(|c| matches!(c, Component::Normal(_)))
            && !name.split('/').any(|n| n.starts_with('.')
                || n.ends_with(".pem")
                || n.ends_with(".key")
                || n == "id_rsa")
            && p.canonicalize()? == p
            && p.is_file()
            && p.metadata()?.len() <= max as u64,
        "invalid, linked or oversized input: {name}"
    );
    let s = fs::read_to_string(p)?;
    ensure!(
        !s.trim().is_empty() && !s.contains('\0') && s.len() <= max,
        "expected nonempty text: {name}"
    );
    Ok(s)
}
impl Loaded {
    pub fn load(root: &Path) -> Result<Self> {
        let spec: Plan = serde_json::from_str(&input(root, "swarm.json", 2_000_000)?)?;
        ensure!(
            (1..=4096).contains(&spec.jobs.len()),
            "expected 1..4096 jobs"
        );
        let mut jobs = BTreeMap::new();
        let mut inputs = BTreeMap::new();
        let mut holdout = BTreeMap::new();
        let mut total = 0;
        for job in spec.jobs {
            let id = &job.id;
            ensure!(
                module(id) && !jobs.contains_key(id),
                "duplicate or invalid module: {id}"
            );
            ensure!(
                !job.api.trim().is_empty()
                    && job.api.len() <= 700
                    && !job.api.contains("TODO")
                    && (1..=32).contains(&job.read.len())
                    && (1024..=192000).contains(&job.context),
                "invalid api, read or context for {id}"
            );
            let mut files = Files::new();
            for (i, path) in job.read.iter().enumerate() {
                ensure!(
                    !path.to_ascii_lowercase().starts_with("holdout/"),
                    "holdout cannot be sent"
                );
                let src = input(root, path, job.context).with_context(|| path.clone())?;
                files.insert(format!("source{i}.txt"), src);
            }
            let test = input(root, &format!("tests/{id}.rs"), job.context)
                .with_context(|| format!("tests/{id}.rs"))?;
            ensure!(
                test.contains("#[test]") && !test.contains("TODO"),
                "missing contract for {id}"
            );
            files.insert(format!("accept_{id}.rs"), test);
            let private = format!("holdout/{id}.rs");
            if root.join(&private).try_exists()? {
                let test = input(root, &private, 512000)?;
                ensure!(test.contains("#[test]"), "missing local test for {id}");
                total += test.len();
                holdout.insert(id.clone(), test);
            }
            let bytes = files.values().map(String::len).sum::<usize>();
            total += bytes;
            ensure!(
                bytes <= job.context && total <= 128 * 1024 * 1024,
                "input budget exceeded for {id}"
            );
            inputs.insert(id.clone(), files);
            jobs.insert(id.clone(), job);
        }
        let mut ancestors: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut width = 0;
        while ancestors.len() < jobs.len() {
            let layer: Vec<_> = jobs
                .values()
                .filter(|j| {
                    !ancestors.contains_key(&j.id)
                        && j.deps.iter().all(|d| ancestors.contains_key(d))
                })
                .collect();
            ensure!(!layer.is_empty(), "dependency cycle or missing module");
            width = width.max(layer.len());
            for job in layer {
                let mut deps = BTreeSet::new();
                for d in &job.deps {
                    deps.insert(d.clone());
                    deps.extend(ancestors[d].iter().cloned());
                }
                ensure!(
                    deps.len() <= 128,
                    "too many transitive dependencies; split {}",
                    job.id
                );
                ancestors.insert(job.id.clone(), deps);
            }
        }
        Ok(Self {
            jobs,
            inputs,
            holdout,
            ancestors,
            width,
        })
    }
    /// Sorting by transitive ancestor count guarantees a topological order.
    /// Contracting adjacent jobs in that order cannot create a cycle.
    pub fn batches(&self, pack: usize) -> Vec<Vec<String>> {
        let mut order: Vec<_> = self.jobs.keys().collect();
        order.sort_by_key(|k| self.ancestors[*k].len());
        let mut batches = Vec::new();
        let mut current: Vec<String> = Vec::new();
        let (mut chars, mut bytes) = (0, 0);
        for id in order {
            let job = &self.jobs[id];
            let cost = job.api.len() + 2 * id.len() + 32;
            let size = self.inputs[id].values().map(String::len).sum::<usize>() + 160;
            if !current.is_empty()
                && (current.len() >= pack
                    || chars + cost > 800
                    || bytes + size > job.context
                    || self.jobs[&current[0]].context != job.context)
            {
                batches.push(std::mem::take(&mut current));
                chars = 0;
                bytes = 0;
            }
            current.push(id.clone());
            chars += cost;
            bytes += size;
        }
        if !current.is_empty() {
            batches.push(current)
        }
        batches
    }
    // Called only on the local copy, after the Sky receipt and hashes are checked.
    pub fn local_tests(&self, suite: &mut Files, ids: &[String]) -> Vec<String> {
        let mut tests = ids.to_vec();
        for id in ids {
            if let Some(test) = self.holdout.get(id) {
                let marker = format!("_{id}");
                tests.push(marker.clone());
                suite
                    .get_mut("lib.rs")
                    .unwrap()
                    .push_str(&format!("#[cfg(test)] mod accept_{marker};\n"));
                suite.insert(format!("accept_{marker}.rs"), test.clone());
            }
        }
        tests
    }
    pub fn suite(&self, modules: &Files, ids: &[String]) -> Files {
        let mut lib = String::from("#![forbid(unsafe_code)]\n");
        let mut f = Files::new();
        for (name, src) in modules {
            lib.push_str(&format!("pub mod {name};\n"));
            f.insert(format!("{name}.rs"), src.clone());
        }
        for id in ids {
            if !modules.contains_key(id) {
                lib.push_str(&format!("pub mod {id};\n"));
            }
            lib.push_str(&format!("#[cfg(test)] mod accept_{id};\n"));
            let t = format!("accept_{id}.rs");
            f.insert(t.clone(), self.inputs[id][&t].clone());
        }
        f.insert("lib.rs".into(), lib);
        f.insert("Cargo.toml".into(), MANIFEST.into());
        f
    }
}
pub fn init(paths: &[String]) -> Result<()> {
    use std::io::Write;
    ensure!(!paths.is_empty(), "init source1 [source2 ...]");
    let root = std::env::current_dir()?.canonicalize()?;
    let mut jobs = vec![];
    for (i, p) in paths.iter().enumerate() {
        input(&root, p, 192000)?;
        let stem = Path::new(p)
            .file_stem()
            .unwrap()
            .to_string_lossy()
            .to_ascii_lowercase()
            .replace('-', "_");
        let id = if module(&stem) {
            stem
        } else {
            format!("part{i}")
        };
        if jobs.iter().any(|j: &Job| j.id == id) {
            bail!("duplicate stem: {id}")
        }
        jobs.push(Job {
            id,
            read: vec![p.clone()],
            api: "TODO".into(),
            deps: vec![],
            attempt: 0,
            context: limit(),
        });
    }
    fs::create_dir_all("tests")?;
    ensure!(
        fs::canonicalize("tests")? == root.join("tests"),
        "linked tests"
    );
    writeln!(
        fs::File::create_new("swarm.json")?,
        "{}",
        serde_json::to_string_pretty(&Plan { jobs })?
    )?;
    Ok(())
}
