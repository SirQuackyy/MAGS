#!/usr/bin/env python3
"""Read-only local A/B audit. Do not export prompts, transcript content or paths."""
import argparse
from collections import Counter
from contextlib import closing
import json
import math
from pathlib import Path
import sqlite3


def record(raw):
    try:
        data = json.loads(raw)
        return data if isinstance(data, dict) else {}
    except (TypeError, ValueError):
        return {}


def oid(value):
    return isinstance(value, str) and len(value) == 40 and all(c in "0123456789abcdef" for c in value)


def summarize(db):
    # A saved proof describes a historical run. Only the native engine can
    # authorize application against current project refs and tools.
    def value(key):
        row = db.execute("SELECT value FROM meta WHERE key=?", (key,)).fetchone()
        return row[0] if row else None

    def arm(idea, kept):
        tasks = db.execute("SELECT status,attempts,retries FROM tasks WHERE idea_id=?", (idea,)).fetchall()
        plan = record(value("plan-v1:" + idea))
        proof = record(value("verified-v1:" + idea))
        events = [record(row[0]) for row in db.execute(
            "SELECT value FROM meta WHERE substr(key,1,length(?1))=?1", ("effect-v1:" + idea + ":",))]
        unknown = sum(e.get("state") != "confirmed" for e in events)
        base = plan.get("base")
        states = {t[0] for t in tasks}
        runs = proof.get("runs")
        checked = proof.get("checked")
        inputs = proof.get("inputs")
        gates = proof.get("checks")
        required = {"tasks", "conflicts", "rules", "codeHealth", "coverage", "revisions"}
        green = (oid(base) and oid(proof.get("head")) and oid(proof.get("tree"))
                 and isinstance(inputs, dict) and inputs.get("green") == proof["head"]
                 and isinstance(checked, int) and str(checked) == value("merge-done:" + idea)
                 and isinstance(runs, list) and isinstance(gates, list)
                 and all(isinstance(g, dict) and g.get("state") != "blocked" for g in gates)
                 and required <= {g.get("gate") for g in gates if g.get("state") in ("passed", "warning")}
                 and all(isinstance(run, dict) and run.get("head") == proof["head"] for run in runs))
        if unknown:
            state = "unknown effect"
        elif "failed" in states or value("merge-blocked:" + idea):
            state = "blocked"
        elif "cancelled" in states or value("mags-cancelled:" + idea):
            state = "cancelled"
        elif value("discarded:" + idea):
            state = "discarded"
        elif states == {"done"} and green:
            state = "kept" if kept else "checked"
        elif states & {"running", "pending", "ready", "awaiting-review", "paused"}:
            state = "unfinished"
        else:
            state = "unverified"
        spent = db.execute("SELECT sum(input), sum(cached_input), sum(output), sum(reasoning), sum(total) "
                           "FROM token_usage WHERE idea_id=?", (idea,)).fetchone()
        created = db.execute("SELECT created_ms FROM ideas WHERE id=?", (idea,)).fetchone()
        latency = checked - created[0] if green and created and checked >= created[0] else None
        play = green and any(r.get("stage") == "PlayMode" and r.get("xml") for r in runs)
        return dict(state=state, retries=sum(t[2] for t in tasks), attempts=sum(t[1] for t in tasks),
                    unknown_effects=unknown, recorded_play_ms=latency if play else None,
                    tokens=dict(zip(("input", "cached", "output", "reasoning", "total"), spent)),
                    provider_cost=None), base

    pairs, invalid, times, outcomes = [], 0, [], Counter()
    for (raw,) in db.execute("SELECT value FROM meta WHERE key GLOB 'ab:*' ORDER BY key"):
        group = record(raw)
        try:
            ids = [group[k]["idea"] for k in "ab"]
            if not all(isinstance(i, str) and i for i in ids) or ids[0] == ids[1]:
                raise ValueError()
        except (KeyError, TypeError, ValueError):
            invalid += 1
            continue
        records = [arm(i, group.get("kept") == k) for i, k in zip(ids, "ab")]
        same = oid(records[0][1]) and records[0][1] == records[1][1]
        pair = {"same_base": same}
        for k, (entry, _) in zip("ab", records):
            pair[k] = entry
            outcomes[entry["state"]] += 1
            if same and entry["state"] in ("checked", "kept") and entry["recorded_play_ms"] is not None:
                times.append(entry["recorded_play_ms"])
        pairs.append(pair)
    times.sort()
    return dict(pairs=pairs, invalid_pairs=invalid, outcomes=dict(outcomes), play_samples=len(times),
                play_ms={f"p{p}": times[math.ceil(p / 100 * len(times)) - 1] if times else None for p in (50, 95)})


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("snapshot", type=Path)
    args = cli.parse_args()
    with closing(sqlite3.connect(args.snapshot.resolve().as_uri() + "?mode=ro", uri=True)) as db:
        db.execute("PRAGMA query_only=ON")
        db.execute("BEGIN")
        print(json.dumps(summarize(db), indent=2))
