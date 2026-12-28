mod application;
mod arithmetic;
mod check;
mod gate;
mod interface;
mod local;
mod mcp;
mod meter;
mod plan;
mod pool;
mod repair;
mod reverse;
mod sky;
mod worker;
use anyhow::{Context, Result, bail, ensure};
use serde_json::json;
use std::{
    env, fs,
    path::PathBuf,
    sync::{atomic::Ordering, mpsc},
    time::{Instant, SystemTime, UNIX_EPOCH},
};
use worker::{Engine, sha};

const MAX_JOBS: usize = 128;
const DEFAULT_JOBS: usize = 64;
const PARALLEL_JOBS: usize = 3;

fn number(args: &[String], opt: &str, default: usize) -> Result<usize> {
    Ok(match args.iter().position(|a| a == opt) {
        Some(i) => args.get(i + 1).context("missing number")?.parse()?,
        None => default,
    })
}
fn probe(count: usize) -> Result<()> {
    let t = Instant::now();
    std::thread::scope(|s| -> Result<()> {
        // Per-session channels also release waiting threads if spawning fails.
        let (ready, opened) = mpsc::channel();
        let mut jobs = vec![];
        for _ in 0..count {
            let ready = ready.clone();
            let (go, wait) = mpsc::channel();
            let handle = std::thread::Builder::new().spawn_scoped(s, move || -> Result<()> {
                let session = sky::Session::open();
                ready.send(()).ok();
                wait.recv()?;
                session?.ping()
            })?;
            jobs.push((go, handle));
        }
        drop(ready);
        for _ in 0..count {
            opened.recv()?;
        }
        for (go, _) in &jobs {
            go.send(())?;
        }
        for (_, handle) in jobs {
            handle
                .join()
                .map_err(|_| anyhow::anyhow!("session panic"))??;
        }
        Ok(())
    })?;
    println!(
        "{}",
        json!({"simultaneous_mcp":count,"model_calls":0,"elapsed_ms":t.elapsed().as_millis()})
    );
    Ok(())
}
const HELP: &str = "sky-swarm mcp | prepare-native BINARY RECIPE.json NEW_DIR\nsky-swarm reverse native FILE SYMBOL | reverse calls FILE SYMBOL... | reverse js APP_DIR PATH FUNCTION | reverse app JS_ROOT ENTRY\nsky-swarm prepare JS_ROOT ENTRY RECIPE.json NEW_DIR\nsky-swarm assemble RUN_DIR ADAPTER.json NEW_DIR\nsky-swarm status | init SOURCE... | plan [--pack 1..8] | probe [--jobs 64] | run --budget NEW_DELEGATIONS [--deps full|api|parallel] [--native auto|sky] [--python sky|auto] [--jobs 64] [--pack 1..8]\n1..128 slots (default 3 with --deps parallel, otherwise 64). Run from the directory containing swarm.json. Only use approved inputs. Budget 0 rechecks cached work.";
fn state_dir() -> Result<PathBuf> {
    let root = env::current_dir()?.canonicalize()?;
    Ok(PathBuf::from(env::var_os("HOME").context("HOME")?)
        .join(".local/state/sky-swarm")
        .join(sha(root.as_os_str().as_encoded_bytes())))
}
fn main() -> Result<()> {
    // SAFETY: apply a private mask before any workers or child processes exist.
    unsafe {
        libc::umask(0o077);
    }

    let args: Vec<_> = env::args().skip(1).collect();
    let cmd = args.first().map(String::as_str).unwrap_or("--help");
    match cmd {
        "--help" | "-h" => {
            println!("{HELP}");
            return Ok(());
        }
        "mcp" if args.len() == 1 => return mcp::serve(),
        "reverse" => return reverse::extract(&args[1..]),
        "assemble" => return application::assemble(&args[1..]),
        "prepare" | "prepare-native" => return application::prepare(&args),
        "init" => return plan::init(&args[1..]),
        "status" if args.len() == 1 => {
            let dir = state_dir()?;
            let active = if dir.join("lock").exists() {
                let lock = fs::File::open(dir.join("lock"))?;
                match lock.try_lock() {
                    Ok(()) => false,
                    Err(fs::TryLockError::WouldBlock) => true,
                    Err(fs::TryLockError::Error(e)) => return Err(e.into()),
                }
            } else {
                false
            };
            let latest = fs::read_dir(&dir)?
                .filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| p.join("report.json").is_file())
                .max();
            let mut report: serde_json::Value = match latest {
                Some(p) => serde_json::from_slice(&fs::read(p.join("report.json"))?)?,
                None if active => json!({"summary":null}),
                None => bail!("no completed runs"),
            };
            report["active"] = json!(active);
            if active {
                report["progress"] = fs::read(dir.join("progress.json"))
                    .ok()
                    .and_then(|b| serde_json::from_slice(&b).ok())
                    .unwrap_or_default();
            }
            println!("{report}");
            return Ok(());
        }
        "plan" | "run" | "probe" => {}
        _ => bail!(HELP),
    }
    for pair in args[1..].chunks(2) {
        ensure!(
            pair.len() == 2
                && ((pair[0] == "--jobs" && cmd != "plan")
                    || (pair[0] == "--pack" && cmd != "probe")
                    || (matches!(
                        pair[0].as_str(),
                        "--budget" | "--deps" | "--native" | "--python"
                    ) && cmd == "run"))
                && args.iter().filter(|v| *v == &pair[0]).count() == 1,
            "{HELP}"
        );
    }
    let dep_policy = args
        .windows(2)
        .find(|p| p[0] == "--deps")
        .map_or("full", |p| p[1].as_str());
    let parallel = dep_policy == "parallel";
    let count = number(
        &args,
        "--jobs",
        if parallel {
            PARALLEL_JOBS
        } else {
            DEFAULT_JOBS
        },
    )?;
    ensure!((1..=MAX_JOBS).contains(&count), "jobs 1..{MAX_JOBS}");
    if cmd == "probe" {
        return probe(count);
    }
    let root = env::current_dir()?.canonicalize()?;
    let plan = plan::Loaded::load(&root)?;
    let pack = number(&args, "--pack", 1)?;
    ensure!((1..=8).contains(&pack), "--pack 1..8");
    let batches = plan.batches(pack);
    if cmd == "plan" {
        println!(
            "{}",
            json!({"model":sky::MODEL,"modules":plan.jobs.len(),"holdout_modules":plan.holdout.len(),"widest_layer":plan.width,"max_new_delegations":batches.len(),"parallel_ready":interface::declarations(&plan, &batches).is_ok(),"parallel_default_jobs":PARALLEL_JOBS,"selected_bytes":plan.inputs.values().flat_map(|f|f.values()).map(String::len).sum::<usize>()})
        );
        return Ok(());
    }
    let budget = number(&args, "--budget", usize::MAX)?;
    ensure!(budget <= 4096, "explicit --budget 0..4096 required");
    ensure!(
        matches!(dep_policy, "full" | "api" | "parallel"),
        "--deps full|api|parallel"
    );
    let native = args
        .windows(2)
        .find(|p| p[0] == "--native")
        .map_or("auto", |p| p[1].as_str());
    ensure!(matches!(native, "auto" | "sky"), "--native auto|sky");
    let python = args
        .windows(2)
        .find(|p| p[0] == "--python")
        .map_or("sky", |p| p[1].as_str());
    ensure!(matches!(python, "auto" | "sky"), "--python auto|sky");
    ensure!(
        python == "sky" || pack == 1,
        "--python auto requires --pack 1"
    );
    let declarations = if parallel {
        interface::declarations(&plan, &batches)?
    } else {
        check::Files::new()
    };
    // A first local port needs Rust, not an account or an existing Sky installation.
    // A present but invalid installation still fails validation.
    let home = PathBuf::from(env::var_os("HOME").context("HOME")?);
    let (base, version) = if budget == 0
        && !home.join(".codex/sky/selected.json").try_exists()?
        && !home.join(".codex/sky/current").try_exists()?
    {
        (None, "local-only".to_string())
    } else {
        let (base, version) = sky::installation()?;
        (Some(base), version)
    };
    check::preflight()?;
    let state = state_dir()?;
    fs::create_dir_all(&state)?;
    let guard = fs::File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(state.join("lock"))?;
    guard.try_lock().context("project already active")?;
    let t = Instant::now();
    let leaves = if python == "auto" {
        local::python(&plan).context("Python static translator unavailable; use --python sky")?
    } else {
        check::Files::new()
    };
    let run = state.join(format!(
        "run-{}",
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
    ));
    fs::create_dir(&run)?;
    let progress = state.join("progress.json");
    let completed = std::sync::Mutex::new((0usize, 0usize));
    let publish = |passed: usize, failed: usize| -> Result<()> {
        let update = json!({"run":run,"total":plan.jobs.len(),"passed":passed,"failed":failed});
        let mut file = tempfile::NamedTempFile::new_in(progress.parent().unwrap())?;
        serde_json::to_writer(&mut file, &update)?;
        file.persist(&progress)?;
        Ok(())
    };
    publish(0, 0)?;
    println!("run {}", run.display());
    std::io::Write::flush(&mut std::io::stdout())?;
    let group = if pack == 1 {
        local::group(&plan, &state, &leaves, native == "auto").unwrap_or_default()
    } else {
        None
    };
    let engine = Engine {
        plan: &plan,
        state,
        base,
        version,
        budget,
        native_auto: native == "auto",
        leaves: &leaves,
        api_only: dep_policy != "full",
        spent: 0.into(),
        paused: Default::default(),
    };
    let result = pool::execute(&plan, count, batches, parallel, |lane, id, step, row| {
        let generating = matches!(step, pool::Step::Generate);
        let result = if let Some(local) = group.as_ref().and_then(|g| g.get(id, row)) {
            Ok(local)
        } else {
            engine.dispatch(lane, id, step, row, &declarations)
        };
        if generating && result.is_ok() {
            return result;
        }
        if let Ok(mut tally) = completed.lock() {
            if result.is_ok() {
                tally.0 += id.len()
            } else {
                tally.1 += id.len()
            }
            // A transient progress I/O error must not invalidate a Sky receipt.
            let _ = publish(tally.0, tally.1);
        }
        result
    });
    let complete = result.modules.len() == plan.jobs.len();
    let mut lint = None;
    let mut formatted_harness = None;
    let mut final_fixes = vec![];
    let mut candidate_hashes = json!({});
    let integrated = (|| -> Result<()> {
        ensure!(complete, "incomplete modules");
        let ids = plan.jobs.keys().cloned().collect::<Vec<_>>();
        let mut suite = plan.suite(&result.modules, &ids);
        formatted_harness = Some(check::format_harness(&mut suite)?);
        let (remaining, edits) = check::finalize(&mut suite)?;
        lint = Some(remaining);
        final_fixes = edits;
        if plan.holdout.is_empty() {
            check::verify(&suite, &ids)?;
        } else {
            // Run all contracts together without exporting local-only tests.
            let mut local = suite.clone();
            let tests = plan.local_tests(&mut local, &ids);
            check::verify(&local, &tests)?;
        }
        check::library(&suite)?;
        for (name, text) in &suite {
            candidate_hashes[name] = json!(sha(text));
        }
        let stage = run.join("stage");
        fs::create_dir(&stage)?;
        check::write(&stage, &suite)?;
        fs::rename(stage, run.join("candidate"))?;
        Ok(())
    })();
    let new: Vec<_> = result
        .records
        .values()
        .filter(|r| r["mode"] == "new")
        .collect();
    let mut usage = json!({});
    let mut coverage = json!({});
    for key in [
        "input_tokens",
        "output_tokens",
        "cached_input_tokens",
        "reasoning_tokens",
    ] {
        coverage[key] = json!(
            new.iter()
                .map(|r| r["usage"]["usage_counts"][key].as_u64().unwrap_or(0))
                .sum::<u64>()
        );
        usage[key] = json!(
            new.iter()
                .filter_map(|r| r["usage"]["known_tokens"][key].as_u64())
                .sum::<u64>()
        );
    }
    let summary = json!({
        "run":run,"model":sky::MODEL,"sky":engine.version,
        "deps":dep_policy,"jobs":count,"parallel_drafts":result.records.values().filter(|r|r["generation_ms"].is_number()).count(),"elapsed_ms":t.elapsed().as_millis(),"peak_dispatched":result.peak,
        "provider_pause":engine.paused.get(),
        "skipped_after_pause":result.records.values().filter(|r| r["stage"]=="provider_paused").count(),
        "reserved":engine.spent.load(Ordering::SeqCst),"new_delegations":new.len(),
        "cache_hits":result.records.values().filter(|r|r["mode"]=="cache" && r["state"]=="passed").count(),
        "native":native,"python":python,
        "local_python":result.modules.keys().filter(|id|leaves.contains_key(*id) && result.records[*id]["mode"]=="local").count(),
        "local_group_check":group.is_some(),
        "local_after_failure":result.records.values().filter(|r|r["local_after_failure"]==true && r["state"]=="passed").count(),
        "local_translations":result.records.values().filter(|r|r["mode"]=="local" && r["state"]=="passed").count(),
        "local_repairs":result.records.values().filter(|r|r["local_repair"]==true && r["state"]=="passed").count(),
        "recovered":result.records.values().filter(|r|r["mode"]=="recovery").count(),
        "meter":meter::aggregate(&new),
        "local_modules_with_holdout":plan.holdout.len(),
        "formatted_harness_files":formatted_harness,"final_fixes":final_fixes,
        "formatted_modules":result.records.values().filter_map(|r|r["formatted"].as_array()).map(Vec::len).sum::<usize>(),
        "clippy_fixes":result.records.values().filter_map(|r|r["clippy_fixes"].as_array()).map(Vec::len).sum::<usize>(),
        "clippy":lint,"pack":pack,"reported_new_tokens":usage,"reported_attempts_by_counter":coverage,
        "observed_new_attempts":new.iter().filter_map(|r|r["usage"]["observed_attempts"].as_u64()).sum::<u64>(),
        "usage_incomplete":new.iter().filter(|r|r["usage"]["state"]!="complete").count(),
        "passed":result.modules.len(),"total":plan.jobs.len(),"integrated":integrated.is_ok(),
        "error":integrated.as_ref().err().map(|e|format!("{e:#}"))
    });
    fs::write(
        run.join("pending.json"),
        serde_json::to_vec_pretty(
            &json!({"summary":summary,"batches":result.records,"candidate_sha256":candidate_hashes}),
        )?,
    )?;
    fs::rename(run.join("pending.json"), run.join("report.json"))?;
    if env::var_os("SKY_SWARM_BACKGROUND").is_none() {
        println!("{summary}");
    }
    integrated
}

#[cfg(test)]
mod tests;
