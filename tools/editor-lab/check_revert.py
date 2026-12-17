"""One native, reversible Light override in an attached disposable North Pier Lab.

Requires --write. The positive review is cancelled once, then opened again and
confirmed. Ctrl+Z must restore the edited intensity, then its original inherited
value. A lost acknowledgement stops the run. Never save or retry the gesture.
"""
import argparse
import json
import os
from pathlib import Path
import re
import secrets
import struct
import subprocess
import threading
import time

from check_components import SCENE, fingerprint, need
from check_prefab import finite, lantern, verify_component
from probe import call

HERE = Path(__file__).resolve().parent
PREFIXES = ("MAGS_RECEIPT ", "MAGS_INPUT_TIMEOUT", "MAGS_COMPONENT_", "MAGS_REVERT_", "MAGS_PREFAB_")
STEPS = ("original", "edited", "review", "cancelled", "review-again", "reverted", "undo-revert", "restored")


def digest(value):
    return isinstance(value, str) and re.fullmatch("[a-f0-9]{64}", value)


def verify_trace(log, before, capture=False):
    target, _ = lantern(before)
    events, states, times = [], [], []
    for line in log.splitlines():
        if not line.startswith(PREFIXES):
            continue
        tag, _, data = line.partition(" ")
        if tag == "MAGS_RECEIPT":
            match = re.fullmatch(r'"(select|inspect|undo|snapshot)" ok=true ms=(\d+)', data)
            need(match, "Unconfirmed or unrelated Unity request")
            events.append(match[1])
            times.append(int(match[2]))
        elif tag == "MAGS_REVERT_STATE":
            state = json.loads(data)
            states.append(state)
            events.append(state["step"])
        elif tag == "MAGS_COMPONENT_STEP":
            events.append(json.loads(data))
        elif tag == "MAGS_PREFAB_PAINT":
            paint = json.loads(data)
            need(finite(paint["w"]) and finite(paint["h"]) and paint["w"] >= 12 and paint["h"] >= 8,
                 "Missing or collapsed visible target")
            events.append("paint " + paint["tag"])
        elif tag in ("MAGS_COMPONENT_CLICK", "MAGS_REVERT_INPUT", "MAGS_REVERT_CAPTURE"):
            events.append(tag + " " + data)
        else:
            need(line == "MAGS_REVERT_DONE", "Unexpected activity or interrupted Inspector replay")
            events.append("done")
    need(tuple(r["step"] for r in states) == STEPS, "Missing or repeated state")
    base, edited, first, cancelled, second, reverted, undone, restored = states
    page, revision, key = base["page"], base["revision"], base["key"]
    need(type(page) is int and 0 <= page < 80 and key.startswith(before["epoch"] + ".")
         and type(revision) is int and revision >= before["revision"]
         and edited["signature"] != base["signature"], "Stale identity or missing edit")
    need(revision < edited["revision"] == first["revision"] == cancelled["revision"] == second["revision"]
         < reverted["revision"] < undone["revision"] < restored["revision"], "Bad mutation order")
    for s in states:
        override = s["step"] in ("edited", "review", "cancelled", "review-again", "undo-revert")
        need(s["source"] == target and s["key"] == key and s["page"] == page
             and s["tree"] == before["treeRevision"] and type(s["revision"]) is int
             and type(s["dirty"]) is bool and (s["step"] == "restored" or s["dirty"] is (s is not base))
             and s["override"] is override and s["value"] == (3.75 if override else 3)
             and digest(s["signature"]) and s["signature"] == (edited if override else base)["signature"],
             "Changed selection, serialized signature, origin or intensity")
        if s["step"] not in ("review", "review-again"):
            need(s["review"] is None, "Unexpected pending review")
    review = first["review"]
    need(review == second["review"] and review["op"] == "revert" and review["key"] == key
         and review["type"] == "UnityEngine.Light" and review["label"] == "Light"
         and review["kind"] == "float" and review["path"] == "m_Intensity"
         and review["page"] == 0 and review["propertyPage"] == page and type(review["slot"]) is int
         and 0 < review["slot"] <= 8 and review["source"] == "Lantern.prefab"
         and review["signature"] == edited["signature"] and digest(review["proof"])
         and review["before"] == "3.75" and review["after"] in ("3", "3.0"),
         "Wrong or stale prefab comparison")

    def step(name, current, field=False):
        return dict(step=name, revision=revision, propertyPage=current,
                    catalogPage=None, field=field, confirm=False)

    expected = ["select", step("ctrl-3", None)]
    for i in range(page + 1):
        name = "component-read-light" if i == 0 else "property-next"
        expected += ["MAGS_COMPONENT_CLICK " + name, "inspect", step(name, i)]
    expected += ["original", "MAGS_COMPONENT_CLICK property-intensity", step("property-intensity", page, True),
                 "MAGS_REVERT_INPUT enter", "inspect", "edited",
                 "MAGS_COMPONENT_CLICK property-revert-intensity", "paint component-confirm", "review"]
    if capture:
        expected += ["MAGS_REVERT_CAPTURE review"]
    expected += ["MAGS_COMPONENT_CLICK component-cancel", "cancelled",
                 "MAGS_COMPONENT_CLICK property-revert-intensity", "paint component-confirm", "review-again",
                 "MAGS_COMPONENT_CLICK component-confirm", "inspect", "reverted", "paint property-intensity"]
    if capture:
        expected += ["MAGS_REVERT_CAPTURE reverted"]
    # Editor::received synchronously starts a hierarchy snapshot for every
    # successful Undo. Native readback waits for both requests to finish.
    expected += ["MAGS_REVERT_INPUT ctrl-z", "undo", "snapshot", "undo-revert",
                 "MAGS_REVERT_INPUT ctrl-z", "undo", "snapshot", "restored", "done"]
    need(json.dumps(events, sort_keys=True) == json.dumps(expected, sort_keys=True),
         "Missing, extra or reordered clicks, paints, keys or responses")
    return states, times


