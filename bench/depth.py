"""Measure one non-cumulative, behavior-changing edit per chain and depth."""

import argparse
import contextlib
import fcntl
import inspect
import json
import os
import subprocess
from pathlib import Path

import heavy
from run import different_fixture

# Each source rewrite is applied once to an in-repository CPython reference.
CHANGES = {
    "first": {
        "records": ('elif ch == ";":', 'elif ch in ";|":'),
        "lex": (
            "def lex(s):",
            'def lex(s):\n    s = s.replace("−", "-").replace(":", "//")',
        ),
        "services": (
            "if len(depart) != 5",
            'if len(depart) == 4 and depart[1] == ":":\n            depart = "0" + depart\n        if len(depart) != 5',
        ),
        "bookings": (
            'if parts == ["undo"] and undo:',
            'if parts == ["reset"]:\n            active.clear()\n            undo.clear()\n        elif parts == ["undo"] and undo:',
        ),
    },
    "middle": {
        "transfers": (
            "sign = -1",
            'value = value.replace(",", ".")\n        sign = -1',
        ),
        "postfix": (
            "for tok in lex(s):",
            'tokens = lex(s)\n    expanded = []\n    for tok in tokens:\n        if tok == "(" and expanded and (expanded[-1].isdigit() or expanded[-1] == ")"):\n            expanded.append("*")\n        expanded.append(tok)\n    for tok in expanded:',
        ),
        "arrivals": (
            '0 if u == "A" else 7',
            '0 if u == "A" else (15 if t % 1440 >= 1080 else 7)',
        ),
        "shortlist": (
            "j = bisect_right(ends, start)",
            "j = bisect_right(ends, start - 1)",
        ),
    },
    "last": {
        "settle": (
            "return result",
            "return sorted(result, key=lambda x: (-x[2], x[0], x[1]))",
        ),
        "evaluate": ("abs(result) > 10**9", "abs(result) > 100_000"),
        "risk": ("else time - normal", "else ((time - normal + 4) // 5) * 5"),
        "occupancy": (
            "gap = max(gap, a - last)",
            "if a - last >= 5:\n                    gap = max(gap, a - last)",
        ),
    },
}
EXTRA = [
    [
        "1|甲|b|1.90",
        '1|"a|b"|c|7.05\r\n2|c|z|2.4',
        "a;x;y;1,20",
        "a;z;x;3\nb;y;x;3",
        "k;a;b;4,5\nk;z;x;1",
        "m;a;b;2.4\nn;z;b;2.4",
    ],
    [
        "−7:3",
        "9:−4",
        "7:0",
        "2(3+4)",
        "(2+3)(4-1)",
        "-2(-3)",
        "1000*1000",
        "100000+1",
        "-100000-1",
        "1000*100",
    ],
    [
        "t A Z 8:00 20",
        "a A C 8:02 12\nb C Z 8:27 1",
        "a A C 18:02 10\nb C Z 18:23 4\nc A Z 19:00 2",
        "a A Z 08:15 6\nb A Z 08:17 5",
        "h A C 17:00 60\nj C Z 18:07 1",
    ],
    [
        "put a 1 4 5;reset;undo",
        "put a 1 4 5;reset;put b 6 10 7",
        "put a 0 3 6;put b 3 6 8",
        "put a 1 4 5;put b 6 10 7",
        "put a 0 1 3;reset;put b 2 4 6;undo;undo",
        "put a 0 1 2;put b 6 7 3",
    ],
]


def changes(stage):
    ns = {}
    files = {}
    counts = {}
    for i, (ref, ret, values, _) in enumerate(heavy.specs()):
        name = ref.__name__
        source = inspect.getsource(ref)
        if name in CHANGES[stage]:
            old, new = CHANGES[stage][name]
            assert source.count(old) == 1, name
            source = source.replace(old, new)
            files[f"inputs/{name}.py"] = source
        # The workspace being tested supplies no executable input.
        exec(source, ns)  # noqa: S102 - constants from these four reference modules only
        fn = ns[name]
        assert all(fn(v) == ref(v) for v in values[:2]), name
        checks = []
        changed = 0
        for v in values[2:] + EXTRA[i // 3]:
            expected = fn(v)
            changed += expected != ref(v)
            lit = heavy.literal(expected)
            if ret == "Option<i64>" and expected is not None:
                lit = "Some(" + lit + ")"
            checks.append(
                f"let expected: {ret}={lit}; assert_eq!(crate::{name}::{name}({json.dumps(v, ensure_ascii=False)}), expected);"
            )
        counts[name] = {"changed": changed, "tested": len(checks)}
        files[f"holdout/{name}.rs"] = (
            "#[test]\nfn oracle(){\n" + "\n".join(checks) + "\n}\n"
        )
    assert all(counts[k]["changed"] for k in CHANGES[stage]), counts
    return files, counts


@contextlib.contextmanager
def temporary_edits(root, patch):
    restore = {}
    try:
        for path, text in patch.items():
            f = root / path
            restore[f] = f.read_bytes()
            f.write_text(text)
        yield
    finally:
        for f, prior in restore.items():
            f.write_bytes(prior)


def measure(root, stage, mode, budget, label, exe):
    if not label.isidentifier():
        raise ValueError(label)
    patch, _ = changes(stage)
    with (root / ".depth.lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        if changed := different_fixture("heavy", root):
            raise ValueError(changed)
        with (root / (label + ".log")).open("x") as log, temporary_edits(root, patch):
            p = subprocess.run(
                [
                    str(exe),
                    "run",
                    "--deps",
                    mode,
                    "--jobs",
                    "4",
                    "--pack",
                    "1",
                    "--budget",
                    str(budget),
                ],
                cwd=root,
                stdout=log,
                stderr=subprocess.STDOUT,
                check=False,
            )
        if changed := different_fixture("heavy", root):
            raise ValueError(changed)
    return p.returncode


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("stage", choices=list(CHANGES))
    parser.add_argument("root", type=Path)
    parser.add_argument("--deps", required=True, choices=["full", "api"])
    parser.add_argument("--budget", type=int, default=0)
    parser.add_argument("--label", required=True)
    parser.add_argument(
        "--bin", type=Path, default=Path.home() / ".local/bin/sky-swarm"
    )
    args = parser.parse_args()
    os.umask(0o077)
    return measure(
        args.root.resolve(),
        args.stage,
        args.deps,
        args.budget,
        args.label,
        args.bin.resolve(),
    )


if __name__ == "__main__":
    raise SystemExit(main())
