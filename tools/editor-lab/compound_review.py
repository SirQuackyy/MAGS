"""Record one attached Edit Mode gesture in a fresh scene58/Lab COPY only.

Copy the closed fixture with the current bridge. Require empty .mags-disposable
and .mags-compound-review markers. Open the copy via ForgeLab.Open. Run

    python3 -Bu compound_review.py COPY/Lab PAIR --pid PID --allow-disposable-save

For an independently imported clean copy with the saved scene and same markers

    python3 -Bu compound_review.py IMPORT/Lab CHECK --pid PID --validate-pair PAIR

No launch, service, eval, scene open, implicit retry or source text edits. The
second mode uses only ping, snapshot, status and the loaded scene graph.
"""
import argparse
import hashlib
import json
import math
from pathlib import Path
import re
import time

from probe import call

SCENE = "Assets/North Pier.unity"
PREFAB = "Assets/Lantern.prefab"
GUID = "304ea29f541e7427a948079d7e534279"
PREFIX = f"GlobalObjectId_V1-2-{GUID}-"
TARGET = PREFIX + "3520547042628550760-167173607"
OTHER = PREFIX + "3520547042628550760-996887595"
PARENT = PREFIX + "467049362-0"
BEFORE, AFTER = [0, 25, 0], [20, 25, 0]
BASE = "4cfd0555f42744b604166f8321f6298c51deab8cb63badeb47bdaf28715b1e43"
FIXED = {
    SCENE + ".meta": "e8aef42b13d4246542158ad7cdd3205d5f715bddf8e11624ae417a3fc656e7a1",
    PREFAB: "0fa7096c9681d6173617f0b27a30d78d9d498edc326e75cd8a12759ec3811956",
    PREFAB + ".meta": "25242c215910f299347a21c677ddb3f5572983e47fd9857d395729c24995e9a3",
}
VERSION = "6000.5.10f1"
LANTERN = "Pier Lantern"


def need(ok, issue):
    if not ok:
        raise ValueError(issue)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def read(path, limit=1024*1024):
    need(path.resolve(strict=True) == path and path.is_file() and path.stat().st_nlink == 1
         and path.stat().st_size <= limit, "Linked, nonregular or oversized fixture file")
    with path.open("rb") as handle:
        data = handle.read(limit+1)
    need(len(data) <= limit, "Fixture grew while reading")
    return data


def sources(root):
    """Seal every project input, allowing only the requested scene to change."""
    h = hashlib.sha256()
    count = size = 0
    fixed = {}
    for folder in ("Assets", "Packages", "ProjectSettings"):
        base = root / folder
        need(base.is_dir() and not base.is_symlink(), "Invalid fixture root")
        for file in sorted(base.rglob("*")):
            need(not file.is_symlink(), "Linked project input")
            if file.is_dir():
                continue
            rel = file.relative_to(root).as_posix()
            if rel == SCENE:
                continue
            data = read(file, 8*1024*1024)
            count += 1
            size += len(data)
            need(count <= 4096 and size <= 64*1024*1024, "Unexpectedly large fixture")
            h.update(rel.encode() + b"\0" + hashlib.sha256(data).digest())
            if rel in FIXED:
                fixed[rel] = sha(data)
    need(fixed == FIXED, "Different North Pier scene metadata or Lantern prefab")
    return h.hexdigest()


def vector(value, expected, tolerance=0.00001, euler=False):
    need(type(value) is list and len(value) == len(expected), "Missing transform vector")
    for v, want in zip(value, expected):
        need(type(v) in (float, int) and math.isfinite(v), "Non-finite transform")
        delta = v - want
        need(abs((delta + 180) % 360 - 180 if euler else delta) <= tolerance, "Wrong transform")


def quaternion(angles):
    # Unity applies Z, X, Y. The fixture has zero Z throughout, so q = qY*qX.
    x, y, z = (math.radians(a)/2 for a in angles)
    need(z == 0, "Unexpected Z rotation")
    sx, cx, sy, cy = math.sin(x), math.cos(x), math.sin(y), math.cos(y)
    return [sx*cy, cx*sy, -sx*sy, cx*cy]


