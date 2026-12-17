"""Verify a simulated compile display on a real, disposable queue-checked diff."""
import hashlib
import json
import re
import sqlite3
from contextlib import closing

from review_inputs import need

LIMIT = "Assets/_Project/Scripts/Limit.cs"
TALLY = "Assets/_Project/Scripts/Tally.cs"
STEPS = ["rv-receipt", "rv-receipt-hide", "rv-receipt", "rv-reload", "rv-close", "finish"]
GATES = {"tasks", "conflicts", "rules", "codeHealth", "coverage", "revisions"}


def exact(a, b):
    # Do not let false masquerade as a selected index 0 or a decision count.
    return json.dumps(a, sort_keys=True) == json.dumps(b, sort_keys=True)


def matched_proof(root, idea, proof):
    db = root / ".gamedev-studio/studio.db"
    need(db.is_file() and db.resolve() == db, "Missing the original local queue proof")
    with closing(sqlite3.connect(db.as_uri() + "?mode=ro", uri=True)) as conn:
        conn.execute("PRAGMA query_only=ON")
        conn.execute("PRAGMA trusted_schema=OFF")
        rows = dict(conn.execute("SELECT key,value FROM meta WHERE key LIKE ?", ("%:" + idea,)))
    need(all(k + ":" + idea not in rows for k in (
        "main-merge", "discarded", "review-revert", "merge-recheck", "merge-blocked"
    )), "A decision or queue update was recorded")
    checked = proof["checked"]
    need(rows.get("merge-done:" + idea) == str(checked), "Last check changed")
    timestamp, pin = rows.get("phone-merge-pin:" + idea, "").split(":", 1)
    need(timestamp == str(checked) and json.loads(pin) == ["main", proof["base"], proof["head"]],
         "Rebound project or candidate")
    record = json.loads(rows["verified-v1:" + idea])
    need(record["runs"] == [] and record["inputs"]["green"] == proof["head"]
         and record["inputs"]["branch"] == "main" and record["inputs"]["base"] == proof["base"]
         and exact({key: record[key] for key in ("checked", "head", "tree")},
                   {key: proof[key] for key in ("checked", "head", "tree")}),
         "Engine proof changed or a simulated row entered executable evidence")
    checks = record["checks"]
    need(all(c["state"] != "blocked" for c in checks) and
         GATES <= {c["gate"] for c in checks if c["state"] in ("passed", "warning")},
         "Incomplete or blocked queue proof")


def verify(root, git, lines):
    events = [line.partition(" ")[::2] for line in lines
              if line.startswith(("MAGS_CHECK_PROOF", "MAGS_CHECK_REVIEW", "MAGS_CHECK_RECOVERY",
                                  "MAGS_CHECK_RESULT", "MAGS_CHECK_FAILED", "MAGS_SAMPLE_"))]
    names = ["MAGS_CHECK_PROOF"]
    for index in range(len(STEPS)):
        names.append("MAGS_CHECK_REVIEW")
        if index == 4:
            names.append("MAGS_SAMPLE_STALE")
        if index < 5:
            names.append("MAGS_SAMPLE_CLICK")
    names.append("MAGS_CHECK_RESULT")
    need([tag for tag, _ in events] == names, "Incomplete or repeated native receipt actions")
    proof, result = json.loads(events[0][1]), json.loads(events[-1][1])
    steps = [json.loads(x) for tag, x in events if tag == "MAGS_CHECK_REVIEW"]
    need([x for tag, x in events if tag == "MAGS_SAMPLE_CLICK"] == STEPS[:-1]
         and [x for tag, x in events if tag == "MAGS_SAMPLE_STALE"] == ["callback-refused"]
         and [s["step"] for s in steps] == STEPS
         and exact([s["index"] for s in steps], list(range(len(STEPS))))
         and steps[-1]["review"] is None, "Wrong click path or missing stale refusal")
    base, head, new = proof["base"], proof["head"], result["replacement"]
    need(len({base, head, new}) == 3 and all(re.fullmatch("[0-9a-f]{40}", h) for h in (base, head, new))
         and type(proof["checked"]) is int and proof["checked"] > 0
         and exact(result, dict(base=base, candidate=head, replacement=new,
                                synthetic=True, executions=0, decisions=0)),
         "Receipt was not a presentation-only sample")
    views = [step["review"] for step in steps[:-1]]
    idea = views[0]["id"]
    generation = views[0]["generation"]
    need(re.fullmatch(r"idea-[0-9]+-[a-z0-9-]+", idea)
         and type(generation) is int and generation > 0, "Invalid review identity")
    for i, review in enumerate(views):
        current = i < 4
        open_row = i in (1, 3)
        pin = dict(branch="main", base=base, head=head, checked=proof["checked"]) if current else None
        need(review["id"] == idea and review["quick"] is False and review["busy"] is False
             and review["discard"] is False and review["confirm"] is None
             and review["base"] == base and review["head"] == (head if current else new)
             and review["files"] == [LIMIT, TALLY] and review["available"] is current
             and review["failure"] == (None if current else "moved")
             and exact(review["destination"], pin) and review["runChecks"] == ([] if current else None)
             and exact(review["inspectedRun"], 0 if open_row else None)
             and type(review["generation"]) is int
             and (review["generation"] == generation if current else review["generation"] > generation),
             f"Wrong target, inspector state or generation at {i}")
        painted = {"rv-receipt": "Compile · Simulated"} if current else {}
        if open_row:
            painted.update({
                "receipt-project": base, "receipt-head": head,
                "receipt-editor": hashlib.sha256(b"MAGS sample only. No Unity Editor.\n").hexdigest(),
                "receipt-log": hashlib.sha256(f"Offline sample\n{base}\n{head}\n".encode()).hexdigest(),
            })
        need(exact(review["receiptSample"], dict(synthetic=True, generation=generation,
                                                  armed=current, painted=painted)),
             f"Wrong painted or stale digest rows at {i}")
    need(root.resolve() == root and (root / ".mags-disposable").is_file()
         and not (root / "ProjectSettings").exists()
         and not git("remote") and git("symbolic-ref", "--short", "HEAD") == "main"
         and git("rev-parse", "HEAD") == base and not git("status", "--porcelain", "--untracked-files=no")
         and git("rev-parse", f"refs/heads/studio/{idea}/integration") == new
         and git("rev-parse", f"refs/heads/studio/{idea}/candidate") == head
         and git("rev-parse", head + "^{tree}") == proof["tree"]
         and git("merge-base", base, head) == base and git("show", "-s", "--format=%P", new) == head
         and git("diff", "--no-renames", "--name-only", base, head).splitlines() == [LIMIT, TALLY]
         and git("diff", "--no-renames", "--name-only", head, new).splitlines() == [LIMIT],
         "Unexpected project writes, candidate or integration ancestry")
    for sha, n in ((base, 3), (head, 10), (new, 14)):
        source = ("class Limit { public const int Goal = %d; }\n" % n).encode()
        oid = hashlib.sha1(b"blob %d\0" % len(source) + source).hexdigest()
        need(git("rev-parse", f"{sha}:{LIMIT}") == oid, "Unexpected source blob")
    matched_proof(root, idea, proof)
    return dict(result, tree=proof["tree"], checked=proof["checked"], clicks=STEPS[:-1],
                expanded=2, staleCallbackRefused=True, scope="Offline simulated compile presentation")
