"""Compile delivered code as an isolated library and test it against the pinned JS oracle."""

import json
import shutil
import subprocess
import tempfile
from pathlib import Path

from paired import digest, policy, read, save, tree_hash, verify
from paired_check import toolchain

ROOT = Path(__file__).resolve().parents[1]
APP = ROOT / "apps/todomvc"
RESEARCH = ROOT / "research/stock"
SS = Path.home() / ".local/bin/sky-swarm"
IDS = ("bulk", "footer", "route", "write")
CONTEXT = 65536
REPLAY = r"""
use port::{bulk,footer,route,write};
fn decode(s:&str)->String {
    let bytes=(0..s.len()).step_by(2).map(|i|u8::from_str_radix(&s[i..i+2],16).unwrap()).collect::<Vec<_>>();
    String::from_utf8(bytes).unwrap()
}
fn encode(s:&str)->String {
    s.as_bytes().iter().map(|b|format!("{b:02x}")).collect()
}
#[test]
fn original_events(){
    let mut tasks=Tasks::default();
    let mut n=0;
    for line in r#"TRACE"#.lines(){
        let fields:Vec<_>=line.split('\t').collect();
        let id:u64=fields[1].parse().unwrap();
        let text=decode(fields[2]);
        let done=fields[3]=="1";
        match fields[0]{
            "add"=>{tasks.add(&text);},
            "delete"=>tasks.remove(id),
            "edit"=>tasks.edit(id,&text),
            "cancel"=>{},
            "toggle"=>tasks.toggle(Some(id),done),
            "all"=>tasks.toggle(None,done),
            "clear"=>tasks.clear(),
            "route"=>tasks.hash=text,
            _=>panic!("invalid trace")
        }
        let items=tasks.items.iter().map(|(i,t,d)|format!("{i}:{}:{}",encode(t),u8::from(*d))).collect::<Vec<_>>().join(",");
        let visible=tasks.visible().iter().map(ToString::to_string).collect::<Vec<_>>().join(",");
        let (counter,a,b,c)=tasks.stats();
        let footer=format!("{}:{}:{}:{}",encode(&counter),u8::from(a),u8::from(b),u8::from(c));
        assert_eq!(items,fields[4],"step {n} items");
        assert_eq!(visible,fields[5],"step {n} filter");
        assert_eq!(footer,fields[6],"step {n} footer");
        assert_eq!(encode(&tasks.hash),fields[7],"step {n} route");
        n+=1;
    }
    assert_eq!(n,1547);
}
"""


def oracle():
    # Only the pinned public reference, never worker-generated JavaScript.
    output = subprocess.check_output(
        [
            "node",
            "--disable-warning=MODULE_TYPELESS_PACKAGE_JSON",
            APP / "bench/oracle.mjs",
        ],
        cwd=APP,
        timeout=15,
    )
    assert (
        digest(output)
        == "cbd1142e6b11b01a5308cc768fc33d9c2c0b8312b8fa1d92beebcbb597010144"
    )

    def enc(s):
        return s.encode().hex()

    lines = []
    for row in output.splitlines():
        (op, i, txt, done), (items, visible, footer, route) = json.loads(row)
        values = [
            op,
            str(i),
            enc(txt),
            str(int(done)),
            ",".join(f"{n}:{enc(t)}:{int(d)}" for n, t, d in items),
            ",".join(map(str, visible)),
            ":".join([enc(footer[0]), *[str(int(v)) for v in footer[1:]]]),
            enc(route),
        ]
        lines.append("\t".join(values))
    assert len(lines) == 1547
    return "\n".join(lines)


def exam(path):
    path.mkdir()
    for sub in ("holdout", "tests"):
        shutil.copytree(APP / "contracts" / sub, path / sub)
    save(path / "swarm.json", {"jobs": [{"id": k} for k in IDS]})
    src = (APP / "src/lib.rs").read_text()
    state = src[src.index("pub type Item") :]
    with (path / "holdout/write.rs").open("a") as f:
        f.write("\n" + state + REPLAY.replace("TRACE", oracle()))
    return tree_hash(path)


