"""Public synthetic Python reference routines, independently evaluated by CPython."""

import json
import random
from pathlib import Path
from textwrap import dedent


def cases():
    r = random.Random(61064)
    words = [
        "aB cdef",
        "Abc",
        "",
        "  a\tb\nc ",
        "ß",
        "é中a🙂e\u0301",
        "Straße 42",
        "x\0y",
        "   ",
        "A é 3A!",
        "00_1-a",
        "\n\r",
        "🙂🙂",
        "a-a",
        "１２_λ",
        "abcABC",
        "x_y_Z",
    ]
    words += [
        "".join(r.choices("aAbbc-_\t é中🙂1λ0", k=r.randrange(1, 38)))
        for _ in range(50)
    ]
    nums = [
        0,
        5,
        -1,
        1,
        -2,
        2,
        7,
        -7,
        31,
        -31,
        63,
        64,
        255,
        256,
        999,
        10000,
        -10000,
        100000,
        -100000,
    ] + [r.randint(-100000, 100000) for _ in range(48)]
    arrays = [
        [2, 1, 1, 3],
        [1, 2],
        [],
        [0],
        [1],
        [-1],
        [-3, -2, -1],
        [4, 4, 4],
        [1, 1, 1, 2, 2, 1],
        [0, 2, 0, -1],
        [9, 1, 6, -5, 6],
        [1, -1] * 6,
        [-2147483648, 2147483647],
        [-2147483648, -2147483648],
        [2147483647, 2147483647, 0],
    ]
    arrays += [
        [r.randint(-10, 10) for _ in range(r.randrange(1, 31))] for _ in range(52)
    ]

    def task(name, typ, body):
        inp, ret = typ
        data = {"a": arrays, "s": words, "n": nums}[inp]
        arg = {"a": "a: &[i32]", "s": "s: &str", "n": "n: i64"}[inp]
        out = {
            "v": "Vec<i32>",
            "i": "i64",
            "s": "String",
            "b": "bool",
            "u": "usize",
            "w": "Vec<i64>",
        }[ret]
        source = f"def {name}({inp}):\n" + "".join(
            "    " + line + "\n" for line in dedent(body).strip().splitlines()
        )
        ns = {}
        exec(source, ns)  # noqa: S102 - in-file constant CPython references only
        api = f"pub fn {name}({arg}) -> {out}"
        if inp == "n":
            api += " for -100000..=100000"
        if inp == "a":
            api += " for 0..=32 elements, full i32 range"

        def lit(x, expected=False):
            if isinstance(x, str):
                return json.dumps(x, ensure_ascii=False).replace("\\u0000", "\\0")
            if isinstance(x, list):
                return ("vec!" if expected else "&") + str(x)
            return str(x).lower()

        def test(items):
            return (
                "#[test]\nfn oracle() {\n"
                + "".join(
                    f"    assert_eq!(crate::{name}::{name}({lit(x)}), {lit(ns[name](x), True)});\n"
                    for x in items
                )
                + "}\n"
            )

        return name, source, api, test(data[:2]), test(data[2:]), len(data) - 2

    # The paired panel includes all three input families and nontrivial boundaries.
    yield task(
        "first_pair",
        "au",
        "return next((i for i in range(1,len(a)) if a[i-1]==a[i]),len(a))",
    )
    yield task(
        "run_lengths",
        "av",
        """
        out=[]
        for i,x in enumerate(a):
            if i and x==a[i-1]: out[-1]+=1
            else: out.append(1)
        return out""",
    )
    yield task("peak_span", "ai", "return max(a)-min(a) if a else 0")
    yield task("floor_bucket", "ni", "return n//17")
    yield task("center_cut", "ss", 'return s[(len(s)-1)//2:len(s)//2+1] if s else ""')
    yield task(
        "ascii_tag",
        "ss",
        'return "".join(c.lower() if "A"<=c<="Z" else c for c in s if c.isascii() and c.isalnum())',
    )
    yield task(
        "zig_sum", "ai", "return sum(x if i%2==0 else -x for i,x in enumerate(a))"
    )
    yield task("pair_deltas", "aw", "return [y-x for x,y in zip(a,a[1:])]")
    for name, typ, body in [
        ("distinct", "av", "return list(dict.fromkeys(a))"),
        ("positive", "av", "return [v for v in a if v>0]"),
        ("reverse_tail", "av", "return list(a[:1])+list(a[:0:-1])"),
        ("local_peaks", "au", "return sum(x<y>z for x,y,z in zip(a,a[1:],a[2:]))"),
        (
            "last_zero",
            "ai",
            "return next((i for i in reversed(range(len(a))) if not a[i]),-1)",
        ),
        ("monotone", "ab", "return all(x<=y for x,y in zip(a,a[1:]))"),
        ("symmetry", "ab", "return a==a[::-1]"),
        ("sorted_unique", "av", "return sorted(set(a))"),
        ("median_low", "ai", "return sorted(a)[(len(a)-1)//2] if a else 0"),
        (
            "argmin_last",
            "au",
            "return max((i for i,x in enumerate(a) if x==min(a)),default=0)",
        ),
        ("zero_crossings", "au", "return sum((x<0)!=(y<0) for x,y in zip(a,a[1:]))"),
        ("running_max", "av", "return [max(a[:i+1]) for i in range(len(a))]"),
        (
            "reverse_pairs",
            "av",
            "return [x for i in range(0,len(a),2) for x in reversed(a[i:i+2])]",
        ),
        ("interleave", "av", "return list(a[::2])+list(a[1::2])"),
        ("prefix_sums", "aw", "return [sum(a[:i]) for i in range(len(a)+1)]"),
        ("rotate_right", "av", "return list(a[-1:])+list(a[:-1])"),
        ("top_three", "av", "return sorted(a,reverse=True)[:3]"),
        ("signs", "av", "return [(x>0)-(x<0) for x in a]"),
        (
            "inversions",
            "au",
            "return sum(x>y for i,x in enumerate(a) for y in a[i+1:])",
        ),
        (
            "shortest_gap",
            "ai",
            "return min((abs(y-x) for x,y in zip(a,a[1:])),default=0)",
        ),
        (
            "longest_streak",
            "au",
            """
         best=current=0
         for x in a:
             current=current+1 if x>0 else 0
             best=max(best,current)
         return best""",
        ),
        ("stable_partition", "av", "return sorted(a,key=lambda x:x<0)"),
        (
            "compress_runs",
            "av",
            "return [x for i,x in enumerate(a) if not i or x!=a[i-1]]",
        ),
        ("backwards", "ss", "return s[::-1]"),
        ("last_two", "ss", "return s[-2:]"),
        ("word_count", "su", "return len(s.split())"),
        ("compact_space", "ss", 'return " ".join(s.split())'),
        ("ascii_digits", "ss", 'return "".join(c for c in s if "0"<=c<="9")'),
        ("unique_chars", "ss", 'return "".join(dict.fromkeys(s))'),
        ("reverse_words", "ss", 'return " ".join(reversed(s.split()))'),
        ("strip_edges", "ss", 'return s.strip(" _-")'),
        ("escape_tabs", "ss", 'return s.replace(chr(9),"\\\\t")'),
        ("kebab", "ss", 'return "-".join(s.lower().replace("_"," ").split())'),
        ("mirror", "sb", "return s==s[::-1]"),
        ("codepoint_sum", "si", "return sum(map(ord,s))"),
        ("longest_word", "ss", 'return max(s.split(),key=len,default="")'),
        (
            "first_repeat",
            "ss",
            'return next((c for i,c in enumerate(s) if c in s[:i]),"")',
        ),
        ("initials", "ss", 'return "".join(w[0] for w in s.split())'),
        ("rotate_text", "ss", "return s[1:]+s[:1]"),
        (
            "remove_vowels",
            "ss",
            'return "".join(c for c in s if c not in "aeiouAEIOU")',
        ),
        ("upper_words", "ss", 'return " ".join(x.upper() for x in s.split())'),
        ("drop_middle", "ss", "return s[:len(s)//2]+s[len(s)//2+1:]"),
        ("mod_hour", "ni", "return n%24"),
        ("ceil_pages", "ni", "return -(-n//31)"),
        ("digit_sum", "ni", "return sum(int(c) for c in str(abs(n)))"),
        ("is_square", "nb", "return n>=0 and int(n**0.5)**2==n"),
        ("balanced_mod", "ni", "return (n+180)%360-180"),
        ("triangular", "ni", "return n*(n+1)//2"),
        ("binary_weight", "ni", "return abs(n).bit_count()"),
        ("round_even", "ni", "return round(n/8)"),
        (
            "roman_unit",
            "ns",
            'return ["","I","II","III","IV","V","VI","VII","VIII","IX"][abs(n)%10]',
        ),
        ("clock_text", "ns", 'return f"{n//60%24:02d}:{n%60:02d}"'),
        ("reverse_decimal", "ni", "return int(str(abs(n))[::-1])*(-1 if n<0 else 1)"),
        ("is_leap", "nb", "return n%4==0 and (n%100!=0 or n%400==0)"),
        (
            "base_three",
            "ns",
            '''
          x=abs(n)
          out=""
          while x:
              out=str(x%3)+out
              x//=3
          return out or "0"''',
        ),
        ("collatz_step", "ni", "return 3*n+1 if n%2 else n//2"),
    ]:
        yield task(name, typ, body)


def generate(root, n):
    all_tasks = list(cases())
    assert len({t[0] for t in all_tasks}) == len(all_tasks) == 64, len(all_tasks)
    for folder in ("inputs", "tests", "holdout"):
        (root / folder).mkdir(exist_ok=True, parents=True)
    jobs = []
    counts = {}
    for name, source, api, visible, hidden, count in all_tasks[:n]:
        path = f"inputs/{name}.py"
        (root / path).write_text(source)
        (root / "tests" / f"{name}.rs").write_text(visible)
        (root / "holdout" / f"{name}.rs").write_text(hidden)
        jobs.append({"id": name, "read": [path], "api": api})
        counts[name] = count
    (root / "swarm.json").write_text(json.dumps({"jobs": jobs}, indent=2))
    (root / "counts.json").write_text(json.dumps(counts))


if __name__ == "__main__":
    import sys

    generate(Path(sys.argv[1]), int(sys.argv[2]))
