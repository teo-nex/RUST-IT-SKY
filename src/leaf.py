"""Conservative compiler for single-return Python leaves. No source execution."""

import ast
import json
import re
import warnings

LO, HI = -(2**63), 2**63 - 1
# Python str.split also treats ASCII information separators as whitespace.
WORDS = r"input.split(|c: char| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)).filter(|word| !word.is_empty())"
BUILTINS = {
    "min",
    "max",
    "sum",
    "abs",
    "list",
    "len",
    "sorted",
    "ord",
    "map",
    "reversed",
    "dict",
    "all",
    "any",
    "zip",
}
SIGNATURE = re.compile(
    r"pub fn ([a-z][a-z0-9_]*)\(([a-z][a-z0-9_]*):\s*(&str|&\[i32\]|i64)\)\s*->\s*(i64|usize|bool|String|Vec<i32>|Vec<i64>)"
    r"(?: for (-?\d+)\.\.=(\d+)( elements, full i32 range)?)?"
)


def require(ok):
    if not ok:
        raise ValueError


def named(node, name):
    return isinstance(node, ast.Name) and node.id == name


def call(node, name, count=1):
    return (
        isinstance(node, ast.Call)
        and named(node.func, name)
        and len(node.args) == count
        and not node.keywords
    )


def method(node, name, count):
    return (
        isinstance(node, ast.Call)
        and isinstance(node.func, ast.Attribute)
        and node.func.attr == name
        and len(node.args) == count
        and not node.keywords
    )


def literal(node):
    if isinstance(node, ast.UnaryOp) and isinstance(node.op, ast.USub):
        return -literal(node.operand)
    require(
        isinstance(node, ast.Constant) and type(node.value) is int and node.value <= HI
    )
    return node.value


def string(node):
    require(isinstance(node, ast.Constant) and type(node.value) is str)
    # This subset accepts printable literals with identical Rust/Python escapes.
    require(node.value.isascii() and node.value.isprintable())
    return json.dumps(node.value)


def interval(code, low, high):
    require(LO <= low <= high <= HI)
    return code, low, high


