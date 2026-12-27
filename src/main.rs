mod application;
mod check;
mod interface;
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
    sync::{Arc, Barrier, atomic::Ordering},
    time::{Instant, SystemTime, UNIX_EPOCH},
};
use worker::{Engine, sha};

fn number(args: &[String], opt: &str, default: usize) -> Result<usize> {
    Ok(match args.iter().position(|a| a == opt) {
        Some(i) => args.get(i + 1).context("missing number")?.parse()?,
        None => default,
    })
}
fn probe(count: usize) -> Result<()> {
    let b = Arc::new(Barrier::new(count));
    let t = Instant::now();
    std::thread::scope(|s| -> Result<()> {
        let jobs: Vec<_> = (0..count)
            .map(|_| {
                s.spawn(|| -> Result<()> {
                    let session = sky::Session::open();
                    b.wait();
                    session?.ping()
                })
            })
            .collect();
        for j in jobs {
            j.join().unwrap()?
        }
        Ok(())
    })?;
    println!(
        "{}",
        json!({"simultaneous_mcp":count,"model_calls":0,"elapsed_ms":t.elapsed().as_millis()})
    );
    Ok(())
}
const HELP: &str = "sky-swarm reverse native FILE SYMBOL | reverse calls FILE SYMBOL... | reverse js APP_DIR PATH FUNCTION | reverse app JS_ROOT ENTRY\nsky-swarm prepare JS_ROOT ENTRY RECIPE.json NEW_DIR\nsky-swarm assemble RUN_DIR ADAPTER.json NEW_DIR\nsky-swarm status | init SOURCE... | plan [--pack 1..8] | probe [--jobs 64] | run --budget NEW_DELEGATIONS [--deps full|api] [--jobs 64] [--pack 1..8]\nRun from the directory containing swarm.json. Only use approved inputs. Budget 0 rechecks cached work.";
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
        "reverse" => return reverse::extract(&args[1..]),
        "assemble" => return application::assemble(&args[1..]),
        "prepare" => return application::prepare(&args[1..]),
        "init" => return plan::init(&args[1..]),
        "status" if args.len() == 1 => {
            let dir = state_dir()?;
            let latest = fs::read_dir(dir)?
                .filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| p.join("report.json").is_file())
                .max()
                .context("no completed runs")?;
            println!("{}", fs::read_to_string(latest.join("report.json"))?);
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
                    || (matches!(pair[0].as_str(), "--budget" | "--deps") && cmd == "run"))
                && args.iter().filter(|v| *v == &pair[0]).count() == 1,
            "{HELP}"
        );
    }
    let count = number(&args, "--jobs", 64)?;
    ensure!((1..=64).contains(&count), "jobs 1..64");
    if cmd == "probe" {
        return probe(count);
    }
    let root = env::current_dir()?.canonicalize()?;
    let plan = plan::Loaded::load(&root)?;
    let pack = number(&args, "--pack", 1)?;
    ensure!((1..=8).contains(&pack), "--pack 1..8");
    if cmd == "plan" {
        println!(
            "{}",
            json!({"model":sky::MODEL,"modules":plan.jobs.len(),"holdout_modules":plan.holdout.len(),"widest_layer":plan.width,"max_new_delegations":plan.batches(pack).len(),"selected_bytes":plan.inputs.values().flat_map(|f|f.values()).map(String::len).sum::<usize>()})
        );
        return Ok(());
    }
    let budget = number(&args, "--budget", usize::MAX)?;
    ensure!(budget <= 4096, "explicit --budget 0..4096 required");
    let dep_policy = args
        .windows(2)
        .find(|p| p[0] == "--deps")
        .map(|p| p[1].as_str())
        .unwrap_or("full");
    ensure!(matches!(dep_policy, "full" | "api"), "--deps full|api");
    let (base, version) = sky::installation()?;
    check::preflight()?;
    let state = state_dir()?;
    fs::create_dir_all(&state)?;
    let guard = fs::File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(state.join("lock"))?;
    guard.try_lock().context("project already active")?;
    let run = state.join(format!(
        "run-{}",
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
    ));
    fs::create_dir(&run)?;
    println!("run {}", run.display());
    let engine = Engine {
        plan: &plan,
        state,
        base,
        version,
        budget,
        api_only: dep_policy == "api",
        spent: 0.into(),
    };
    let t = Instant::now();
    let result = pool::execute(&plan, count, pack, |lane, id, deps, row| {
        engine.job(lane, id, deps, row)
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
        "deps":dep_policy,"elapsed_ms":t.elapsed().as_millis(),"peak_dispatched":result.peak,
        "reserved":engine.spent.load(Ordering::SeqCst),"new_delegations":new.len(),
        "cache_hits":result.records.values().filter(|r|r["mode"]=="cache" && r["state"]=="passed").count(),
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
        run.join("report.json"),
        serde_json::to_vec_pretty(
            &json!({"summary":summary,"batches":result.records,"candidate_sha256":candidate_hashes}),
        )?,
    )?;
    println!("{summary}");
    integrated
}

#[cfg(test)]
mod tests;
