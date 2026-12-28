use super::*;
use check::Files;
use plan::Loaded;
use serde_json::Value;
use std::sync::atomic::AtomicUsize;

fn fixture(spec: Value) -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    let dir = t.path();
    fs::create_dir(dir.join("tests")).unwrap();
    fs::write(dir.join("source.py"), "def f(): return 42").unwrap();
    for j in spec.as_array().unwrap() {
        let id = j["id"].as_str().unwrap();
        fs::write(
            dir.join(format!("tests/{id}.rs")),
            format!("#[test] fn answer() {{ assert_eq!(crate::{id}::f(),42); }}"),
        )
        .unwrap();
    }
    fs::write(dir.join("swarm.json"), json!({"jobs":spec}).to_string()).unwrap();
    t
}
fn job(id: &str, deps: &[&str]) -> Value {
    json!({"id":id,"api":"pub fn f()->u32","read":["source.py"],"deps":deps})
}
fn load(t: &tempfile::TempDir) -> Result<Loaded> {
    Loaded::load(&t.path().canonicalize()?)
}
fn answer(ids: &[String]) -> Files {
    ids.iter()
        .map(|k| (k.clone(), "pub fn f()->u32{42}".into()))
        .collect()
}
#[test]
fn full_pool_and_refill() {
    let jobs = (0..2 * MAX_JOBS)
        .map(|k| job(&format!("part{k}"), &[]))
        .collect();
    let fixture = fixture(Value::Array(jobs));
    let plan = load(&fixture).unwrap();
    let barrier = std::sync::Barrier::new(MAX_JOBS);
    let count = AtomicUsize::new(0);
    let r = pool::execute::<()>(&plan, MAX_JOBS, plan.batches(1), false, |_, ids, _, _| {
        if count.fetch_add(1, Ordering::SeqCst) < MAX_JOBS {
            barrier.wait();
        }
        Ok(answer(ids))
    });
    assert_eq!(
        (r.peak, r.modules.len(), r.records.len()),
        (MAX_JOBS, 2 * MAX_JOBS, 2 * MAX_JOBS)
    );
    let lanes: std::collections::BTreeSet<_> = r
        .records
        .values()
        .map(|v| v["lane"].as_u64().unwrap())
        .collect();
    assert_eq!(lanes.len(), MAX_JOBS);
    let ids: Vec<_> = r.modules.keys().cloned().collect();
    check::verify(&plan.suite(&r.modules, &ids), &ids).unwrap();
}
#[test]
fn isolates_failure() {
    let t = fixture(json!([
        job("a", &[]),
        job("b", &["a"]),
        job("c", &["b"]),
        job("d", &[])
    ]));
    let p = load(&t).unwrap();
    let r = pool::execute::<()>(&p, 2, p.batches(1), false, |_, ids, _, _| {
        ensure!(ids[0] != "a", "broken");
        Ok(answer(ids))
    });
    assert_eq!(r.records["c"]["state"], "blocked");
    assert_eq!(r.records["b"]["state"], "blocked");
    assert_eq!(r.records["a"]["state"], "failed");
    assert_eq!(r.modules.len(), 1);
    assert!(r.modules.contains_key("d"));
}
#[test]
fn packs_in_dependency_order() {
    let t = fixture(json!([job("a", &["c"]), job("b", &["a"]), job("c", &[])]));
    let p = load(&t).unwrap();
    let r = pool::execute::<()>(&p, 2, p.batches(2), false, |_, ids, deps, _| {
        let pool::Step::Normal(deps) = deps else {
            panic!()
        };
        if ids[0] == "b" {
            ensure!(
                deps.contains_key("a") && deps.contains_key("c"),
                "missing predecessors"
            )
        }
        Ok(answer(ids))
    });
    assert_eq!(r.modules.len(), 3);
    assert_eq!(r.records.len(), 2);
}
#[test]
fn rejects_cycles_duplicates_unknowns() {
    for spec in [
        json!([job("a", &["b"]), job("b", &["a"])]),
        json!([job("a", &[]), job("a", &[])]),
        json!([job("a", &["b"])]),
        json!([job("mod", &[])]),
    ] {
        assert!(load(&fixture(spec)).is_err());
    }
}
#[test]
fn rejects_links_and_escape() {
    for name in ["link", "../source.py", "/etc/hosts", ".env"] {
        let mut j = job("a", &[]);
        j["read"] = json!([name]);
        let t = fixture(json!([j]));
        std::os::unix::fs::symlink("source.py", t.path().join("link")).unwrap();
        assert!(load(&t).is_err());
    }
}
#[test]
fn reject_false_success() {
    for code in [
        "fn nope(){}",
        "mod accept_x {#[test] fn wrong(){assert_eq!(1,2)}}",
        "fn bad(){ unsafe {} } compile_error!(\"rejected\");",
    ] {
        assert!(
            check::verify(
                &Files::from([("lib.rs".into(), code.into())]),
                &["x".into()]
            )
            .is_err()
        );
    }
}
#[test]
fn budget_zero_cannot_start_model() {
    let t = fixture(json!([job("a", &[])]));
    let p = load(&t).unwrap();
    let engine = Engine {
        native_auto: true,
        leaves: &Files::new(),
        plan: &p,
        state: t.path().into(),
        base: Some(t.path().into()),
        version: "fixture".into(),
        budget: 0,
        api_only: false,
        spent: 0.into(),
        paused: Default::default(),
    };
    let mut row = json!({});
    assert!(
        engine
            .job(
                &mut worker::Lane::default(),
                &["a".into()],
                Files::new(),
                &mut row,
                false
            )
            .unwrap_err()
            .to_string()
            .contains("budget")
    );
    assert!(!std::path::Path::new(row["folder"].as_str().unwrap()).exists());
}

