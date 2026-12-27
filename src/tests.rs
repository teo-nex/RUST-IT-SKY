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
    let r = pool::execute::<()>(&plan, MAX_JOBS, 1, |_, ids, _, _| {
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
    let r = pool::execute::<()>(&p, 2, 1, |_, ids, _, _| {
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
    let r = pool::execute::<()>(&p, 2, 2, |_, ids, deps, _| {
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
        plan: &p,
        state: t.path().into(),
        base: t.path().into(),
        version: "fixture".into(),
        budget: 0,
        api_only: false,
        spent: 0.into(),
    };
    let mut row = json!({});
    assert!(
        engine
            .job(
                &mut worker::Lane::default(),
                &["a".into()],
                Files::new(),
                &mut row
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
            plan: &plan,
            state: dir.path().into(),
            base: dir.path().into(),
            version: "test".into(),
            budget: 0,
            api_only,
            spent: 0.into(),
        };
        let mut row = json!({});
        let deps = Files::from([("base".into(), format!("// {}\n{body}", "x".repeat(30000)))]);
        let error = engine
            .job(
                &mut worker::Lane::default(),
                &["part".into()],
                deps,
                &mut row,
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
