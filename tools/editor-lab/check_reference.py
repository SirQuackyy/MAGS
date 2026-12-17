"""Run Find once on a new, interactive North Pier reference lab.

After create.py, add the empty .mags-reference-find marker before first launch.
Use -executeMethod PierReferenceLab.Create and wait for MAGS_REFERENCE_READY.
The harness never launches Unity, changes a field, saves, or retries a command.
"""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess

from check_components import SCENE, fingerprint, need
from probe import call


def identities(snapshot):
    rows = snapshot["rows"]
    need(snapshot["limited"] is False and snapshot["dirty"] is False,
         "A clean, complete scene snapshot is required")
    need(len({r["id"] for r in rows}) == len(rows), "Ambiguous object IDs")
    cameras = [r for r in rows if r["name"] == "Main Camera" and r["scene"] == SCENE]
    twins = [(i, r) for i, r in enumerate(rows)
             if r["name"] == "Pier Lantern" and r["scene"] == SCENE]
    need(len(cameras) == 1 and cameras[0]["depth"] == 0 and len(twins) == 2
         and all(r["prefab"] is True and r["depth"] == 1 for _, r in twins),
         "Missing camera or twin lantern fixture")
    for row in (cameras[0], twins[0][1], twins[1][1]):
        need(row["id"].startswith("GlobalObjectId_"), "Saved scene IDs required")
    return cameras[0]["id"], twins[1][1]["id"], twins[1][0]


def check_trace(log, before):
    camera, expected, index = identities(before)
    events, receipts, details = [], [], {}
    for line in log.splitlines():
        if line.startswith("MAGS_RECEIPT "):
            receipt = re.fullmatch(r'MAGS_RECEIPT "(select|inspect)" ok=true ms=(\d+)', line)
            need(receipt, "Failed or unexpected Unity command")
            receipts.append(int(receipt[2]))
            events.append(receipt[1])
        elif line.startswith("MAGS_COMPONENT_CLICK "):
            events.append("click " + line.split(" ", 1)[1])
        elif line.startswith("MAGS_COMPONENT_STEP "):
            step = json.loads(line.split(" ", 1)[1])
            need(step["field"] is False and step["confirm"] is False
                 and step["catalogPage"] is None, "Unexpected edit or picker")
            name = step["step"]
            events.append(name)
            details[name] = step
        elif line.startswith(("MAGS_REFERENCE_", "MAGS_SCENE_GROUP ")):
            event, data = line.split(" ", 1)
            events.append(event)
            details[event] = json.loads(data)
        else:
            need(not line.startswith(("MAGS_INPUT_TIMEOUT", "MAGS_COMPONENT_")),
                 "Unexpected component activity or aborted replay")
    need(events == [
        "select", "ctrl-3", "click component-read-camera-data", "inspect",
        "component-read-camera-data", "MAGS_REFERENCE_SOURCE", "click property-find",
        "select", "MAGS_SCENE_GROUP", "MAGS_REFERENCE_DONE",
    ], "Missing, duplicate or out-of-order Find input")
    source = details["MAGS_REFERENCE_SOURCE"]
    done = details["MAGS_REFERENCE_DONE"]
    tree = details["MAGS_SCENE_GROUP"]
    need(source["source"] == camera and source["target"] == expected
         and source["page"] == details["component-read-camera-data"]["propertyPage"] == 0
         and source["path"] == "m_VolumeTrigger" and source["value"] == "Pier Lantern (Transform)"
         and source["editable"] is False and source["key"].startswith(before["epoch"] + ".")
         and re.fullmatch("[a-f0-9]{64}", source["signature"]),
         "Wrong or editable Inspector reference")
    need(details["ctrl-3"]["revision"] == details["component-read-camera-data"]["revision"]
         == source["revision"] < done["revision"]
         and source["tree"] == before["treeRevision"] == done["tree"]
         and done["target"] == expected and done["dirty"] is False and done["hierarchy"] is True
         and done["targetStamp"], "Unverified selection or changed hierarchy")
    need(tree["step"] == "reference" and tree["active"] == index and tree["search"] is False
         and index in tree["rows"], "Second lantern was not revealed in the Hierarchy")
    return done, receipts


def verify_after(before, state, done):
    _, target, _ = identities(before)
    selected = state["selection"]
    need(state["rows"] == before["rows"] and state["limited"] is False
         and selected["id"] == target and selected["name"] == "Pier Lantern"
         and selected["scene"] == SCENE and selected["position"][0] < 0
         and selected["prefab"] is True and selected["dirty"] is False
         and state["dirty"] is False and state["revision"] == done["revision"]
         and state["treeRevision"] == done["tree"], "Unity did not confirm the selected twin")


