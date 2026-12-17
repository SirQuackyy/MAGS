"""Run the debug-only macOS Chat replay in two previously nonexistent Studios.

The engine bindings and saved replies are synthetic. Panel clicks, text input,
Undo and Redo run in the local GPUI window. No provider or Unity is required.
"""
import argparse
from contextlib import closing
import hashlib
import json
import mmap
import os
from pathlib import Path
import sqlite3
import subprocess
import sys

from review_inputs import need


MARKERS = (".mags-disposable", ".mags-thread-fixture")
PROJECTS = ("Alpha", "Beta")
TABLES = ("ideas", "tasks", "threads", "backlog", "token_usage", "thread_events", "turn_commits")


def observation(step, thread="primary", draft="", confirmed=False, sequence=1):
    alpha = step.startswith("alpha-")
    return dict(step=step, project="Alpha" if alpha else "Beta", thread=thread,
                characters=len(draft), confirmed=confirmed, sequence=sequence,
                steps=["levels", "lighting"] if alpha else ["lighting", "levels"])


EXPECTED = [
    observation("alpha-start"),
    observation("alpha-draft", draft="First unsent"),
    "MAGS_THREAD_CLICK thread-arm",
    observation("alpha-question", draft="First unsent", confirmed=True),
    observation("beta-start"),
    observation("beta-draft", draft="Second unsent"),
    "MAGS_THREAD_CLICK thread-second",
    observation("beta-other", "second"),
    observation("beta-typed", "second", "Other thread"),
    "MAGS_THREAD_KEY ctrl-z",
    observation("beta-undo", "second"),
    "MAGS_THREAD_KEY ctrl-shift-z",
    observation("beta-redo", "second", "Other thread"),
    observation("alpha-return", draft="First unsent", sequence=2),
    "MAGS_THREAD_KEY ctrl-z",
    observation("alpha-history", draft="First unsent", sequence=2),
    observation("beta-return", "second", "Other thread"),
    "MAGS_THREAD_CLICK thread-primary",
    observation("beta-original", draft="Second unsent"),
    "MAGS_THREAD_DONE",
]


def unique(pairs):
    record = dict(pairs)
    need(len(record) == len(pairs), "Duplicate JSON field")
    return record


def exact(actual, expected):
    return json.dumps(actual, sort_keys=True, allow_nan=False) == json.dumps(
        expected, sort_keys=True, allow_nan=False)


PROJECT_STEPS = [
    "click editor-home", "Beta two-projects", "click resume-queue",
    "click editor-home", "Beta two-projects", "click resume-knowledge",
    "click editor-home", "Alpha two-projects", "click resume-knowledge",
    "click editor-home", "Beta two-projects", "click resume-knowledge",
    "preserved-notes stale-refused",
    "click editor-home", "Beta two-projects", "click resume-scene", "scene",
]


def slot(step, visible, active, lane):
    return dict(step=step, visible=visible, active=active, lane=lane,
                background=visible != active, **{"global": 1, "foreignIdeas": 0})


SLOT_EVENTS = [
    slot("initial", "Beta", "Beta", "B"),
    slot("before-alpha", "Beta", "Alpha", "B"),
    slot("alpha", "Alpha", "Alpha", "A+"),
    observation("alpha-active", draft="First unsent", sequence=2),
    slot("before-beta", "Alpha", "Beta", "A+"),
    slot("beta", "Beta", "Beta", "B+"),
    observation("beta-active", draft="Second unsent"),
]


def switched(source, target):
    return {"from": source, "to": target, "loaded": 2, "reused": True, "policy": "keep-running",
            "paused": "Alpha", "service": False, "saved": True, "backgroundNotice": True}


SWITCH_CLICKS = ["MAGS_PROJECTS click editor-home", "MAGS_PROJECTS click recent-switch"]
SWITCH_EVENTS = [
    *SWITCH_CLICKS, slot("alpha-switch", "Alpha", "Alpha", "A"),
    observation("alpha-switch", draft="First unsent", sequence=2), switched("Beta", "Alpha"),
    *SWITCH_CLICKS, slot("beta-switch", "Beta", "Beta", "B"),
    observation("beta-switch", draft="Second unsent"), switched("Alpha", "Beta"),
]