def number(node, variables):
    if isinstance(node, ast.Name):
        return variables[node.id]
    if isinstance(node, ast.UnaryOp) and isinstance(node.op, ast.USub):
        x, l, h = number(node.operand, variables)
        return interval(f"-({x})", -h, -l)
    if call(node, "abs"):
        x, l, h = number(node.args[0], variables)
        return interval(f"({x}).abs()", 0, max(abs(l), abs(h)))
    if isinstance(node, ast.BinOp):
        x, a, b = number(node.left, variables)
        y, c, d = number(node.right, variables)
        if isinstance(node.op, ast.Add):
            return interval(f"({x}) + ({y})", a + c, b + d)
        if isinstance(node.op, ast.Sub):
            return interval(f"({x}) - ({y})", a - d, b - c)
        if isinstance(node.op, ast.Mult):
            values = [a * c, b * c, a * d, b * d]
            return interval(f"({x}) * ({y})", min(values), max(values))
        require(c == d and c > 0)
        if isinstance(node.op, ast.FloorDiv):
            return interval(f"({x}).div_euclid({y})", a // c, b // c)
        if isinstance(node.op, ast.Mod):
            return interval(f"({x}).rem_euclid({y})", 0, c - 1)
        raise ValueError
    v = literal(node)
    return interval(str(v), v, v)


def predicate(node, variables):
    if isinstance(node, ast.BoolOp):
        op = " && " if isinstance(node.op, ast.And) else " || "
        return "(" + op.join(predicate(v, variables) for v in node.values) + ")"
    require(isinstance(node, ast.Compare) and len(node.ops) == 1)
    op = {
        ast.Eq: "==",
        ast.NotEq: "!=",
        ast.Lt: "<",
        ast.LtE: "<=",
        ast.Gt: ">",
        ast.GtE: ">=",
    }[type(node.ops[0])]
    x = number(node.left, variables)[0]
    y = number(node.comparators[0], variables)[0]
    return f"({x}) {op} ({y})"


def sliced(node, arg, chars):
    it = "input.chars()" if chars else "input.iter().copied()"
    if named(node, arg):
        return it
    require(
        isinstance(node, ast.Subscript)
        and named(node.value, arg)
        and isinstance(node.slice, ast.Slice)
    )
    sl = node.slice
    step = literal(sl.step) if sl.step else 1
    if step == -1:
        require(sl.lower is None and sl.upper is None)
        return it + ".rev()"
    require(1 <= step <= 1000000)
    size = "input.chars().count()" if chars else "input.len()"

    def bound(n):
        k = literal(n)
        require(abs(k) <= 1000000)
        return str(k) if k >= 0 else f"{size}.saturating_sub({-k})"

    if sl.upper:
        it += f".take({bound(sl.upper)})"
    if sl.lower:
        it += f".skip({bound(sl.lower)})"
    if step > 1:
        it += f".step_by({step})"
    return it


def words(node, arg):
    if call(node, "reversed"):
        return words(node.args[0], arg) + ".rev()"
    require(method(node, "split", 0) and named(node.func.value, arg))
    return WORDS


def generator(node):
    require(
        isinstance(node, (ast.GeneratorExp, ast.ListComp)) and len(node.generators) == 1
    )
    g = node.generators[0]
    require(not g.is_async)
    return g


def text(node, arg, out):
    if out == "usize" and call(node, "len"):
        return (
            sliced(node.args[0], arg, True)
            if named(node.args[0], arg)
            else words(node.args[0], arg)
        ) + ".count()"
    if out == "i64" and call(node, "sum"):
        value = node.args[0]
        require(call(value, "map", 2) and named(value.args[0], "ord"))
        return (
            sliced(value.args[1], arg, True)
            + ".map(|ch| i64::from(u32::from(ch))).sum()"
        )
    require(out == "String")
    if isinstance(node, ast.BinOp) and isinstance(node.op, ast.Add):
        return f"{sliced(node.left, arg, True)}.chain({sliced(node.right, arg, True)}).collect()"
    if not method(node, "join", 1):
        return sliced(node, arg, True) + ".collect()"
    sep = string(node.func.value)
    items = node.args[0]
    if sep == '""' and method(items, "fromkeys", 1) and named(items.func.value, "dict"):
        it = sliced(items.args[0], arg, True)
        return f"let mut seen = std::collections::HashSet::new(); {it}.filter(|c|seen.insert(*c)).collect()"
    if isinstance(items, (ast.GeneratorExp, ast.ListComp)):
        g = generator(items)
        require(isinstance(g.target, ast.Name) and sep == '""')
        var = g.target.id
        if (
            isinstance(items.elt, ast.Subscript)
            and named(items.elt.value, var)
            and literal(items.elt.slice) == 0
            and not g.ifs
        ):
            return (
                words(g.iter, arg) + ".filter_map(|word|word.chars().next()).collect()"
            )
        require(named(items.elt, var))
        it = sliced(g.iter, arg, True)
        for cond in g.ifs:
            require(
                isinstance(cond, ast.Compare)
                and len(cond.ops) == 1
                and named(cond.left, var)
            )
            neg = {ast.In: "", ast.NotIn: "!"}[type(cond.ops[0])]
            it += f".filter(|c| {neg}{string(cond.comparators[0])}.contains(*c))"
        return it + ".collect()"
    return f"{words(items, arg)}.collect::<Vec<_>>().join({sep})"


def grouped_sequence(node, arg):
    """Lower prefix extrema and fixed-width chunks to single iterator passes."""
    require(isinstance(node, ast.ListComp) and 1 <= len(node.generators) <= 2)
    require(
        all(
            not g.is_async and not g.ifs and isinstance(g.target, ast.Name)
            for g in node.generators
        )
    )
    first = node.generators[0]
    index = first.target.id
    require(index != arg and index not in BUILTINS)

    def length(x):
        return call(x, "len") and named(x.args[0], arg)

    def plus(x):
        require(
            isinstance(x, ast.BinOp)
            and isinstance(x.op, ast.Add)
            and named(x.left, index)
        )
        return literal(x.right)

    def section(x):
        require(
            isinstance(x, ast.Subscript)
            and named(x.value, arg)
            and isinstance(x.slice, ast.Slice)
            and x.slice.step is None
        )
        return x.slice

    if len(node.generators) == 1:
        require(call(first.iter, "range") and length(first.iter.args[0]))
        require(call(node.elt, "max") or call(node.elt, "min"))
        bound = section(node.elt.args[0])
        require(bound.lower is None and plus(bound.upper) == 1)
        op = node.elt.func.id
        seed = "i32::MIN" if op == "max" else "i32::MAX"
        return f"input.iter().scan({seed}, |prev,&item| {{ *prev=(*prev).{op}(item); Some(*prev) }}).collect()"
    require(
        call(first.iter, "range", 3)
        and literal(first.iter.args[0]) == 0
        and length(first.iter.args[1])
    )
    width = literal(first.iter.args[2])
    second = node.generators[1]
    require(named(node.elt, second.target.id) and 1 <= width <= 1000000)
    require(call(second.iter, "reversed"))
    block = section(second.iter.args[0])
    require(named(block.lower, index) and plus(block.upper) == width)
    return (
        f"input.chunks({width}).flat_map(|chunk|chunk.iter().rev().copied()).collect()"
    )


def array(node, arg, out):
    if (
        out == "Vec<i32>"
        and isinstance(node, ast.ListComp)
        and isinstance(node.generators[0].iter, ast.Call)
        and named(node.generators[0].iter.func, "range")
    ):
        return grouped_sequence(node, arg)

    if out == "usize" and call(node, "len") and named(node.args[0], arg):
        return "input.len()"
    if (
        out == "Vec<i32>"
        and isinstance(node, ast.BinOp)
        and isinstance(node.op, ast.Add)
    ):
        require(call(node.left, "list") and call(node.right, "list"))
        return f"{sliced(node.left.args[0], arg, False)}.chain({sliced(node.right.args[0], arg, False)}).collect()"
    if out == "Vec<i32>" and not isinstance(node, ast.ListComp):
        if call(node, "list"):
            node = node.args[0]
        if method(node, "fromkeys", 1) and named(node.func.value, "dict"):
            it = sliced(node.args[0], arg, False)
            return f"let mut seen = std::collections::HashSet::new(); {it}.filter(|x|seen.insert(*x)).collect()"
        return sliced(node, arg, False) + ".collect()"
    if out == "i64" and isinstance(node, ast.IfExp) and named(node.test, arg):
        empty = literal(node.orelse)
        extrema = {
            key: (
                f'i64::from(*input.iter().{key}().expect("nonempty"))',
                -(2**31),
                2**31 - 1,
            )
            for key in ("min", "max")
        }

        class Extremes(ast.NodeTransformer):
            def visit_Call(self, n):
                require((call(n, "min") or call(n, "max")) and named(n.args[0], arg))
                return ast.Name(id=n.func.id)

            def visit_Name(self, n):
                raise ValueError

        expr = number(Extremes().visit(node.body), extrema)[0]
        return f"if input.is_empty() {{ {empty} }} else {{ {expr} }}"
    inner = node.args[0] if any(call(node, k) for k in ("sum", "all", "any")) else node
    g = generator(inner)
    if isinstance(g.target, ast.Tuple):
        require(
            call(g.iter, "zip", 2)
            and len(g.target.elts) == 2
            and all(isinstance(v, ast.Name) for v in g.target.elts)
        )
        names = [v.id for v in g.target.elts]
        require(len(set(names)) == 2)
        it = f"{sliced(g.iter.args[0], arg, False)}.zip({sliced(g.iter.args[1], arg, False)})"
        pattern = "(x,y)"
    else:
        require(isinstance(g.target, ast.Name))
        names = [g.target.id]
        it = sliced(g.iter, arg, False)
        pattern = "x"
    require(not BUILTINS.intersection(names))
    env = {
        name: (f"i64::from({v})", -(2**31), 2**31 - 1) for name, v in zip(names, "xy")
    }
    for test in g.ifs:
        it += f".filter(|&{pattern}| {predicate(test, env)})"
    if isinstance(node, ast.ListComp):
        if out == "Vec<i32>":
            require(len(names) == 1 and named(inner.elt, names[0]))
            return it + ".collect()"
        require(out == "Vec<i64>")
        return it + f".map(|{pattern}|{number(inner.elt, env)[0]}).collect()"
    pred = predicate(inner.elt, env)
    if out == "bool" and (call(node, "all") or call(node, "any")):
        return it + f".{node.func.id}(|{pattern}| {pred})"
    require(out == "usize" and call(node, "sum"))
    return it + f".filter(|&{pattern}| {pred}).count()"


def translate(api, source):
    match = SIGNATURE.fullmatch(api.strip())
    require(match)
    name, _, typ, out, low, high, items = match.groups()
    tree = ast.parse(source)
    require(len(tree.body) == 1 and sum(1 for _ in ast.walk(tree)) <= 120)
    f = tree.body[0]
    require(
        isinstance(f, ast.FunctionDef)
        and f.name == name
        and not f.decorator_list
        and not f.returns
    )
    a = f.args
    require(
        len(a.args) == 1
        and not (
            a.args[0].annotation
            or a.kwonlyargs
            or a.posonlyargs
            or a.defaults
            or a.kwarg
            or a.vararg
        )
    )
    require(len(f.body) == 1 and isinstance(f.body[0], ast.Return))
    arg = a.args[0].arg
    require(arg not in BUILTINS and name not in BUILTINS)
    expr = f.body[0].value
    if typ == "i64":
        require(not items)
        lo, hi = (int(low), int(high)) if low else (LO, HI)
        env = {arg: interval("input", lo, hi)}
        require(out in ("i64", "bool"))
        body = predicate(expr, env) if out == "bool" else number(expr, env)[0]
        if out == "bool" and isinstance(expr, ast.BoolOp):
            body = body[1:-1]
    elif typ == "&str":
        body = text(expr, arg, out)
    else:
        body = array(expr, arg, out)
    return f"pub fn {name}(input: {typ}) -> {out} {{ {body} }}\n"


if __name__ == "__main__":
    warnings.simplefilter("error")
    results = {}
    with open("sources.json", encoding="utf-8") as file:
        for module, (api, source) in json.load(file).items():
            try:
                results[module] = translate(api, source)
            except (
                ValueError,
                TypeError,
                KeyError,
                AttributeError,
                SyntaxError,
                RecursionError,
                Warning,
            ):
                continue
    print(json.dumps(results))