def saved_delta(before, after):
    """Read only. Require exactly four changed scalar lines on one saved instance."""
    a, b = before.splitlines(keepends=True), after.splitlines(keepends=True)
    need(len(a) == len(b), "Unexpected inserted or removed scene content")
    owner = None
    old, new = {}, {}
    ref = b"    - target: {fileID: 7813200689646720730, guid: 09122e1349d26439bb5cd24d8cb5eae6, type: 3}"
    for i, (left, right) in enumerate(zip(a, b)):
        if left.startswith(b"--- "):
            owner = left.rstrip()
        if left == right:
            continue
        need(i >= 2 and owner == b"--- !u!1001 &167173607" and a[i-2].rstrip() == ref,
             "Another object or property changed")
        match = re.fullmatch(rb"      propertyPath: m_LocalRotation\.([xyzw])", a[i-1].rstrip())
        need(match and match[1] not in old, "Unexpected or duplicate override")
        for line, values in ((left, old), (right, new)):
            number = re.fullmatch(rb"      value: ([-+0-9.eE]+)\r?\n", line)
            need(number, "Unexpected saved property")
            values[match[1]] = float(number[1])
    need(len(new) == 4 and all(old[k] != v for k, v in new.items()), "Expected four quaternion changes")
    pair = [[values[k] for k in (b"x", b"y", b"z", b"w")] for values in (old, new)]
    for values, angles in zip(pair, (BEFORE, AFTER)):
        vector(values, quaternion(angles))
    return pair


def rows(state):
    tree = state["rows"]
    need(state["limited"] is False and 3 <= len(tree) <= 128
         and len({row["id"] for row in tree}) == len(tree)
         and all(row["scene"] == SCENE for row in tree), "Unexpected or incomplete hierarchy")
    parents = [i for i, row in enumerate(tree) if row["name"] == "Pier" and row["depth"] == 0]
    need(len(parents) == 1 and tree[parents[0]]["id"] == PARENT, "Wrong Pier identity")
    twins = [r for r in tree if r["name"] == LANTERN]
    children = []
    for row in tree[parents[0]+1:]:
        if row["depth"] == 0:
            break
        if row["depth"] == 1 and row["name"] == LANTERN:
            children.append(row)
    need(twins == children and [r["id"] for r in twins] == [TARGET, OTHER]
         and all(r["prefab"] is True for r in twins), "Ambiguous or replaced Lanterns")
    return tree


def graph(data, angles, dirty):
    need(data["source"] == "loadedScenes" and data["truncated"] is False
         and len(data["scenes"]) == 1, "Expected one complete loaded scene")
    scene = data["scenes"][0]
    need(scene["path"] == SCENE and scene["isActive"] is True and scene["isDirty"] is dirty,
         "Wrong loaded scene or dirty state")
    pier = [n for n in data["roots"] if n["name"] == "Pier" and n["scene"] == SCENE]
    need(len(pier) == 1 and not pier[0].get("truncated"), "Ambiguous Pier")
    twins = [n for n in pier[0]["children"] if n["name"] == LANTERN]
    need(len(twins) == 2, "Missing or ambiguous Lanterns")
    result = []
    for node, sign, rotation in zip(twins, (1, -1), (angles, [0, 0, 0])):
        need(node["prefabSource"] == PREFAB and node["active"] is True and not node.get("truncated"),
             "Wrong Lantern source")
        components = node["components"]
        types = [c["fullType"] for c in components]
        need(types.count("UnityEngine.Transform") == types.count("UnityEngine.Light") == 1
             and "UnityEngine.Rendering.Universal.UniversalAdditionalLightData" in types
             and not any("Collider" in t for t in types), "Expected a non-collider URP Lantern")
        fields = components[types.index("UnityEngine.Transform")]["fields"]
        vector(fields["m_LocalPosition"], [sign*1.4, 1.6, sign*.9])
        vector(fields["m_LocalScale"], [.7, 1, .45])
        vector(fields["m_LocalRotation"], quaternion(rotation))
        result.append(fields["m_LocalRotation"])
    return result


def selected(state, angles, dirty):
    obj = state["selection"]
    need(obj and obj["id"] == TARGET and obj["parent"] == PARENT and obj["scene"] == SCENE
         and obj["name"] == LANTERN and obj["prefab"] is True and obj["overrides"] is True
         and obj["dirty"] is dirty and obj["light"] == 3 and not obj.get("hierarchyIssue"),
         "Selection no longer names the editable positive-X Lantern")
    vector(obj["position"], [1.4, 1.6, .9])
    vector(obj["scale"], [.7, 1, .45])
    vector(obj["rotation"], angles, .003, euler=True)


def same(a, b):
    need(all(a[k] == b[k] for k in ("revision", "sceneSet", "selection", "dirty")),
         "Scene, selection or revision changed during verification")


