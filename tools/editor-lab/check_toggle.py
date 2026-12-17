"""One Bell enable-switch change and one Ctrl+Z on a fresh marked North Pier clone."""
import argparse
import json
import mmap
import os
from pathlib import Path
import re
import secrets
import struct
import subprocess
import threading
import time

from check_components import SCENE, fingerprint, need
from probe import call

HERE = Path(__file__).resolve().parent
TICKET = "Library/MagsInspectorToggle.json"
PREFIXES = ("MAGS_RECEIPT ", "MAGS_COMPONENT_", "MAGS_INPUT_TIMEOUT", "MAGS_TOGGLE_", "MAGS_PREFAB_")


def same(a, b):
    return json.dumps(a, sort_keys=True) == json.dumps(b, sort_keys=True)


def bell(snapshot):
    need(snapshot["activeScene"] == SCENE and snapshot["playing"] is False and snapshot["dirty"] is False
         and snapshot["limited"] is False and snapshot["componentInspector"] == 1, "Expected clean North Pier")
    rows = [row for row in snapshot["rows"] if row["name"] == "Bell" and row["scene"] == SCENE]
    need(len(rows) == 1 and rows[0]["id"].startswith("GlobalObjectId_") and rows[0]["prefab"] is False,
         "Expected exactly one saved non-prefab Bell")
    return rows[0]["id"]


def verify_trace(text, before, capture=False):
    source = bell(before)
    events, states, elapsed = [], [], []
    for line in text.splitlines():
        tag, _, body = line.partition(" ")
        if tag == "MAGS_RECEIPT":
            found = re.fullmatch(r'"(select|inspect|undo|snapshot)" ok=true ms=(\d+)', body)
            need(found, "Unconfirmed or unrelated operation")
            events.append(found[1])
            elapsed.append(int(found[2]))
        elif tag == "MAGS_COMPONENT_STEP":
            events.append(json.loads(body))
        elif tag == "MAGS_TOGGLE_STATE":
            row = json.loads(body)
            states.append(row)
            events.append(row["step"])
        elif tag == "MAGS_PREFAB_PAINT":
            paint = json.loads(body)
            need(paint["tag"] == "component-toggle" and 12 <= paint["w"] <= 500 and 8 <= paint["h"] <= 80,
                 "Expected a painted enabled control")
            events.append("paint")
        elif tag in ("MAGS_COMPONENT_CLICK", "MAGS_TOGGLE_CAPTURE", "MAGS_TOGGLE_INPUT"):
            events.append(line)
        else:
            need(line == "MAGS_TOGGLE_DONE", "Unexpected or interrupted toggle replay")
            events.append("done")
    need(len(states) == 3, "Missing or duplicate observations")
    base, edited, restored = states
    key, slots, revision = base["key"], base["slots"], base["revision"]
    need(isinstance(slots, list) and len(slots) == 2 and slots[1] == key and slots[0] != slots[1]
         and all(isinstance(k, str) and k.startswith(before["epoch"] + ".")
                 and len(k) > len(before["epoch"]) + 1 for k in slots),
         "Wrong component identities")
    need(all(type(s["revision"]) is int for s in states)
         and before["revision"] <= revision < edited["revision"] < restored["revision"],
         "Missing monotonic revisions")
    for index, state in enumerate(states):
        need(same(state, dict(step=("original", "disabled", "restored")[index], revision=state["revision"],
                              tree=before["treeRevision"], source=source, key=key, page=0, trigger=True,
                              enabled=index != 1, dirty=index == 1, slots=slots, signature=state["signature"]))
             and isinstance(state["signature"], str) and re.fullmatch("[a-f0-9]{64}", state["signature"]), "Unexpected source, slot or field change")
    need(base["signature"] != edited["signature"] and restored["signature"] == base["signature"],
         "Original serialized state was not restored")

    def step(name, page):
        return dict(step=name, revision=revision, propertyPage=page, catalogPage=None, field=False, confirm=False)

    expected = ["select", step("ctrl-3", None), "MAGS_COMPONENT_CLICK component-read-box", "inspect",
                step("component-read-box", 0), "paint", "original"]
    if capture:
        expected += ["MAGS_TOGGLE_CAPTURE before"]
    expected += ["MAGS_COMPONENT_CLICK component-toggle", "inspect", "disabled", "MAGS_TOGGLE_INPUT ctrl-z",
                 "undo", "snapshot", "restored", "done"]
    need(same(events, expected), "Unexpected input, command or Undo sequence")
    return restored, elapsed


