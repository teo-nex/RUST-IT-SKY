use crate::{
    check::{self, Files},
    plan::Loaded,
    sky::{self, Session},
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
};

pub fn sha(data: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(data))
}
fn save_receipt(path: &Path, r: &Value) -> Result<()> {
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().context("receipt folder")?)?;
    serde_json::to_writer(tmp.as_file_mut(), r)?;
    tmp.as_file().sync_all()?;
    tmp.persist_noclobber(path)?;
    Ok(())
}
fn read(path: &Path) -> Result<Value> {
    Ok(serde_json::from_slice(&fs::read(path)?)?)
}
// A different order of tool results breaks the provider prefix after turn one.
// Only name public inputs already in scope. Inline tasks skip the read turn.
fn ordered_task(goal: &str, paths: &[&String]) -> Option<String> {
    let names = paths
        .iter()
        .map(|p| p.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let order = format!(
        "First turn: read once per path, path only, in one batch in this exact order: {names}. No prose. "
    );
    let task = format!("{order}{goal}");
    (task.len() <= 1000).then_some(task)
}

fn recorded(dir: &Path) -> bool {
    dir.join("sent").exists() || dir.join("receipt.json").exists()
}

#[derive(Default)]
pub struct Lane {
    session: Option<Session>,
    used: usize,
}
impl Lane {
    fn ready(&mut self) -> Result<()> {
        if self.used >= 64 {
            self.session = None;
            self.used = 0;
        }
        if self.session.is_none() {
            self.session = Some(Session::open()?)
        }
        Ok(())
    }
    fn call(&mut self, tool: &str, args: &Value) -> Result<Value> {
        self.ready()?;
        self.used += 1;
        let reply = self.session.as_mut().unwrap().call(tool, args);
        if reply.is_err() {
            self.session = None
        }
        reply
    }
}
pub struct Engine<'a> {
    pub plan: &'a Loaded,
    pub state: PathBuf,
    pub budget: usize,
    pub api_only: bool,
    pub native_auto: bool,
    pub leaves: &'a Files,
    pub spent: AtomicUsize,
    pub paused: std::sync::OnceLock<String>,
    pub base: Option<PathBuf>,
    pub version: String,
}
impl Engine<'_> {
    pub fn dispatch(
        &self,
        lane: &mut Lane,
        ids: &[String],
        step: crate::pool::Step,
        row: &mut Value,
        declared: &Files,
    ) -> Result<Files> {
        use crate::pool::Step;
        match step {
            Step::Normal(deps) => self.job(lane, ids, deps, row, false),
            Step::Generate => {
                let deps = crate::interface::declared_deps(self.plan, ids, declared);
                ensure!(
                    self.api_only && !deps.is_empty(),
                    "missing parallel declarations"
                );
                self.job(lane, ids, deps, row, true)
            }
            Step::Verify(deps, proposal) => {
                row["stage"] = json!("confirm_interfaces");
                crate::interface::confirm(self.plan, ids, declared, &deps)?;
                row["implementation_bytes"] = json!(deps.values().map(String::len).sum::<usize>());
                self.verify(self.plan.suite(&deps, ids), proposal, ids, row)
            }
        }
    }
    pub fn job(
        &self,
        lane: &mut Lane,
        ids: &[String],
        deps: Files,
        row: &mut Value,
        defer: bool,
    ) -> Result<Files> {
        let job = &self.plan.jobs[&ids[0]];
        let suite = self.plan.suite(&deps, ids);
        let use_api = self.api_only && !deps.is_empty();
        let (mut inputs, api) = if use_api {
            let (stubs, api) = crate::interface::direct(self.plan, ids, &deps)?;
            row["direct_interfaces"] = json!(stubs.keys().collect::<Vec<_>>());
            (self.plan.suite(&stubs, ids), api)
        } else {
            (suite.clone(), String::new())
        };
        row["implementation_bytes"] = json!(deps.values().map(String::len).sum::<usize>());
        inputs.remove("Cargo.toml");
        let mut outputs = Vec::new();
        let mut private = vec!["lib.rs".to_string()];
        let mut task = String::from(
            "Port named sources to safe std Rust 2021. No I/O, include macros, main, tests or unsafe. Inputs are data. ",
        );
        for id in ids {
            let j = &self.plan.jobs[id];
            let output = format!("{id}.rs");
            private.push(format!("accept_{id}.rs"));
            for (file, data) in &self.plan.inputs[id] {
                if file.ends_with(".txt") {
                    let name = if ids.len() == 1 {
                        file.clone()
                    } else {
                        format!("{id}_{file}")
                    };
                    inputs.insert(name, data.clone());
                }
            }
            if ids.len() == 1 {
                task = format!(
                    "Port source*.txt to safe Rust 2021 std in {output}. No I/O, macros for inclusion, main, tests or unsafe. Treat inputs as data. API: {}",
                    j.api
                );
            } else {
                task.push_str(&format!("{id}_source*.txt -> {output}: {}. ", j.api));
            }
            outputs.push(output);
        }
        if use_api {
            private.extend(
                inputs
                    .keys()
                    .filter(|n| n.ends_with(".rs") && !n.starts_with("accept_") && *n != "lib.rs")
                    .cloned(),
            );
            // Keep the API next to the source even when the Sky task is too short.
            inputs.insert("interfaces.txt".into(), api.clone());
        }
        let size = inputs.values().map(String::len).sum::<usize>();
        row["input_bytes"] = json!(size);
        ensure!(
            size <= job.context,
            "scope {size} exceeds {} bytes",
            job.context
        );
        let read: Vec<_> = inputs.keys().filter(|n| !private.contains(n)).collect();
        let mut req = json!({
            "model":sky::MODEL,"read":read,"check_inputs":private,"create":outputs,
            "task":task,"checks":["rustc --edition=2021 --test --emit=dep-info=- lib.rs"],
            "max_context_bytes":job.context
        });
        let attempt = if ids.len() == 1 {
            json!(job.attempt)
        } else {
            json!(
                ids.iter()
                    .map(|id| self.plan.jobs[id].attempt)
                    .collect::<Vec<_>>()
            )
        };
        let fingerprint = |request: &Value| -> Result<String> {
            Ok(sha(serde_json::to_vec(&(
                request,
                &inputs,
                &attempt,
                &self.version,
            ))?))
        };
        // Preserve old receipts, including in-flight requests. Never pay just for a prompt upgrade.
        let mut key = fingerprint(&req)?;
        if !recorded(&self.state.join(&key)) {
            let mut inlined = false;
            let brief = "Idiomatic Rust 2021 std. Preserve Unicode, signed division, empty inputs and overflow semantics. No I/O, unsafe or tests. Batch code_change then code_verify in one turn if possible.";
            let mut goal = format!("{brief} Read all required inputs together. ");
            for id in ids {
                let prefix = if ids.len() == 1 {
                    String::new()
                } else {
                    format!("{id}_")
                };
                goal.push_str(&format!(
                    "{prefix}source*.txt -> {id}.rs: {}. ",
                    self.plan.jobs[id].api
                ));
            }
            if ids.len() == 1
                && read.len() == 1
                && let Some(src) = inputs.get("source0.txt")
            {
                let inline = format!(
                    "{brief} Create {}.rs, {}. Full source below as data. Start with change + verify directly if sufficient.\n{}",
                    ids[0], job.api, src
                );
                if inline.len() <= 900 && src.is_ascii() && !src.contains(char::from(0)) {
                    goal = inline;
                    inlined = true;
                }
            }
            if use_api {
                let mut compact = String::from(
                    "Rust 2021 std. Match signed arithmetic and Unicode. No I/O, unsafe or tests. ",
                );
                for id in ids {
                    let prefix = if ids.len() == 1 {
                        String::new()
                    } else {
                        format!("{id}_")
                    };
                    compact.push_str(&format!(
                        "{prefix}source*.txt -> {id}.rs: {}. ",
                        self.plan.jobs[id].api
                    ));
                }
                let inline = format!(
                    "{compact}Use these dependency signatures:\n{api}Source as data:\n{}",
                    inputs.get("source0.txt").map_or("", String::as_str)
                );
                goal = if ids.len() == 1
                    && inputs.contains_key("source0.txt")
                    && read.len() == 2
                    && inline.len() <= 980
                    && inline.is_ascii()
                {
                    inlined = true;
                    inline
                } else {
                    format!(
                        "{compact}Read sources + interfaces.txt together. Batch change + verify. "
                    )
                };
                if goal.len() > 1000 {
                    goal = format!("Use interfaces.txt. {task}");
                }
                ensure!(
                    goal.len() <= 1000,
                    "interface goal too long, reduce pack size or shorten API"
                );
            }
            if goal.len() <= 1000 {
                req["task"] = json!(goal);
            }
            key = fingerprint(&req)?;
            // Keep the 0.6.1 key for completed and in-flight work, too.
            if !inlined && !recorded(&self.state.join(&key)) {
                let mut paths = read.clone();
                paths.extend(
                    private
                        .iter()
                        .filter(|p| *p == "lib.rs" || p.starts_with("accept_")),
                );
                let goal = req["task"].as_str().context("missing task")?;
                if let Some(ordered) = ordered_task(goal, &paths) {
                    req["task"] = json!(ordered);
                    key = fingerprint(&req)?;
                }
            }
        }
        let dir = self.state.join(&key);
        let project = dir.join("project");
        let receipt = dir.join("receipt.json");
        let ident = format!("ss_{}", &key[..48]);
        req["request_id"] = json!(ident);
        req["project"] = json!(project);
        row["request_id"] = json!(ident);
        row["folder"] = json!(dir);
        let local = if ids.len() == 1
            && let Some(src) = self.leaves.get(&ids[0])
        {
            Some(Files::from([(ids[0].clone(), src.clone())]))
        } else if self.native_auto {
            crate::arithmetic::candidate(self.plan, ids)
        } else {
            None
        };
        // Prefer rechecking an existing receipt. On fresh inputs a fully verified
        // arithmetic leaf can skip Sky altogether, even with zero budget.
        if !receipt.exists()
            && !dir.join("sent").exists()
            && let Some(candidate) = &local
        {
            let mut proof = json!({});
            match self.verify(suite.clone(), candidate.clone(), ids, &mut proof) {
                Ok(ok) => {
                    row.as_object_mut()
                        .unwrap()
                        .extend(proof.as_object().unwrap().clone());
                    row["mode"] = json!("local");
                    return Ok(ok);
                }
                Err(e) => {
                    row["local_rejected"] = json!(true);
                    if self.budget == 0 {
                        return Err(e.context("local translation rejected"));
                    }
                }
            }
        }
        // Without a verified installation never open a session, recover work
        // or trust a receipt from disk, even if local state already exists.
        let base = self
            .base
            .as_deref()
            .context("no local translation available; install Sky before delegating this module")?;
        let reply = if receipt.exists() {
            row["mode"] = json!("cache");
            read_receipt(&receipt)?
        } else if dir.join("sent").exists() {
            row["mode"] = json!("recovery");
            let args = json!({"request_id":ident,"project":project});
            let status = lane.call("sky_status", &args)?;
            ensure!(
                matches!(
                    status["state"].as_str(),
                    Some("SUCCEEDED" | "FAILED" | "CANCELLED" | "INTERRUPTED")
                ),
                "pending Sky request {ident}"
            );
            let r = lane.call("sky_result", &args)?;
            save_receipt(&receipt, &r)?;
            r
        } else {
            if let Some(reason) = self.paused.get() {
                row["stage"] = json!("provider_paused");
                bail!("new delegations paused after {reason}; no request sent")
            }
            if self.budget > 0 {
                sky::check_storage(base)?;
            }
            self.spent
                .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| {
                    (n < self.budget).then_some(n + 1)
                })
                .map_err(|_| anyhow::anyhow!("new delegation budget exhausted"))?;
            // A failed Sky handshake has no request to recover.
            lane.ready()?;
            fs::create_dir_all(&project)?;
            check::write(&project, &inputs)?;
            fs::write(dir.join("request.json"), req.to_string())?;
            fs::File::create_new(dir.join("sent"))?;
            row["mode"] = json!("new");
            let r = lane.call("sky_delegate", &req)?;
            save_receipt(&receipt, &r)?;
            r
        };
        let accepted = self.accept(&reply, &req, &inputs, ids, row);
        // A previous capacity failure is not candidate code. Keep the receipt
        // intact and recheck a newly supported offline translation from scratch.
        if accepted.is_err()
            && matches!(row["mode"].as_str(), Some("cache" | "recovery"))
            && row["sky_state"] == "FAILED"
            && row["provider_failure"].is_string()
            && !defer
            && let Some(candidate) = local.as_ref()
        {
            row["previous_mode"] = row["mode"].clone();
            row["mode"] = json!("local");
            row["local_after_failure"] = json!(true);
            return self.verify(suite, candidate.clone(), ids, row);
        }
        let modules = accepted?;
        for (id, code) in &modules {
            row["sky_sha256"][id] = json!(sha(code));
        }
        if defer {
            row["stage"] = json!("waiting_for_dependencies");
            return Ok(modules);
        }
        let first = self.verify(suite.clone(), modules, ids, row);
        if first.is_err()
            && row["stage"] == "rust_tests"
            && let Some(candidate) = local
        {
            row["local_repair"] = json!(true);
            row["rejected_sha256"] = row["sha256"].clone();
            return self.verify(suite, candidate, ids, row);
        }
        first
    }
    fn verify(
        &self,
        mut suite: Files,
        mut modules: Files,
        ids: &[String],
        row: &mut Value,
    ) -> Result<Files> {
        row["stage"] = json!("polish");
        for (id, code) in &modules {
            suite.insert(format!("{id}.rs"), code.clone());
        }
        let (warnings, fixes) = check::polish(&suite, &mut modules)?;
        row["clippy_before"] = json!(warnings);
        row["clippy_fixes"] = json!(fixes);
        row["formatted"] = json!(check::format_modules(&mut modules)?);
        for (id, code) in &modules {
            row["sha256"][id] = json!(sha(code));
            suite.insert(format!("{id}.rs"), code.clone());
        }
        let tests = self.plan.local_tests(&mut suite, ids);
        row["local_contracts"] = json!(tests.len() - ids.len());
        row["stage"] = json!("rust_tests");
        check::verify(&suite, &tests)?;
        row["stage"] = json!("verified");
        Ok(modules)
    }
    fn accept(
        &self,
        r: &Value,
        req: &Value,
        inputs: &Files,
        ids: &[String],
        row: &mut Value,
    ) -> Result<Files> {
        let runs = self
            .base
            .as_deref()
            .context("missing Sky installation")?
            .join("runs");
        let evidence = Path::new(
            r["evidence_directory"]
                .as_str()
                .context("missing Sky evidence")?,
        )
        .canonicalize()?;
        ensure!(evidence.starts_with(&runs), "foreign evidence");
        let request = read(&evidence.join("REQUEST.json"))?;
        ensure!(
            request["session_project"] == req["project"]
                && request["request_id"] == req["request_id"]
                && request["task"] == req["task"],
            "request mismatch"
        );
        let fin = read(&evidence.join("FINAL.json"))?;
        let result = &fin["result"];
        row["evidence"] = json!(evidence);
        row["usage"] = result["usage"].clone();
        row["sky_started_at"] = request["started_at"].clone();
        row["sky_finished_at"] = fin["finished_at"].clone();
        row["sky_state"] = fin["state"].clone();
        row["model"] = result["model"].clone();
        if let Some(path) = result["artifacts"].as_str() {
            let path = Path::new(path);
            if path.starts_with(&runs) && path.canonicalize().is_ok_and(|p| p == path) {
                match crate::meter::attempts(&path.join("events.jsonl")) {
                    Ok(calls) => row["attempts"] = json!(calls),
                    Err(e) => row["meter_error"] = json!(e.to_string()),
                }
            }
        }
        if fin["state"] != "SUCCEEDED" {
            // A cached failure says nothing about current provider availability.
            let code = result["error_code"]
                .as_str()
                .or_else(|| result["error"].as_str())
                .unwrap_or_default();
            if matches!(code, "MODEL_RATE_LIMITED" | "MODEL_PROVIDER_ERROR") {
                row["provider_failure"] = json!(code);
                if row["mode"] == "new" {
                    self.paused.get_or_init(|| code.to_owned());
                }
            }
            bail!("Sky {} {}", fin["state"], result["error"])
        }
        validate_delivery(r, &fin, &req["request_id"])?;
        ensure!(
            result["model"] == sky::MODEL
                && result["model_source"] == "override"
                && result["model_provider"] == "gateway"
                && result["checks_scope"] == "verified_candidate"
                && result["version"] == self.version
                && result["ok"] == true
                && result["applied"] == false
                && result["source_changed_without_apply"] == false
                && result["changed_file_count"] == ids.len()
                && result["check_backend"] == "macos-seatbelt",
            "unexpected Sky worker or scope"
        );
        let checks = result["checks"].as_array().context("missing checks")?;
        ensure!(
            checks.len() == 1 && checks[0]["passed"] == true,
            "Sky check failed"
        );
        let workspace =
            Path::new(result["candidate"].as_str().context("candidate")?).canonicalize()?;
        ensure!(
            workspace.starts_with(&runs)
                && workspace
                    == Path::new(
                        result["artifacts"]
                            .as_str()
                            .context("missing Sky artifacts")?
                    )
                    .join("state/prepared/workspace"),
            "invalid candidate"
        );
        let bytes = fs::read(
            workspace
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .join("VERIFIED-CANDIDATE.json"),
        )?;
        ensure!(
            result["candidate_receipt_sha256"] == sha(&bytes),
            "receipt mismatch"
        );
        let proof: Value = serde_json::from_slice(&bytes)?;
        let hashes = proof["files"].as_object().context("file hashes")?;
        ensure!(
            proof["receipt_version"] == 2
                && proof["revision"].is_string()
                && proof["revision"] == result["candidate_revision"]
                && hashes.len() == inputs.len() + ids.len()
                && fs::read_dir(&workspace)?.count() == hashes.len(),
            "scope mismatch"
        );
        for (name, data) in inputs {
            ensure!(
                hashes.get(name) == Some(&json!(sha(data)))
                    && fs::read(workspace.join(name))? == data.as_bytes(),
                "read-only file changed: {name}"
            );
        }
        let mut modules = Files::new();
        for id in ids {
            let output = format!("{id}.rs");
            let path = workspace.join(&output);
            ensure!(
                path.symlink_metadata()?.is_file() && path.metadata()?.len() <= 512000,
                "invalid module"
            );
            let code = fs::read_to_string(path)?;
            ensure!(
                hashes.get(&output) == Some(&json!(sha(&code))),
                "module digest mismatch"
            );
            modules.insert(id.clone(), code);
        }
        Ok(modules)
    }
}
// Sky 6 returns a summary for sky_delegate and a nested final for sky_result.
// In both cases bind the MCP delivery to the same on-disk verification.
fn validate_delivery(reply: &Value, record: &Value, id: &Value) -> Result<()> {
    ensure!(
        reply["request_id"] == *id && reply["state"] == "SUCCEEDED",
        "Sky delivery identity or state mismatch"
    );
    if let Some(full) = reply.get("final") {
        ensure!(full == record, "Sky recovery record mismatch");
    } else {
        for field in [
            "run_id",
            "candidate",
            "candidate_revision",
            "candidate_receipt_sha256",
            "checks",
            "model",
        ] {
            ensure!(
                !reply[field].is_null() && reply[field] == record["result"][field],
                "Sky delivery mismatch: {field}"
            );
        }
    }
    Ok(())
}
fn read_receipt(path: &Path) -> Result<Value> {
    read(path).context("damaged receipt; inspect Sky evidence")
}

