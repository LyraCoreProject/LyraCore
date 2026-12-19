"""Report independent observations without assigning or changing a verdict."""
from collections import defaultdict


def fields(value):
    if isinstance(value, dict):
        if value.keys() == {"type", "value"}:
            return fields(value["value"])
        return {k: fields(v) for k, v in value.items()}
    if isinstance(value, list):
        return [fields(v) for v in value]
    return value


def observations(trace, entry):
    """Keep events in order within a family, from login through the last reply."""
    actor = trace["header"]["character_guid"]
    rows = [(p["checkpoint"], p["opcode"], fields(p["fields"])) for p in trace["packets"]]
    subjects = {o["guid"] for _, op, f in rows if op == 169 for o in f.get("objects", [])
                if o.get("values", {}).get("field_2") == 9 and o["values"].get("field_3") == entry}
    if len(subjects) != 1:
        raise ValueError("ambiguous participant")
    subject, = subjects
    roles = {actor: "player", subject: "subject", 0: "none"}
    data = defaultdict(list)
    for phase, op, f in rows:
        def add(kind, *values):
            data[kind].append((phase, *values))

        def role(key):
            return roles.get(f.get(key), "other")

        if op == 169:
            for o in f.get("objects", []):
                if o.get("guid") != subject:
                    continue
                for n in (22, 23, 28, 29, 30, 34, 46, 131, 143):
                    key = f"field_{n}"
                    if key in o.get("values", {}):
                        add(f"subject {key}", o["values"][key])
        elif op == 221 and f.get("guid") == subject:
            add("segments", f["kind"], len(f.get("offsets", [])))
            for key in ("duration", "flags", "position", "destination", "facing"):
                if key in f:
                    add("movement " + key, f[key])
        elif op in (766, 781, 782, 316) and f.get("guid") == subject:
            add("reaction" if op == 316 else "gait", op, f.get("reaction"), f.get("speed"))
        elif op in (323, 324):
            add("attack start" if op == 323 else "attack stop",
                role("attacker"), role("victim"), f.get("dead"))
        elif op == 330:
            add("swing outcome", role("attacker"), role("victim"), f["hit_info"], f["victim_state"])
            add("swing damage", f["damage"], f["blocked"], f["absorbed"], f["resisted"])
        elif op in (305, 306):
            add("cast " + role("caster"), op, f["spell"], f.get("flags"))
            if op == 306:
                add("cast recipients", [roles.get(g, "other") for g in f["hits"]],
                    [(roles.get(m["guid"], "other"), m["reason"]) for m in f["misses"]])
        elif op in (274, 304):
            add("result", op, f.get("spell"), f.get("result"), f.get("reason"))
        elif op in (352, 353, 358, 464, 482, 501, 815):
            add("terminal order" if op != 482 else "pushback", op)
            for key in ("amount", "kind", "loot_type", "error", "delay", "money"):
                if key in f:
                    add(f"{op} {key}", f[key])
    return data


def report(references, candidates, entry, *, strict, legal):
    """Differences include possible consequences of a single upstream change.

    Never match against whichever reference happens to agree. Keep both indexed
    comparisons and both within-side contrasts. No contrast implies causation.
    """
    if len(references) != 2 or len(candidates) != 2:
        raise ValueError("two indexed histories required")
    rows = [observations(t, entry) for t in (*references, *candidates)]
    changes = {}
    for key in sorted(set().union(*rows)):
        a, b, c, d = [r.get(key, []) for r in rows]
        if a != c or b != d:
            changes[key] = dict(indexed=[a != c, b != d], reference_varies=a != b,
                                candidate_varies=c != d, reference=[a, b], candidate=[c, d])
    return dict(strict=strict, legal=legal, differences=changes)
