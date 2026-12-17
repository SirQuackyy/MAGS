"""Verify native Shift/Ctrl/Cmd Hierarchy input on one attached, clean North Pier clone.

The only Unity changes are selection of the saved lanterns. The replay starts
and ends on the second sibling. A separate status read during comparison must
agree with the native view. No launches of Unity, project edits or retries.
"""
import argparse
import json
import math
import mmap
import os
from pathlib import Path
import re
import subprocess
import threading

from check_components import SCENE, clear_mailbox, fingerprint, need
from check_prefab import lantern
from check_revert import preflight_lantern
from probe import call

HERE = Path(__file__).resolve().parent
GROUPS = ("range", "added")
QUERY = "Pier Lantern"


def twins(before):
    second, parent = lantern(before)
    first = next(r["id"] for r in before["rows"] if r["name"] == QUERY and r["scene"] == SCENE)
    need(all(r["scene"] == SCENE for r in before["rows"]) and first != second,
         "Only the clean single-scene North Pier fixture is supported")
    return first, second, parent


def near(value, target):
    return type(value) in (float, int) and math.isfinite(value) and abs(value - target) < 1e-5


def check_member(row, expected, parent, sign):
    need(row["id"] == expected and row["parent"] == parent and row["name"] == QUERY
         and row["scene"] == SCENE and row["dirty"] is False and row["prefab"] is True
         and len(row["position"]) == 3 and near(row["light"], 3)
         and all(near(x, want) for x, want in zip(row["position"], [1.4 * sign, 1.6, .9 * sign])),
         "Wrong saved twin or changed transform, light, hierarchy or prefab")


def light_comparison(step, required):
    """Require a real comparison paint for the new opt-in proof. Keep legacy traces readable."""
    info = step.get("lightComparison")
    members = step["group"]["members"]
    if not required and info is None and all("lightInfo" not in m for m in members):
        return False
    need(isinstance(info, dict) and info.get("kind") == "Point" and info.get("range") == "10"
         and (step["step"] != "range" or info.get("painted") is True),
         "Point Light comparison was missing, stale or not painted")
    keys = set()
    for row in members:
        value, key = row.get("lightInfo"), row.get("lightKey")
        need(isinstance(key, str) and key and key not in keys and row.get("lightStamp")
             and isinstance(value, dict) and value.get("version") == 1 and value.get("key") == key
             and value.get("type") == "Point" and near(value.get("range"), 10)
             and isinstance(value.get("rgba"), list) and len(value["rgba"]) == 4
             and all(near(a, b) for a, b in zip(value["rgba"], [1, .6, .2, 1]))
             and info.get("color") == value["rgba"], "Light member, range or color changed")
        keys.add(key)
    return True


def unique(pairs):
    data = dict(pairs)
    need(len(data) == len(pairs), "Ambiguous shutdown evidence")
    return data


def check_anchor_paint(paint, before, *, failed):
    counters = {"initialRevision", "elapsedMs", "busy", "inactive", "draws", "missingTitle",
                "missingSearch", "lostFocus"}
    need(type(paint) is dict and set(paint) == counters
         and all(type(v) is int and v >= 0 for v in paint.values())
         and type(before.get("revision")) is int and paint["initialRevision"] == before["revision"]
         and paint["draws"] == paint["missingTitle"] + paint["missingSearch"] + paint["lostFocus"] + int(not failed)
         and (not failed or (paint["elapsedMs"] >= 10000 and paint["busy"] + paint["inactive"] + paint["draws"] > 0)),
         "Missing fresh active frame or inconsistent anchor diagnostics")


def check_anchor_failure(log, before):
    """A closed, failed pre-input replay permits read-only inspection only."""
    lines = log.splitlines()
    prefix = "MAGS_GROUP_ANCHOR_DRAIN "
    need(len(lines) == 3 and re.fullmatch(r'MAGS_RECEIPT "select" ok=true ms=([0-9]+)', lines[0])
         and lines[1].startswith(prefix) and lines[2] == "MAGS_GROUP_FAILED no active fresh paint at anchor",
         "Not a single acknowledged pre-input selection")
    proof = json.loads(lines[1][len(prefix):], object_pairs_hook=unique)
    need(type(proof) is dict and set(proof) == {"workerClosed", "updatesEmpty", "waitMs", "revision", "tree",
                                              "gestures", "mutations", "readOnly", "anchorPaint"}
         and all(proof[k] is True for k in ("workerClosed", "updatesEmpty", "readOnly"))
         and all(type(proof[k]) is int for k in ("waitMs", "revision", "tree", "gestures", "mutations"))
         and proof["gestures"] == proof["mutations"] == 0 and 0 <= proof["waitMs"] <= 8000
         and type(before.get("treeRevision")) is int and proof["tree"] == before["treeRevision"] > 0
         and type(before.get("revision")) is int and proof["revision"] == before["revision"] + 1
         and before.get("playing") is False and before.get("dirty") is False,
         "Unknown selection, worker, input or mutation after anchor timeout")
    check_anchor_paint(proof["anchorPaint"], before, failed=True)
    return proof


