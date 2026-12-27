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
        vec!["probe", "--jobs", "129"],
        vec!["probe", "--jobs", "0"],
        vec!["run", "--jobs", "129", "--budget", "0"],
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

#[test]
fn selected_native_dependencies() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::write(dir.join("cart.c"),"int price(int n){return n*3;} int sum(int n){return price(n)+1;} int main(void){return sum(2);}").unwrap();
    assert!(
        Command::new("/usr/bin/cc")
            .current_dir(dir)
            .args(["-O0", "cart.c", "-o", "cart"])
            .status()
            .unwrap()
            .success()
    );
    let data = value(cli(dir, &["reverse", "calls", "cart", "sum", "price"]));
    assert_eq!(data["functions"]["sum"]["direct_calls"], json!(["price"]));
    assert_eq!(data["coverage"], "partial");
    let recipe = json!({"jobs":[
        {"id":"child","api":"pub fn price(n:i32)->i32","sources":["price"]},
        {"id":"parent","api":"pub fn sum(n:i32)->i32","sources":["sum"]}
    ]});
    fs::create_dir(dir.join("tests")).unwrap();
    fs::write(dir.join("spec.json"), recipe.to_string()).unwrap();
    let args = ["prepare-native", "cart", "spec.json", "port"];
    assert!(!cli(dir, &args).status.success());
    assert!(!dir.join("port").exists());
    for name in ["child", "parent"] {
        fs::write(dir.join(format!("tests/{name}.rs")), "#[test] fn check(){}").unwrap();
    }
    let report = value(cli(dir, &args));
    assert_eq!(report["model_calls"], 0);
    assert_eq!(report["width"], 1);
    let manifest: Value =
        serde_json::from_slice(&fs::read(dir.join("port/swarm.json")).unwrap()).unwrap();
    assert_eq!(manifest["jobs"][1]["deps"], json!(["child"]));
    assert!(
        fs::read_to_string(dir.join("port/inputs/child_0.txt"))
            .unwrap()
            .contains("ret")
    );
    assert!(!cli(dir, &args).status.success());

    assert!(
        !cli(dir, &["reverse", "calls", "cart", "sum", "sum"])
            .status
            .success()
    );
}
#[test]
fn app_slices_are_local_and_match_upstream() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("prepared");
    let result = value(cli(
        dir,
        &[
            "prepare",
            "apps/todomvc/original",
            "app.js",
            "apps/todomvc/contracts/recipe.json",
            out.to_str().unwrap(),
        ],
    ));
    assert_eq!(result["model_calls"], 0);
    let g: Value = serde_json::from_slice(&fs::read(out.join("analysis.json")).unwrap()).unwrap();
    assert_eq!(g["reachable"].as_array().unwrap().len(), 7);
    assert_eq!(g["imports"]["view.js"], json!(["helpers.js"]));
    assert!(
        fs::read_to_string(out.join("inputs/write_0.txt"))
            .unwrap()
            .starts_with("addItem(title)")
    );
    assert_eq!(
        value(cli(&out, &["plan", "--pack", "4"]))["max_new_delegations"],
        1
    );
    assert_eq!(value(cli(&out, &["plan"]))["widest_layer"], 4);
}