#[test]
fn holdout_is_local_and_can_veto() {
    let dir = fixture(json!([job("a", &[])]));
    fs::create_dir(dir.path().join("holdout")).unwrap();
    let secret = "#[test] fn hidden_sentinel(){assert_eq!(crate::a::f(), 7);}";
    fs::write(dir.path().join("holdout/a.rs"), secret).unwrap();
    let plan = load(&dir).unwrap();
    let ids = vec!["a".into()];
    assert!(
        !plan.inputs["a"]
            .values()
            .any(|v| v.contains("hidden_sentinel"))
    );
    let mut files = plan.suite(&answer(&ids), &ids);
    assert!(!files.values().any(|v| v.contains("hidden_sentinel")));
    check::verify(&files, &ids).unwrap();
    let all = plan.local_tests(&mut files, &ids);
    assert!(
        check::verify(&files, &all)
            .unwrap_err()
            .to_string()
            .contains("test suite")
    );
    let mut spec = job("a", &[]);
    spec["read"] = json!(["holdout/a.rs"]);
    fs::write(
        dir.path().join("swarm.json"),
        json!({"jobs":[spec]}).to_string(),
    )
    .unwrap();
    assert!(load(&dir).is_err());
}

#[test]
fn polish_only_touches_outputs_and_is_stable() {
    let a = "pub fn multiple(x: usize,y:usize)->bool{x % (y|1) == 0}";
    let mut owned = Files::from([("a".into(), a.into())]);
    let mut files = Files::from([
        ("lib.rs".into(), "pub mod a;pub mod b;".into()),
        ("a.rs".into(), a.into()),
        ("b.rs".into(), a.into()),
    ]);
    let (warnings, fixes) = check::polish(&files, &mut owned).unwrap();
    assert_eq!(warnings.len(), 2);
    assert_eq!(fixes.len(), 1);
    assert_eq!(owned.len(), 1);
    assert!(owned["a"].contains(".is_multiple_of(y | 1)"));
    assert_eq!(check::format_modules(&mut owned).unwrap(), ["a"]);
    assert!(check::format_modules(&mut owned).unwrap().is_empty());
    files.insert("a.rs".into(), owned["a"].clone());
    assert_eq!(check::lint(&files).unwrap().len(), 1);
}