def check_shutdown(log):
    """No completion until the original overview receiver and every sender have exited."""
    markers = [line for line in log.splitlines() if line.startswith("MAGS_")]
    prefix = "MAGS_GROUP_DRAIN "
    need(len(markers) >= 3 and markers[-1] == "MAGS_GROUP_DONE" and markers[-2].startswith(prefix)
         and markers[-3].startswith("MAGS_GROUP_STATE ")
         and sum(line.startswith("MAGS_GROUP_DRAIN") for line in markers) == 1
         and sum(line.startswith("MAGS_GROUP_DONE") for line in markers) == 1
         and not any(line.startswith(("MAGS_GROUP_FAILED", "MAGS_INPUT_TIMEOUT")) for line in markers),
         "Missing, repeated or out-of-order group shutdown")

    restored = json.loads(markers[-3].split(" ", 1)[1], object_pairs_hook=unique)
    data = json.loads(markers[-2][len(prefix):], object_pairs_hook=unique)
    need(type(restored) is dict and restored.get("step") == "restored" and restored.get("dirty") is False
         and restored.get("single") is True and restored.get("group") is None
         and type(data) is dict and set(data) == {"workerClosed", "updatesEmpty", "waitMs", "revision", "tree"}
         and data["workerClosed"] is True and data["updatesEmpty"] is True
         and type(data["waitMs"]) is int and 0 <= data["waitMs"] <= 8000
         and all(type(data[k]) is int and type(restored.get(k)) is int and data[k] == restored[k] > 0
                 for k in ("revision", "tree")), "Unconfirmed comparison worker exit or changed restoration")
    return data


def completed_trace(root, out):
    """Do not publish another status read before checking the worker and its mailbox."""
    trace = (out / "input.log").read_text()
    check_shutdown(trace)
    clear_mailbox(root)
    return trace


def verify_trace(log, before, hold, require_light_comparison=False):
    check_shutdown(log)
    first, second, parent = twins(before)
    steps, events, timings = [], [], []
    for line in log.splitlines():
        if line.startswith("MAGS_RECEIPT "):
            match = re.fullmatch(r'MAGS_RECEIPT "(select|selectGroup)" ok=true ms=(\d+)', line)
            need(match, "Unexpected, failed or mutating Unity command")
            events.append(match[1])
            timings.append(int(match[2]))
        elif line.startswith("MAGS_GROUP_DRAIN "):
            events.append("drained")
        elif line.startswith("MAGS_GROUP_STATE "):
            row = json.loads(line.split(" ", 1)[1], object_pairs_hook=unique)
            events.append(row["step"])
            steps.append(row)
        elif line.startswith("MAGS_"):
            events.append(line)
    need(events == ["select", "anchor", "MAGS_GROUP_CLICK search-tree shift=false ctrl=false cmd=false",
                    "find", "MAGS_GROUP_TEXT filter", "filtered",
                    "MAGS_GROUP_CLICK tree-first shift=true ctrl=false cmd=false", "selectGroup",
                    f"MAGS_GROUP_PREVIEW {hold}", "range",
                    "MAGS_GROUP_CLICK tree-first shift=false ctrl=true cmd=false", "selectGroup", "removed",
                    "MAGS_GROUP_CLICK tree-first shift=false ctrl=false cmd=true", "selectGroup", "added",
                    "MAGS_GROUP_CLICK inspector-second shift=false ctrl=false cmd=false", "select",
                    "restored", "drained", "MAGS_GROUP_DONE"], "Unexpected, missing or reordered input or receipt")
    # Retained pre-diagnostic traces remain inspectable. New runs must
    # include the paint receipt before issuing their final independent read.
    if "anchorPaint" in steps[0]:
        check_anchor_paint(steps[0]["anchorPaint"], before, failed=False)
    prior = 0
    groups = []
    for s in steps:
        step = s["step"]
        need(s["query"] == {"anchor": None, "find": ""}.get(step, QUERY)
             and s["dirty"] is False and s["tree"] == before["treeRevision"]
             and type(s["revision"]) is int and s["revision"] >= before["revision"]
             and s.get("single") is (step not in GROUPS) and s.get("paintRevision") == s["revision"]
             and (s["revision"] == prior if step in ("find", "filtered") else s["revision"] > prior),
             "Stale revision, wrong filter, scene change or lost selection")
        prior = s["revision"]
        if step in GROUPS:
            group = s["group"]
            need(s["selection"] is None and group["count"] == 2 and len(group["members"]) == 2
                 and group["primary"] == group["members"][0]["id"]
                 and (step != "range" or s["summary"] is True)
                 and s["light"] == "3" and len(s["position"]) == 3 and s["position"][0] == "Mixed"
                 and s["position"][2] == "Mixed" and near(float(s["position"][1]), 1.6),
                 "Missing painted comparison, wrong axis, or exposed a single editable object")
            rows = {m["id"]: m for m in group["members"]}
            need(set(rows) == {first, second} and all(m["activeSelf"] is True for m in rows.values()),
                 "Range included hidden descendants or different objects")
            check_member(rows[first], first, parent, 1)
            check_member(rows[second], second, parent, -1)
            light_comparison(s, require_light_comparison)
            groups.append(rows)
        else:
            need(s["group"] is None and s["summary"] is False and s["light"] is None
                 and s["position"] is None and s.get("lightComparison") is None, "Stale selection comparison")
            check_member(s["selection"], second, parent, -1)
            need(s["selection"] == steps[0]["selection"], "Single-object state changed")
    need(groups[0] == groups[1], "Member metadata changed after toggling the first sibling")
    for row in groups[0].values():
        if row["id"] == second:
            need({k: v for k, v in row.items() if k not in ("activeSelf", "lightEnabled", "lightStamp", "lightKey", "lightIssue", "lightInfo")} == steps[0]["selection"],
                 "Group and single-object values disagree")
    return steps, timings


