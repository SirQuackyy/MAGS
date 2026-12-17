"""One reviewed Rigidbody Add and Remove on a clean marked North Pier lab.

Cancel each review first, then confirm once and Undo each accepted change
through GPUI. No save, fallback, batch launch, retry or automatic cleanup.
"""
import argparse
import json
import mmap
import os
from pathlib import Path
import re
import secrets
import time

from check_components import SCENE, fingerprint, need
from check_toggle import bell, launch, preflight as toggle_preflight, same, verify_final, verify_pair
from probe import call

TICKET = "Library/MagsInspectorStructure.json"
PHASES = ("add", "remove", "undo-remove", "undo-add")
CAPTURES = {"MAGS_STRUCTURE_CAPTURE " + step: step for step in PHASES[:2]}


def preflight(root, app):
    toggle_preflight(root, app)
    marker = root / TICKET
    need(not marker.is_symlink() and not marker.exists()
         and not list((root / "Library").glob("MagsInspectorStructure.*.issued")), "Already armed")
    with app.open("rb") as f, mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ) as payload:
        need(all(payload.find(s) != -1 for s in (b"MAGS_STRUCTURE_DONE", b"MagsInspectorStructure.json")),
             "Expected the structure replay binary")
    return marker


def verify_trace(text, before, capture=False):
    source = bell(before)
    events, states, timings = [], [], []
    for line in text.splitlines():
        kind, _, body = line.partition(" ")
        if kind == "MAGS_RECEIPT":
            found = re.fullmatch(r'"(select|inspect|undo|snapshot)" ok=true ms=(\d+)', body)
            need(found, "Unexpected or failed command")
            events.append(found[1])
            timings.append(int(found[2]))
        elif kind == "MAGS_STRUCTURE_STATE":
            state = json.loads(body)
            events.append("state:" + state["step"])
            states.append(state)
        elif kind == "MAGS_PREFAB_PAINT":
            hit = json.loads(body)
            need(hit["tag"] == "component-confirm" and 12 <= hit["w"] <= 500 and 8 <= hit["h"] <= 80,
                 "Missing visible review")
            events.append("paint")
        elif kind == "MAGS_COMPONENT_STEP":
            events.append(json.loads(body))
        elif kind in ("MAGS_COMPONENT_CLICK", "MAGS_STRUCTURE_CAPTURE", "MAGS_STRUCTURE_INPUT"):
            events.append(line)
        else:
            need(line == "MAGS_STRUCTURE_DONE", "Unconfirmed structure replay")
            events.append("done")
    need(len(states) == 6, "Missing Inspector readback")
    original, membership, added, removed, readded, restored = states
    keys = original["keys"]
    expanded = added["keys"]
    need(type(keys) is list and len(keys) == 2 and type(expanded) is list and len(expanded) == 3
         and expanded[:2] == keys and all(isinstance(k, str) and k.startswith(before["epoch"] + ".")
         and len(k) > len(before["epoch"]) + 1 for k in expanded) and len(set(expanded)) == 3,
         "Incorrect or repeated instance keys")
    labels = ("original", "membership", "added", "removed", "undo-remove", "restored")
    last, tree = before["revision"], before["treeRevision"]
    for i, row in enumerate(states):
        body = i in (2, 4)
        expected = dict(step=labels[i], revision=row["revision"], tree=row["tree"], source=source,
                        signature=row["signature"], keys=expanded if body else keys, focus=3 if i == 2 else None,
                        dirty=1 < i < 5, detail=expanded[2] if body else keys[1] if i in (0, 5) else None)
        need(same(expected, row) and isinstance(row["signature"], str)
             and re.fullmatch("[a-f0-9]{64}", row["signature"]), "Wrong target, focus or dirty state")
        need(type(row["revision"]) is int and type(row["tree"]) is int and
             ((i == 0 and last <= row["revision"] and tree == row["tree"])
              or (i == 1 and last == row["revision"] and tree == row["tree"])
              or (i > 1 and last < row["revision"] and tree <= row["tree"] <= tree + 1)),
             "Revision or tree did not match the verified readback")
        last, tree = row["revision"], row["tree"]
    need(original["signature"] == restored["signature"] and added["signature"] == readded["signature"]
         and membership["signature"] == removed["signature"]
         and len({states[i]["signature"] for i in range(3)}) == 3, "Undo did not restore exact state")

    def step(name, selected=original, prop=None, cat=None, field=False, confirm=False):
        return dict(step=name, revision=selected["revision"], propertyPage=prop,
                    catalogPage=cat, field=field, confirm=confirm)

    def click(name):
        return "MAGS_COMPONENT_CLICK " + name

    expected = ["select", step("ctrl-3"), click("component-read-box"), "inspect",
                step("component-read-box", prop=0), "state:original", click("component-fold"), "inspect",
                step("component-fold"), "state:membership", click("component-search"),
                step("component-search", field=True), "inspect", step("search", cat=0)]
    for name, button, selected, prop, cat, result in [
            ("add", "component-add-rigidbody", original, None, 0, "added"),
            ("remove", "component-remove", added, 0, None, "removed")]:
        review = [click(button), step(button, selected, prop, cat, confirm=True), "paint"]
        expected += review + [click("component-cancel"), step("component-cancel", selected, prop, cat)] + review
        if capture:
            expected.append("MAGS_STRUCTURE_CAPTURE " + name)
        expected += [click("component-confirm"), "inspect", "state:" + result]
    for step_name, label in [("undo-remove", "undo-remove"), ("undo-add", "restored")]:
        expected += ["MAGS_STRUCTURE_INPUT ctrl-z " + step_name, "undo", "snapshot", "state:" + label]
    need(same(events, expected + ["done"]), "Unexpected or missing command, control, cancellation or Undo")
    return dict(revision=last, tree=tree, signature=restored["signature"], slots=keys, key=keys[1]), timings