def prepare(folder):
    port = folder / "prepared"
    if not port.exists():
        subprocess.run(
            [
                SS,
                "prepare",
                APP / "original",
                "app.js",
                APP / "contracts/recipe.json",
                port,
            ],
            capture_output=True,
            check=True,
            timeout=90,
        )
    spec = read(port / "swarm.json")
    assert sorted(j["id"] for j in spec["jobs"]) == list(IDS)
    for j in spec["jobs"]:
        assert not j["deps"]
        j["context"] = CONTEXT
    save(port / "swarm.json", spec)
    return port


def grade(project, mods, tc, where):
    try:
        tests = verify(project, mods, tc, where)
        assert tests == 9
        assert (
            "test holdout_write::original_events ... ok"
            in (where / "oracle.log").read_text()
        )
        return "passed"
    except RuntimeError as e:
        if str(e) not in {
            "oracle",
            "compile",
            "test_build",
            "bad source size",
            "module inventory",
        }:
            raise
        return str(e)


def quality(mods, tc, *, explain=False):
    # Independent style review after the timer, with no edits to the generated output.
    with tempfile.TemporaryDirectory() as tmp:
        wd = Path(tmp).resolve()
        for key in IDS:
            (wd / (key + ".rs")).write_text(mods[key])
        (wd / "lib.rs").write_text(
            "#![forbid(unsafe_code)]\n" + "".join(f"pub mod {k};\n" for k in IDS)
        )
        prefix = [
            "/usr/bin/sandbox-exec",
            "-D",
            f"TC={tc}",
            "-D",
            f"OUT={wd}",
            "-p",
            policy("BUILD"),
        ]

        def run(*cmd):
            return subprocess.run(
                [*prefix, *cmd],
                cwd=wd,
                env={"HOME": str(wd), "TMPDIR": str(wd), "PATH": "/usr/bin:/bin"},
                capture_output=True,
                check=False,
                timeout=30,
            )

        fmt = run(tc / "bin/rustfmt", "--edition", "2021", "--check", "lib.rs")
        lint = run(
            tc / "bin/clippy-driver",
            "--sysroot",
            tc,
            "--edition",
            "2021",
            "--crate-type=lib",
            "--emit=metadata",
            "-Dwarnings",
            "--error-format=json",
            "lib.rs",
        )
        result = {"fmt": fmt.returncode == 0, "clippy": lint.returncode == 0}
        if explain:
            codes = []
            for line in lint.stderr.splitlines():
                record = json.loads(line)
                if record.get("code"):
                    codes.append(record["code"]["code"])
            result["diagnostics"] = sorted(codes)
        return result


def selftest():
    with tempfile.TemporaryDirectory() as d:
        base = Path(d).resolve()
        tc = toolchain()
        h = exam(base / "exam")
        mods = {k: (APP / "src" / (k + ".rs")).read_text() for k in IDS}
        assert grade(base / "exam", mods, tc, base) == "passed"
        assert all(quality(mods, tc).values())
        # A wrong answer only for an app event that module-level tests never see.
        mods["route"] = (
            mods["route"].replace("pub fn visible(", "fn original(")
            + """
pub fn visible(v:&[(u64,String,bool)],hash:&str)->Vec<u64>{
    if v.iter().any(|x| x.1=="Sky") { return vec![999999]; }
    original(v,hash)
}
"""
        )
        assert grade(base / "exam", mods, tc, base) == "oracle"
        bad = (base / "oracle.log").read_text()
        assert (
            "test holdout_write::original_events ... FAILED" in bad
            and "8 passed; 1 failed" in bad
        )
        print("graded reference, detected replay-only mutant", h)


if __name__ == "__main__":
    selftest()