def guarded_events():
    return [dict(item, workflowGuards={
        "retired": True, "previousInputCleared": True,
        "repairDraft": "restored" if item["to"] == "Beta" else "absent",
    }) if isinstance(item, dict) and "reused" in item else item for item in SWITCH_EVENTS]


def verify(log, projects=False, events=False, switch=False, workflow_guards=False):
    need(not workflow_guards or switch, "Confirmations require the production picker")
    need(sum(map(bool, (projects, events, switch))) <= 1, "Use separate fixtures for replay modes")
    for marker in ("MAGS_SLOT", "MAGS_THREAD", "MAGS_SWITCH", "MAGS_PROJECTS"):
        need(all(line.startswith(marker) for line in log.splitlines() if marker in line), "Ambiguous replay marker")
    for denied in ("MAGS_RECEIPT", "MAGS_THREAD_BLOCKED", "MAGS_THREAD_FAILED",
                   "panicked at", "First unsent", "Second unsent", "Other thread",
                   "query draft", "note draft", "repair draft", "Late result"):
        need(denied not in log, "Dispatch, failure or draft exposed in log")
    records = []
    for line in log.splitlines():
        if "MAGS_SWITCH" in line:
            need(switch and line.startswith("MAGS_SWITCH "), "Unexpected project switch")
            item = json.loads(line.split(" ", 1)[1], object_pairs_hook=unique)
            need(isinstance(item, dict) and "reused" in item, "Unexpected switch outcome")
            records.append(item)
            continue
        if switch and "MAGS_PROJECTS" in line:
            records.append(line)
            continue
        if "MAGS_SLOT" in line:
            need((events or switch) and line.startswith("MAGS_SLOT "), "Unexpected project inbox check")
            item = json.loads(line.split(" ", 1)[1], object_pairs_hook=unique)
            need(isinstance(item, dict) and "visible" in item, "Unexpected inbox observation")
            records.append(item)
            continue
        if "MAGS_THREAD" not in line:
            continue
        if line.startswith("MAGS_THREAD "):
            item = json.loads(line.split(" ", 1)[1], object_pairs_hook=unique)
            need(isinstance(item, dict) and "project" in item, "Unexpected thread observation")
            records.append(item)
        else:
            records.append(line)
    picks = guarded_events() if workflow_guards else SWITCH_EVENTS
    extension = SLOT_EVENTS + picks if switch else SLOT_EVENTS if events else []
    expected = EXPECTED[:-1] + extension + EXPECTED[-1:]
    need(exact(records, expected), "Wrong observation, missing handoff or repeated input")
    steps = [line for line in log.splitlines() if "MAGS_PROJECTS" in line]
    need(steps == (["MAGS_PROJECTS " + step for step in PROJECT_STEPS] if projects else SWITCH_CLICKS * 2 if switch else []),
         "Wrong, missing or repeated project activity")
    if projects:
        need(log.index("beta-original") < log.index(steps[0]) < log.index(steps[-1]) < log.index("MAGS_THREAD_DONE"),
             "Project controls used outside the verified session")
    return dict(observations=[r for r in records if isinstance(r, dict) and "project" in r],
                engineHandoffs=[r for r in records if isinstance(r, dict) and "visible" in r],
                clicks=[r.split()[1] for r in records if str(r).startswith("MAGS_THREAD_CLICK ")],
                keys=[r.split()[1] for r in records if str(r).startswith("MAGS_THREAD_KEY ")],
                switches=[r for r in records if isinstance(r, dict) and "reused" in r],
                projectSwitch=("Projects dock · already-open Studio" if switch else
                               "Engines.activate + delayed app binding" if events else "app-level Studio binding"),
                stream="synthetic local fixture",
                dispatches=0, projectReplay=steps)


def fixture(out):
    out.mkdir(mode=0o700)
    roots = [out / "ThreadLab", *(out / project / "Pier" for project in PROJECTS)]
    for root in roots:
        (root / "Assets").mkdir(parents=True)
        for name in MARKERS:
            (root / name).touch(exist_ok=False)
    return roots, fingerprint(roots)


