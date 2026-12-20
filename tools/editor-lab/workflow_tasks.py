"""Inspect a real Git input merge in synthetic offline Workflow fixtures on macOS."""
import argparse
from contextlib import closing
import hashlib
import json
import mmap
import os
from pathlib import Path
import re
import sqlite3
import subprocess
import sys
import zlib

from review_inputs import need


IDEA = "idea-0001-pier-lighting-offline-review"
QA = "Final QA · 1 of 2 prerequisites complete · Pending"
MARKERS = (".mags-disposable", ".mags-workflow-test")
TASKS = [("base", "unity-systems", "done", [], "other-thread"),
         ("light", "unity-systems", "paused", ["base"], "light-thread"),
         ("qa", "qa-telemetry", "pending", ["base", "light"], None)]
KEYS = [("shift-down", "light"), ("down", "qa"), ("left", "light"), ("right", "qa"),
        ("end", "base"), ("up", "qa"), ("home", "light"), ("escape", ""),
        ("enter", "light"), ("down", "qa")]


def sha(data):
    return hashlib.sha256(data).hexdigest()


def unique(pairs):
    data = dict(pairs)
    need(len(data) == len(pairs), "Duplicate JSON field")
    return data


def parse(data):
    return json.loads(data, object_pairs_hook=unique)


def compact(value):
    return json.dumps(value, separators=(",", ":"), ensure_ascii=False, allow_nan=False).encode()


def exact(actual, expected):
    return json.dumps(actual, sort_keys=True, allow_nan=False) == json.dumps(
        expected, sort_keys=True, allow_nan=False)


def state(step, selected, graph=False):
    return ("STATE", dict(step=step, selected=selected, graph=graph,
                          timeline=step == "timeline", qa=QA if selected else None))


def script(seed):
    rows = [state("start", ""), ("CLICK", "cursor"), state("cursor", "light")]
    for key, selected in KEYS:
        rows.extend([("KEY", key), state(key, selected)])
    rows.extend([
        ("CLICK", "inputs"), ("AUDIT", dict(task="qa", missing=True)), state("missing", "qa"),
        ("CLICK", "graph"), state("graph", "qa", True),
        ("CLICK", "graph-base"), state("graph-select", "base", True),
        ("CLICK", "graph"), state("table", "base"), ("CLICK", "row-light"), state("row", "light"),
        ("GUARD", "changed-selection"), ("CLICK", "inputs"),
        ("AUDIT", dict(task="light", lines=[
            "Plan base · " + seed["base"], "Input snapshot · " + seed["snapshot"],
            f"base · {seed['output']} merged as {seed['snapshot']}"])),
        state("verified", "light"), ("CLICK", "timeline"), state("timeline", "light"), ("DONE", "")
    ])
    return rows


def retry_script(before, after):
    def seen(step, state, blocked=False):
        return "RETRY", dict(step=step, state=state, revision=after if blocked else before,
                             selected=["light", "qa"], kept=1, blocked=blocked)
    return [
        seen("start", "closed"), ("CLICK", "retry-preview"), seen("opened", "review"),
        ("KEY", "shift-enter"), seen("modifier", "review"),
        ("KEY", "escape"), seen("keyboard-back", "closed"),
        ("CLICK", "retry-preview"), seen("reopened", "review"),
        ("CLICK", "retry-back"), seen("button-back", "closed"),
        ("CLICK", "retry-preview"), seen("pending", "review"),
        ("GUARD", "provider-uncertain"), ("CLICK", "retry-confirm"), seen("stopped", "stale", True),
        ("CLICK", "retry-back"), seen("dismissed", "closed", True),
        ("CLICK", "retry-preview"), seen("blocked", "unconfirmed", True),
        ("KEY", "enter"), seen("closed", "closed", True), ("DONE", ""),
    ]