#[test]
fn usage_separates_cache_hits_from_billing() {
    let t = tempfile::tempdir().unwrap();
    let path = t.path().join("events.jsonl");
    let usage = json!({"input_tokens":100,"output_tokens":20,"cached_input_tokens":80});
    let trace = format!(
        "{}\n{}\n",
        json!({"event":"model_request","ts_ms":100,"model":sky::MODEL}),
        json!({"event":"model_response","ts_ms":150,"usage":usage})
    );
    fs::write(&path, trace).unwrap();
    let rows = meter::attempts(&path).unwrap();
    let row = json!({"attempts":rows,"usage":{"state":"complete","observed_attempts":1}});
    let m = meter::aggregate(&[&row]);
    assert_eq!(m["api_usd_est"], 0.000124);
    assert_eq!(m["provider_cached_input_fraction_min"], 0.8);
}

#[test]
fn format_final_harness_preserves_owned_modules() {
    let mut suite = Files::from([
        (
            "lib.rs".into(),
            "pub mod a;#[cfg(test)] mod accept_a;".into(),
        ),
        (
            "accept_a.rs".into(),
            "#[test] fn probe(){assert_eq!(crate::a::f(),1);}".into(),
        ),
        ("a.rs".into(), "pub fn f()->i32{1}".into()),
        ("Cargo.toml".into(), check::MANIFEST.into()),
    ]);
    assert_eq!(check::format_harness(&mut suite).unwrap(), 2);
    assert_eq!(check::format_harness(&mut suite).unwrap(), 0);
    assert_eq!(suite["a.rs"], "pub fn f()->i32{1}");
    assert_eq!(suite["Cargo.toml"], check::MANIFEST);
    check::verify(&suite, &["a".into()]).unwrap();
}

#[test]
fn interface_skips_transitive_bodies_but_real_code_is_tested() {
    let dir = fixture(json!([
        job("base", &[]),
        job("middle", &["base"]),
        job("top", &["middle"])
    ]));
    let plan = load(&dir).unwrap();
    let ids = vec!["top".to_owned()];
    let mut deps = Files::from([
        ("base".into(), "pub fn f()->u32{42}".into()),
        ("middle".into(), "pub fn f()->u32{crate::base::f()}".into()),
    ]);
    let (stubs, contract) = interface::direct(&plan, &ids, &deps).unwrap();
    assert_eq!(stubs.keys().collect::<Vec<_>>(), ["middle"]);
    assert!(!contract.contains("base") && !stubs["middle"].contains("base"));
    let run = |real: &Files| {
        let mut files = plan.suite(real, &ids);
        files.insert(
            "top.rs".into(),
            "pub fn f()->u32{crate::middle::f()}".into(),
        );
        check::verify(&files, &ids)
    };
    run(&deps).unwrap();
    deps.insert("middle".into(), "pub fn f()->u32{0}".into());
    assert_eq!(
        interface::direct(&plan, &ids, &deps).unwrap(),
        (stubs, contract)
    );
    assert!(run(&deps).is_err());
}