def run(args):
    root = args.lab.resolve(strict=True)
    app = args.binary.resolve(strict=True)
    out = args.out.resolve()
    helper = args.capture_helper.resolve(strict=True) if args.capture_helper else None
    need(args.write and args.pid > 0 and root not in (out, *out.parents) and not out.exists(),
         "Expected --write, a specific Editor PID and a new external evidence directory")
    need(not helper or helper.is_file() and os.access(helper, os.X_OK), "Expected a PID capture helper")
    marker = preflight(root, app)

    def attached():
        beat = json.loads((root / "Library/AgentBridge/heartbeat.json").read_text())
        need(beat["pid"] == args.pid and not beat.get("isPlaying")
             and Path(beat["projectPath"]).resolve(strict=True) == root, "Wrong Editor")

    attached()
    ping = call(root, "ping", {})
    need(ping["pid"] == args.pid and Path(ping["projectPath"]).resolve(strict=True) == root
         and ping["unityVersion"] == "6000.5.10f1" and ping["epoch"], "Unexpected session")
    epoch = ping["epoch"]

    def read(action, **fields):
        attached()
        state = call(root, "editor_objects", dict(editorEpoch=epoch, action=action, **fields))
        need(state["epoch"] == epoch and state["activeScene"] == SCENE and state["playing"] is False
             and state["componentInspector"] == 1, "Editor session changed")
        return state

    before = read("snapshot")
    source = bell(before)
    need(before["epoch"] == epoch, "Session changed")
    original = fingerprint(root)
    out.mkdir(parents=True, mode=0o700)
    home = out / "home"
    home.mkdir()
    (out / "before.json").write_text(json.dumps(before, indent=2))
    ticket = secrets.token_hex(16)
    env = dict(PATH="/usr/bin:/bin", HOME=str(home), XDG_CONFIG_HOME=str(home / "config"),
               APPDATA=str(home / "preferences"), LANG="en_US.UTF-8", GIT_ALLOW_PROTOCOL="",
               GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1", MAGS_EDITOR="1",
               MAGS_EDITOR_LAB=str(root), MAGS_CHECK_DRAW="1", MAGS_CHECK_INPUT="components",
               MAGS_DISABLE_STREAM="1", MAGS_COMPONENT_DISPOSABLE="1", MAGS_COMPONENT_ID=source,
               MAGS_COMPONENT_PID=str(args.pid), MAGS_COMPONENT_EPOCH=epoch, MAGS_STRUCTURE_WRITE="1",
               MAGS_COMPONENT_STRUCTURE=ticket, MAGS_STRUCTURE_HOLD_MS="2200" if helper else "0")
    with marker.open("x") as f:
        json.dump(dict(ticket=ticket, pid=str(args.pid), epoch=epoch, source=source), f)
    try:
        captured = launch(app, out, env, helper, CAPTURES, ("MAGS_STRUCTURE_",))
        for phase in PHASES:
            issued = marker.with_suffix("." + phase + ".issued")
            need(issued.is_file() and not issued.is_symlink() and issued.stat().st_size == 0,
                 "Missing dispatch. Inspect receipts before any new run.")
        restored, timings = verify_trace((out / "input.log").read_text(), before, bool(helper))
        snapshot = read("snapshot")
        (out / "after.json").write_text(json.dumps(snapshot, indent=2))
        field = read("inspect", op="read", id=source, revision=restored["revision"], page=0,
                     key=restored["key"], propertyPage=0)
        (out / "after-field.json").write_text(json.dumps(field, indent=2))
        confirmations = []
        checked = dict(before, treeRevision=restored["tree"])
        if verify_pair(checked, restored, snapshot, field):
            # Closing the viewport can invalidate Unity's hierarchy cache once.
            # Require two identical full reads at the new generation in that case.
            for i in range(2):
                time.sleep(.2)
                observed = read("snapshot")
                (out / f"after-hierarchy-{i}.json").write_text(json.dumps(observed, indent=2))
                confirmations.append(observed)
        verify_final(checked, restored, snapshot, field, confirmations)
    finally:
        final = fingerprint(root)
        (out / "hashes.json").write_text(json.dumps(dict(before=original, after=final), indent=2))
        need(original == final, "Project inputs changed")
    result = dict(scope="live local", source="Bell", enabled=True, trigger=True, writes=2, undo=2, cancelled=2, addedSlot=3, dirty=False,
                  receiptsMs=timings, sourceUnchanged=True, captured=captured, readOnlyRechecks=len(confirmations))
    (out / "result.json").write_text(json.dumps(result, indent=2))
    need(not helper or captured, "Add, Remove and two Undos passed. Requested capture unavailable.")
    print(json.dumps(result))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--lab", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--pid", type=int, required=True)
    parser.add_argument("--capture-helper", type=Path)
    parser.add_argument("--write", action="store_true", required=True)
    run(parser.parse_args())
