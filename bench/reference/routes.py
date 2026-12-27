"""Public synthetic exercise. Recurring timetable with transfer penalties."""


def services(s):
    rows = []
    for line in s.split("\n"):
        fields = line.split("#", 1)[0].split()
        if len(fields) != 5:
            continue
        code, a, b, depart, duration = fields
        if len(depart) != 5 or depart[2] != ":" or a == b:
            continue
        hour, minute = depart[:2], depart[3:]
        if (
            not duration
            or len(duration) > 4
            or any(c not in "0123456789" for c in hour + minute + duration)
        ):
            continue
        h, m, d = int(hour), int(minute), int(duration)
        if h < 24 and m < 60 and 0 < d <= 1440:
            rows.append((code, a, b, h * 60 + m, d))
    return rows


def arrivals(s):
    # For each line cancelled (also no cancellation), earliest arrival from A to Z.
    import heapq

    edges = {}
    codes = {""}
    for code, src, dst, minute, duration in services(s):
        edges.setdefault(src, []).append((code, dst, minute, duration))
        codes.add(code)
    answers = []
    for drop in sorted(codes):
        best = {"A": 480}
        queue = [(480, "A")]
        while queue:
            t, u = heapq.heappop(queue)
            if t != best[u]:
                continue
            ready = t + (0 if u == "A" else 7)
            for code, v, minute, duration in edges.get(u, []):
                if code == drop:
                    continue
                arrival = ready + (minute - ready) % 1440 + duration
                if arrival < best.get(v, 10**12):
                    best[v] = arrival
                    heapq.heappush(queue, (arrival, v))
        answers.append((drop, best.get("Z", -1)))
    return answers


def risk(s):
    # Disconnections rank first. Tie on delays places smaller codes first.
    entries = arrivals(s)
    normal = entries[0][1]
    if normal < 0:
        return []
    out = []
    for key, time in entries[1:]:
        if time < 0 or time > normal:
            delay = -1 if time < 0 else time - normal
            out.append((key, delay))
    return sorted(out, key=lambda x: (x[1] >= 0, -x[1], x[0]))