def trace(log, retry=False, recorded_tool=False, recorded_capture=False, motion_layouts=False, save_motion=False, reopen_motion=False):
    for pattern in ("MAGS_RECEIPT", "MAGS_FLOW_FAILED", "panicked at", "MAGS_CHECK_FAILED"):
        need(pattern not in log, "Unexpected command, failed replay or panic")
    events = []
    for line in log.splitlines():
        if "MAGS_FLOW" not in line:
            continue
        need(line.startswith("MAGS_FLOW_"), "Ambiguous evidence line")
        tag, _, value = line[10:].partition(" ")
        events.append((tag, parse(value) if tag in {"SEED", "STATE", "AUDIT", "RETRY"} else value))
    need(events and events[0][0] == "SEED", "Missing fixture identity")
    seed = events[0][1]
    need(set(seed) == {"id", "synthetic", "base", "output", "snapshot", "plan"}
         and seed["id"] == IDEA and seed["synthetic"] is True, "Wrong workflow identity")
    hashes = [seed[k] for k in ("base", "output", "snapshot")]
    need(len(set(hashes)) == 3 and all(isinstance(x, str) and re.fullmatch("[a-f0-9]{40}", x)
                                      and x != "0" * 40 for x in hashes)
         and re.fullmatch("[a-f0-9]{64}", seed["plan"]), "Invalid Git or plan identity")
    if recorded_capture:
        steps = [("CLICK", "row-light"), ("CLICK", "timeline"), ("CLICK", "recorded-open-capture"),
                 ("CAPTURE", "opened")]
        if recorded_capture == "1":
            steps += [("CLICK", "play-vfx-samples"), ("CAPTURE", "playback-blocked"),
                      ("CLICK", "play-vfx-samples"), ("CAPTURE", "playing"),
                      ("CLICK", "vfx-sample-rate"), ("CLICK", "play-animation"),
                      ("CLICK", "next-animation"), ("CAPTURE", "playback-paused"),
                      ("CLICK", "vfx-sample-sheet"), ("CAPTURE", "sheet-returned"),
                      ("CLICK", "saved-vfx-sample"), ("CAPTURE", "timed-sample")]
        if recorded_capture == "upscale":
            steps += [("CLICK", "saved-upscale-comparison"), ("CAPTURE", "second-comparison")]
        if recorded_capture == "golden":
            steps += [("CLICK", "saved-golden-actual"), ("CLICK", "saved-golden-difference"),
                      ("CAPTURE", "golden-difference")]
        if recorded_capture in ("ui-matrix", "ui-screen"):
            steps += [("CLICK", "saved-ui-matrix-4k"), ("CLICK", "saved-ui-matrix-ultrawide"),
                      ("CLICK", "saved-ui-matrix-tall"), ("CAPTURE", "ui-matrix-last")]
        if recorded_capture == "motion":
            steps += [("CLICK", "saved-motion-sheet"), ("CAPTURE", "second-comparison")]
            if motion_layouts:
                steps += [("CLICK", "motion-angle-second"), ("CLICK", "motion-sample-fourth"),
                          ("CAPTURE", "motion-pose"), ("CLICK", "motion-loop"),
                          ("CAPTURE", "motion-loop"), ("CLICK", "motion-sample-fourth"),
                          ("CLICK", "motion-loop"), ("CLICK", "motion-full-sheet"),
                          ("CAPTURE", "motion-sheet-restored"),
                          ("CLICK", "motion-sheet-canvas"), ("CLICK", "motion-sheet-canvas"),
                          ("CAPTURE", "motion-clicked-pose"), ("CLICK", "motion-time-ruler"),
                          ("CAPTURE", "motion-scrubbed-pose"), ("CLICK", "mark-motion-note"),
                          ("CLICK", "motion-full-sheet"), ("CLICK", "jump-motion-note"),
                          ("CAPTURE", "motion-note-restored"), ("CAPTURE", "motion-note-left"),
                          ("CLICK", "recorded-open-capture"), ("CLICK", "motion-angle-second"),
                          ("CLICK", "motion-sample-fourth"), ("CLICK", "saved-motion-sheet"),
                          ("CLICK", "jump-motion-note"), ("CAPTURE", "motion-note-reopened"),
                          ("CLICK", "motion-full-sheet")]
        if reopen_motion:
            at = steps.index(("CLICK", "mark-motion-note"))
            steps[at] = ("CAPTURE", "motion-note-cold-reopen")
        if save_motion:
            need(recorded_capture == "motion" and motion_layouts, "Expected a recorded motion fixture")
            at = steps.index(("CLICK", "mark-motion-note")) + 1
            steps[at:at] = [("CLICK", "save-motion-note"), ("CAPTURE", "motion-note-saved")]
        steps += [("CLICK", "refresh-output"), ("CAPTURE", "rejected"),
                  ("CAPTURE", "returned"), ("DONE", "")]
        need(exact(events[1:], steps), "Wrong capture, replacement or return route")
        return dict(fixture=seed, clicks=[v for k, v in steps if k == "CLICK"],
                    exactCapture=True, changedFileRejected=True, returnedToRecordedEvent=True,
                    fractionalSampleTiming=recorded_capture == "1",
                    verifiedSamplePlayback=recorded_capture == "1",
                    secondComparison=recorded_capture == "upscale",
                    secondMotionSheet=recorded_capture == "motion",
                    goldenComparison=recorded_capture == "golden",
                    uiMatrixFourResolutions=recorded_capture in ("ui-matrix", "ui-screen"),
                    motionPose=motion_layouts,
                    motionLoopComparison=motion_layouts,
                    motionPointerPose=motion_layouts,
                    motionTimeScrub=motion_layouts,
                    motionNoteRestored=motion_layouts,
                    motionNoteAcrossTabs=motion_layouts,
                    motionNoteReloadedFromDisk=save_motion or reopen_motion,
                    motionNoteColdProcessReopen=reopen_motion,
                    execution="saved capture receipt fixture, no invocation")
    if recorded_tool:
        steps = [("CLICK", "row-light"), ("CLICK", "timeline"), ("CLICK", "recorded-open-tool"),
                 ("HISTORY", "opened"), ("CLICK", "tool-back-to-history"),
                 ("HISTORY", "returned"), ("DONE", "")]
        if recorded_tool == "shader-check":
            steps[2:2] = [("CLICK", "recorded-details"), ("HISTORY", "shader-report")]
        need(exact(events[1:], steps), "Wrong recorded result or return route")
        return dict(fixture=seed, clicks=[v for k, v in steps if k == "CLICK"],
                    returnedToRecordedTool=True, skippedCompilerDistinguished=recorded_tool == "shader-check",
                    execution="synthetic history, no invocation")
    if retry:
        rows = [v for k, v in events if k == "RETRY"]
        need(len(rows) == 11 and all(isinstance(v, dict) for v in rows), "Missing recovery observation")
        pins = [rows[i].get("revision") for i in (0, -1)]
        need(all(isinstance(x, str) and re.fullmatch("[a-f0-9]{64}", x) and x != "0" * 64 for x in pins)
             and pins[0] != pins[1], "Missing change of receipt revision")
        need(exact(events[1:], retry_script(*pins)), "Wrong retry selection, guarded click or provider evidence")
        return dict(fixture=seed, states=rows, revisions=pins, clicks=[v for k, v in events if k == "CLICK"],
                    keys=[v for k, v in events if k == "KEY"], execution="blocked before scheduler dispatch")
    need(exact(events[1:], script(seed)), "Wrong key, selected task, graph, receipt or activation")
    return dict(fixture=seed, states=[v for k, v in events if k == "STATE"],
                clicks=[v for k, v in events if k == "CLICK"],
                keys=[v for k, v in events if k == "KEY"],
                audits=[v for k, v in events if k == "AUDIT"],
                staleSelection="refused by the app-level owner check")