def exact(left, right):
    # Structural equality without Python's implicit True == 1 or 0 == 0.0.
    def encode(v):
        return json.dumps(v, allow_nan=False, sort_keys=True, separators=(",", ":"))
    return encode(left) == encode(right)


def verify_pair(before, last, snapshot, read):
    source, parent = lantern(before)
    need(exact(snapshot["rows"], before["rows"]) and snapshot["limited"] is False,
         "Saved hierarchy membership changed")
    # EditorObjects increments this cache counter on a deferred Unity
    # hierarchyChanged event, independently of the guarded object revision.
    # Only one increment after the final native observation can be reconciled.
    start, a, b = before["treeRevision"], snapshot["treeRevision"], read["treeRevision"]
    need(all(type(n) is int for n in (start, a, b, last["tree"]))
         and start == last["tree"] and start <= a <= b <= start + 1,
         "Unexpected hierarchy revision sequence")
    for s in (snapshot, read):
        sel = s["selection"]
        need(type(s["revision"]) is int and s["revision"] == last["revision"]
             and s["epoch"] == before["epoch"] and s["activeScene"] == SCENE and s["playing"] is False
             and s["dirty"] is last["dirty"] and sel["id"] == source and sel["parent"] == parent
             and sel["scene"] == SCENE and sel["prefab"] is True and sel["name"] == "Pier Lantern"
             and sel["dirty"] is last["dirty"] and sel["position"][0] < 0,
             "Edited target, session, scene or revision changed")
    def common(s):
        return {k: v for k, v in s.items()
                if k not in ("rows", "limited", "treeRevision", "inspector", "inspectorStamp")}
    need(exact(common(read), common(snapshot)), "Selection or scene changed during final field read")
    verify_component(read, dict(type="UnityEngine.Light", key=last["key"], page=last["page"],
                                path="m_Intensity", signature=last["signature"],
                                origin="inherited", editable=True, value=3))
    return b != start


def verify_final(before, last, snapshot, read, rechecks=()):
    advanced = verify_pair(before, last, snapshot, read)
    need(len(rechecks) == (2 if advanced else 0), "Missing or unexpected independent hierarchy snapshots")
    for checked in rechecks:
        # Compare all fields, including the complete ordered rows, loaded
        # scene scope, exact selected transform and the new counter itself.
        need(exact(checked, dict(snapshot, treeRevision=read["treeRevision"])),
             "Hierarchy, session or scene failed to settle at the verified revision")


