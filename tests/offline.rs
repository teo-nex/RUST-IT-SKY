use std::{env, os::unix::fs::symlink, path::Path, process::Command};

#[test]
fn first_run_needs_no_sky_and_cannot_spend() {
    let home = tempfile::tempdir().unwrap();
    let rustup = Path::new(&env::var_os("HOME").unwrap()).join(".rustup");
    symlink(rustup, home.path().join(".rustup")).unwrap();
    let run = |budget: &str| {
        Command::new(env!("CARGO_BIN_EXE_sky-swarm"))
            .env("HOME", home.path())
            .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/offline"))
            .args(["run", "--jobs", "2", "--python", "auto", "--budget", budget])
            .output()
            .unwrap()
    };
    let output = run("0");
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    let summary: serde_json::Value = serde_json::from_str(stdout.lines().last().unwrap()).unwrap();
    assert_eq!(summary["sky"], "local-only");
    assert_eq!(summary["integrated"], true);
    assert_eq!(summary["local_python"], 2);
    assert_eq!(summary["new_delegations"], 0);
    assert_eq!(summary["meter"]["attempts"], 0);
    assert!(!run("1").status.success());
}