class Attached:
    def __init__(self, root, pid):
        self.root, self.pid = root, pid
        self.epoch = None
        self.steps = []
        self.ping()

    def identity(self, data):
        need(data["pid"] == self.pid and data["unityVersion"] == VERSION and data["isPlaying"] is False
             and Path(data["projectPath"]).resolve(strict=True) == self.root, "Wrong Editor or project")

    def send(self, command, **args):
        for name in (".mags-disposable", ".mags-compound-review"):
            need(read(self.root/name, 0) == b"", "Requires empty disposable copy markers")
        mb = self.root/"Library/AgentBridge"
        for d in (mb, mb/"inbox", mb/"outbox"):
            need(d.is_dir() and d.resolve(strict=True) == d, "Unexpected mailbox layout")
        beat = json.loads(read(mb/"heartbeat.json", 16384))
        self.identity(beat)
        need(beat["protocol"] == 1 and -1000 <= time.time_ns()//1_000_000 - beat["utcMs"] < 5000
             and beat["isCompiling"] is False and beat["isUpdating"] is False
             and not beat.get("busyJobId"), "Stale or busy Editor")
        if self.epoch:
            args["editorEpoch"] = self.epoch
        self.steps.append(args.get("action", command))
        return call(self.root, command, args, timeout=20)

    def ping(self):
        reply = self.send("ping")
        self.identity(reply)
        need({"editor_objects", "scene_graph"} <= set(reply["commands"])
             and re.fullmatch("[a-f0-9]{32}", reply["epoch"])
             and self.epoch in (None, reply["epoch"]), "Wrong capabilities or changed session")
        self.epoch = reply["epoch"]

    def obj(self, action, dirty, **args):
        state = self.send("editor_objects", action=action, **args)
        need(state["epoch"] == self.epoch and state["activeScene"] == SCENE
             and state["playing"] is False and state["paused"] is False and state["dirty"] is dirty
             and state["sceneSet"] and not state.get("selectionGroup")
             and type(state["revision"]) is int and state["revision"] > 0,
             "Unexpected scene, revision or session")
        return state

    def check(self, angles, dirty, previous=None):
        snap = self.obj("snapshot", dirty)
        tree = rows(snap)
        if previous is not None:
            need(tree == previous, "Hierarchy changed during capture")
        verified = graph(self.send("scene_graph", includeComponents=True, includeFields=True,
                                   maxDepth=16, maxNodes=128), angles, dirty)
        status = self.obj("status", dirty)
        same(snap, status)
        if status["treeRevision"] != snap["treeRevision"]:
            # Unity can notify hierarchyChanged after our own prefab override.
            # Compare a second complete read only. Never issue another gesture.
            need(previous is not None and status["treeRevision"] > snap["treeRevision"],
                 "Hierarchy changed before the reviewed gesture")
            fresh = self.obj("snapshot", dirty)
            same(status, fresh)
            need(rows(fresh) == tree and fresh["treeRevision"] == status["treeRevision"],
                 "Hierarchy did not settle")
            current = graph(self.send("scene_graph", includeComponents=True, includeFields=True,
                                      maxDepth=16, maxNodes=128), angles, dirty)
            status = self.obj("status", dirty)
            same(fresh, status)
            need(verified == current and status["treeRevision"] == fresh["treeRevision"],
                 "Hierarchy changed again during readback")
        return status, tree, verified


def store(out, name, data):
    with (out/name).open("xb") as file:
        file.write(data)


def record(session, out, before, seal):
    root = session.root

    def untouched():
        need(read(root/SCENE) == before and sources(root) == seal, "Project changed before save")

    original, tree, graph_before = session.check(BEFORE, False)
    untouched()
    # A lost acknowledgement permanently consumes this copy's write opportunity.
    with (root/"Library/mags-compound-requested").open("x") as claim:
        claim.write(sha(session.epoch.encode()))
    chosen = session.obj("select", False, id=TARGET, revision=original["revision"])
    selected(chosen, BEFORE, False)
    same(chosen, session.obj("status", False))
    need(chosen["sceneSet"] == original["sceneSet"], "Changed selected scene")
    untouched()
    start = session.obj("begin", False, id=TARGET, revision=chosen["revision"])
    same(chosen, start)
    token = start["gesture"]
    need(re.fullmatch("[a-f0-9]{32}", token), "Missing gesture receipt")
    changed = session.obj("commit", True, id=TARGET, revision=start["revision"], gesture=token,
                          field="rotation", axis=0, value=20)
    selected(changed, AFTER, True)
    need(changed["revision"] > start["revision"], "Missing commit revision")
    current, _, changed_graph = session.check(AFTER, True, tree)
    same(changed, current)
    need(graph_before[1] == changed_graph[1], "Sibling changed before save")
    session.ping()
    untouched()
    same(current, session.obj("status", True))
    saved = session.obj("save", False, revision=current["revision"], id=TARGET)
    selected(saved, AFTER, False)
    need(saved["revision"] > current["revision"], "Missing save receipt")
    final, _, graph_after = session.check(AFTER, False, tree)
    same(saved, final)
    need(changed_graph == graph_after, "A transform changed on save")
    session.ping()
    after = read(root/SCENE)
    need(sources(root) == seal, "Unrelated project sources changed")
    old, new = saved_delta(before, after)
    vector(old, graph_before[0])
    vector(new, graph_after[0])
    store(out, "after.unity", after)
    files = ("before.unity", "after.unity", "scene.meta")
    hashes = {name: sha(read(out/name)) for name in files}
    need(hashes == {"before.unity": BASE, "after.unity": sha(after), "scene.meta": FIXED[SCENE+".meta"]},
         "Saved evidence changed")
    records = [dict(step=step, id=TARGET, rotation=angles, dirty=state["dirty"], revision=state["revision"])
               for step, state, angles in (("before", chosen, BEFORE), ("commit", changed, AFTER),
                                            ("save", final, AFTER))]
    return dict(compound=True, before=BEFORE, after=AFTER, records=records, hashes=hashes,
                other=OTHER, quaternionBefore=old, quaternionAfter=new, sibling=graph_after[1],
                changedProperties=4, commands=session.steps)


