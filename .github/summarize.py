from collections import defaultdict
import sys, json
runs = defaultdict(list)
for name in sys.argv[1:]:
    for line in open(name):
        if line.startswith("RUN "):
            _, n, who, mode, at = line.split()
        elif line.startswith("OBS "):
            row = json.loads(line[4:])
            runs[mode,who,row["case"]].append(row)
for key, rows in sorted(runs.items()):
    print(*key, "n", len(rows), "old failed", sum(r['read_rate']>250 or r['read_rate']<=0 for r in rows))
    for field in ("read_rate", "excess", "host_rate", "normal_ms", "read_before", "host_interval", "host_calls","normal"):
        values = [r[field] for r in rows]
        print(" ", field, min(values), max(values))