def capture_frame(helper, child, out, label, env):
    need(label in ("review", "reverted") and child.poll() is None, "Invalid capture target")
    destination = out / (label + ".png")
    need(not destination.exists() and not destination.is_symlink(), "Capture already exists")
    subprocess.run([helper, str(child.pid), destination], cwd=out,
                   env={k: env[k] for k in ("PATH", "HOME", "LANG")},
                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                   timeout=int(env["MAGS_COMPONENT_HOLD_MS"]) / 1000 * .95, check=True)
    need(destination.is_file() and not destination.is_symlink(), "Expected one fresh PNG")
    with destination.open("rb") as f:
        head = f.read(24)
    need(len(head) == 24 and head[:8] == b"\x89PNG\r\n\x1a\n" and head[12:16] == b"IHDR"
         and min(struct.unpack(">II", head[16:24])) >= 100, "Invalid capture header or dimensions")


def launch(app, out, root, env, helper):
    # Retain only lab receipts. Never inherit credentials, emit a full app log
    # or leave a desktop running after the deadline.
    captures, failures = [], []
    with (out / "input.log").open("x") as log, subprocess.Popen(
            [app], cwd=out, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
            text=True, errors="replace") as child:
        timer = threading.Timer(110, child.kill)
        timer.start()
        try:
            for line in child.stdout:
                if line.startswith(PREFIXES):
                    log.write(line.replace(str(root), "<Lab>").replace(str(out), "<evidence>"))
                    log.flush()
                    if line.startswith(("MAGS_REVERT_CAPTURE ", "MAGS_COMPONENT_FAILED")):
                        print(line.split(" ", 1)[0] if "FAILED" in line else line.strip(), flush=True)
                    if helper and line.startswith("MAGS_REVERT_CAPTURE "):
                        label = line.strip().split(" ", 1)[1]
                        try:
                            capture_frame(helper, child, out, label, env)
                            captures.append(label)
                        except (subprocess.SubprocessError, OSError, ValueError):
                            # Capture failure must never interrupt the verified Undo path.
                            failures.append(label)
            need(child.wait() == 0, "Desktop interrupted, no retry")
        finally:
            timer.cancel()
    return captures, failures


def preflight_lantern(asset):
    # Older North Pier fixtures saved a plain Light with no MonoBehaviour.
    # A selection would make the Unity URP Inspector add data implicitly.
    # Recognize only that definite failure before arming the one-shot test.
    # Unity's selection guard remains authoritative for all other formats.
    if asset.startswith(b"%YAML") and re.search(rb"(?m)^--- !u!108 ", asset):
        need(re.search(rb"(?m)^--- !u!114 ", asset),
             "Unprepared URP Light. Generate a fresh disposable lab with the current PierLab.Create.")