def validated_pair(folder, imported):
    manifest = json.loads(read(folder/"verified.json"))
    data = {name: read(folder/name) for name in ("before.unity", "after.unity", "scene.meta")}
    need(manifest["compound"] is True and manifest["before"] == BEFORE and manifest["after"] == AFTER
         and manifest["hashes"] == {name: sha(value) for name, value in data.items()}
         and sha(data["before.unity"]) == BASE and sha(data["scene.meta"]) == FIXED[SCENE+".meta"]
         and data["after.unity"] == imported and manifest["other"] == OTHER, "Unverified scene pair")
    old, new = saved_delta(data["before.unity"], imported)
    need(manifest["quaternionBefore"] == old and manifest["quaternionAfter"] == new
         and manifest["changedProperties"] == 4, "Unverified saved rotation")
    entries = manifest["records"]
    need(len(entries) == 3 and all(row["id"] == TARGET for row in entries)
         and [row["step"] for row in entries] == ["before", "commit", "save"]
         and [row["rotation"] for row in entries] == [BEFORE, AFTER, AFTER]
         and [row["dirty"] for row in entries] == [False, True, False]
         and entries[0]["revision"] < entries[1]["revision"] < entries[2]["revision"],
         "Unexpected gesture or save history")
    return manifest


def run(args):
    root = args.lab.resolve(strict=True)
    out = args.out.resolve()
    need(__debug__ and root.name == "Lab" and root.parent.name.casefold() != "scene58"
         and args.pid > 0 and not (root/".git").exists() and not (root/".git").is_symlink()
         and not out.is_relative_to(root) and not root.is_relative_to(out)
         and bool(args.allow_disposable_save) != bool(args.validate_pair), "Separate marked Lab copy required")
    need(read(root/"ProjectSettings/ProjectVersion.txt").splitlines()[0] == b"m_EditorVersion: 6000.5.10f1",
         "Unexpected Unity version")
    before = read(root/SCENE)
    seal = sources(root)
    project = sha(f"{root}:{root.stat().st_dev}:{root.stat().st_ino}".encode())
    if args.validate_pair:
        pair = validated_pair(args.validate_pair.resolve(strict=True), before)
        need(pair["project"] != project, "Reimport must use an independent copy")
    else:
        need(sha(before) == BASE, "Requires the exact, unmodified scene58/Lab source")
    out.mkdir(mode=0o700)
    session = Attached(root, args.pid)
    epoch = sha(session.epoch.encode())
    if args.validate_pair:
        need(pair["epoch"] != epoch, "Expected a separate Editor session")
        state, _, graph_after = session.check(AFTER, False)
        session.ping()
        vector(graph_after[0], pair["quaternionAfter"])
        vector(graph_after[1], pair["sibling"])
        need(read(root/SCENE) == before and sources(root) == seal, "Imported sources changed")
        result = dict(imported=True, id=TARGET, other=OTHER, rotation=AFTER, quaternion=graph_after[0],
                      revision=state["revision"], hashes=pair["hashes"], commands=session.steps)
    else:
        store(out, "before.unity", before)
        store(out, "scene.meta", read(root/(SCENE+".meta")))
        result = record(session, out, before, seal)
    result.update(project=project, epoch=epoch, pid=args.pid, otherSources=seal, unityVersion=VERSION)
    store(out, "verified.json", (json.dumps(result, indent=2)+"\n").encode())
    print("PASS", "independent imported scene" if args.validate_pair else "attached scene pair",
          TARGET, result["hashes"]["after.unity"])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("lab", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--pid", type=int, required=True)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--allow-disposable-save", action="store_true")
    mode.add_argument("--validate-pair", type=Path)
    run(parser.parse_args())
