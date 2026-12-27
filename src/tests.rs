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
    let jobs = (0..128).map(|k| job(&format!("part{k}"), &[])).collect();
    let fixture = fixture(Value::Array(jobs));
    let plan = load(&fixture).unwrap();
    let barrier = Barrier::new(64);
    let count = AtomicUsize::new(0);
    let r = pool::execute::<()>(&plan, 64, 1, |_, ids, _, _| {
        if count.fetch_add(1, Ordering::SeqCst) < 64 {
            barrier.wait();
        }
        Ok(answer(ids))
    });
    assert_eq!((r.peak, r.modules.len(), r.records.len()), (64, 128, 128));
    let lanes: std::collections::BTreeSet<_> = r
        .records
        .values()
        .map(|v| v["lane"].as_u64().unwrap())
        .collect();
    assert_eq!(lanes.len(), 64);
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
        plan: &p,
        state: t.path().into(),
        base: t.path().into(),
        version: "fixture".into(),
        budget: 0,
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