def verify_pair(before, restored, snapshot, field):
    source = bell(before)
    need(bell(snapshot) == source and same(before["rows"], snapshot["rows"]), "Hierarchy changed")
    tree = before["treeRevision"]
    a, b = snapshot["treeRevision"], field["treeRevision"]
    need(all(type(n) is int for n in (tree, a, b)) and tree <= a <= b <= tree + 1,
         "Unexpected hierarchy generation")
    for state in (snapshot, field):
        selection = state["selection"]
        need(state["epoch"] == before["epoch"] and state["activeScene"] == SCENE
             and state["revision"] == restored["revision"] and state["dirty"] is False
             and state["playing"] is False and state["componentInspector"] == 1
             and selection["id"] == source and selection["scene"] == SCENE and selection["name"] == "Bell"
             and selection["prefab"] is False and selection["dirty"] is False, "Changed scene or selection")
    need(same(snapshot["selection"], field["selection"]), "Selection drift during final read")
    data = field["inspector"]
    rows, detail = data["components"], data["detail"]
    props = [p for p in detail["properties"] if p["path"] == "m_IsTrigger"]
    need(data["signature"] == restored["signature"] and data["page"] == 0 and data["pages"] == 1
         and data["count"] == 2 and [r["key"] for r in rows] == restored["slots"]
         and [r["type"] for r in rows] == ["UnityEngine.Transform", "UnityEngine.BoxCollider"]
         and rows[1]["enabled"] is True and rows[1]["toggleable"] is True
         and rows[1]["override"] is False and rows[1]["missing"] is False and rows[1]["hidden"] is False
         and rows[1]["prefabOrigin"] == "" and detail["key"] == restored["key"] and detail["page"] == 0
         and detail["pages"] == 1 and len(props) == 1 and props[0]["kind"] == "bool"
         and props[0]["value"] is True, "Post-Undo serialized values changed")
    return b != tree


def verify_final(before, restored, snapshot, field, confirmations=()):
    advanced = verify_pair(before, restored, snapshot, field)
    need(len(confirmations) == (2 if advanced else 0), "Missing or unexpected hierarchy confirmations")
    for state in confirmations:
        need(same(state, dict(snapshot, treeRevision=field["treeRevision"])),
             "Hierarchy, scene or selection failed to settle")


def preflight(root, app):
    need(root.name == "Lab" and root.resolve(strict=True) == root and not (root / ".git").exists()
         and not (root / ".git").is_symlink(),
         "Use a separate disposable Lab clone")
    for name in (".mags-disposable", SCENE, "Assets/Editor/PierLab.cs", "Assets/Lantern.prefab",
                 "Library/AgentBridge/heartbeat.json"):
        item = root / name
        need(item.is_file() and item.resolve(strict=True) == item, "North Pier files missing or linked")
    creator = (root / "Assets/Editor/PierLab.cs").read_text()
    need('new GameObject("Bell").AddComponent<BoxCollider>()' in creator and "gate.isTrigger = true" in creator,
         "Unexpected lab generator")
    for name in ("EditorInspector.cs", "EditorInspectorEdit.cs", "EditorObjects.cs"):
        rel = Path("Packages/com.studio.agentbridge/Editor/Commands") / name
        need((root / rel).resolve(strict=True) == root / rel
             and (root / rel).read_bytes() == (HERE.parents[1] / "crates/studio-templates/bundle" / rel).read_bytes(),
             "Install this candidate's Inspector bridge in the fresh clone")
    marker = root / TICKET
    need(all(not p.exists() and not p.is_symlink() for p in (marker, marker.with_suffix(".issued"))),
         "This copy was already armed. Never retry an uncertain edit.")
    need(app.is_file() and os.access(app, os.X_OK), "Missing development binary")
    with app.open("rb") as f, mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ) as data:
        need(data[:4] in (b"\xcf\xfa\xed\xfe", b"\xca\xfe\xba\xbe", b"\xca\xfe\xba\xbf")
             and all(data.find(s) != -1 for s in (b"MAGS_TOGGLE_DONE", b"MagsInspectorToggle.issued")),
             "Expected the guarded toggle development binary")
    return marker


