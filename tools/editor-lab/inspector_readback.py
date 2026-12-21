"""Observe the attached North Pier import after snap-guards selects the saved Pier.

    python3 -Bu inspector_readback.py IMPORT/Lab NEW_OUT --pid PID

No selection, focus, project launch, project setup, writes to source files,
or retry. Only ping, snapshot, status and inspect/read are sent to the exact
marked Editor. The output is separate from both the lab and the GPUI replay.
"""
import argparse
import json
from pathlib import Path
import re

from compound_review import Attached, PARENT, SCENE, VERSION, need, read, rows, sha, sources, vector

SCENE_HASH = "c198ffcd487b2e741ea36d53f8fce1a6f8640b011e37777ac012d8e13a4a3ca8"
MODEL = "Assets/_Project/Art/Models/forge/03Lantern-4c3703b37aa0.glb"
MODEL_HASH = "6946f3d61f5f7380afb82656309f1b211e26ece2e36a3705de0db0a699591597"
META_HASH = "8d46a47bd5ca4c70679db1e1a01927533e4354ce4a042620c16ec46e9d23b717"
BRIDGE = "Packages/com.studio.agentbridge/Editor/Commands/"
INSPECTOR_HASH = "b1f81ca8a7de1b0c42f200cd5b8a9b46ba9f602bf5f6dfb9f1494544ada0192c"


def equal(a, b):
    return json.dumps(a, sort_keys=True, allow_nan=False) == json.dumps(b, sort_keys=True, allow_nan=False)


def validate_copy(root, pid):
    need(__debug__ and root.name == "Lab" and root.resolve(strict=True) == root and pid > 0
         and not (root / ".git").exists() and not (root / ".git").is_symlink(), "Expected a marked import copy")
    for marker in (".mags-disposable", ".mags-compound-review", ".mags-merge-import"):
        need(read(root / marker, 0) == b"", "Missing empty import marker")
    need(read(root.parent / "attached.pid", 32).strip() == str(pid).encode()
         and read(root / "ProjectSettings/ProjectVersion.txt").splitlines()[0] == b"m_EditorVersion: 6000.5.10f1",
         "Wrong attached PID or Editor version")
    need(sha(read(root / SCENE)) == SCENE_HASH and sha(read(root / MODEL, 8*1024*1024)) == MODEL_HASH
         and sha(read(root / (MODEL + ".meta"))) == META_HASH
         and sha(read(root / (BRIDGE + "EditorInspector.cs"))) == INSPECTOR_HASH,
         "Wrong imported scene, model, metadata or Inspector bridge")
    return sources(root)


class ReadOnly(Attached):
    def send(self, command, **args):
        action = args.get("action")
        need((command == "ping" and not args) or (command == "editor_objects" and (
             (action == "snapshot" and set(args) == {"action"}) or
             (action == "status" and args == {"action": "status", "componentOverview": True}) or
             (action == "inspect" and args.get("op") == "read" and args.get("id") == PARENT
              and type(args.get("revision")) is int and equal(args.get("page"), 0)
              and not set(args) - {"action", "id", "revision", "page", "op", "key",
                                   "focusSlot", "browse", "expectedSlots"}))),
             "Only read-only Inspector commands for the saved Pier are permitted")
        need(read(self.root / ".mags-merge-import", 0) == b"", "Missing import marker")
        return super().send(command, **args)


def selected(state):
    obj = state.get("selection")
    need(obj and obj["id"] == PARENT and obj["scene"] == SCENE and obj["name"] == "Pier"
         and obj["parent"] == "" and obj["prefab"] is False and obj["dirty"] is False
         and obj["overrides"] is False and not obj.get("hierarchyIssue") and obj["light"] is None
         and state.get("selectionGroup") is None, "Requires the exact saved Pier root already selected by snap-guards")
    vector(obj["position"], [0, 0, 0])
    vector(obj["rotation"], [0, 0, 0], euler=True)
    vector(obj["scale"], [1.25, 1, .85])


def check_state(first, state):
    selected(state)
    need(all(equal(first[k], state[k]) for k in
             ("epoch", "revision", "treeRevision", "sceneSet", "activeScene", "selection", "assetRevision"))
         and state["activeScene"] == SCENE and state["dirty"] is False
         and state["playing"] is False and state["paused"] is False
         and type(state["revision"]) is int and state["revision"] > 0
         and type(state["treeRevision"]) is int and equal(state["componentInspector"], 1)
         and all(k not in state for k in ("inspectorError", "componentEdited", "catalog")),
         "Changed session, selection, tree, assets or component response")


def verify_panel(state, first, stamp):
    panel = state["inspector"]
    need(state["inspectorStamp"] == stamp and re.fullmatch(r"[0-9a-f]{32}", stamp)
         and re.fullmatch(r"[0-9a-f]{64}", panel["signature"])
         and equal([panel["page"], panel["pages"], panel["count"]], [0, 1, 1])
         and equal(panel["slotSummary"], {"disabled": 0, "missing": 0})
         and equal(panel["components"], first["components"]) and len(panel["components"]) == 1,
         "Membership, order, field stamp or counts changed")
    slot = panel["components"][0]
    need(slot["type"] == "UnityEngine.Transform" and slot["name"] == "Transform"
         and slot["missing"] is False and slot["hidden"] is False and slot["enabled"] is None
         and slot["key"].startswith(state["epoch"] + ".") and len(slot["key"]) > len(state["epoch"]) + 1,
         "Wrong, hidden or ambiguous Transform")
    return panel


