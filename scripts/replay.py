"""Compile delivered code as an isolated library and test it against the pinned JS oracle."""

import hashlib
import json
import shutil
import subprocess
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
APP = ROOT / "apps/todomvc"
DATA = ROOT / "research/stock"
RULES = (ROOT / "src/check.rs").read_text()
IDS = ("bulk", "footer", "route", "write")


def digest(data):
    return hashlib.sha256(data).hexdigest()


def read(path):
    return json.loads(path.read_bytes())


def save(path, data):
    tmp = path.with_suffix(".pending")
    tmp.write_text(json.dumps(data, indent=2, ensure_ascii=False) + "\n")
    tmp.replace(path)


def tree_hash(root):
    h = hashlib.sha256()
    for path in sorted(root.rglob("*")):
        if path.is_file():
            h.update(
                str(path.relative_to(root)).encode()
                + b"\0"
                + digest(path.read_bytes()).encode()
            )
    return h.hexdigest()


def policy(name):
    return RULES.split(f'const {name}: &str = r#"', 1)[1].split('"#;', 1)[0]


def verify(project, modules, tc, where):
    names = [j["id"] for j in read(project / "swarm.json")["jobs"]]
    if set(modules) != set(names):
        raise ValueError("module inventory")
    for value in modules.values():
        if not isinstance(value, str) or not 1 <= len(value.encode()) <= 512000:
            raise ValueError("bad source size")
    # Build modules without test files in scope. Execute only an independent test crate.
    with tempfile.TemporaryDirectory(dir=project.parent) as tmp:
        wd = Path(tmp).resolve()
        cmd = ["/usr/bin/sandbox-exec"]
        build = [
            *cmd,
            "-D",
            f"TC={tc}",
            "-D",
            f"OUT={wd}",
            "-p",
            policy("BUILD"),
            tc / "bin/rustc",
            "--sysroot",
            tc,
            "--edition=2021",
        ]

        def run(args, phase):
            env = {"PATH": "/usr/bin:/bin", "HOME": str(wd), "TMPDIR": str(wd)}
            with (where / (phase + ".log")).open("wb") as f:
                out = subprocess.run(
                    args,
                    cwd=wd,
                    check=False,
                    env=env,
                    stdout=f,
                    stderr=subprocess.STDOUT,
                    timeout=60,
                )
            if out.returncode:
                raise RuntimeError(phase)
            return (where / (phase + ".log")).read_text(errors="replace")

        for mod in names:
            (wd / f"{mod}.rs").write_text(modules[mod])
        (wd / "lib.rs").write_text(
            "#![forbid(unsafe_code)]\n" + "".join(f"pub mod {m};\n" for m in names)
        )
        run(
            [
                *build,
                "--crate-type=rlib",
                "--crate-name",
                "port",
                "lib.rs",
                "-o",
                "libport.rlib",
            ],
            "compile",
        )
        test = "#![forbid(unsafe_code)]\npub use port::*;\n"
        for prefix in ("tests", "holdout"):
            for m in names:
                src = (project / prefix / f"{m}.rs").read_text()
                test += f"mod {prefix}_{m} {{\n{src}\n}}\n"
        (wd / "check.rs").write_text(test)
        run(
            [
                *build,
                "--test",
                "check.rs",
                "--extern",
                "port=libport.rlib",
                "-o",
                "grade",
            ],
            "test_build",
        )
        output = run(
            [
                *cmd,
                "-D",
                f"BIN={wd / 'grade'}",
                "-p",
                policy("TEST"),
                wd / "grade",
                "--test-threads=1",
                "--include-ignored",
            ],
            "oracle",
        )
        passed = [
            s
            for s in output.splitlines()
            if s.startswith("test ") and s.endswith(" ... ok")
        ]
        if not all(
            any(s.startswith(f"test {p}_{m}::") for s in passed)
            for p in ("tests", "holdout")
            for m in names
        ):
            raise RuntimeError("incomplete test inventory")
        return len(passed)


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


def replay(rows):
    tc = Path(
        subprocess.check_output(
            ["rustup", "run", "stable", "rustc", "--print", "sysroot"], text=True
        ).strip()
    ).resolve()
    with tempfile.TemporaryDirectory() as d:
        tmp = Path(d).resolve()
        assert (
            exam(tmp / "exam")
            == "cf4984d0dffacc77bafa55f962c00bd2069e8b9b8d81bf50397b5b55ca6c70ff"
        )
        for r in rows:
            name = r["run"]
            values = read(DATA / "candidates" / (name + ".json"))
            mods = values["delivered"]
            raw = mods | values["raw"]
            for label, files in [("delivered", mods), ("raw", raw)]:
                if label == "raw" and not values["raw"]:
                    continue
                dest = tmp / (name + label)
                dest.mkdir()
                assert grade(tmp / "exam", files, tc, dest) == "passed", name
                review = quality(files, tc)
                for k in ("fmt", "clippy"):
                    col = k if label == "delivered" else "raw_" + k
                    assert str(review[k]) == r[col], (name, col, review[k])
            print(f"{name} passed 8 module tests and 1547 JS events")
