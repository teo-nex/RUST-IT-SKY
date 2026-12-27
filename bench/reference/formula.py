"""Public synthetic exercise. Integer expression language with floor division."""


def lex(s):
    out = []
    i = 0
    while i < len(s):
        c = s[i]
        if "0" <= c <= "9":
            j = i
            while i < len(s) and ("0" <= s[i] <= "9" or s[i] == "_"):
                i += 1
            num = s[j:i]
            if "__" in num or num[-1] == "_" or len(num) > 9:
                return []
            out.append(str(int(num.replace("_", ""))))
        elif s[i : i + 2] == "//":
            out.append("//")
            i += 2
        elif c in "+-*()%":
            out.append(c)
            i += 1
        elif c in " \t\r\n":
            i += 1
        else:
            return []
    return out


def postfix(s):
    prec = {"+": 1, "-": 1, "*": 2, "//": 2, "%": 2, "~": 3}
    out, stack = [], []
    want_value = True
    for tok in lex(s):
        if tok[0].isdigit():
            if not want_value:
                return []
            out.append(tok)
            want_value = False
        elif tok == "(":
            if not want_value:
                return []
            stack.append(tok)
        elif tok == ")":
            if want_value:
                return []
            while stack and stack[-1] != "(":
                out.append(stack.pop())
            if not stack:
                return []
            stack.pop()
        elif want_value:
            if tok == "-":
                stack.append("~")
            elif tok != "+":
                return []
        else:
            while stack and prec.get(stack[-1], 0) >= prec[tok]:
                out.append(stack.pop())
            stack.append(tok)
            want_value = True
    if want_value or "(" in stack:
        return []
    return out + stack[::-1]


def evaluate(s):
    stack = []
    for tok in postfix(s):
        if tok[0].isdigit():
            stack.append(int(tok))
        elif tok == "~":
            stack[-1] *= -1
        else:
            b = stack.pop()
            a = stack.pop()
            if tok == "+":
                result = a + b
            elif tok == "-":
                result = a - b
            elif tok == "*":
                result = a * b
            elif not b:
                return None
            elif tok == "%":
                result = a % b
            else:
                result = a // b
            if abs(result) > 10**9:
                return None
            stack.append(result)
    return stack[0] if stack else None