def verify_detail(panel, key, membership):
    detail = panel["detail"]
    need(panel["signature"] != membership and equal(panel["focusSlot"], 1)
         and "browse" not in panel and detail["key"] == key and equal(detail["page"], 0)
         and "nested" not in detail and 0 < len(detail["properties"]) <= 12,
         "Wrong card, field signature, slot or page")
    for path, value in (("m_LocalPosition", [0, 0, 0]), ("m_LocalScale", [1.25, 1, .85])):
        fields = [item for item in detail["properties"] if item["path"] == path]
        need(len(fields) == 1 and fields[0]["kind"] == "vector3" and fields[0]["editable"] is False,
             "Wrong or editable Transform field")
        vector(fields[0]["value"], value)


def observe(session):
    first = session.obj("snapshot", False)
    check_state(first, first)
    initial_tree = rows(first)

    def current(action, **args):
        state = session.obj(action, False, **args)
        check_state(first, state)
        return state

    overview = current("status", componentOverview=True)
    stamp = overview["inspectorStamp"]
    base = verify_panel(overview, overview["inspector"], stamp)
    need(not any(k in base for k in ("detail", "browse", "focusSlot")), "Unexpected initial detail")
    signature = base["signature"]
    slot = base["components"][0]
    item = dict(slot=1, **{k: slot[k] for k in ("name", "type", "missing", "hidden", "key", "enabled")})

    def inspect(**args):
        state = current("inspect", id=PARENT, revision=first["revision"], page=0, op="read", **args)
        return verify_panel(state, base, stamp)

    def browse(query, group="all", *, initial=False):
        args = dict(query=query, filter=group, page=0)
        panel = inspect(browse=args, **({} if initial else {"expectedSlots": signature}))
        hits = [item] if group == "all" else []
        expected = dict(base, browse=dict(args, items=hits, count=len(hits), pages=1))
        need(equal(panel, expected), "Wrong ordered search results or slot signature")
        return panel

    original = browse("Transform", initial=True)
    expanded = inspect(focusSlot=1, key=slot["key"], expectedSlots=signature)
    verify_detail(expanded, slot["key"], signature)
    returned = browse("Transform")
    need(equal(returned, original), "Back changed the ordered result page")
    browse("#1")
    browse("#1", "disabled")
    browse("#1", "missing")
    need(equal(inspect(), base), "Close did not restore the original component list")
    end = current("status", componentOverview=True)
    need(equal(verify_panel(end, base, stamp), base), "Final overview changed")
    need(equal(rows(current("snapshot")), initial_tree), "Hierarchy changed across reads")
    session.ping()
    need(session.steps == ["ping", "snapshot", "status"] + ["inspect"] * 7 + ["status", "snapshot", "ping"],
         "Unexpected bridge command sequence")
    return dict(scope="attached Unity bridge only, saved Pier Transform, no desktop input",
                unityVersion=VERSION, pid=session.pid, epochSha256=sha(session.epoch.encode()),
                selection=PARENT, treeRevision=first["treeRevision"], revision=first["revision"],
                stamp=stamp, keySha256=sha(slot["key"].encode()), membership=signature,
                detail=expanded["signature"], slot=1, page=0, orderedResultsEqual=True,
                slotSearchCount=1, disabledCount=0, missingCount=0, commands=session.steps,
                reads=7, writes=0, dirty=False, hierarchyUnchanged=True)


def run(args):
    root = args.lab.absolute()
    out = args.out.absolute()
    need(out.resolve() == out and not out.is_relative_to(root) and not root.is_relative_to(out)
         and not out.exists() and not out.is_symlink(), "Use a fresh evidence directory outside the lab")
    sources_before = validate_copy(root, args.pid)
    proof = read(root.parent / "verified.json")
    imported = json.loads(proof)["scene"]
    project = sha(f"{root}:{root.stat().st_dev}:{root.stat().st_ino}".encode())
    need(imported["project"] == project and imported["pid"] == args.pid and imported["imported"] is True
         and imported["otherSources"] == sources_before and imported["hashes"]["after.unity"] == SCENE_HASH,
         "Missing or different attached import evidence")
    out.mkdir(mode=0o700)
    session = ReadOnly(root, args.pid)
    need(sha(session.epoch.encode()) == imported["epoch"], "The import Editor session changed")
    result = observe(session)
    need(read(root.parent / "verified.json") == proof, "The import evidence changed")
    need(validate_copy(root, args.pid) == sources_before, "Unity source files changed during readback")
    result.update(otherSources=sources_before, importProofSha256=sha(proof), sceneSha256=SCENE_HASH, modelSha256=MODEL_HASH,
                  inspectorSha256=INSPECTOR_HASH)
    with (out / "verified.json").open("x") as receipt:
        json.dump(result, receipt, indent=2)
    print("PASS attached Unity Inspector · Pier Transform · 7 reads · identical Back · zero writes")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("lab", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--pid", type=int, required=True)
    run(parser.parse_args())