def fingerprint(roots):
    identities = []
    for root in roots:
        for path in (root, root / "Assets", *(root / name for name in MARKERS)):
            need(path.resolve(strict=True) == path, "Replaced fixture path")
            stat = path.stat()
            if path.name in MARKERS:
                need(path.is_file() and stat.st_size == 0 and stat.st_nlink == 1, "Invalid marker")
                identities.append((stat.st_dev, stat.st_ino, stat.st_ctime_ns))
            else:
                need(path.is_dir(), "Missing fixture directory")
                identities.append((stat.st_dev, stat.st_ino))
        need(not any((root / "Assets").iterdir()), "Unexpected asset")
        need(not any(os.path.lexists(root / name) for name in
                     ("ProjectSettings", ".git", ".mags-workspace.json", "Library/AgentBridge/heartbeat.json")),
             "Unexpected project, repository or Editor")
    return identities


def file(path):
    need(path.resolve(strict=True) == path and path.is_file() and path.stat().st_nlink == 1,
         "Invalid fixture file")
    return path


def payload(path):
    need(file(path).stat().st_size < 65536, "Oversized Chat file")
    return json.loads(path.read_bytes(), object_pairs_hook=unique)


def expected_history(project):
    base = dict(role="assistant", ts=0, replyTo=None, selectionSummary=None, diff=None,
                **{"from": "unity"})
    messages = [
        dict(base, id="fixture-ready", mode="edit", text=f"{project} · Edit ready for review",
             state="ready", idea="fixture-edit"),
        dict(base, id="fixture-stream", mode="ask", text="", state="streaming", idea=None),
    ]
    first = dict(id="primary", title="Lantern rig", createdMs=20, updatedMs=20,
                 threadId=f"{project}-thread", messages=messages)
    second = dict(id="second", title="Material notes", createdMs=10,
                  updatedMs=30 if project == "Alpha" else 10, threadId=None, messages=[])
    return dict(version=1, conversations=[second, first] if project == "Alpha" else [first, second])


def expected_stream(project):
    advanced = project == "Alpha"
    text = "Alpha · Inspection continued" if advanced else "Beta · Inspecting lights"
    return dict(id="fixture-stream", conversation="primary", seq=2 if advanced else 1,
                state="streaming", text=text, idea=None, diff=None, error=None)


def switch_preferences(roots):
    import tomllib

    hub, alpha, beta = roots
    path = file(hub.parent / "prefs/gamedev-studio/config.toml")
    need(path.stat().st_size <= 1024 * 1024, "Unexpected test configuration size")
    cfg = tomllib.loads(path.read_text())
    expected = [dict(name="Pier", path=str(root)) for root in (alpha, beta)]
    workspace = cfg.get("workspace", {})
    need(exact(cfg.get("projects"), expected) and cfg.get("last_project") == str(beta)
         and workspace.get("background") == "keep-running" and exact(workspace.get("max_background"), 1)
         and "daily_cap" not in workspace, "Workspace or last project changed")
    return dict(lastProject="Beta", background="keep-running", maxBackground=1, paused="Alpha")