#[test]
fn api_mode_fits_a_large_dependency_and_reuses_unchanged_signatures() {
    let dir = fixture(json!([job("base", &[]), job("part", &["base"])]));
    let plan = load(&dir).unwrap();
    let dry = |api_only: bool, body: &str| {
        let engine = Engine {
            native_auto: true,
            leaves: &Files::new(),
            plan: &plan,
            state: dir.path().into(),
            base: Some(dir.path().into()),
            version: "test".into(),
            budget: 0,
            api_only,
            spent: 0.into(),
            paused: Default::default(),
        };
        let mut row = json!({});
        let deps = Files::from([("base".into(), format!("// {}\n{body}", "x".repeat(30000)))]);
        let error = engine
            .job(
                &mut worker::Lane::default(),
                &["part".into()],
                deps,
                &mut row,
                false,
            )
            .unwrap_err();
        (error.to_string(), row)
    };
    let original = "pub fn convert(i:u32)->u32{i+1}";
    assert!(dry(false, original).0.contains("exceeds"));
    let (msg, row) = dry(true, original);
    assert!(msg.contains("budget"));
    assert!(row["input_bytes"].as_u64().unwrap() < 1024);
    assert_eq!(
        row["request_id"],
        dry(true, "pub fn convert(n:u32)->u32{n*2}").1["request_id"]
    );
    assert_ne!(
        row["request_id"],
        dry(true, "pub fn convert(n:u64)->u64{n*2}").1["request_id"]
    );
}

#[test]
fn parallel_generates_across_chain_and_accepts_real_modules_in_order() {
    let dir = fixture(json!([job("a", &[]), job("b", &["a"]), job("c", &["b"])]));
    let plan = load(&dir).unwrap();
    let groups = plan.batches(1);
    let stubs = interface::declarations(&plan, &groups).unwrap();
    let start = std::sync::Barrier::new(3);
    let report = pool::execute::<()>(&plan, 3, groups, true, |_, ids, step, row| {
        let id = &ids[0];
        match step {
            pool::Step::Normal(deps) => {
                start.wait();
                ensure!(deps.is_empty() && id == "a", "unexpected root");
                Ok(answer(ids))
            }
            pool::Step::Generate => {
                start.wait();
                let partial = interface::declared_deps(&plan, ids, &stubs);
                ensure!(
                    partial.len() == 1 && partial.values().all(|s| s.contains("unimplemented!")),
                    "not a direct stub"
                );
                row["request_id"] = json!(id);
                Ok(answer(ids))
            }
            pool::Step::Verify(deps, proposal) => {
                ensure!(
                    row["request_id"] == *id && proposal == answer(ids),
                    "lost proposal"
                );
                ensure!(
                    deps.len() == plan.ancestors[id].len()
                        && deps.values().all(|s| s.contains("42")),
                    "missing implementation"
                );
                interface::confirm(&plan, ids, &stubs, &deps)?;
                Ok(proposal)
            }
        }
    });
    assert_eq!((report.peak, report.modules.len()), (3, 3));
    assert!(
        report.records["b"]["generation_ms"].is_number()
            && report.records["b"]["verification_ms"].is_number()
    );
}

#[test]
fn failed_parent_keeps_billed_draft_and_never_releases_descendants() {
    let dir = fixture(json!([
        job("a", &[]),
        job("b", &["a"]),
        job("c", &["b"]),
        job("d", &[])
    ]));
    let plan = load(&dir).unwrap();
    let report = pool::execute::<()>(&plan, 4, plan.batches(1), true, |_, ids, step, row| {
        ensure!(!matches!(step, pool::Step::Verify(..)), "unexpected verify");
        if ids[0] == "a" {
            anyhow::bail!("parent failed")
        }
        row["mode"] = json!("new");
        row["usage"] = json!({"state":"complete","observed_attempts":1});
        row["attempts"] = json!([{"start_ms":0,"end_ms":1,"api_usd_est":0.001}]);
        Ok(answer(ids))
    });
    assert_eq!(report.modules, answer(&["d".into()]));
    for key in ["b", "c"] {
        let row = &report.records[key];
        assert_eq!(row["state"], "blocked");
        assert_eq!(meter::aggregate(&[row])["api_usd_est"], 0.001);
    }
    let one = pool::execute::<()>(&plan, 1, plan.batches(1), true, |_, ids, _, _| {
        if ids[0] == "a" {
            anyhow::bail!("failed")
        }
        assert_eq!(ids[0], "d");
        Ok(answer(ids))
    });
    assert_eq!(one.records["b"]["state"], "blocked");
    assert_eq!(one.records["c"]["state"], "blocked");
}