def fixture(out):
    out.mkdir(mode=0o700)
    roots = [out / "TaskLab", out / "Pier"]
    for root in roots:
        (root / "Assets").mkdir(parents=True)
        for marker in MARKERS:
            (root / marker).touch(exist_ok=False)
    return roots, identities(roots)


def identities(roots):
    result = []
    for root in roots:
        for path in (root, root / "Assets", *(root / name for name in MARKERS)):
            need(path.resolve(strict=True) == path, "Fixture redirected")
            st = path.stat()
            if path.name in MARKERS:
                need(path.is_file() and st.st_size == 0 and st.st_nlink == 1, "Expected empty fixture markers")
                result.append((st.st_dev, st.st_ino, st.st_ctime_ns))
            else:
                need(path.is_dir(), "Lost fixture directory")
                result.append((st.st_dev, st.st_ino))
        need(not any((root / "Assets").iterdir()) and not any(os.path.lexists(root / path) for path in (
            "ProjectSettings", "Library/AgentBridge/heartbeat.json", ".mags-workspace.json", "worktrees")),
            "Unexpected asset or project activity")
        inbox = root / "Library/AgentBridge/chat/inbox"
        if os.path.lexists(inbox):
            need(inbox.resolve(strict=True) == inbox and not any(inbox.iterdir()), "Chat dispatched")
    return result


