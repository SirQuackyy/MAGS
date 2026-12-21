"""Independent checks for recheck_review.py --scenario branch-recovery.

The lab commits two external changes, with no branch reset, remotes or push.
Only a user-equivalent click on the second green review may merge main.
"""
import json
import re

from review_inputs import need

LIMIT = "Assets/_Project/Scripts/Limit.cs"
TALLY = "Assets/_Project/Scripts/Tally.cs"
NOTE = "Project-note.txt"


def verify(root, git, lines):
    events = [line.split(" ", 1) for line in lines if line.startswith("MAGS_CHECK_")]
    names = ["PROOF"]
    for i in range(5):
        names.append("REVIEW")
        if i == 4:
            names.append("PROOF")
        names.append("RECOVERY")
    names += ["REVIEW", "RESULT"]
    relevant = [pair for pair in events if pair[0] in
                {"MAGS_CHECK_" + n for n in (*names, "FAILED")}]
    need([x[0] for x in relevant] == ["MAGS_CHECK_" + n for n in names],
         "Incomplete or repeated recovery action")

    def read(kind):
        return [json.loads(raw) for name, raw in relevant if name == "MAGS_CHECK_" + kind]

    first, last = read("PROOF")
    result, = read("RESULT")
    steps = read("REVIEW")
    actions = read("RECOVERY")
    need([s["index"] for s in steps] == list(range(6))
         and [a["index"] for a in actions] == list(range(5))
         and [s["step"] for s in steps] == ["rv-merge"] + ["rv-recheck"] * 3 + ["rv-merge", "finish"]
         and steps[-1]["review"] is None, "Wrong recovery input sequence")
    initial, old, moved = first["base"], first["head"], actions[0]["after"]
    base, new, merged = [result[key] for key in ("base", "candidate", "merge")]
    commits = [initial, old, moved, base, new, merged]
    need(all(re.fullmatch(r"[0-9a-f]{40}", sha) for sha in commits) and len(set(commits)) == 6
         and (last["base"], last["head"]) == (base, new), "Missing exact updated candidate")
    need([a["before"] for a in actions] == [initial, moved, moved, base, base]
         and [a["after"] for a in actions] == [moved, moved, base, base, base]
         and [a["published"] for a in actions] == [old] * 4 + [new],
         "Premature branch update, checks overwrote local work or candidate drifted")
    views = [s["review"] for s in steps[:-1]]
    idea = views[0]["id"]
    need(re.fullmatch(r"idea-[0-9]+-[a-z0-9-]+", idea)
         and len({v["generation"] for v in views[:4]}) == 1
         and views[4]["generation"] > views[0]["generation"], "Missing fresh review after recovery")
    ticks = [first["checked"]]
    for i, (v, action, reason) in enumerate(zip(views, actions, (None, "moved", "conflict", "dirty", None))):
        proof = first if i < 4 else last
        expected = None if reason else {k: proof[k] for k in ("base", "head", "checked")}
        if expected:
            expected["branch"] = "main"
        need(v["id"] == idea and v["quick"] is False and v["busy"] is False
             and v["discard"] is False and v["confirm"] is None
             and v["available"] is (reason is None) and v["retry"] is (reason is not None)
             and v["base"] == proof["base"] and v["head"] == proof["head"]
             and v["files"] == [LIMIT, TALLY] and v["failure"] == reason
             and v["destination"] == expected, f"Wrong displayed review or blocked state at {i}")
        title = {1: "Review out of date", 2: "Merge conflict", 3: "Unsaved changes"}.get(i)
        notice = None if title is None else dict(label=title, limit=i == 2, recheck=True, raw=False)
        need(v["notice"] == notice, f"Missing recovery action or raw queue text at {i}")
        if i in (2, 3):
            gate = "conflicts" if i == 2 else "integration"
            need(action["blocked"]["gate"] == {"gate": gate, "state": "blocked", "count": 1},
                 "No measured failed gate")
            ticks.append(action["blocked"]["checked"])
        else:
            need(action["blocked"] is None, "Unexpected failed check")
    ticks.append(last["checked"])
    need(all(type(t) is int and t > 0 for t in ticks) and ticks == sorted(set(ticks)),
         "Stale or replayed gate evidence")

    def parents(sha):
        return git("show", "-s", "--format=%P", sha).split()

    def files(a, b):
        return git("diff", "--no-renames", "--name-only", a, b).splitlines()

    need(not git("remote") and git("symbolic-ref", "--short", "HEAD") == "main"
         and git("rev-parse", "HEAD") == merged
         and not git("status", "--porcelain", "--untracked-files=no")
         and all(git("rev-parse", f"refs/heads/studio/{idea}/{b}") == new for b in ("integration", "candidate")),
         "Unexpected checkout or changed published integration")
    need(parents(moved) == [initial] and parents(base) == [moved]
         and parents(new) == [old, base] and parents(merged) == [base, new],
         "Local correction or merge did not preserve exact parents")
    need(files(initial, moved) == [LIMIT, NOTE] and files(moved, base) == [LIMIT]
         and files(old, new) == [NOTE] and files(base, merged) == [LIMIT, TALLY]
         and files(initial, old) == [LIMIT, TALLY], "An unrelated change was lost or applied")
    for rev, goal in ((initial, 3), (old, 10), (moved, 6), (base, 3), (merged, 10)):
        need(git("show", f"{rev}:{LIMIT}") == "class Limit { public const int Goal = %d; }" % goal,
             "The conflict or recovered values did not match the lab")
    need(git("show", f"{merged}:{NOTE}") == "Independent project change."
         and git("show", f"{merged}:{TALLY}") == "class Tally { public int Apples; }"
         and all(p["tree"] == git("rev-parse", p["head"] + "^{tree}") for p in (first, last))
         and git("rev-parse", merged + "^{tree}") == last["tree"], "Unverified final content")
    draft = root / "Library/Local-draft.txt"
    need(draft.resolve() == draft and draft.read_bytes() == b"Keep this unpublished draft.\n"
         and not (root / f"worktrees/candidate-{idea}/Local-draft.txt").exists(),
         "Private work was lost or remained in the candidate")
    return {"workflow": idea, "proofs": [first, last], "actions": actions, "result": result}