def run(args):
    root = args.lab.resolve(strict=True)
    app = args.binary.resolve(strict=True)
    out = args.out.resolve()
    need(args.write and root.name == "Lab" and not (root / ".git").exists() and args.pid > 0
         and root not in (out, *out.parents) and app.is_file() and os.access(app, os.X_OK)
         and 0 <= args.hold_ms <= 5000, "Explicit --write, isolated Lab, PID and fresh output required")
    helper = args.capture_helper.resolve(strict=True) if args.capture_helper else None
    if helper:
        need(helper.is_file() and os.access(helper, os.X_OK) and args.hold_ms >= 1000,
             "Capture requires an executable helper and --hold-ms 1000 or longer")
    beat_file = root / "Library/AgentBridge/heartbeat.json"
    for name in (".mags-disposable", SCENE, "Assets/Editor/PierLab.cs", "Assets/Lantern.prefab",
                 "Assets/Amber.mat", "Library/AgentBridge/heartbeat.json"):
        path = root / name
        need(path.is_file() and path.resolve() == path, "Missing or linked lab marker or resource")
    preflight_lantern((root / "Assets/Lantern.prefab").read_bytes())
    package = Path("Packages/com.studio.agentbridge/Editor")
    for file in ("EditorInspector.cs", "EditorInspectorEdit.cs", "EditorObjects.cs"):
        rel = package / "Commands" / file
        need((root / rel).read_bytes() == (HERE.parents[1] / "crates/studio-templates/bundle" / rel).read_bytes(),
             "Use the matching embedded Inspector bridge")
    need("Inspector revert requires the attached desktop." in (root / package / "Core/Bridge.cs").read_text(),
         "Missing attached desktop guard")
    marker = root / "Library/MagsInspectorRevert.json"
    issued = marker.with_suffix(".issued")
    need(all(not p.exists() and not p.is_symlink() for p in (marker, issued)),
         "One-shot replay already armed. No retry on this copy.")

    def attached():
        beat = json.loads(beat_file.read_text())
        need(beat["pid"] == args.pid and not beat.get("isPlaying")
             and Path(beat["projectPath"]).resolve(strict=True) == root, "Wrong Editor or project")

    attached()
    ping = call(root, "ping", {})
    need(ping["pid"] == args.pid and Path(ping["projectPath"]).resolve(strict=True) == root
         and ping["unityVersion"] == "6000.5.10f1" and ping["epoch"], "Unexpected Unity session")
    epoch = ping["epoch"]

    def read(action, **extra):
        attached()
        state = call(root, "editor_objects", dict(editorEpoch=epoch, action=action, **extra))
        need(state["epoch"] == epoch and state["activeScene"] == SCENE and state["playing"] is False
             and state["componentInspector"] == 1, "Editor session changed")
        return state

    before = read("snapshot")
    source, _ = lantern(before)
    original = fingerprint(root)
    out.mkdir(parents=True, exist_ok=False)
    # Persist the exact post-compile baseline used for this session. A
    # pre-compile snapshot can have the same PID and a different bridge epoch.
    (out / "before.json").write_text(json.dumps(before, indent=2))
    home = out / "home"
    home.mkdir()
    ticket = secrets.token_hex(16)
    env = dict(PATH="/usr/bin:/bin", HOME=str(home), XDG_CONFIG_HOME=str(home / "config"),
               APPDATA=str(home / "preferences"), LANG="en_US.UTF-8", GIT_ALLOW_PROTOCOL="",
               GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1", MAGS_EDITOR="1",
               MAGS_EDITOR_LAB=str(root), MAGS_CHECK_DRAW="1", MAGS_CHECK_INPUT="components",
               MAGS_DISABLE_STREAM="1", MAGS_COMPONENT_DISPOSABLE="1", MAGS_COMPONENT_ID=source,
               MAGS_COMPONENT_PID=str(args.pid), MAGS_COMPONENT_EPOCH=epoch, MAGS_COMPONENT_WRITE="1",
               MAGS_COMPONENT_REVERT=ticket, MAGS_COMPONENT_HOLD_MS=str(args.hold_ms))
    with marker.open("x") as f:
        json.dump(dict(ticket=ticket, pid=str(args.pid), epoch=epoch, source=source), f)
    try:
        captures, failures = launch(app, out, root, env, helper)
        need(issued.is_file() and not issued.is_symlink() and issued.stat().st_size == 0, "Missing edit dispatch")
        snapshot = read("snapshot")
        (out / "after.json").write_text(json.dumps(snapshot, indent=2))
        states, times = verify_trace((out / "input.log").read_text(), before, bool(args.hold_ms))
        last = states[-1]
        check = read("inspect", op="read", id=source, revision=last["revision"], page=0,
                     key=last["key"], propertyPage=last["page"])
        (out / "after-field.json").write_text(json.dumps(check, indent=2))
        rechecks = []
        if verify_pair(before, last, snapshot, check):
            # Observe two later update intervals. Never replay an input,
            # overwrite an earlier observation or accept a second revision.
            for i in (1, 2):
                time.sleep(.2)
                observed = read("snapshot")
                (out / f"after-hierarchy-{i}.json").write_text(json.dumps(observed, indent=2))
                rechecks.append(observed)
        verify_final(before, last, snapshot, check, rechecks)
    finally:
        final = fingerprint(root)
        (out / "hashes.json").write_text(json.dumps({"before": original, "after": final}, indent=2))
        need(original == final, "Project sources changed")
    result = dict(verified="live local", source="Pier Lantern", twinOrdinal=2, field="m_Intensity",
                  edits=1, reviews=2, cancelled=1, reverted=1, undo=2, sameSignature=True, saved=False,
                  states=states, receiptsMs=times, dirty=last["dirty"], sourceUnchanged=True,
                  treeRevisionBefore=before["treeRevision"], treeRevisionAfter=check["treeRevision"],
                  hierarchyRechecks=len(rechecks), captures=captures, captureErrors=failures)
    (out / "result.json").write_text(json.dumps(result, indent=2))
    print(json.dumps({k: v for k, v in result.items() if k != "states"}))
    need(not helper or (captures == ["review", "reverted"] and not failures),
         "Undo verified, one or more requested captures failed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("lab", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--pid", type=int, required=True)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--write", action="store_true", required=True)
    parser.add_argument("--hold-ms", type=int, default=0)
    parser.add_argument("--capture-helper", type=Path, help="Executable receiving the GPUI PID and output PNG path")
    run(parser.parse_args())