def checked(path):
    need(path.resolve(strict=True) == path and path.is_file() and path.stat().st_nlink == 1,
         "Invalid artifact")
    return path


def read(path):
    need(checked(path).stat().st_size < 65536, "Oversized artifact")
    return path.read_bytes()


def git_object(git, oid, kind):
    # The new tiny fixture has only loose objects. Never ask the checkout to run
    # a Git command, checkout filter, fetch, hook or external helper for evidence.
    need(re.fullmatch("[a-f0-9]{40}", oid), "Invalid Git object identity")
    compressed = read(git / "objects" / oid[:2] / oid[2:])
    state = zlib.decompressobj()
    raw = state.decompress(compressed, 65536)
    need(state.eof and not state.unused_data and hashlib.sha1(raw).hexdigest() == oid,
         "Object digest or compressed length mismatch")
    header, sep, content = raw.partition(b"\0")
    need(sep and header == f"{kind} {len(content)}".encode(), "Wrong object kind or length")
    return content


def git_proof(root, seed):
    git = root / ".git"
    base, out, snap = (seed[key] for key in ("base", "output", "snapshot"))
    name = sha(compact([IDEA, "base", out]))
    refs = {"heads/main": out, "mags/fixture-input": snap, "mags/outputs/" + name: out}
    need(read(git / "HEAD") == b"ref: refs/heads/main\n", "Unexpected branch")
    actual = {str(p.relative_to(git / "refs")): read(p) for p in (git / "refs").rglob("*")
              if p.is_file() or p.is_symlink()}
    need(actual == {k: (v + "\n").encode() for k, v in refs.items()}, "Refs changed or a new ref appeared")
    for path in ("packed-refs", "objects/info/alternates", "info/grafts", "index.lock", "MERGE_HEAD"):
        need(not os.path.lexists(git / path), "Unexpected repository state")
    evidence = {}
    for oid, parents, content in [(base, [], b"Unlit\n"), (out, [base], b"Lantern lit\n"),
                                  (snap, [base, out], b"Lantern lit\n")]:
        header = git_object(git, oid, "commit").split(b"\n\n", 1)[0].decode().splitlines()
        need([line[7:] for line in header if line.startswith("parent ")] == parents,
             "Wrong ordered input parents")
        trees = [line[5:] for line in header if line.startswith("tree ")]
        need(len(trees) == 1, "Expected one tree")
        tree = git_object(git, trees[0], "tree")
        entry, sep, identity = tree.partition(b"\0")
        need(entry == b"100644 Task-note.txt" and sep and len(identity) == 20, "Unexpected task tree")
        need(git_object(git, identity.hex(), "blob") == content, "Wrong task bytes")
        evidence[oid] = (trees[0], identity.hex())
    need(evidence[out] == evidence[snap] and read(root / "Task-note.txt") == b"Lantern lit\n",
         "Input tree or source changed")
    return evidence[out]


def retry_pins(conn):
    # Independently reconstruct both snapshots from the one final database. Only
    # the fixture evidence of the provider's unknown outcome is allowed to vary.
    header = conn.execute("""SELECT id,seq,title,prompt,kind,gate,blueprint,constraints,source,created_ms,
                             updated_ms FROM ideas WHERE id=?""", (IDEA,)).fetchone()
    rows, stamps = [], []
    query = """SELECT task_id,role,title,detail,deps,consumes,status,attempts,thread_id,summary,retries,
                      last_turn_id,updated_ms FROM tasks WHERE idea_id=? ORDER BY rowid"""
    for row in conn.execute(query, (IDEA,)):
        name, role, title, detail, deps, consumes, status, attempts, thread, summary, retries, turn, stamp = row
        need(retries == 0 and turn is None and summary is None, "Altered retry, turn or task evidence")
        rows.append([dict(id=name, role=role, title=title, detail=detail, deps=parse(deps),
                          consumes_assets=parse(consumes), status=status, attempts=attempts), thread, summary])
        stamps.append((name, retries, turn, stamp))
    effects = conn.execute("SELECT key,value FROM meta WHERE key GLOB 'effect-v1:*' ORDER BY key").fetchall()
    need(effects == [(f"effect-v1:{IDEA}:light:offline", '{"state":"uncertain"}')],
         "Missing or ambiguous provider evidence")
    return [sha(compact(["retry-v1", compact(header).decode(), rows, stamps, records]))
            for records in ([], effects)]