#[test]
fn parallel_contracts_are_checked_before_and_after_generation() {
    let mut a = job("base", &[]);
    a["api"] = json!("pub fn f(x:&str) -> Vec<(String, i64)>; returns rows");
    let dir = fixture(json!([a, job("part", &["base"])]));
    let mut plan = load(&dir).unwrap();
    let deps = interface::declarations(&plan, &plan.batches(1)).unwrap();
    let ids = ["part".into()];
    assert!(interface::confirm(&plan, &ids, &deps, &answer(&["base".into()])).is_err());
    let matching = Files::from([(
        "base".into(),
        "pub fn f(s: &str)->Vec<(String,i64)>{vec![]}".into(),
    )]);
    interface::confirm(&plan, &ids, &deps, &matching).unwrap();
    assert_eq!(
        interface::direct(&plan, &ids, &matching).unwrap(),
        interface::direct(&plan, &ids, &deps).unwrap()
    );
    for bad in [
        "fn f()",
        "pub fn f<T>(x:T)",
        "pub fn f(x:Label)",
        "pub fn f()->u32 {0}",
        "#[cfg(test)] pub fn f()",
        "pub unsafe fn f()",
        "not a function",
    ] {
        plan.jobs.get_mut("base").unwrap().api = bad.into();
        assert!(
            interface::declarations(&plan, &plan.batches(1)).is_err(),
            "{bad}"
        );
        assert!(
            interface::declarations(&plan, &plan.batches(2))
                .unwrap()
                .is_empty()
        );
    }
}

#[test]
fn paused_provider_never_reserves_or_sends_another_request() {
    let dir = fixture(json!([job("a", &[])]));
    let plan = load(&dir).unwrap();
    let engine = Engine {
        plan: &plan,
        base: Some(dir.path().into()),
        state: dir.path().into(),
        budget: 8,
        spent: 0.into(),
        paused: std::sync::OnceLock::from("MODEL_RATE_LIMITED".to_owned()),
        native_auto: true,
        leaves: &Files::new(),
        api_only: true,
        version: "fixture".into(),
    };
    let mut row = json!({});
    engine
        .job(
            &mut worker::Lane::default(),
            &["a".into()],
            Files::new(),
            &mut row,
            false,
        )
        .unwrap_err();
    assert_eq!(row["stage"], "provider_paused");
    assert_eq!(engine.spent.load(Ordering::SeqCst), 0);
    assert!(!std::path::Path::new(row["folder"].as_str().unwrap()).exists());
}

