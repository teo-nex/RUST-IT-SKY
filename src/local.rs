//! Coalesce cold local leaves without changing delivery, budget or receipt keys.
//! If any check fails, regular per-job checks and Sky fallback still run.
use crate::{
    arithmetic,
    check::{self, Files},
    plan::Loaded,
    worker::sha,
};
use anyhow::Result;
use serde_json::{Value, json};
use std::path::Path;

pub struct Group {
    pub modules: Files,
    pub formatted: Vec<String>,
}

impl Group {
    pub fn get(&self, ids: &[String], row: &mut Value) -> Option<Files> {
        let [id] = ids else { return None };
        let code = self.modules.get(id)?;
        row["mode"] = json!("local");
        row["local_group"] = json!(true);
        row["stage"] = json!("verified");
        row["local_contracts"] = json!(1);
        row["sha256"][id] = json!(sha(code));
        if self.formatted.contains(id) {
            row["formatted"] = json!([id]);
        }
        Some(Files::from([(id.clone(), code.clone())]))
    }
}

pub fn group(plan: &Loaded, state: &Path, leaves: &Files, native: bool) -> Result<Option<Group>> {
    // Never skip recovery or an existing Sky receipt. Limit the combined sandbox size.
    if !(2..=128).contains(&plan.jobs.len())
        || plan.holdout.len() != plan.jobs.len()
        || plan.holdout.values().map(String::len).sum::<usize>() > 8 * 1024 * 1024
        || std::fs::read_dir(state)?.any(|entry| {
            entry.map_or(true, |e| {
                e.path().join("sent").exists() || e.path().join("receipt.json").exists()
            })
        })
    {
        return Ok(None);
    }
    let ids = plan.jobs.keys().cloned().collect::<Vec<_>>();
    let mut modules = Files::new();
    for id in &ids {
        let job = &plan.jobs[id];
        if !job.deps.is_empty()
            || job.context < plan.inputs[id].values().map(String::len).sum::<usize>() + 256
        {
            return Ok(None);
        }
        if let Some(src) = leaves.get(id) {
            modules.insert(id.clone(), src.clone());
        } else if let Some(files) = native
            .then(|| arithmetic::candidate(plan, std::slice::from_ref(id)))
            .flatten()
        {
            modules.extend(files)
        } else {
            return Ok(None);
        }
    }
    let formatted = check::format_modules(&mut modules)?;
    let mut suite = plan.suite(&modules, &ids);
    if !check::lint(&suite)?.is_empty() {
        return Ok(None);
    }
    let tests = plan.local_tests(&mut suite, &ids);
    check::verify(&suite, &tests)?;
    Ok(Some(Group { modules, formatted }))
}

pub fn python(plan: &Loaded) -> Result<Files> {
    let mut sources = std::collections::BTreeMap::new();
    for (id, j) in &plan.jobs {
        if j.deps.is_empty()
            && j.read.len() == 1
            && j.read[0].ends_with(".py")
            && plan.holdout.contains_key(id)
            && plan.inputs[id]["source0.txt"].len() <= 4096
        {
            sources.insert(id.clone(), json!([j.api, plan.inputs[id]["source0.txt"]]));
        }
    }
    let mut leaves = Files::new();
    for chunk in sources.into_iter().collect::<Vec<_>>().chunks(128) {
        let data = Value::Object(chunk.iter().cloned().collect());
        let compiled = check::python_leaves(&data)?;
        for (id, code) in compiled {
            anyhow::ensure!(
                data.get(&id).is_some() && code.len() <= 8192,
                "invalid translation"
            );
            leaves.insert(id, code);
        }
    }
    Ok(leaves)
}
