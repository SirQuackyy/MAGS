#!/usr/bin/env python3
"""Compare dispatch policies offline. No prompts, agent calls, writes or live timers."""
import argparse
import collections
import graphlib
import heapq
import json
import math
from pathlib import Path
import sqlite3


def trace(path):
    """Model each completed prefix independently. Use observed thread spans as proxies."""
    groups = collections.defaultdict(list)
    states = collections.Counter()
    with sqlite3.connect(path.resolve().as_uri() + "?mode=ro", uri=True) as conn:
        conn.execute("PRAGMA query_only=ON")
        rows = conn.execute("""
            SELECT t.idea_id,t.task_id,t.deps,t.status,max(e.ts_ms)-min(e.ts_ms)
            FROM tasks t LEFT JOIN threads h USING(idea_id,task_id)
            LEFT JOIN thread_events e USING(thread_id)
            GROUP BY t.rowid ORDER BY t.rowid""")
        for idea, task, deps, status, duration in rows:
            states[status] += 1
            if status == "done" and duration and duration > 0:
                groups[idea].append(dict(id=task, deps=json.loads(deps), ms=duration))
    samples = []
    for tasks in groups.values():
        # Missing predecessors must never become artificial roots.
        known = {row["id"] for row in tasks}
        while True:
            eligible = {row["id"] for row in tasks if set(row["deps"]) <= known}
            if eligible == known:
                break
            known = eligible
        if known:
            samples.append([row for row in tasks if row["id"] in known])
    return samples, dict(states)


def positive(x):
    if type(x) is not int or x < 1:
        raise ValueError("Capacity and time must be positive integer units")
    return x


def replay(tasks, workers, policy, capacity=None, aging_ms=60000):
    """Non-preemptive event simulation with atomic resource bundles."""
    capacity = {k: positive(v) for k, v in (capacity or {}).items()}
    workers, aging_ms = positive(workers), positive(aging_ms)
    if policy not in ("plan", "fifo", "critical"):
        raise ValueError("Unknown scheduling policy")
    plan = {t["id"]: i for i, t in enumerate(tasks)}
    if not plan or len(plan) != len(tasks):
        raise ValueError("Need distinct task IDs and a nonempty plan")
    deps = {t["id"]: set(t.get("deps", [])) for t in tasks}
    if any(not d <= plan.keys() for d in deps.values()):
        raise ValueError("Missing predecessor")
    order = tuple(graphlib.TopologicalSorter(deps).static_order())
    claims, duration, after = {}, {}, collections.defaultdict(set)
    for t in tasks:
        key = t["id"]
        claims[key] = {k: positive(v) for k, v in t.get("claims", {}).items()}
        if any(q > capacity.get(k, 0) for k, q in claims[key].items()):
            raise ValueError("Unserviceable resource claim")
        duration[key] = positive(t["ms"])
        for kind in ("download_ms", "import_ms", "startup_ms"):
            delay = t.get(kind, 0)
            if type(delay) is not int or delay < 0:
                raise ValueError("Invalid setup delay")
            duration[key] += delay
        for parent in deps[key]:
            after[parent].add(key)
    rank = {}
    for key in reversed(order):
        rank[key] = duration[key] + max((rank[k] for k in after[key]), default=0)
    ready = {k: 0 for k in plan if not deps[k]}
    now, running, queue_ms = 0, [], []

    def priority(k):
        if policy == "plan":
            return (plan[k],)
        if policy == "fifo":
            return ready[k], plan[k]
        waited = now - ready[k]
        if waited >= aging_ms:
            return 0, ready[k], plan[k]
        return 1, -rank[k], ready[k], plan[k]

    while running or ready:
        for k in sorted(ready, key=priority):
            if len(running) == workers:
                break
            if any(q > capacity[r] for r, q in claims[k].items()):
                continue
            for r, q in claims[k].items():
                capacity[r] -= q
            queue_ms.append(now - ready.pop(k))
            heapq.heappush(running, (now + duration[k], plan[k], k))
        if not running:
            raise ValueError("No runnable work")
        now = running[0][0]
        while running and running[0][0] == now:
            _, _, k = heapq.heappop(running)
            for r, q in claims[k].items():
                capacity[r] += q
            for child in after[k]:
                deps[child].remove(k)
                if not deps[child]:
                    ready[child] = now
    return now, queue_ms


def compare(samples, workers, capacity=None, aging_ms=60000):
    if not samples:
        raise ValueError("No comparable task spans")
    results = {}
    for policy in ("plan", "fifo", "critical"):
        elapsed, waits = 0, []
        for tasks in samples:
            ms, delays = replay(tasks, workers, policy, capacity, aging_ms)
            elapsed += ms
            waits.extend(delays)
        waits.sort()
        results[policy] = dict(sum_makespan_ms=elapsed, max_wait_ms=max(waits),
                               p95_wait_ms=waits[math.ceil(.95 * len(waits)) - 1])
    return dict(workers=workers, graphs=len(samples),
                tasks=sum(map(len, samples)), policies=results)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--db", type=Path, help="Saved MAGS SQLite snapshot")
    source.add_argument("--fixture", type=Path, help="JSON with tasks and optional capacity")
    parser.add_argument("--workers", type=int, default=4)
    parser.add_argument("--aging-ms", type=int, default=60000)
    args = parser.parse_args()
    if args.db:
        graphs, counts = trace(args.db)
        report = compare(graphs, args.workers, aging_ms=args.aging_ms)
        report.update(statuses=counts, excluded=sum(counts.values()) - report["tasks"],
                      source="Completed prefixes only. Thread spans include waits and retries.")
    else:
        fixture = json.loads(args.fixture.read_text())
        report = compare([fixture["tasks"]], args.workers, fixture.get("capacity"), args.aging_ms)
        report.update(source="Synthetic durations and claims")
    print(json.dumps(report, indent=2))