#[test]
fn python_static_translation_is_bounded_and_needs_local_evidence() {
    let mut cases = Vec::new();
    let specs = [
        (
            "rotate",
            "pub fn rotate(x: &str) -> String",
            "return x[3:] + x[:3]",
            r#"assert_eq!(crate::rotate::rotate("💡b中xα"), "xα💡b中");"#,
        ),
        (
            "offset",
            "pub fn offset(x: i64) -> i64 for -500..=500",
            "return (x-19)//7",
            r#"assert_eq!(crate::offset::offset(-4), -4);"#,
        ),
        (
            "drop",
            "pub fn drop(x: &[i32]) -> Vec<i32>",
            "return [n for n in x if n < -2]",
            r#"assert_eq!(crate::drop::drop(&[-3,0,-4]), vec![-3,-4]);"#,
        ),
        (
            "blocks",
            "pub fn blocks(x: &[i32]) -> Vec<i32>",
            "return [z for j in range(0,len(x),3) for z in reversed(x[j:j+3])]",
            r#"assert_eq!(crate::blocks::blocks(&[1,2,3,4,5]), vec![3,2,1,5,4]);"#,
        ),
        (
            "prefix",
            "pub fn prefix(x: &[i32]) -> Vec<i32>",
            "return [min(x[:j+1]) for j in range(len(x))]",
            r#"assert_eq!(crate::prefix::prefix(&[5,4,7]),vec![5,4,4]);"#,
        ),
        (
            "words",
            "pub fn words(x: &str) -> String",
            r#"return "/".join(reversed(x.split()))"#,
            r#"assert_eq!(crate::words::words("α\u{1d}β\u{85}猫"), "猫/β/α");"#,
        ),
    ];
    for (id, api, _, _) in specs {
        cases.push(json!({"id":id,"api":api,"read":[format!("{id}.py")]}));
    }
    let dir = fixture(json!(cases));
    fs::create_dir(dir.path().join("holdout")).unwrap();
    for (id, _, body, test) in specs {
        fs::write(
            dir.path().join(format!("{id}.py")),
            format!("def {id}(x):\n    {body}\n"),
        )
        .unwrap();
        for folder in ["tests", "holdout"] {
            fs::write(
                dir.path().join(format!("{folder}/{id}.rs")),
                format!("#[test] fn check() {{ {test} }}"),
            )
            .unwrap();
        }
    }
    let mut plan = load(&dir).unwrap();
    let leaves = local::python(&plan).unwrap();
    assert_eq!(leaves.len(), specs.len());
    let group = local::group(&plan, dir.path(), &leaves, false)
        .unwrap()
        .unwrap();
    assert_eq!(group.modules.len(), specs.len());
    plan.holdout.insert(
        "words".into(),
        "#[test] fn reject(){assert!(false);}".into(),
    );
    assert!(local::group(&plan, dir.path(), &leaves, false).is_err());
    plan.holdout.remove("rotate");
    assert!(!local::python(&plan).unwrap().contains_key("rotate"));
}

#[test]
fn unknown_python_or_unbounded_overflow_falls_back() {
    let api = "pub fn f(x: i64) -> i64";
    let jobs = json!({
        "write":[api,"def f(x): return open('foo','w').write('ignored')"],
        "shadow":[api,"def f(abs): return abs(abs)"],
        "overflow":[api,"def f(x): return x+1"],
        "div":[api,"def f(x): return x//0"],
        "top":[api,"raise Exception()\ndef f(x): return x"],
        "syntax":[api,"def f("],
        "modified":[api,"@modify\ndef f(x): return x"],
        "cast":[api,"def f(x): return int(x)"],
        "supported":[api,"def f(arg): return arg%97"]
    });
    let outputs = check::python_leaves(&jobs).unwrap();
    assert_eq!(outputs.keys().collect::<Vec<_>>(), ["supported"]);
}

#[test]
fn rejects_unproved_index_bounds_and_non_boolean_counts() {
    let count = "pub fn f(data: &[i32]) -> usize for 0..=50 elements, full i32 range";
    let jobs = json!({
        "bad_count":[count,"def f(v): return sum(x for x in v)"],
        "bad_operand":[count,"def f(v): return sum(x and x+1 for x in v)"],
        "before":[count,"def f(v): return next((k for k in range(len(v)) if v[k-1]),0)"],
        "after":[count,"def f(v): return next((k for k in range(len(v)) if v[k+1]),0)"],
        "shadow":[count,"def f(range): return next((k for k in range(len(range)) if range[k]),0)"],
        "unsafe_decimal":["pub fn f(x: i64) -> i64","def f(v): return int(str(abs(v))[::-1])"],
        "safe":[count,"def f(v): return next((k for k in range(2,len(v)-1) if v[k-2]>v[k+1]),0)"],
        "pair":[count,"def f(v): return sum(a>b+5 for j,a in enumerate(v) for b in v[j+3:])"],
        "unsafe_pair":[count,"def f(v): return sum(a<b for j,a in enumerate(v) for b in v[j-2:])"]
    });
    let outputs = check::python_leaves(&jobs).unwrap();
    assert_eq!(outputs.keys().collect::<Vec<_>>(), ["pair", "safe"]);
}
