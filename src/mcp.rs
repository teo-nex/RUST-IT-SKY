//! Small stdio adapter. Only swarm_run can spend a delegation budget.
//! Each tool has fixed argv and an isolated working directory.
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{self, BufRead, Write},
    path::Path,
    process::Command,
};

fn tools() -> Vec<Value> {
    let path = json!({"type":"string","description":"Absolute local path"});
    let string = json!({"type":"string","minLength":1});
    let jobs = json!({"type":"integer","minimum":1,"maximum":crate::MAX_JOBS,"default":crate::DEFAULT_JOBS});
    let run_jobs = json!({"type":"integer","minimum":1,"maximum":crate::MAX_JOBS,
        "description":format!("Default {} with deps=parallel, otherwise {}. Respect provider capacity.",crate::PARALLEL_JOBS,crate::DEFAULT_JOBS)});
    let pack = json!({"type":"integer","minimum":1,"maximum":8,"default":1});
    let spec = |name: &str, description: &str, properties: Value, required: &[&str]| {
        json!({
            "name":name,"description":description,
            "inputSchema":{"type":"object","properties":properties,"required":required,"additionalProperties":false}
        })
    };
    vec![
        spec(
            "swarm_reverse",
            "Local static analysis, no target execution. path = binary for native (+symbol) or calls (+symbols), JS root for app (+entry) or js (+source,+symbol). JS entry/source relative. Large results saved locally.",
            json!({"kind":{"type":"string","enum":["native","calls","app","js"]},"path":path,"symbol":string,"entry":string,"source":string,"symbols":{"type":"array","items":string,"minItems":1,"maxItems":crate::MAX_JOBS}}),
            &["kind", "path"],
        ),
        spec(
            "swarm_prepare",
            "Stage an offline Rust port in a new directory. path = JS root (+relative entry) or native binary. Recipe JSON {jobs:[{id,api,sources,deps}]} beside tests/ID.rs and optional local holdout/ID.rs. Sources = file.js#function or symbol / 0x address.",
            json!({"kind":{"type":"string","enum":["native","js"]},"path":path,"entry":string,"recipe":path,"output":path}),
            &["kind", "path", "recipe", "output"],
        ),
        spec(
            "swarm_plan",
            "Validate swarm.json and contracts locally. Inspect width, parallel_ready and maximum delegation count before a run.",
            json!({"project":path,"pack":pack}),
            &["project"],
        ),
        spec(
            "swarm_run",
            "Run one Rust port queue through Sky / Terra 6.1. Use only provider-approved sources, APIs and tests. budget explicitly caps NEW delegations (multiple calls possible). 0 rechecks locally. For long runs use background=true to return a run path immediately, then swarm_status. Otherwise waits for candidate and cost summary. Check status after interruption.",
            json!({"project":path,"python":{"type":"string","enum":["auto","sky"],"default":"sky","description":"auto tries a static subset of simple Python leaves first. Requires pack=1 and local holdouts."},"background":{"type":"boolean","default":false},"native":{"type":"string","enum":["auto","sky"],"default":"auto","description":"auto can translate simple arm64 i32 arithmetic locally with holdout tests. sky disables local translation."},"budget":{"type":"integer","minimum":0,"maximum":4096},"jobs":run_jobs,"pack":pack,"deps":{"type":"string","enum":["api","full","parallel"],"description":"full uses real code. api uses verified signatures. parallel starts consumers from declared public signatures, then verifies on real dependencies. A blocked proposal can consume budget."}}),
            &["project", "budget"],
        ),
        spec(
            "swarm_status",
            "Check latest completed report and project lock. Never submits work.",
            json!({"project":path}),
            &["project"],
        ),
        spec(
            "swarm_probe",
            "Open real Sky MCP sessions and ping them without generating code. Tests local concurrency only.",
            json!({"jobs":jobs}),
            &[],
        ),
        spec(
            "swarm_assemble",
            "Stage a verified run and a local Cargo adapter into a new directory without building or running it.",
            json!({"run":path,"adapter":path,"output":path}),
            &["run", "adapter", "output"],
        ),
    ]
}
fn validate(schema: &Value, args: &Value) -> Result<()> {
    for k in schema["required"].as_array().unwrap() {
        let k = k.as_str().unwrap();
        ensure!(args.get(k).is_some(), "missing {k}");
    }
    for (k, v) in args.as_object().context("arguments must be an object")? {
        let p = &schema["properties"][k];
        let valid = match p["type"].as_str() {
            Some("boolean") => v.is_boolean(),
            Some("integer") => v.as_u64().is_some_and(|n| {
                (p["minimum"].as_u64().unwrap()..=p["maximum"].as_u64().unwrap()).contains(&n)
            }),
            Some("string") => v.as_str().is_some_and(|s| {
                !s.trim().is_empty()
                    && !s.contains('\0')
                    && p["enum"]
                        .as_array()
                        .is_none_or(|options| options.contains(v))
                    && (!matches!(
                        k.as_str(),
                        "project" | "path" | "run" | "recipe" | "output" | "adapter"
                    ) || Path::new(s).is_absolute())
            }),
            Some("array") => v.as_array().is_some_and(|a| {
                (1..=crate::MAX_JOBS).contains(&a.len())
                    && a.iter().all(|i| {
                        i.as_str()
                            .is_some_and(|s| !s.trim().is_empty() && !s.contains('\0'))
                    })
            }),
            _ => false,
        };
        ensure!(valid, "unexpected or invalid {k}");
    }
    Ok(())
}
fn compact(report: &Value) -> Result<Value> {
    let s = &report["summary"];
    let run = Path::new(s["run"].as_str().context("missing run")?);
    let failed:Vec<_>=report["batches"].as_object().context("missing batches")?.iter()
        .filter(|(_,r)|r["state"]!="passed").take(16).map(|(k,r)|json!({"batch":k,"state":r["state"],"reason":r["error"].as_str().map(|s|s.chars().take(250).collect::<String>())})).collect();
    Ok(
        json!({"summary":s,"report":run.join("report.json"),"candidate":(s["integrated"]==true).then(||run.join("candidate")),"first_failures":failed}),
    )
}
// Only acknowledge after the child has validated the plan and taken the lock.
// Its diagnostics cannot go to the server's own stdout or block a full pipe.
fn start(cmd: &mut Command) -> Result<(Value, bool)> {
    use std::{
        io::{Read, Seek},
        os::unix::process::CommandExt,
        process::Stdio,
    };
    let mut errors = tempfile::tempfile()?;
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(errors.try_clone()?)
        .env("SKY_SWARM_BACKGROUND", "1")
        .process_group(0)
        .spawn()?;
    let mut ticket = String::new();
    let result = io::BufReader::new(child.stdout.take().unwrap()).read_line(&mut ticket);
    if result.is_err() || !ticket.starts_with("run ") {
        let status = child.wait()?;
        result?;
        errors.rewind()?;
        let mut detail = String::new();
        errors.take(2048).read_to_string(&mut detail)?;
        bail!("run failed to start ({status}) {detail}");
    }
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok((
        json!({"started":true,"run":ticket[4..].trim_end(),"next":"swarm_status"}),
        false,
    ))
}