def run(args):
    root = args.lab.resolve(strict=True)
    need(root.name == "Lab" and not (root / ".git").exists() and args.pid > 0,
         "A new isolated Lab and explicit Unity PID are required")
    for name in (".mags-disposable", ".mags-reference-find", SCENE, "Assets/Harbour.unity",
                 "Assets/Editor/PierLab.cs", "Assets/Editor/PierReferenceLab.cs",
                 "Assets/Lantern.prefab", "Library/AgentBridge/heartbeat.json"):
        path = root / name
        need(path.is_file() and path.resolve() == path, "Marked North Pier Find lab required")
    app = args.binary.resolve(strict=True)
    out = args.out.resolve()
    need(root not in (out, *out.parents) and app.is_file() and os.access(app, os.X_OK),
         "Supply a development binary and new evidence directory outside the lab")
    need(0 <= args.hold_ms <= 5000, "Hold must be between 0 and 5000 ms")

    def attached():
        heartbeat = json.loads((root / "Library/AgentBridge/heartbeat.json").read_text())
        need(heartbeat["pid"] == args.pid and not heartbeat.get("isPlaying")
             and Path(heartbeat["projectPath"]).resolve(strict=True) == root,
             "Wrong Unity process, project or Editor mode")

    attached()
    ping = call(root, "ping", {})
    need(ping["pid"] == args.pid and Path(ping["projectPath"]).resolve(strict=True) == root
         and ping["unityVersion"] == "6000.5.10f1" and ping["epoch"], "Wrong Editor or version")
    epoch = ping["epoch"]

    def read(action, **fields):
        attached()
        state = call(root, "editor_objects", dict(action=action, editorEpoch=epoch, **fields))
        need(state["epoch"] == epoch and state["activeScene"] == SCENE
             and state["playing"] is False and state["componentInspector"] == 1,
             "Wrong active scene, version or session")
        return state

    before = read("snapshot")
    camera, target, _ = identities(before)
    original = fingerprint(root)
    out.mkdir(mode=0o700, parents=True, exist_ok=False)
    home = out / "home"
    home.mkdir()
    env = dict(PATH="/usr/bin:/bin", HOME=str(home), XDG_CONFIG_HOME=str(home / "config"),
               APPDATA=str(home / "preferences"), LANG="en_US.UTF-8", GIT_ALLOW_PROTOCOL="",
               GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1", MAGS_EDITOR="1",
               MAGS_EDITOR_LAB=str(root), MAGS_CHECK_DRAW="1", MAGS_CHECK_INPUT="components",
               MAGS_DISABLE_STREAM="1", MAGS_COMPONENT_DISPOSABLE="1", MAGS_COMPONENT_ID=camera,
               MAGS_COMPONENT_PID=str(args.pid), MAGS_COMPONENT_EPOCH=epoch,
               MAGS_COMPONENT_FIND=target, MAGS_COMPONENT_HOLD_MS=str(args.hold_ms))
    log = out / "input.log"
    try:
        with log.open("x") as f:
            subprocess.run([app], cwd=out, env=env, stdout=f, stderr=subprocess.STDOUT,
                           check=True, timeout=75)
        done, receipts = check_trace(log.read_text(), before)
        verify_after(before, read("snapshot"), done)
        status = read("status", componentOverview=True)
        need(status["selection"]["id"] == target and status["revision"] == done["revision"]
             and status["inspectorStamp"] == done["targetStamp"] and status["dirty"] is False,
             "Selected Inspector changed after the GPUI receipt")
    finally:
        final = fingerprint(root)
        (out / "hashes.json").write_text(json.dumps({"before": original, "after": final}, indent=2))
        need(original == final, "Find changed project source files")
    result = dict(verified="live local", source="Main Camera", field="m_VolumeTrigger",
                  referenced="Pier Lantern", twinOrdinal=2, hierarchyVisible=True,
                  receiptsMs=receipts, edits=0, saved=False, dirty=False, sourceUnchanged=True)
    (out / "result.json").write_text(json.dumps(result, indent=2))
    print(json.dumps(result))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("lab", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--pid", type=int, required=True)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--hold-ms", type=int, default=0, help="Optional pause for local window capture")
    run(parser.parse_args())