def verify_disk(roots, baseline, switch=False):
    need(fingerprint(roots) == baseline, "Fixture root, Assets or marker changed")
    hub, *studios = roots
    need(not os.path.lexists(hub / "Library/AgentBridge/chat"), "Chat written in inactive project")
    observed = {}
    for root, label in zip(studios, PROJECTS):
        chat = root / "Library/AgentBridge/chat"
        need(chat.resolve(strict=True) == chat and {p.name for p in chat.iterdir()}
             <= {"inbox", "history.json", "stream"}, "Unexpected Chat output")
        inbox = chat / "inbox"
        if os.path.lexists(inbox):
            need(inbox.resolve(strict=True) == inbox and not any(inbox.iterdir()),
                 "Submitted or claimed Chat request")
        history = chat / "history.json"
        stream = chat / "stream/fixture-stream.json"
        need(list(stream.parent.iterdir()) == [stream], "Additional or missing stream")
        need(exact(payload(history), expected_history(label)), "Saved conversation changed")
        state = payload(stream)
        updated = state.pop("updatedMs", None)
        need(type(updated) is int and updated > 0 and exact(state, expected_stream(label)),
             "Stream stale or crossed projects")
        db = file(root / ".gamedev-studio/studio.db")
        for suffix in ("-wal", "-shm", "-journal"):
            sidecar = db.with_name(db.name + suffix)
            if os.path.lexists(sidecar):
                file(sidecar)
        with closing(sqlite3.connect(db.as_uri() + "?mode=ro", uri=True)) as conn:
            conn.execute("PRAGMA query_only=ON")
            conn.execute("PRAGMA trusted_schema=OFF")
            if switch:
                rows = conn.execute("SELECT key,value FROM meta WHERE key GLOB 'mags-sync-*'").fetchall()
                need(rows == ([("mags-sync-paused", "yes")] if label == "Alpha" else []),
                     "Sync pause changed or leaked between projects")
            for table in TABLES:
                need(conn.execute(f"SELECT 1 FROM {table} LIMIT 1").fetchone() is None,
                     "Unexpected persisted Studio work")
        observed[label] = dict(historySha256=hashlib.sha256(history.read_bytes()).hexdigest(),
                               streamSha256=hashlib.sha256(stream.read_bytes()).hexdigest(),
                               emptyTables=list(TABLES), emptyInbox=True)
    return observed


def verify_draft_focus(log, expected):
    rows = [line for line in log.splitlines() if "MAGS_DRAFT_FOCUS" in line]
    need(rows == (["MAGS_DRAFT_FOCUS Alpha ctrl-k enter stale-rejected",
                   "MAGS_DRAFT_FOCUS Beta cmd-k enter stale-rejected"] if expected else []),
         "Missing, stale or repeated request focus")
    if expected:
        switches = [i for i, row in enumerate(log.splitlines()) if row.startswith("MAGS_SWITCH ")]
        controls = [i for i, row in enumerate(log.splitlines()) if row == "MAGS_PROJECTS click recent-switch"]
        focus = [i for i, row in enumerate(log.splitlines()) if row in rows]
        need(len(switches) == len(controls) == len(focus) == 2 and
             controls[0] < focus[0] < switches[0] < controls[1] < focus[1] < switches[1],
             "Request focus crossed a switch boundary")
    return rows


