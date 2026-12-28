use serde_json::{Value, json};
use std::io::Write;
use std::process::{Command, Stdio};

fn exchange(messages: Vec<Value>) -> Vec<Value> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_sky-swarm"))
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    for m in messages {
        writeln!(stdin, "{m}").unwrap();
    }
    drop(stdin);
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect()
}
fn call(id: u32, tool: &str, args: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":tool,"arguments":args}})
}
fn content(v: &Value) -> Value {
    serde_json::from_str(v["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
}
#[test]
fn discovery_and_plan() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/tiny");
    let r = exchange(vec![
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        call(3, "swarm_plan", json!({"project":path})),
        json!({"jsonrpc":"2.0","id":"p","method":"ping"}),
    ]);
    assert_eq!(r.len(), 4);
    assert_eq!(r[0]["result"]["protocolVersion"], "2025-03-26");
    let tools = r[1]["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 7);
    let run = tools.iter().find(|t| t["name"] == "swarm_run").unwrap();
    assert_eq!(run["inputSchema"]["properties"]["jobs"]["maximum"], 128);
    let prop = &run["inputSchema"]["properties"];
    assert_eq!(prop["python"]["default"], "sky");
    assert_eq!(prop["deps"]["enum"], json!(["api", "full", "parallel"]));
    assert_eq!(content(&r[2])["modules"], 3);
    assert_eq!(content(&r[2])["parallel_default_jobs"], 3);
    assert_eq!(content(&r[2])["parallel_ready"], false);
    assert_eq!(r[3]["id"], "p");
}
#[test]
fn no_implicit_spending_or_shell() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path();
    let r = exchange(vec![
        call(1, "swarm_run", json!({"project":path})),
        call(2, "swarm_run", json!({"project":"relative","budget":12})),
        call(
            3,
            "swarm_run",
            json!({"project":path,"budget":1,"args":["--jobs","1"]}),
        ),
        call(4, "swarm_run", json!({"project":path,"budget":0.5})),
        call(5, "swarm_run", json!({"project":path,"budget":-1})),
        call(
            6,
            "swarm_run",
            json!({"project":path,"budget":1,"jobs":129}),
        ),
        call(7, "swarm_probe", json!({"jobs":0})),
        call(8, "swarm_probe", json!({"jobs":129})),
        call(
            9,
            "swarm_reverse",
            json!({"kind":"calls","path":path,"symbols":[null]}),
        ),
        call(10, "swarm_reverse", json!({"kind":"native","path":path})),
        call(11, "shell", json!({})),
    ]);
    assert_eq!(r.len(), 11);
    for v in r {
        assert_eq!(v["result"]["isError"], true);
        assert!(content(&v)["error"].is_string());
    }
    assert_eq!(path.read_dir().unwrap().count(), 0);
}

#[test]
fn local_arithmetic_requires_holdout_and_respects_budget() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().canonicalize().unwrap();
    let job =
        json!({"jobs":[{"id":"times","api":"pub fn scale(x: i32) -> i32","read":["leaf.txt"]}]});
    std::fs::write(path.join("swarm.json"), job.to_string()).unwrap();
    std::fs::write(
        path.join("leaf.txt"),
        "arm64 scale:\n100 ubfm w0, w0, #30, #29\n104 ret x30\n",
    )
    .unwrap();
    std::fs::create_dir(path.join("tests")).unwrap();
    std::fs::write(
        path.join("tests/times.rs"),
        "#[test] fn sample(){assert_eq!(crate::times::scale(-2),-8);}",
    )
    .unwrap();
    let req = call(1, "swarm_run", json!({"project":path,"budget":0}));
    let first = exchange(vec![req.clone()]);
    assert_eq!(first[0]["result"]["isError"], true);
    assert_eq!(content(&first[0])["summary"]["reserved"], 0);
    std::fs::create_dir(path.join("holdout")).unwrap();
    std::fs::write(
        path.join("holdout/times.rs"),
        "#[test] fn other(){assert_eq!(crate::times::scale(i32::MAX),-4);}",
    )
    .unwrap();
    let successful = exchange(vec![
        req.clone(),
        call(2, "swarm_status", json!({"project":path})),
    ]);
    let data = content(&successful[0]);
    assert_eq!(data["summary"]["local_translations"], 1);
    assert_eq!(data["summary"]["integrated"], true);
    assert_eq!(data["summary"]["new_delegations"], 0);
    assert_eq!(content(&successful[1])["summary"], data["summary"]);
    assert_eq!(content(&successful[1])["active"], false);
    std::fs::write(
        path.join("holdout/times.rs"),
        "#[test] fn reject(){assert_eq!(crate::times::scale(2),99);}",
    )
    .unwrap();
    let rejected = content(&exchange(vec![req])[0]);
    assert_eq!(rejected["summary"]["integrated"], false);
    assert!(rejected["candidate"].is_null());
}