def database(root, seed, tree, blob, revisions=None, recorded_tool=False, recorded_capture=False):
    db = checked(root / ".gamedev-studio/studio.db")
    for suffix in ("-wal", "-journal", "-shm"):
        sidecar = db.with_name(db.name + suffix)
        if os.path.lexists(sidecar):
            checked(sidecar)
    with closing(sqlite3.connect(db.as_uri() + "?mode=ro", uri=True)) as conn:
        conn.execute("PRAGMA query_only=ON")
        conn.execute("PRAGMA trusted_schema=OFF")
        ideas = conn.execute("SELECT id,gate,kind,blueprint FROM ideas").fetchall()
        need(len(ideas) == 1 and ideas[0][:3] == (IDEA, "approved", "Full-Feature")
             and sha(ideas[0][3].encode()) == seed["plan"], "Plan or fixture approval changed")
        plan = parse(ideas[0][3])
        need([(n["id"], n["role"], n["deps"]) for n in plan["tasks"]] ==
             [(i, role, deps) for i, role, _, deps, _ in TASKS], "Wrong approved dependency graph")
        tasks = TASKS
        if revisions is not None:
            tasks = [(i, role, status, deps, thread)
                     for (i, role, _, deps, thread), status in zip(TASKS, ("done", "failed", "cancelled"))]
            need(exact(revisions, retry_pins(conn)), "Rendered retry review differs from the SQLite snapshot")
        need(conn.execute("SELECT 1 FROM meta WHERE key GLOB 'mags-*-retry:*' LIMIT 1").fetchone() is None,
             "A retry was requested")
        rows = conn.execute("SELECT idea_id,task_id,role,status,deps,thread_id,attempts FROM tasks ORDER BY rowid")
        need([(i, t, r, s, parse(d), th, a) for i, t, r, s, d, th, a in rows] ==
             [(IDEA, t, r, s, deps, th, 0) for t, r, s, deps, th in tasks], "Tasks changed or restarted")
        history_role = ("qa-telemetry" if recorded_capture in ("golden", "accessibility", "ui-matrix") else
                        "2d-ui-design" if recorded_capture == "ui-screen" else
                        "animation-rigging" if recorded_capture in ("cutscene", "motion") else
                        "3d-modeling" if recorded_capture or recorded_tool == "shader-check"
                        else "unity-systems")
        need(conn.execute("SELECT idea_id,task_id,thread_id,role,retired FROM threads ORDER BY thread_id").fetchall()
             == [(IDEA, "light", "light-thread", history_role, 0),
                 (IDEA, "base", "other-thread", "unity-systems", 0)], "Wrong task thread ownership")
        metadata = dict(conn.execute("SELECT key,value FROM meta WHERE instr(key,?) > 0", (IDEA,)))
        bound = dict(base=seed["base"], revision=seed["plan"], fallbacks={})
        def task_input(id_, oid, parents):
            return dict(plan=bound, task=id_, role="unity-systems", predecessors=parents,
                        assets={}, snapshot=oid, scope=dict(targets=[], requiredFiles=[], checks=[]), outputs=[])
        first = task_input("base", seed["base"], {})
        second = task_input("light", seed["snapshot"], {"base": seed["output"]})
        receipt = dict(input=first, commit=seed["output"], tree=tree, changes={"Task-note.txt": blob},
                       assets={}, result=sha(compact("Ready")), runs=[])
        expected = {f"plan-v1:{IDEA}": bound, f"inputs-v1:{IDEA}:base": first,
                    f"inputs-v1:{IDEA}:light": second, f"output-v1:{IDEA}:base": receipt}
        if revisions is not None:
            expected[f"effect-v1:{IDEA}:light:offline"] = dict(state="uncertain")
        need(set(expected) <= set(metadata) and all(exact(parse(metadata[k]), v) for k, v in expected.items()),
             "Input receipt differs from saved parents, commit, plan or role")
        need(not any(k.startswith(("plan-v1:", "inputs-v1:", "output-v1:", "main-merge:", "merge-done:",
                                   "mags-pause:", "mags-drain:", "mags-cancelled:", "effect-v1:", "verified-v1:"))
                     and k not in expected for k in metadata), "Unexpected task or workflow action")
        for table in ("backlog", "checkpoints", "token_usage", "token_ledger", "turn_commits"):
            need(conn.execute(f"SELECT 1 FROM {table} LIMIT 1").fetchone() is None, "Unexpected execution evidence")
        recorded = conn.execute("SELECT thread_id,item_id,kind,status,truncated FROM thread_events").fetchall()
        event = "shader-check-fixture" if recorded_tool == "shader-check" else "console-fixture"
        expected_record = [("light-thread", event, "tool-call", "completed", 0)] if recorded_tool else []
        if recorded_capture:
            event = {"cutscene": "cutscene-capture-fixture", "upscale": "texture-upscale-fixture",
                     "shader": "shader-preview-fixture", "terrain": "terrain-preview-fixture",
                     "accessibility": "accessibility-preview-fixture", "sketch": "level-sketch-preview-fixture",
                     "motion": "motion-contact-fixture", "golden": "golden-compare-fixture",
                     "ui-screen": "ui-screen-preview-fixture",
                     "ui-matrix": "ui-resolution-matrix-fixture"}.get(
                recorded_capture, "vfx-capture-fixture")
            expected_record = [("light-thread", event, "tool-call", "completed", 0)]
        need(recorded == expected_record, "A recorded tool event was changed or executed")