def run(binary, out, hold_ms, projects=False, events=False, switch=False, workflow_guards=False, resume=False, outputs=False):
    need(not resume or switch, "Pass --switch with --resume-draft")
    need(not workflow_guards or switch, "Pass --switch with --workflow-guards")
    need(sum(map(bool, (projects, events, switch, outputs))) <= 1, "Use separate marked fixtures")
    if switch:
        need(sys.version_info >= (3, 11), "Use Python 3.11+ to inspect saved project preferences")
    need(sys.platform == "darwin" and 0 <= hold_ms <= 3500, "Use a Mac and hold 0–3500 ms")
    binary = binary.resolve(strict=True)
    need(binary.is_file() and os.access(binary, os.X_OK), "Missing executable")
    with binary.open("rb") as stream:
        need(stream.read(4) in (b"\xcf\xfa\xed\xfe", b"\xca\xfe\xba\xbe", b"\xca\xfe\xba\xbf"),
             "Expected macOS development executable")
        with mmap.mmap(stream.fileno(), 0, access=mmap.ACCESS_READ) as data:
            for marker in (b"MAGS_THREAD_BLOCKED", b"MAGS_THREAD_DONE", b".mags-thread-fixture"):
                need(data.find(marker) >= 0, "Missing opt-in driver")
            if switch:
                need(data.find(b"MAGS_THREAD_PICKER") >= 0 and data.find(b"MAGS_SWITCH") >= 0,
                     "Missing project picker replay")
            if workflow_guards:
                need(data.find(b"MAGS_THREAD_WORKFLOW_GUARDS") >= 0 and data.find(b"workflowGuards") >= 0,
                     "Missing workflow confirmation replay")
            if events or switch:
                need(data.find(b"MAGS_THREAD_EVENTS") >= 0 and data.find(b"MAGS_SLOT") >= 0,
                     "Missing desktop event replay")
            binary_hash = hashlib.sha256(data).hexdigest()
    out = out.resolve()
    roots, baseline = fixture(out)
    env = dict(PATH="/usr/bin:/bin:/usr/sbin:/sbin", LANG="en_US.UTF-8", HOME=str(out),
               XDG_CONFIG_HOME=str(out / "prefs"), XDG_DATA_HOME=str(out / "data"),
               GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull, GIT_ALLOW_PROTOCOL="",
               GIT_CEILING_DIRECTORIES=str(out), GIT_TERMINAL_PROMPT="0",
               MAGS_EDITOR="1", MAGS_EDITOR_LAB=str(roots[0]), MAGS_CHECK_INPUT="thread-switch",
               MAGS_CHECK_DRAW="1", MAGS_DISABLE_STREAM="1", MAGS_THREAD_HOLD_MS=str(hold_ms))
    if projects or switch:
        env["MAGS_PROJECTS_CHECK"] = "1"
    if events or switch:
        env["MAGS_THREAD_EVENTS"] = "1"
    if switch:
        env["MAGS_THREAD_PICKER"] = "1"
    if workflow_guards:
        env["MAGS_THREAD_WORKFLOW_GUARDS"] = "1"
    if resume:
        env["MAGS_RESUME_REQUEST"] = "1"
    if outputs:
        env["MAGS_THREAD_OUTPUTS"] = "1"
    log = out / "input.log"
    with log.open("x") as stream:
        subprocess.run([binary], cwd=out, env=env, stdout=stream, stderr=subprocess.STDOUT,
                       check=True, timeout=70)
    result = verify(file(log).read_text(), projects, events, switch, workflow_guards)
    draft_rows = verify_draft_focus(file(log).read_text(), resume)
    if resume:
        result["focus"] = draft_rows
    if switch:
        result["preferences"] = switch_preferences(roots)
    output_rows = [line for line in file(log).read_text().splitlines()
                   if line.startswith("MAGS_OUTPUT_SWITCH ")]
    need(output_rows == ([
        "MAGS_OUTPUT_SWITCH opened beta-review.txt Store kit",
        "MAGS_OUTPUT_SWITCH dismissed beta-review.txt",
        "MAGS_OUTPUT_SWITCH opened alpha-review.txt Storyboard shots",
        "MAGS_OUTPUT_SWITCH dismissed alpha-review.txt",
    ] if outputs else []), "Previous preview survived a project switch")
    if outputs:
        for name, source in (("beta", "Beta"), ("alpha", "Alpha")):
            need(file(roots[0] / f"{name}-review.txt").read_text() == f"{source} fixture result\n",
                 "Preview file changed")
        result["reviewSwitch"] = output_rows
    result.update(projects=verify_disk(roots, baseline, switch), binarySha256=binary_hash,
                  logSha256=hashlib.sha256(log.read_bytes()).hexdigest())
    with (out / "verified.json").open("x") as stream:
        json.dump(result, stream, indent=2)
        stream.write("\n")
    print(json.dumps(result))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", required=True, type=Path)
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--hold-ms", type=int, default=0)
    extension = parser.add_mutually_exclusive_group()
    extension.add_argument("--projects", action="store_true")
    extension.add_argument("--events", action="store_true",
                           help="Delay project publication while two real engine channels forward synthetic events")
    extension.add_argument("--switch", action="store_true",
                           help="Add two production Switch clicks between the already-open disposable Studios")
    extension.add_argument("--outputs", action="store_true",
                           help="Validate result dismissal between Studio sessions sharing a visible preview root")
    parser.add_argument("--workflow-guards", action="store_true",
                        help="With --switch, seed inert pending actions and check feedback ownership")
    parser.add_argument("--resume-draft", action="store_true",
                        help="Use the command palette to focus the exact unsent request after both switches")
    args = parser.parse_args()
    run(args.binary, args.out, args.hold_ms, args.projects, args.events, args.switch, args.workflow_guards, args.resume_draft, args.outputs)
