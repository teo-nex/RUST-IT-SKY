"""Four additional CPython oracles, disjoint from the paired panel."""

import json
import random
from textwrap import dedent


def generate(root):
    rng = random.Random(61065)
    arrays = [
        [1, -1, 2],
        [],
        [0],
        [1],
        [2, 2, 2, 2],
        [-9, -1, -9],
        [2147483647, -2147483648, 2147483647],
    ]
    arrays += [
        [rng.randint(-20, 20) for _ in range(rng.randrange(2, 50))] for _ in range(60)
    ]
    rows = ["x,y", 'a,"b,c",d', "", '""', '"a""b",é🙂', ",,,", "a,", '"a",""', "A,,B"]
    paths = [
        "a/b/../c",
        "/x/../y",
        "",
        "///",
        "..",
        "a/../../b",
        "../..",
        "/../../tmp",
        "a//.//b",
        "./ ./..",
        "/.",
    ]
    for _ in range(64):
        paths.append(
            "/".join(
                rng.choices(
                    ["", "..", ".", "abc", "x", "柱", " ...", "é"],
                    k=rng.randrange(1, 12),
                )
            )
        )
        fields = [
            "".join(rng.choices('a,"中ß🙂 1', k=rng.randrange(8)))
            for _ in range(rng.randrange(1, 8))
        ]
        rows.append(",".join('"' + x.replace('"', '""') + '"' for x in fields))
    jobs = []
    counts = {}
    for folder in ("inputs", "tests", "holdout"):
        (root / folder).mkdir(exist_ok=True, parents=True)

    def add(name, api, src, values):
        src = dedent(src).strip() + "\n"
        ns = {}
        exec(src, ns)  # noqa: S102 - in-file constant CPython references only

        def lit(x):
            if isinstance(x, str):
                return json.dumps(x, ensure_ascii=False)
            if isinstance(x, list):
                return "&" + str(x)
            return str(x)

        def test(xs):
            return (
                "#[test]\nfn oracle(){\n"
                + "".join(
                    f"assert_eq!(crate::{name}::{name}({lit(x)}),{lit(ns[name](x))});\n"
                    for x in xs
                )
                + "}\n"
            )

        path = f"inputs/{name}.py"
        (root / path).write_text(src)
        (root / "tests" / f"{name}.rs").write_text(test(values[:2]))
        (root / "holdout" / f"{name}.rs").write_text(test(values[2:]))
        jobs.append({"id": name, "read": [path], "api": f"pub fn {name}{api}"})
        counts[name] = len(values) - 2

    add(
        "lexical_path",
        "(s: &str) -> String. Lexical only, no filesystem.",
        """
        def lexical_path(s):
            absolute=s.startswith("/")
            parts=[]
            for x in s.split("/"):
                if x in ("","."):continue
                if x==".." and parts and parts[-1]!="..":
                    parts.pop()
                elif not (absolute and x==".."):
                    parts.append(x)
            return (("/" if absolute else "")+"/".join(parts)) or "."
    """,
        paths,
    )
    add(
        "field_count",
        "(s: &str) -> usize. Count CSV fields matching this scanner.",
        """
        def field_count(s):
            if not s:return 0
            quoted=False
            n=1
            i=0
            while i<len(s):
                if s[i]=='"':
                    if quoted and s[i+1:i+2]=='"':i+=1
                    else:quoted=not quoted
                elif s[i]==',' and not quoted:n+=1
                i+=1
            return n
    """,
        rows,
    )
    add(
        "max_ring",
        "(a: &[i32]) -> i64. Length up to 64. Use linear time.",
        """
        def max_ring(a):
            if not a:return 0
            total=best=worst=hi=lo=a[0]
            for x in a[1:]:
                hi=max(x,x+hi)
                lo=min(x,x+lo)
                total+=x
                best=max(best,hi)
                worst=min(worst,lo)
            return best if best<0 else max(best,total-worst)
    """,
        arrays,
    )
    add(
        "nearest_span",
        "(a: &[i32]) -> usize. Length up to 64. O(n) monotonic deque.",
        """
        def nearest_span(a):
            from collections import deque
            q=deque([(0,0)])
            total=0
            best=len(a)+1
            for i,x in enumerate(a,1):
                total+=x
                while q and total-q[0][1]>=17:
                    best=min(best,i-q.popleft()[0])
                while q and q[-1][1]>=total:q.pop()
                q.append((i,total))
            return best if best<=len(a) else 0
    """,
        arrays,
    )
    (root / "swarm.json").write_text(json.dumps({"jobs": jobs}, indent=2))
    (root / "counts.json").write_text(json.dumps(counts))