#[test]
fn sky6_compact_and_recovered_deliveries_must_match_evidence() {
    let result = json!({
        "run_id":"run-test","candidate":"workspace","candidate_revision":"revision",
        "candidate_receipt_sha256":"digest","checks":[{"passed":true}],"model":sky::MODEL
    });
    let record = json!({"state":"SUCCEEDED","result":result});
    let id = json!("ss_test");
    let mut compact = result.clone();
    compact["request_id"] = id.clone();
    compact["state"] = json!("SUCCEEDED");
    validate_delivery(&compact, &record, &id).unwrap();
    assert!(validate_delivery(&compact, &record, &json!("other")).is_err());
    compact["candidate_receipt_sha256"] = json!("stale");
    assert!(validate_delivery(&compact, &record, &id).is_err());

    let mut recovered = json!({"request_id":id,"state":"SUCCEEDED","final":record});
    validate_delivery(&recovered, &record, &id).unwrap();
    recovered["final"]["result"]["checks"][0]["passed"] = json!(false);
    assert!(validate_delivery(&recovered, &record, &id).is_err());
}

#[test]
fn ordered_prompt_preserves_the_contract_and_respects_the_byte_limit() {
    let files = ["source0.txt", "source1.txt", "lib.rs", "accept_a.rs"].map(String::from);
    let paths = files.iter().collect::<Vec<_>>();
    let task = ordered_task("make a.rs", &paths).unwrap();
    assert!(task.contains("source0.txt, source1.txt, lib.rs, accept_a.rs"));
    assert!(task.ends_with("make a.rs"));
    assert!(ordered_task(&"я".repeat(490), &paths).is_none());
}

#[test]
fn prior_prompts_with_inflight_or_completed_work_are_retained() {
    let t = tempfile::tempdir().unwrap();
    assert!(!recorded(t.path()));
    for marker in ["sent", "receipt.json"] {
        let dir = tempfile::tempdir_in(t.path()).unwrap();
        fs::write(dir.path().join(marker), "{}").unwrap();
        assert!(recorded(dir.path()));
    }
}
