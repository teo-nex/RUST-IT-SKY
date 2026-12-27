"""Public synthetic dependency chains and deterministic CPython outputs."""

import inspect
import json
import random
from pathlib import Path

from reference import accounts, formula, rooms, routes


def samples():
    rng = random.Random(61073)
    book = [
        "put a 1 5 3;put b 2 6 4",
        "put a 1 2 2;put b 2 4 2;put c 1 4 4",
        "",
        "undo;del a",
        "put z 1 2 2;put z 1 2 3;undo;del z;undo",
        "put é 0 1 0;put b 0 1 0",
        "put bad １２ 30 1",
    ]
    money = [
        "k;a;b;1.10",
        '1;ab;d;-0.4\n2;a;"b;c";1.',
        "",
        ";;\r\n",
        'k;"a""b";c;3.01\rk;a;b;1',
        "z;中;🙂;1\r\n2;🙂;中;1.00",
        'a;b;c;"12',
        'a;"x\ny";z;1\r\nb;x;y;1',
    ]
    trains = [
        "t A Z 07:59 10",
        "a A C 08:00 20\nb C Z 08:27 1",
        "",
        "e A A 00:01 2",
        "a A B 08:00 1\nb B Z 08:07 2\nc A Z 23:59 25",
        "a A Z 00:00 1440 # overnight\na A Z 08:01 0",
        "a A 中 08:10 1\nb 中 Z 08:18 1\nc A Z 08:19 1",
    ]
    expr = [
        "1+2*3",
        "-5//2",
        "",
        "0",
        "()",
        "--4*+3",
        "-5%2",
        "5%-2",
        "5//-2",
        "3 * (12--1)",
        "3 * )",
        "中",
        "０",
        "1_000 + 03",
        "1__2",
        "1_",
        "1 2",
        "2(1)",
        "((4))",
        "1//0",
        "999999999*9",
        "7/2",
        "-(1+2)%(-4)",
        "8//-0",
        "1+-+(2)",
        "5 % -3 + 1",
    ]
    keys = [
        "a",
        "b",
        "中",
        "é",
        "c",
        "🙂",
        "z",
        "x",
        "k",
        "m",
        "k1",
        "k2",
        "k3",
        "k4",
        "n1",
        "n2",
    ]

    def expression(n):
        if not n:
            return rng.choice(
                ["0", "1", "-2", "+3", "(-7)", "456", "00_1", "9", "3", "12"]
            )
        return (
            "("
            + expression(n - 1)
            + rng.choice(["+", "-", "*", "//", "%"])
            + expression(n - 1)
            + ")"
        )

    for i in range(48):
        m = []
        b = []
        t = []
        for j in range(8 + i % 17):
            a, c = rng.sample(keys, 2)
            v = rng.choice(
                [
                    "1",
                    "3.20",
                    "-1.11",
                    "+12.",
                    "0.001",
                    "0.07",
                    "00.00",
                    "999999999.99",
                    "0",
                    "3x",
                    ".3",
                    "-0.09",
                ]
            )
            if j % 5 == 1:
                a = '"a;b"'
            m.append(f"{j % 13};{a}; {c} ;{v}")
            start = rng.randint(0, 20)
            b.append(
                rng.choice(
                    [f"put {c} {start} {start + rng.randint(1, 9)} {rng.randrange(10)}"]
                    * 7
                    + [f"del {a}", "undo"]
                )
            )
            src = rng.choice("AABCD")
            dst = rng.choice("BCDEZZ")
            t.append(
                f"{j % 9} {src} {dst} {rng.randrange(25):02}:{rng.randrange(61):02} {rng.randrange(180)}"
            )
        if i % 2 == 0:
            t += ["x A B 08:10 30", "z B Z 08:47 129", "s A Z 12:00 2"]
        trains.append("\n".join(t))
        money.append(rng.choice(["\n", "\r\n", "\r"]).join(m))
        book.append(";".join(b))
        expr.append(expression(1 + i % 4))
    return money, expr, trains, book


def specs():
    money, expr, trains, book = samples()
    cash = "Vec<(String,String,i64)>"
    return [
        (accounts.records, "Vec<Vec<String>>", money, []),
        (accounts.transfers, cash, money, ["records"]),
        (accounts.settle, cash, money, ["transfers"]),
        (formula.lex, "Vec<String>", expr, []),
        (formula.postfix, "Vec<String>", expr, ["lex"]),
        (formula.evaluate, "Option<i64>", expr, ["postfix"]),
        (routes.services, "Vec<(String,String,String,i64,i64)>", trains, []),
        (routes.arrivals, "Vec<(String,i64)>", trains, ["services"]),
        (routes.risk, "Vec<(String,i64)>", trains, ["arrivals"]),
        (rooms.bookings, "Vec<(i64,i64,String,i64)>", book, []),
        (rooms.shortlist, "Vec<(i64,Vec<String>)>", book, ["bookings"]),
        (rooms.occupancy, "(i64,i64,i64,i64)", book, ["bookings", "shortlist"]),
    ]


def literal(v):
    if isinstance(v, str):
        return json.dumps(v, ensure_ascii=False) + ".to_owned()"
    if isinstance(v, list):
        return "vec![" + ",".join(map(literal, v)) + "]"
    if isinstance(v, tuple):
        return "(" + ",".join(map(literal, v)) + ")"
    return str(v)


def normalize(s):
    return s.replace("×", "*").replace("÷", "//")


def generate(root, revise=False):
    for sub in ("inputs", "tests", "holdout"):
        (root / sub).mkdir(parents=True, exist_ok=True)
    jobs = []
    counts = {}
    for fn, ret, values, deps in specs():
        name = fn.__name__
        path = f"inputs/{name}.py"
        source = inspect.getsource(fn)
        changed = revise and name in ("lex", "postfix", "evaluate")
        if changed:
            values = values + [
                "-7÷3",
                "2×3+1",
                "(10-7)×-5",
                "1÷0",
                "6×2÷-5",
                "×",
                "10_0÷(-3)",
                "2×3×4",
            ]
            if name == "lex":
                source = source.replace(
                    "def lex(s):\n",
                    'def lex(s):\n    s = s.replace("×", "*").replace("÷", "//")\n',
                )
        (root / path).write_text(source)
        api = f"pub fn {name}(s: &str) -> {ret}"
        if deps:
            api += "; call " + ", ".join("crate::" + d + "::" + d for d in deps)
        jobs.append({"id": name, "api": api, "read": [path], "deps": deps})
        counts[name] = len(values) - 2
        for sub, items in [("tests", values[:2]), ("holdout", values[2:])]:
            checks = []
            for item in items:
                expected = fn(normalize(item) if changed else item)
                lit = literal(expected)
                if ret == "Option<i64>" and expected is not None:
                    lit = "Some(" + lit + ")"
                checks.append(
                    f"let expected: {ret}={lit}; assert_eq!(crate::{name}::{name}({json.dumps(item, ensure_ascii=False)}), expected);"
                )
            content = "#[test]\nfn oracle(){\n" + "\n".join(checks) + "\n}\n"
            assert len(content.encode()) < 512000
            (root / sub / f"{name}.rs").write_text(content)
    (root / "swarm.json").write_text(json.dumps({"jobs": jobs}, indent=2))
    (root / "counts.json").write_text(json.dumps(counts))


if __name__ == "__main__":
    import sys

    generate(Path(sys.argv[1]))
