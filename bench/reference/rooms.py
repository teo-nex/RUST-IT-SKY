"""Public synthetic exercise. Undoable bookings and weighted interval scheduling."""


def bookings(s):
    active = {}
    undo = []
    for line in s.split(";"):
        parts = line.split()
        if parts == ["undo"] and undo:
            key, old = undo.pop()
            if old is None:
                active.pop(key, None)
            else:
                active[key] = old
        elif len(parts) == 2 and parts[0] == "del" and parts[1] in active:
            key = parts[1]
            undo.append((key, active.pop(key)))
        elif len(parts) == 5 and parts[0] == "put":
            key = parts[1]
            nums = parts[2:]
            if any(len(x) > 5 or not x.isascii() or not x.isdecimal() for x in nums):
                continue
            a, b, weight = map(int, nums)
            if a < b:
                undo.append((key, active.get(key)))
                active[key] = (a, b, weight)
    return sorted((b, a, key, w) for key, (a, b, w) in active.items())


def shortlist(s):
    # Optimal non-overlapping prefixes. Tie: fewer bookings then smaller id vector.
    from bisect import bisect_right

    ends = []
    dp = [(0, [])]
    for end, start, key, weight in bookings(s):
        j = bisect_right(ends, start)
        score, picked = dp[j]
        take = (score + weight, picked + [key])
        skip = dp[-1]
        dp.append(min(take, skip, key=lambda x: (-x[0], len(x[1]), x[1])))
        ends.append(end)
    return dp


def occupancy(s):
    rows = bookings(s)
    score, chosen = shortlist(s)[-1]
    ids = set(chosen)
    intervals = [(a, b) for b, a, key, w in rows if key in ids]
    # Return score, total busy minutes, longest internal gap and count of busy blocks.
    busy = gap = blocks = 0
    last = None
    for a, b in intervals:
        busy += b - a
        if last is None or a > last:
            blocks += 1
            if last is not None:
                gap = max(gap, a - last)
        last = b
    return (score, busy, gap, blocks)
