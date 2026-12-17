"""Offline, two-window regression for returning to a staged Forge comparison."""
from contextlib import closing
import hashlib
import json
import sqlite3
import subprocess
import time

from review_inputs import need


WEST = "Assets/West/Lantern.glb"
EAST = "Assets/East/Lantern.glb"
DISTRICTS = [f"Assets/District-{i:02}/Lantern.glb" for i in reversed(range(26))]
STEPS = ["forge"] + ["next-staged"] * 8 + [
    "resume-last", "back-to-staged", "resume", "back-to-staged", "resume",
    "back-to-staged", "finish",
]


def coordinate(binary, command, log, out, peer):
    """Keep the first window open. Each mutation is issued exactly once."""
    with subprocess.Popen([binary], **command) as app:
        try:
            for action in ("insert", "replace", "remove"):
                marker = "MAGS_RESTORE_WAIT " + action
                deadline = time.monotonic() + 50
                while app.poll() is None and time.monotonic() < deadline:
                    if marker in log.read_text(errors="replace").splitlines():
                        peer(action)
                        (out / f"restore-{action}-ready").touch(exist_ok=False)
                        break
                    time.sleep(.05)
                else:
                    raise RuntimeError("Missing Forge comparison checkpoint for " + action)
            need(app.wait(timeout=20) == 0, "Forge restore replay failed")
        finally:
            if app.poll() is None:
                app.kill()


def check_trace(rows, first, replacement):
    need([row["step"] for row in rows] == STEPS, "Unexpected restore input sequence")
    need(all(not row["live"] and not row["confirm"] and not row["receipt"]
             and not row["archived"] for row in rows), "Unexpected approval or live connection")

    def page(row, number, sources, state=None):
        start = (number - 1) * 3
        need(row["staged_list"] == {"page": number, "total": len(sources),
                                     "paths": sources[start:start + 3]}
             and row["prev_staged"] == (number > 1)
             and row["next_staged"] == (start + 3 < len(sources))
             and row["origin"] is None and row["take"] is None,
             f"Wrong staged rows or controls on page {number}")
        need([key for key in ("viewed", "updated", "removed") if row[key]]
             == ([state] if state else []), f"Wrong visible selection notice on page {number}")

    for number in range(1, 10):
        page(rows[number], number, DISTRICTS + [WEST])
    page(rows[11], 10, [EAST] + DISTRICTS + [WEST], "viewed")
    page(rows[13], 1, [WEST, EAST] + DISTRICTS, "updated")
    page(rows[15], 1, [EAST] + DISTRICTS, "removed")
    for i, target in ((10, first), (12, first), (14, replacement)):
        view = rows[i]
        need(view["back"] and view["ready"] and view["origin"] == WEST
             and view["pending"] == view["sha"] == target["sha"]
             and (view["pending_id"], view["revision"]) == (target["pending_id"], target["revision"]),
             f"Wrong staged revision in Compare at observation {i}")


def verify(root, replay, head, git):
    base = head()
    before = git("status", "--porcelain")
    results = {}

    def queue(order, rejected):
        db = root / ".git/mags-forge-v1.sqlite"
        need(db.is_file() and db.resolve() == db, "Expected a private Forge queue")
        with closing(sqlite3.connect(db.as_uri() + "?mode=ro", uri=True)) as conn:
            rows = conn.execute("SELECT id,status,revision,path,sha256,auto_report "
                                "FROM review_items ORDER BY id DESC").fetchall()
        active, discarded, pending = [], [], {}
        for ident, status, revision, path, digest, report in rows:
            source = json.loads(report)["manualVariant"]["source"]
            if status == "pending":
                active.append(source)
                pending[path] = digest
            else:
                need(status == "rejected" and source == WEST, "Unexpected Forge decision")
                discarded.append(revision)
            if source == WEST:
                sample = results["base" if revision == 1 else "replace"]
                need((ident, revision, digest) == (sample["pending_id"], sample["revision"], sample["sha"]),
                     "Stored West review differs from its selected preview")
        actual = {p.relative_to(root).as_posix(): hashlib.sha256(p.read_bytes()).hexdigest()
                  for p in (root / "_Staging").rglob("*") if p.is_file()}
        need(active == order and discarded == rejected and len(pending) == len(active)
             and actual == pending, "Queue or staged payload differs from the expected revisions")
        need(head() == base and git("status", "--porcelain") == before, "Project or index changed")

    def peer(action):
        steps = {
            "base": ["first", "variant-stage", "finish"],
            "insert": ["first", "variant-stage", "finish"],
            "replace": ["variant-discard", "variant-confirm", "second", "variant-stage", "finish"],
            "remove": ["variant-discard", "variant-confirm", "finish"],
        }[action]
        rows = replay("catalog-restore-" + action, len(steps))
        need([r["step"] for r in rows] == steps and all(not r["live"] for r in rows),
             "Unexpected peer inputs")
        result = results[action] = rows[-1]
        need(result["origin"] == (EAST if action == "insert" else WEST)
             and not result["confirm"] and not result["receipt"], "Peer opened the wrong source")
        if action != "remove":
            need(result["pending_id"] and result["pending"] == result["sha"]
                 and result["revision"] == (2 if action == "replace" else 1),
                 "Peer failed to stage the exact selected revision")
        if action == "base":
            queue([WEST], [])
        elif action == "insert":
            queue([EAST] + DISTRICTS + [WEST], [])
        elif action == "replace":
            need(result["sha"] != results["base"]["sha"], "Expected a changed variant")
            queue([WEST, EAST] + DISTRICTS, [1])
        else:
            need(not result["pending"], "Expected the updated take to be removed")
            queue([EAST] + DISTRICTS, [2, 1])

    peer("base")
    rows = replay("catalog-restore", len(STEPS), on_retry=peer)
    check_trace(rows, results["base"], results["replace"])
    keys = [line for line in (root.parent / "catalog-restore.log").read_text().splitlines()
            if line.startswith("MAGS_RESTORE_KEY ")]
    need(keys == ["MAGS_RESTORE_KEY 11 enter", "MAGS_RESTORE_KEY 13 space"],
         "Focused keyboard activation was missed or repeated")
    queue([EAST] + DISTRICTS, [2, 1])
    print("PASS ten staged pages, same-name files, mouse and keyboard Resume, reorder, replacement and removal")