def verify_reads(before, steps, compare, after):
    for state in (compare, after):
        need(state["epoch"] == before["epoch"] and state["treeRevision"] == before["treeRevision"]
             and state["activeScene"] == SCENE and state["playing"] is False and state["dirty"] is False
             and state.get("groupSelection") == 1, "Attached Editor, hierarchy or scene changed")
    painted = next(s for s in steps if s["step"] == "range")
    need(compare["revision"] == painted["revision"] and compare["selectionGroup"] == painted["group"]
         and compare["selection"] is None and compare.get("inspector") is None
         and compare.get("inspectorStamp") is None, "Native comparison differs from independent Unity status")
    need(after["revision"] == steps[-1]["revision"] and after["selection"] == steps[0]["selection"]
         and after["selectionGroup"] is None and after["rows"] == before["rows"] and after["limited"] is False,
         "Wrong exact member, revision or hierarchy after the final Inspector click")


def launch(app, out, root, env, read, light_edit=None):
    compare = None
    with (out / "input.log").open("x") as log, subprocess.Popen(
            [app], cwd=out, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
            text=True, errors="replace") as child:
        timer = threading.Timer(105, child.kill)
        timer.start()
        try:
            for line in child.stdout:
                if not line.startswith(("MAGS_RECEIPT ", "MAGS_GROUP_", "MAGS_INPUT_TIMEOUT")):
                    continue
                log.write(line.replace(str(root), "<Lab>").replace(str(out), "<evidence>"))
                log.flush()
                if light_edit is not None:
                    light_edit.observe(line, read, child.pid, out)
                if line.startswith("MAGS_GROUP_PREVIEW "):
                    need(compare is None, "Repeated preview")
                    print(f"Selection comparison visible in desktop PID {child.pid}", flush=True)
                    compare = read("status", componentOverview=True)
                    (out / "compare.json").write_text(json.dumps(compare, indent=2))
            need(child.wait() == 0, "Desktop interrupted. No retry.")
        finally:
            if child.poll() is None:
                child.kill()
            timer.cancel()
    if compare is None and light_edit is None:
        # No additional Unity query and no automatic replay on failure.
        # Export only after observing normal process exit and a drained worker.
        proof = check_anchor_failure((out / "input.log").read_text(), json.loads((out / "before.json").read_text()))
        clear_mailbox(root)
        with (out / "anchor-failed.json").open("x") as marker:
            json.dump(dict(childExit=0, desktopPid=child.pid, proof=proof), marker, indent=2)
    need(compare is not None, "No independent group readback")
    return compare


