use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

fn cli(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_sky-swarm"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap()
}
fn value(out: Output) -> Value {
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}
#[test]
fn init_without_implicit_spend() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    fs::write(dir.join("part.py"), "def f(): return 42").unwrap();
    assert!(cli(dir, &["init", "part.py"]).status.success());
    assert!(!cli(dir, &["init", "part.py"]).status.success());
    assert!(!cli(dir, &["plan"]).status.success());
    let path = dir.join("swarm.json");
    let mut plan: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    plan["jobs"][0]["api"] = json!("pub fn f()->i32");
    fs::write(path, plan.to_string()).unwrap();
    fs::write(
        dir.join("tests/part.rs"),
        "#[test] fn f() {assert_eq!(crate::part::f(),42);}",
    )
    .unwrap();
    assert_eq!(value(cli(dir, &["plan"]))["max_new_delegations"], 1);
    for args in [
        vec!["run"],
        vec!["run", "--jobs", "65", "--budget", "0"],
        vec!["plan", "--pack", "9"],
        vec!["run", "--budget", "0", "--budget", "0"],
    ] {
        assert!(!cli(dir, &args).status.success())
    }
}
#[test]
fn native_slice_without_running_binary() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("scale");
    assert!(
        Command::new("/usr/bin/cc")
            .args(["-O1", "examples/native/scale.c", "-o"])
            .arg(&target)
            .status()
            .unwrap()
            .success()
    );
    let data = value(cli(dir.path(), &["reverse", "native", "scale", "scale"]));
    assert_eq!(data["source"], "SkyRe 54496abc");
    assert!(data["assembly"].as_str().unwrap().contains("ret"));
    assert!(
        !cli(dir.path(), &["reverse", "native", "scale", "unknown"])
            .status
            .success()
    );
}
#[test]
fn rea_js_slice() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let data = value(cli(
        dir,
        &["reverse", "js", "examples/tiny/original", "clip.js", "clip"],
    ));
    assert_eq!(
        data["function"],
        "function clip(n) { return Math.min(255, Math.max(0, n)); }"
    );
    assert!(data["evidence_id"].as_str().unwrap().starts_with("ev_"));
}