def launch(app, out, env, helper, captures=None, extra_prefixes=()):
    targets = captures or {"MAGS_TOGGLE_CAPTURE before": "before"}
    attempted, captured = set(), set()
    with (out / "input.log").open("x") as log, subprocess.Popen(
            [app], cwd=out, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
            text=True, errors="replace") as child:
        timer = threading.Timer(90, child.kill)
        timer.start()
        try:
            for line in child.stdout:
                if not line.startswith(PREFIXES + extra_prefixes):
                    continue
                log.write(line.replace(env["MAGS_EDITOR_LAB"], "<Lab>").replace(str(out), "<out>"))
                log.flush()
                label = targets.get(line.strip())
                if helper and label and label not in attempted:
                    attempted.add(label)
                    dst = out / (label + ".png")
                    try:
                        need(not dst.exists() and not dst.is_symlink(), "Unexpected output file")
                        subprocess.run([helper, str(child.pid), dst], env={k: env[k] for k in ("PATH", "LANG", "HOME")},
                                       cwd=out, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                                       timeout=1.7, check=True)
                        need(dst.is_file() and not dst.is_symlink(), "Missing capture")
                        with dst.open("rb") as image:
                            head = image.read(24)
                        if (head.startswith(b"\x89PNG\r\n\x1a\n") and head[12:16] == b"IHDR"
                                and min(struct.unpack(">II", head[16:24])) > 100):
                            captured.add(label)
                    except (OSError, ValueError, subprocess.SubprocessError, struct.error):
                        # Never interrupt the native Undo path for a missed frame.
                        pass
            need(child.wait() == 0, "Desktop failed")
        finally:
            timer.cancel()
    return captured == set(targets.values())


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
               MAGS_COMPONENT_PID=str(args.pid), MAGS_COMPONENT_EPOCH=epoch, MAGS_TOGGLE_WRITE="1",
               MAGS_COMPONENT_TOGGLE=ticket, MAGS_TOGGLE_HOLD_MS="2200" if helper else "0")
    with marker.open("x") as f:
        json.dump(dict(ticket=ticket, pid=str(args.pid), epoch=epoch, source=source), f)
    try:
        captured = launch(app, out, env, helper)
        issued = marker.with_suffix(".issued")
        need(issued.is_file() and not issued.is_symlink() and issued.stat().st_size == 0,
             "No dispatch. Check the receipt log before any new run.")
        restored, timings = verify_trace((out / "input.log").read_text(), before, bool(helper))
        snapshot = read("snapshot")
        (out / "after.json").write_text(json.dumps(snapshot, indent=2))
        field = read("inspect", op="read", id=source, revision=restored["revision"], page=0,
                     key=restored["key"], propertyPage=0)
        (out / "after-field.json").write_text(json.dumps(field, indent=2))
        confirmations = []
        if verify_pair(before, restored, snapshot, field):
            # Closing the viewport can invalidate Unity's hierarchy cache once.
            # Require two identical full reads at the new generation in that case.
            for i in range(2):
                time.sleep(.2)
                observed = read("snapshot")
                (out / f"after-hierarchy-{i}.json").write_text(json.dumps(observed, indent=2))
                confirmations.append(observed)
        verify_final(before, restored, snapshot, field, confirmations)
    finally:
        final = fingerprint(root)
        (out / "hashes.json").write_text(json.dumps(dict(before=original, after=final), indent=2))
        need(original == final, "Project inputs changed")
    result = dict(scope="live local", source="Bell", enabled=True, trigger=True, writes=1, undo=1, dirty=False,
                  receiptsMs=timings, sourceUnchanged=True, captured=captured, readOnlyRechecks=len(confirmations))
    (out / "result.json").write_text(json.dumps(result, indent=2))
    need(not helper or captured, "Toggle and Undo passed. Requested capture unavailable.")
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