def run(args, light_edit=None):
    root = args.lab.resolve(strict=True)
    app = args.binary.resolve(strict=True)
    out = args.out.resolve()
    need(root.name == "Lab" and not (root / ".git").exists() and root not in (out, *out.parents)
         and 1000 <= args.hold_ms <= 5000 and args.pid > 0 and app.is_file() and os.access(app, os.X_OK),
         "Require an isolated Lab, exact PID, executable desktop and 1000–5000 ms hold")
    for name in (".mags-disposable", SCENE, "Assets/Editor/PierLab.cs", "Assets/Lantern.prefab",
                 "Assets/Amber.mat", "Library/AgentBridge/heartbeat.json"):
        path = root / name
        need(path.is_file() and path.resolve() == path, "Missing or linked North Pier input")
    for name in ("EditorObjects.cs", "EditorSelectionGroup.cs"):
        rel = Path("Packages/com.studio.agentbridge/Editor/Commands") / name
        need((root / rel).read_bytes() == (HERE.parents[1] / "crates/studio-templates/bundle" / rel).read_bytes(),
             "Require the matching embedded selection bridge")
    preflight_lantern((root / "Assets/Lantern.prefab").read_bytes())

    def attached():
        beat = json.loads((root / "Library/AgentBridge/heartbeat.json").read_text())
        need(beat["pid"] == args.pid and not beat.get("isPlaying")
             and Path(beat["projectPath"]).resolve(strict=True) == root, "Wrong attached Editor")

    with app.open("rb") as binary, mmap.mmap(binary.fileno(), 0, access=mmap.ACCESS_READ) as image:
        need(all(image.find(tag) >= 0 for tag in (b"MAGS_GROUP_DRAIN", b"MAGS_GROUP_ANCHOR_DRAIN")),
             "Use the development binary with comparison and first-paint shutdown proof")
    clear_mailbox(root)
    attached()
    ping = call(root, "ping", {})
    need(ping["pid"] == args.pid and Path(ping["projectPath"]).resolve(strict=True) == root
         and ping["unityVersion"] == "6000.5.10f1" and ping["epoch"], "Wrong Unity session")

    def read(action, **kwargs):
        attached()
        state = call(root, "editor_objects", dict(action=action, editorEpoch=ping["epoch"], **kwargs))
        need(state["epoch"] == ping["epoch"] and state["dirty"] is False and state["playing"] is False
             and state["activeScene"] == SCENE and state.get("groupSelection") == 1, "Wrong session or scene")
        return state

    before = read("snapshot")
    first, second, _ = twins(before)
    original = fingerprint(root)
    out.mkdir(parents=True, exist_ok=False)
    (out / "before.json").write_text(json.dumps(before, indent=2))
    home = out / "home"
    home.mkdir()
    env = dict(PATH="/usr/bin:/bin", HOME=str(home), XDG_CONFIG_HOME=str(home / "config"),
               APPDATA=str(home / "preferences"), LANG="en_US.UTF-8", GIT_ALLOW_PROTOCOL="",
               GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1", MAGS_EDITOR="1",
               MAGS_EDITOR_LAB=str(root), MAGS_CHECK_DRAW="1", MAGS_CHECK_INPUT="hierarchy-selection",
               MAGS_DISABLE_STREAM="1", MAGS_GROUP_FIXTURE="pier-twins-v1", MAGS_GROUP_FIRST=first,
               MAGS_GROUP_SECOND=second, MAGS_GROUP_PID=str(args.pid), MAGS_GROUP_EPOCH=ping["epoch"],
               MAGS_GROUP_TREE=str(before["treeRevision"]), MAGS_GROUP_HOLD_MS=str(args.hold_ms))
    extra = {}
    clear_mailbox(root)
    if light_edit is not None:
        light_edit.arm(root, before, args, env)
    try:
        compare = launch(app, out, root, env, read, light_edit)
        trace = completed_trace(root, out)
        if light_edit is not None:
            trace, extra = light_edit.check(root, trace, before, args.hold_ms)
        steps, times = verify_trace(trace, before, args.hold_ms, getattr(args, "require_light_comparison", False))
        need("anchorPaint" in steps[0], "No fresh active anchor frame receipt")
        after = read("snapshot")
        clear_mailbox(root)
        (out / "after.json").write_text(json.dumps(after, indent=2))
        verify_reads(before, steps, compare, after)
    finally:
        final = fingerprint(root)
        (out / "hashes.json").write_text(json.dumps({"before": original, "after": final}, indent=2))
        need(original == final, "Project sources changed")
    result = dict(verified="live local", clicks=5, nativeStates=len(steps), receiptsMs=times,
                  filteredRange=True, toggles=["Ctrl", "Cmd"], exactTwin=2, mixed=["X", "Z"],
                  independentStatus=True, edits=0, saved=False, dirty=False, sourceUnchanged=True)
    if steps[3].get("lightComparison") is not None:
        result["lightComparison"] = steps[3]["lightComparison"]
    result.update(extra)
    (out / "result.json").write_text(json.dumps(result, indent=2))
    print(json.dumps(result))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("lab", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--pid", type=int, required=True)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--hold-ms", type=int, default=1800, help="Allow an independent group status read")
    parser.add_argument("--require-light-comparison", action="store_true",
                        help="Require the stored RGBA, Point type and range on both exact prefab instances")
    run(parser.parse_args())