fn invoke(name: &str, a: &Value) -> Result<(Value, bool)> {
    let tool = tools()
        .into_iter()
        .find(|t| t["name"] == name)
        .context("unknown tool")?;
    validate(&tool["inputSchema"], a)?;
    let arg = |k: &str| a[k].as_str().with_context(|| format!("missing {k}"));
    let mut cmd = Command::new(env::current_exe()?);
    if let Some(project) = a["project"].as_str() {
        ensure!(Path::new(project).is_dir(), "missing project");
        cmd.current_dir(project);
    }
    match name {
        "swarm_reverse" => {
            let kind = arg("kind")?;
            cmd.args(["reverse", kind, arg("path")?]);
            match kind {
                "native" => {
                    cmd.arg(arg("symbol")?);
                }
                "calls" => {
                    cmd.args(
                        a["symbols"]
                            .as_array()
                            .context("missing symbols")?
                            .iter()
                            .map(|s| s.as_str().unwrap()),
                    );
                }
                "js" => {
                    cmd.args([arg("source")?, arg("symbol")?]);
                }
                _ => {
                    cmd.arg(arg("entry")?);
                }
            }
        }
        "swarm_prepare" => {
            if arg("kind")? == "js" {
                cmd.args(["prepare", arg("path")?, arg("entry")?]);
            } else {
                cmd.args(["prepare-native", arg("path")?]);
            }
            cmd.args([arg("recipe")?, arg("output")?]);
        }
        "swarm_assemble" => {
            cmd.args(["assemble", arg("run")?, arg("adapter")?, arg("output")?]);
        }
        _ => {
            cmd.arg(name.strip_prefix("swarm_").unwrap());
            for k in ["jobs", "pack", "budget", "deps", "native", "python"] {
                if let Some(v) = a.get(k) {
                    cmd.arg(format!("--{k}")).arg(
                        v.as_str()
                            .map(str::to_owned)
                            .unwrap_or_else(|| v.to_string()),
                    );
                }
            }
        }
    }
    if name == "swarm_run" && a["background"] == true {
        return start(&mut cmd);
    }
    let out = cmd.output()?;
    let failed = !out.status.success();
    if name == "swarm_run"
        && let Some(s) = out
            .stdout
            .split(|&b| b == b'\n')
            .rev()
            .find(|s| s.starts_with(b"{"))
    {
        let summary: Value = serde_json::from_slice(s)?;
        let run = Path::new(summary["run"].as_str().context("missing run")?);
        let report = serde_json::from_slice(&fs::read(run.join("report.json"))?)?;
        return Ok((compact(&report)?, failed));
    }
    if failed {
        bail!(
            "{}",
            String::from_utf8_lossy(&out.stderr)
                .chars()
                .take(1500)
                .collect::<String>()
        )
    }
    if name == "swarm_reverse" && out.stdout.len() > 12000 {
        let dir = Path::new(&env::var_os("HOME").context("HOME")?)
            .join(".local/state/sky-swarm/analysis");
        fs::create_dir_all(&dir)?;
        let mut f = tempfile::Builder::new().suffix(".json").tempfile_in(dir)?;
        f.write_all(&out.stdout)?;
        let (_, path) = f.keep()?;
        return Ok((
            json!({"evidence":path,"bytes":out.stdout.len(),"model_calls":0}),
            false,
        ));
    }
    let v: Value = serde_json::from_slice(&out.stdout)?;
    if name == "swarm_status" {
        if v["summary"].is_null() {
            return Ok((v, false));
        }
        let mut result = compact(&v)?;
        result["active"] = v["active"].clone();
        result["progress"] = v["progress"].clone();
        return Ok((result, false));
    }
    Ok((v, false))
}
fn rpc(r: Value) -> Option<Value> {
    let id = r.get("id")?;
    let p = &r["params"];
    let answer = match r["method"].as_str() {
        Some("initialize") => {
            let protocol = p["protocolVersion"]
                .as_str()
                .filter(|v| matches!(*v, "2024-11-05" | "2025-03-26" | "2025-06-18"))
                .unwrap_or("2025-11-25");
            json!({"protocolVersion":protocol,"capabilities":{"tools":{}},"serverInfo":{"name":"sky-swarm","version":env!("CARGO_PKG_VERSION")}})
        }
        Some("ping") => json!({}),
        Some("tools/list") => json!({"tools":tools()}),
        Some("tools/call") => {
            let empty = json!({});
            let (value, error) = invoke(
                p["name"].as_str().unwrap_or_default(),
                p.get("arguments").unwrap_or(&empty),
            )
            .unwrap_or_else(|e| (json!({"error":format!("{e:#}")}), true));
            json!({"content":[{"type":"text","text":value.to_string()}],"isError":error})
        }
        _ => {
            return Some(
                json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Unknown method"}}),
            );
        }
    };
    Some(json!({"jsonrpc":"2.0","id":id,"result":answer}))
}
pub fn serve() -> Result<()> {
    let mut out = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let response = match serde_json::from_str(&line?) {
            Ok(r) => rpc(r),
            Err(_) => Some(
                json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Parse error"}}),
            ),
        };
        if let Some(v) = response {
            writeln!(out, "{v}")?;
            out.flush()?;
        }
    }
    Ok(())
}