def run(binary, out, hold_ms, retry=False, recorded_tool=False, capture_inputs=None, capture_kind="1", motion_layouts=None, motion_source_sha=None):
    need(sys.platform == "darwin" and 0 <= hold_ms <= 3500, "Use a Mac and a hold of 0–3500 ms")
    binary = binary.resolve(strict=True)
    need(binary.is_file() and os.access(binary, os.X_OK), "Missing development desktop")
    with binary.open("rb") as stream:
        need(stream.read(4) in (b"\xcf\xfa\xed\xfe", b"\xca\xfe\xba\xbe", b"\xca\xfe\xba\xbf"),
             "Expected a Mach-O desktop")
        with mmap.mmap(stream.fileno(), 0, access=mmap.ACCESS_READ) as data:
            for marker in (b"MAGS_FLOW_DONE", b"MAGS_FLOW_GUARD", b".mags-workflow-test"):
                need(data.find(marker) >= 0, "Missing debug replay")
            if retry:
                need(data.find(b"MAGS_WORKFLOW_RETRY") >= 0 and data.find(b"MAGS_FLOW_RETRY") >= 0,
                     "Missing retry review driver")
            binary_hash = hashlib.sha256(data).hexdigest()
    out = out.resolve()
    roots, identity = fixture(out)
    env = dict(PATH="/usr/bin:/bin:/usr/sbin:/sbin", LANG="en_US.UTF-8", HOME=str(out),
               XDG_CONFIG_HOME=str(out / "prefs"), XDG_DATA_HOME=str(out / "data"),
               GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull, GIT_ALLOW_PROTOCOL="",
               GIT_CEILING_DIRECTORIES=str(out), GIT_TERMINAL_PROMPT="0", GIT_AUTHOR_NAME="Offline fixture",
               GIT_AUTHOR_EMAIL="fixture@localhost", GIT_COMMITTER_NAME="Offline fixture",
               GIT_COMMITTER_EMAIL="fixture@localhost", MAGS_EDITOR="1", MAGS_EDITOR_LAB=str(roots[0]),
               MAGS_CHECK_DRAW="1", MAGS_CHECK_INPUT="workflow-tasks", MAGS_DISABLE_STREAM="1",
               MAGS_WORKFLOW_HOLD_MS=str(hold_ms))
    if retry:
        env["MAGS_WORKFLOW_RETRY"] = "1"
    if recorded_tool:
        env["MAGS_WORKFLOW_RECORDED_TOOL"] = "shader-check" if recorded_tool == "shader-check" else "1"
    if capture_inputs:
        env["MAGS_WORKFLOW_RECORDED_CAPTURE"] = capture_kind
        env["MAGS_EDITOR_LAB"] = str(roots[1])
        names = ("saved-scene.png", *(f"sample-{i}.png" for i in range(len(capture_inputs) - 1)))
        for name, path in zip(names, capture_inputs, strict=True):
            path = path.resolve(strict=True)
            data = path.read_bytes()
            need(data.startswith(b"\x89PNG\r\n\x1a\n") and len(data) <= 16 * 1024 * 1024,
                 "Use disposable Scene and preview PNGs")
            (out / name).write_bytes(data)
    if motion_layouts is not None:
        need(capture_kind == "motion", "Motion layouts require the motion capture replay")
        layout_data = motion_layouts.read_bytes()
        need(len(layout_data) <= 64 * 1024, "Oversized motion fixture manifest")
        (out / "motion-layouts.json").write_bytes(layout_data)
    if motion_source_sha is not None:
        need(motion_layouts is not None and re.fullmatch("[a-f0-9]{64}", motion_source_sha),
             "Motion source requires a valid digest and motion layouts")
        (out / "motion-source.sha256").write_text(motion_source_sha)
    save_motion = os.environ.get("MAGS_WORKFLOW_MOTION_SAVE") == "1"
    if save_motion:
        need(capture_kind == "motion" and motion_layouts and motion_source_sha, "Use a recorded GLB motion fixture")
        env["MAGS_WORKFLOW_MOTION_SAVE"] = "1"
    restore = os.environ.get("MAGS_WORKFLOW_MOTION_REOPEN")
    if restore:
        need(not save_motion and capture_kind == "motion" and motion_layouts and motion_source_sha,
             "Use a recorded GLB motion fixture")
        previous = checked(Path(restore).resolve(strict=True))
        need(re.fullmatch(r"[a-f0-9]{64}\.json", previous.name), "Wrong pose note filename")
        note_dir = out / "prefs/gamedev-studio/pose-notes"
        note_dir.mkdir(parents=True, mode=0o700)
        (note_dir / previous.name).write_bytes(read(previous))
        env["MAGS_WORKFLOW_MOTION_REOPEN"] = "1"
    log = out / "input.log"
    with log.open("x") as stream:
        subprocess.run([binary], cwd=out, env=env, stdout=stream, stderr=subprocess.STDOUT,
                       check=True, timeout=95)
    result = trace(checked(log).read_text(), retry, recorded_tool, capture_kind if capture_inputs else False,
                   motion_layouts is not None, save_motion, bool(restore))
    if save_motion or restore:
        files = list((out / "prefs").rglob("pose-notes/*.json"))
        if not files:
            files = list(out.glob("Library/**/pose-notes/*.json"))
        need(len(files) == 1, "Expected one private note file")
        saved = parse(read(files[0]))["notes"]
        need(len(saved) == 1 and saved[0]["text"] == "Left foot slides at contact"
             and saved[0]["key"]["cell"] == [1, 3]
             and saved[0]["key"]["revision"]["model_sha"] == motion_source_sha,
             "Saved pose text, sample or source revision changed")
        note_bytes = read(files[0])
        if restore:
            need(note_bytes == read(previous), "The cold reopening wrote to the note")
        result["poseNoteSHA256"] = sha(note_bytes)
    need(identities(roots) == identity and not os.path.lexists(roots[0] / ".git"),
         "Replaced fixture, marker or repository")
    tree, blob = git_proof(roots[1], result["fixture"])
    database(roots[1], result["fixture"], tree, blob, result.get("revisions"), recorded_tool,
             capture_kind if capture_inputs else False)
    result.update(verifiedInputTree=tree, verifiedOutputBlob=blob, fixtureRecordsMatch=True,
                  recordedTokenRows=0, logSha256=sha(log.read_bytes()), binarySha256=binary_hash)
    if motion_source_sha is not None:
        result.update(motionNoteReferenceGlbSha256=motion_source_sha)
    with (out / "verified.json").open("x") as stream:
        json.dump(result, stream, indent=2)
        stream.write("\n")
    print(json.dumps(result))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--hold-ms", type=int, default=0)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--retry", action="store_true",
                      help="Exercise local retry review and disputed receipt refusal without running tasks")
    mode.add_argument("--recorded-tool", action="store_true",
                      help="Open the owning panel and return to the same read-only tool event")
    mode.add_argument("--recorded-shader-check", action="store_true",
                      help="Verify skipped compiler and platform estimates in the saved Shader Check")
    mode.add_argument("--recorded-capture", type=Path, nargs=3, metavar=("STILL", "FRAME_A", "FRAME_B"),
                      help="Open a verified saved VFX frame set, reject a replacement and return")
    mode.add_argument("--recorded-cutscene", type=Path, nargs=3, metavar=("STILL", "FRAME_A", "FRAME_B"),
                      help="Open a saved Timeline camera set from Workflow and reject a replacement")
    mode.add_argument("--recorded-upscale", type=Path, nargs=3, metavar=("STILL", "TEXTURE_A", "TEXTURE_B"),
                      help="Select a second saved texture comparison beside Scene and reject a replacement")
    mode.add_argument("--recorded-shader", type=Path, nargs=3, metavar=("STILL", "RENDER", "REPLACEMENT"),
                      help="Check a saved shader image beside Scene and reject a replaced PNG")
    mode.add_argument("--recorded-terrain", type=Path, nargs=3, metavar=("STILL", "MAP", "REPLACEMENT"),
                      help="Check the exact recorded terrain map beside Scene and reject a replaced PNG")
    mode.add_argument("--recorded-accessibility", type=Path, nargs=3, metavar=("STILL", "COMPARISON", "REPLACEMENT"),
                      help="Check the exact recorded color vision comparison beside Scene and reject a replacement")
    mode.add_argument("--recorded-sketch", type=Path, nargs=3, metavar=("STILL", "COMPARISON", "REPLACEMENT"),
                      help="Check a saved source and tiles comparison beside Scene and reject a replacement")
    mode.add_argument("--recorded-ui-matrix", type=Path, nargs=5, metavar=("STILL", "HD", "UHD", "WIDE", "TALL"),
                      help="Select every recorded UI wireframe beside Scene and reject a replacement")
    mode.add_argument("--recorded-ui-screen", type=Path, nargs=5, metavar=("STILL", "HD", "UHD", "WIDE", "TALL"),
                      help="Check a 2D/UI generation proposal at four sizes beside Scene")
    mode.add_argument("--recorded-motion", type=Path, nargs=3, metavar=("STILL", "CLIP_A", "CLIP_B"),
                      help="Select a second verified motion sheet beside Scene and refuse a replacement")
    mode.add_argument("--recorded-golden", type=Path, nargs=3, metavar=("STILL", "EXPECTED", "ACTUAL"),
                      help="Open the three reported Golden images beside Scene and reject a replacement")
    parser.add_argument("--motion-layouts", type=Path, help="Replay angle and sample selection using recorded layout metadata")
    parser.add_argument("--motion-source-sha", help="Verify the pose note reference against the supplied GLB digest")
    args = parser.parse_args()
    captures = (
        ("accessibility", args.recorded_accessibility), ("sketch", args.recorded_sketch),
        ("ui-matrix", args.recorded_ui_matrix), ("ui-screen", args.recorded_ui_screen),
        ("golden", args.recorded_golden), ("motion", args.recorded_motion), ("terrain", args.recorded_terrain), ("shader", args.recorded_shader), ("upscale", args.recorded_upscale),
        ("cutscene", args.recorded_cutscene), ("1", args.recorded_capture),
    )
    capture_kind, capture_inputs = next(((kind, selected) for kind, selected in captures if selected), ("1", None))
    run(args.binary, args.out, args.hold_ms, args.retry, "shader-check" if args.recorded_shader_check else args.recorded_tool,
        capture_inputs, capture_kind, args.motion_layouts, args.motion_source_sha)
