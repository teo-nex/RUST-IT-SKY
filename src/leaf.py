"""Conservative compiler for single-return Python leaves. No source execution."""

import ast
import json
import re
import warnings

LO, HI = -(2**63), 2**63 - 1
# Python str.split also treats ASCII information separators as whitespace.
WORDS = r"input.split(|c: char| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)).filter(|word| !word.is_empty())"
BUILTINS = {
    "enumerate",
    "int",
    "str",
    "set",
    "range",
    "next",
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


def boolean(node):
    # Python and/or can return operands, which are not necessarily booleans.
    if isinstance(node, ast.BoolOp):
        return all(boolean(v) for v in node.values)
    return isinstance(node, ast.Compare) or (
        isinstance(node, ast.UnaryOp) and isinstance(node.op, ast.Not)
    )


def number(node, variables):
    if boolean(node):
        return interval(f"i64::from({predicate(node, variables)})", 0, 1)
    require(not isinstance(node, ast.BoolOp))
    if isinstance(node, ast.Name):
        return variables[node.id]
    if isinstance(node, ast.UnaryOp) and isinstance(node.op, ast.USub):
        x, l, h = number(node.operand, variables)
        return interval(f"-({x})", -h, -l)
    if call(node, "abs"):
        x, l, h = number(node.args[0], variables)
        return interval(f"({x}).abs()", 0, max(abs(l), abs(h)))
    if isinstance(node, ast.IfExp):
        test = predicate(node.test, variables)
        yes, a, b = number(node.body, variables)
        no, c, d = number(node.orelse, variables)
        return interval(f"if {test} {{ {yes} }} else {{ {no} }}", min(a, c), max(b, d))
    if call(node, "max", 2) or call(node, "min", 2):
        x, a, b = number(node.args[0], variables)
        y, c, d = number(node.args[1], variables)
        op = max if node.func.id == "max" else min
        return interval(f"i64::{node.func.id}({x}, {y})", op(a, c), op(b, d))
    if method(node, "bit_count", 0):
        x, lo, hi = number(node.func.value, variables)
        require(lo >= 0)
        return interval(f"i64::from(({x}).count_ones())", 0, hi.bit_length())
    if call(node, "int"):
        # A reversed sequence of decimal digits is still a nonnegative integer.
        # Reject unproven parse safety, including the 19-digit boundary.
        view = node.args[0]
        require(isinstance(view, ast.Subscript) and call(view.value, "str"))
        sl = view.slice
        require(
            isinstance(sl, ast.Slice)
            and sl.lower is None
            and sl.upper is None
            and literal(sl.step) == -1
        )
        x, lo, hi = number(view.value.args[0], variables)
        require(lo >= 0 and hi < 10**18)
        return interval(
            f'({x}).to_string().chars().rev().collect::<String>().parse::<i64>().expect("bounded decimal digits")',
            0,
            10 ** len(str(hi)) - 1,
        )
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


def predicate(node, variables, nested=False):
    if isinstance(node, ast.BoolOp):
        op = " && " if isinstance(node.op, ast.And) else " || "
        body = op.join(predicate(v, variables, True) for v in node.values)
        return f"({body})" if nested else body
    if isinstance(node, ast.UnaryOp) and isinstance(node.op, ast.Not):
        return f"!({predicate(node.operand, variables)})"
    if not isinstance(node, ast.Compare):
        return f"({number(node, variables)[0]}) != 0"
    if len(node.ops) > 1:
        operands = [node.left, *node.comparators]
        if (
            len(node.ops) == 2
            and isinstance(node.ops[0], ast.LtE)
            and isinstance(node.ops[1], (ast.Lt, ast.LtE))
        ):
            a, lo, hi = number(operands[0], variables)
            b, x, y = number(operands[2], variables)
            if lo == hi and x == y and lo < x:
                v = number(operands[1], variables)[0]
                op = "..=" if isinstance(node.ops[1], ast.LtE) else ".."
                return f"({a}{op}{b}).contains(&({v}))"
        pairs = (
            ast.Compare(left=x, ops=[op], comparators=[y])
            for x, y, op in zip(operands, operands[1:], node.ops)
        )
        body = " && ".join(predicate(pair, variables) for pair in pairs)
        return f"({body})" if nested else body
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
        require(sl.lower is None)
        if sl.upper:
            stop = literal(sl.upper)
            require(0 <= stop <= 1000000)
            it += f".skip({stop + 1})"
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


def same_sequence(node, arg, chars):
    require(isinstance(node, ast.Compare) and len(node.ops) == 1)
    neg = {ast.Eq: "", ast.NotEq: "!"}[type(node.ops[0])]
    left = sliced(node.left, arg, chars)
    right = sliced(node.comparators[0], arg, chars)
    return f"{neg}{left}.eq({right})"


def text(node, arg, out):
    if out == "bool":
        return same_sequence(node, arg, True)
    if out == "String" and method(node, "strip", 1) and named(node.func.value, arg):
        return f"input.trim_matches(|c| {string(node.args[0])}.contains(c)).to_owned()"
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


def find_index(node, arg, out):
    """Lower a bounded search. Reject every index not safe for the entire range."""
    items, default = node.args
    require(isinstance(items, ast.GeneratorExp))
    g = generator(items)
    require(isinstance(g.target, ast.Name) and named(items.elt, g.target.id) and g.ifs)
    index = g.target.id
    require(index != arg and index not in BUILTINS)
    rev = call(g.iter, "reversed")
    seq = g.iter.args[0] if rev else g.iter
    require(call(seq, "range", 1) or call(seq, "range", 2))
    start = literal(seq.args[0]) if len(seq.args) == 2 else 0
    end = seq.args[-1]
    trim = 0
    if isinstance(end, ast.BinOp) and isinstance(end.op, ast.Sub):
        trim = literal(end.right)
        end = end.left
    require(
        0 <= start <= 1000000
        and 0 <= trim <= 1000000
        and call(end, "len")
        and named(end.args[0], arg)
    )
    upper = f"input.len().saturating_sub({trim})" if trim else "input.len()"
    it = f"({start}..{upper})" + (".rev()" if rev else "")
    variables = {}

    class Reads(ast.NodeTransformer):
        def visit_Name(self, n):
            raise ValueError

        def visit_Subscript(self, n):
            require(named(n.value, arg))
            term = n.slice
            shift = 0
            if isinstance(term, ast.BinOp):
                shift = {ast.Add: 1, ast.Sub: -1}[type(term.op)] * literal(term.right)
                term = term.left
            require(named(term, index) and -start <= shift <= trim)
            pos = "i" if not shift else f"i{shift:+d}"
            key = f"v{len(variables)}"
            variables[key] = (f"i64::from(input[{pos}])", -(2**31), 2**31 - 1)
            return ast.Name(id=key)

    pred = " && ".join(
        predicate(Reads().visit(x), variables, len(g.ifs) > 1) for x in g.ifs
    )
    require(variables)
    if call(default, "len") and named(default.args[0], arg):
        fallback = "input.len()"
        if out == "i64":
            fallback += " as i64"
    else:
        n = literal(default)
        require(out == "i64" or n >= 0)
        fallback = str(n)
    cast = ".map(|i| i as i64)" if out == "i64" else ""
    return f"{it}.find(|&i| {pred}){cast}.unwrap_or({fallback})"


def pair_count(expr, arg):
    """Count comparisons between each element and a suffix, without cloning."""
    require(isinstance(expr, ast.GeneratorExp) and boolean(expr.elt))
    outer, inner = expr.generators
    require(not any(g.is_async or g.ifs for g in expr.generators))
    require(call(outer.iter, "enumerate") and named(outer.iter.args[0], arg))
    require(isinstance(outer.target, ast.Tuple))
    i, x = outer.target.elts
    y = inner.target
    require(all(isinstance(v, ast.Name) for v in (i, x, y)))
    require(
        len({arg, i.id, x.id, y.id}) == 4
        and not BUILTINS.intersection((i.id, x.id, y.id))
    )
    seq = inner.iter
    require(isinstance(seq, ast.Subscript) and named(seq.value, arg))
    sl = seq.slice
    require(isinstance(sl, ast.Slice) and sl.step is None and sl.upper is None)
    index = sl.lower
    gap = 0
    if isinstance(index, ast.BinOp) and isinstance(index.op, ast.Add):
        gap = literal(index.right)
        index = index.left
    require(named(index, i.id) and 0 <= gap <= 1000000)
    env = {
        n: (f"i64::from({v})", -(2**31), 2**31 - 1)
        for n, v in [(x.id, "x"), (y.id, "y")]
    }
    condition = predicate(expr.elt, env)
    start = f"i+{gap}" if gap else "i"
    return f"input.iter().enumerate().map(|(i,&x)| input.iter().skip({start}).filter(|&&y| {condition}).count()).sum()"


def array(node, arg, out, max_items):
    if (
        call(node, "sum")
        and isinstance(node.args[0], ast.GeneratorExp)
        and len(node.args[0].generators) == 2
    ):
        require(out == "usize" and max_items is not None and max_items <= 65535)
        return pair_count(node.args[0], arg)

    if out in ("usize", "i64") and call(node, "next", 2):
        return find_index(node, arg, out)
    if out == "bool" and isinstance(node, ast.Compare):
        return same_sequence(node, arg, False)
    if out == "Vec<i32>" and call(node, "sorted"):
        data = node.args[0]
        unique = call(data, "set")
        require(named(data.args[0] if unique else data, arg))
        dedup = "values.dedup();" if unique else ""
        return f"let mut values=input.to_vec(); values.sort_unstable(); {dedup} values"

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
        if isinstance(node.body, ast.Subscript):
            source = node.body.value
            require(call(source, "sorted") and named(source.args[0], arg))
            index = node.body.slice
            require(isinstance(index, ast.BinOp) and isinstance(index.op, ast.FloorDiv))
            top = index.left
            divisor = literal(index.right)
            dec = (
                isinstance(top, ast.BinOp)
                and isinstance(top.op, ast.Sub)
                and literal(top.right) == 1
            )
            if dec:
                top = top.left
            require(
                call(top, "len") and named(top.args[0], arg) and 2 <= divisor <= 1000000
            )
            length = "(input.len()-1)" if dec else "input.len()"
            return f"if input.is_empty() {{ {empty} }} else {{let mut data=input.to_vec(); i64::from(*data.select_nth_unstable({length}/{divisor}).1)}}"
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
        size = len(g.target.elts)
        require(
            size in (2, 3)
            and call(g.iter, "zip", size)
            and all(isinstance(v, ast.Name) for v in g.target.elts)
        )
        names = [v.id for v in g.target.elts]
        require(len(set(names)) == size)
        it = f"{sliced(g.iter.args[0], arg, False)}.zip({sliced(g.iter.args[1], arg, False)})"
        pattern = "(x,y)"
        if size == 3:
            it += f".zip({sliced(g.iter.args[2], arg, False)})"
            pattern = "((x,y),z)"
    else:
        require(isinstance(g.target, ast.Name))
        names = [g.target.id]
        it = sliced(g.iter, arg, False)
        pattern = "x"
    require(not BUILTINS.intersection(names))
    env = {
        name: (f"i64::from({v})", -(2**31), 2**31 - 1) for name, v in zip(names, "xyz")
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
    require(out == "usize" and call(node, "sum") and boolean(inner.elt))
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
    if items:
        require(typ == "&[i32]" and 0 <= int(low) <= int(high) <= 2**31 - 1)
    elif low is not None:
        require(typ == "i64")
    expr = f.body[0].value
    if typ == "i64":
        require(not items)
        lo, hi = (int(low), int(high)) if low else (LO, HI)
        env = {arg: interval("input", lo, hi)}
        require(out in ("i64", "bool") and (out != "bool" or boolean(expr)))
        body = predicate(expr, env) if out == "bool" else number(expr, env)[0]
    elif typ == "&str":
        body = text(expr, arg, out)
    else:
        body = array(expr, arg, out, int(high) if items else None)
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
