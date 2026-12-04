# usage.jsonl from turns.jsonl for ROOT (argv[1]). tokens = the last turn's notice (cumulative context);
# tool_uses = tool.py commands in the run's calls.jsonl (controls: 0). Rows with missing turns are skipped.
import json, os, sys
R = sys.argv[1]
man = [json.loads(l) for l in open(os.path.join(R, "manifest.todo.jsonl"))]
turns = {}
for l in open(os.path.join(R, "turns.jsonl")):
    t = json.loads(l); turns.setdefault(t["run"], {})[t["turn"]] = t
out = []
for m in man:
    rid = os.path.basename(m["run"])
    tt = turns.get(rid, {}); n = m.get("turns") or 1
    if len(tt) < n:
        continue
    cj = os.path.join(m["run"], "calls.jsonl") if m.get("run") else ""
    calls = [json.loads(x) for x in open(cj)] if cj and os.path.exists(cj) else []
    out.append({"run": rid, "tokens": tt[n]["tokens"], "tool_uses": len(calls),
                "turn_tokens": [tt[k]["tokens"] for k in sorted(tt)]})
open(os.path.join(R, "usage.jsonl"), "w").write("".join(json.dumps(u) + "\n" for u in out))
print(len(out), "of", len(man), "rows")
