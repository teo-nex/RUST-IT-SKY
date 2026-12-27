use serde_json::{Value, json};
use sky_todos::Tasks;
use std::process::Command;

#[test]
fn original_events() {
    let output = Command::new("node")
        .args([
            "--disable-warning=MODULE_TYPELESS_PACKAGE_JSON",
            "bench/oracle.mjs",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let mut tasks = Tasks::default();
    let mut n = 0;
    for line in String::from_utf8(output.stdout).unwrap().lines() {
        let row: Value = serde_json::from_str(line).unwrap();
        let event = &row[0];
        let op = event[0].as_str().unwrap();
        let id = event[1].as_u64().unwrap();
        let text = event[2].as_str().unwrap();
        let done = event[3].as_bool().unwrap();
        match op {
            "add" => {
                tasks.add(text);
            }
            "delete" => tasks.remove(id),
            "edit" => tasks.edit(id, text),
            "cancel" => {}
            "toggle" => tasks.toggle(Some(id), done),
            "all" => tasks.toggle(None, done),
            "clear" => tasks.clear(),
            "route" => tasks.hash = text.into(),
            _ => panic!("unknown action"),
        }
        let actual = json!([tasks.items, tasks.visible(), tasks.stats(), tasks.hash]);
        assert_eq!(actual, row[1], "step {n} {event}");
        n += 1;
    }
    assert_eq!(n, 1547);
}
