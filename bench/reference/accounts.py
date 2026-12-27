# ruff: noqa: RUF059
"""Public synthetic exercise. Recover a journal of monetary transfers."""


def records(s):
    # Semicolon fields. Quotes start only at the beginning of a field.
    rows, row, field = [], [], []
    i = 0
    quoted = False
    while i < len(s):
        ch = s[i]
        i += 1
        if quoted:
            if ch == '"':
                if s[i : i + 1] == '"':
                    i += 1
                    field.append(ch)
                else:
                    quoted = False
            else:
                field.append(ch)
        elif ch == '"' and not field:
            quoted = True
        elif ch == ";":
            row.append("".join(field))
            field = []
        elif ch in "\r\n":
            if ch == "\r" and s[i : i + 1] == "\n":
                i += 1
            if row or field:
                rows.append(row + ["".join(field)])
            row, field = [], []
        else:
            field.append(ch)
    if not quoted and (row or field):
        rows.append(row + ["".join(field)])
    return rows


def transfers(s):
    seen = set()
    out = []
    for row in records(s):
        if len(row) != 4:
            continue
        key, src, dst, value = (x.strip() for x in row)
        if not key or key in seen or not src or not dst or src == dst:
            continue
        sign = -1 if value[:1] == "-" else 1
        if value[:1] in ("-", "+"):
            value = value[1:]
        head, sep, tail = value.partition(".")
        if not head or len(head) > 9 or len(tail) > 2:
            continue
        if any(c < "0" or c > "9" for c in head + tail):
            continue
        amount = sign * (int(head) * 100 + int((tail + "00")[:2]))
        if amount:
            seen.add(key)
            out.append((src, dst, amount))
    return out


def settle(s):
    balances = {}
    for src, dst, amount in transfers(s):
        balances[src] = balances.get(src, 0) - amount
        balances[dst] = balances.get(dst, 0) + amount
    debt = sorted((-v, k) for k, v in balances.items() if v < 0)
    credit = sorted((v, k) for k, v in balances.items() if v > 0)
    result = []
    while debt and credit:
        a, payer = debt.pop()
        b, payee = credit.pop()
        sent = min(a, b)
        result.append((payer, payee, sent))
        if a > sent:
            debt.append((a - sent, payer))
            debt.sort()
        if b > sent:
            credit.append((b - sent, payee))
            credit.sort()
    return result
