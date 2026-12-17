"""Read the second saved Pier Lantern through GPUI in an attached North Pier lab.

Only the selection, Inspector card and property pages are changed. No Unity
launch, component edit, apply, revert, file write to the project or retry.
"""
import argparse
import json
import math
import os
from pathlib import Path
import re
import subprocess

from check_components import SCENE, fingerprint, need
from check_reference import identities
from probe import call

CHECKS = [
    ("UnityEngine.Transform", "component-transform", "m_LocalPosition", "default",
     ["prefab-transform-card", "prefab-position-disabled", "prefab-position-origin"]),
    ("UnityEngine.Light", "component-read-light", "m_Intensity", "inherited",
     ["prefab-light-card", "prefab-light-remove", "prefab-intensity-origin", "property-intensity"]),
]


def lantern(state):
    _, target, _ = identities(state)
    parents = [r["id"] for r in state["rows"]
               if r["scene"] == SCENE and r["name"] == "Pier" and r["depth"] == 0]
    need(len(parents) == 1 and parents[0].startswith("GlobalObjectId_"), "Missing saved Pier root")
    return target, parents[0]


def finite(n):
    return type(n) in (int, float) and math.isfinite(n)


def check_trace(log, before, capture=False):
    target, _ = lantern(before)
    entries, times, cards = [], [], []
    for line in log.splitlines():
        if line.startswith("MAGS_RECEIPT "):
            receipt = re.fullmatch(r'MAGS_RECEIPT "(select|inspect)" ok=true ms=(\d+)', line)
            need(receipt, "Unexpected or unconfirmed Unity command")
            entries.append((receipt[1], None))
            times.append(int(receipt[2]))
        elif line.startswith(("MAGS_COMPONENT_CLICK ", "MAGS_PREFAB_CAPTURE ")):
            entries.append(tuple(line.split(" ", 1)))
        elif line.startswith(("MAGS_COMPONENT_STEP ", "MAGS_PREFAB_CARD ", "MAGS_PREFAB_PAINT ",
                              "MAGS_PREFAB_DONE ")):
            name, payload = line.split(" ", 1)
            data = json.loads(payload)
            if name == "MAGS_PREFAB_PAINT":
                need(all(finite(data[k]) for k in ("w", "h")) and data["w"] >= 12 and data["h"] >= 8,
                     "Collapsed or missing painted label")
                data = data["tag"]
            if name == "MAGS_PREFAB_CARD":
                cards.append(data)
            entries.append((name, data))
        else:
            need(not line.startswith(("MAGS_COMPONENT_", "MAGS_PREFAB_", "MAGS_INPUT_TIMEOUT")),
                 "Unexpected component activity or failed replay")
    need(len(cards) == 2 and cards[0]["key"] != cards[1]["key"]
         and cards[0]["signature"] != cards[1]["signature"], "Two distinct cards required")
    revision = cards[0]["revision"]
    need(type(revision) is int and revision >= before["revision"], "Stale selection")
    expected = [("select", None)]

    def step(name, page):
        expected.append(("MAGS_COMPONENT_STEP", dict(step=name, revision=revision, propertyPage=page,
                         catalogPage=None, field=False, confirm=False)))

    step("ctrl-3", None)
    for i, (ty, action, path, origin, labels) in enumerate(CHECKS):
        card = cards[i]
        need(card["source"] == target and card["type"] == ty and card["key"].startswith(before["epoch"] + ".")
             and re.fullmatch("[a-f0-9]{64}", card["signature"]) and card["tree"] == before["treeRevision"]
             and card["revision"] == revision and type(card["page"]) is int and 0 <= card["page"] < 80
             and card["path"] == path and card["origin"] == origin and card["editable"] is bool(i),
             "Wrong component, source, field or revision")
        value = card["value"]
        if i == 0:
            need(isinstance(value, list) and len(value) == 3 and all(finite(v) for v in value) and value[0] < 0,
                 "Expected the saved negative-X twin")
        else:
            need(finite(value) and value == 3, "Expected the inherited Lantern intensity")
        for page in range(card["page"] + 1):
            name = action if page == 0 else "property-next"
            expected.extend([("MAGS_COMPONENT_CLICK", name), ("inspect", None)])
            step(name, page)
        expected.extend(("MAGS_PREFAB_PAINT", label) for label in labels)
        if capture:
            expected.append(("MAGS_PREFAB_CAPTURE", path))
        expected.append(("MAGS_PREFAB_CARD", card))
    expected.append(("MAGS_PREFAB_DONE", dict(source=target, revision=revision, tree=before["treeRevision"],
                                             dirty=False, write=False)))
    need(json.dumps(entries, sort_keys=True) == json.dumps(expected, sort_keys=True),
         "Missing, duplicate, changed or out-of-order input or paint evidence")
    return cards, times


def verify_selection(before, state, cards):
    target, parent = lantern(before)
    picked = state["selection"]
    need(state["epoch"] == before["epoch"] and state["treeRevision"] == before["treeRevision"]
         and state["revision"] == cards[0]["revision"] and state["dirty"] is False
         and picked["id"] == target and picked["name"] == "Pier Lantern"
         and picked["parent"] == parent and picked["scene"] == SCENE and picked["prefab"] is True
         and picked["position"] == cards[0]["value"] and picked["dirty"] is False
         and state.get("componentEdited") is not True, "Changed selection, revision or scene")
    if "rows" in state:
        need(lantern(state) == (target, parent) and state["rows"] == before["rows"], "Hierarchy changed")


def verify_component(state, card):
    view = state["inspector"]
    detail = view["detail"]
    matches = [row for row in view["components"] if row["type"] == card["type"]]
    need(view["page"] == 0 and view["signature"] == card["signature"] and len(matches) == 1
         and matches[0]["key"] == detail["key"] == card["key"] and matches[0]["prefabOrigin"] == "source"
         and matches[0]["removable"] is False and matches[0]["override"] is False
         and detail["page"] == card["page"] and "nested" not in detail,
         "Changed component identity, provenance or membership")
    fields = [p for p in detail["properties"] if p["path"] == card["path"]]
    need(len(fields) == 1 and fields[0]["prefabOrigin"] == card["origin"]
         and fields[0]["editable"] is card["editable"] and fields[0]["value"] == card["value"],
         "Changed property value, access or origin")
    p = fields[0]
    if card["path"] == "m_LocalPosition":
        need(p["override"] is True and p["defaultOverride"] is True and p["kind"] == "vector3"
             and p["reason"] == "Use the Transform controls.", "Missing default override restriction")
    else:
        need(p["override"] is False and p["kind"] == "float" and matches[0]["toggleable"] is True
             and matches[0]["toggleReason"] == ""
             and matches[0]["removeReason"] == "Remove inherited prefab components in Unity.",
             "Inherited Light controls differ from the live Editor")


def run(args):
    root = args.lab.resolve(strict=True)
    need(root.name == "Lab" and not (root / ".git").exists() and args.pid > 0,
         "Use an isolated North Pier Lab with its explicit PID")
    for name in (".mags-disposable", SCENE, "Assets/Editor/PierLab.cs", "Assets/Lantern.prefab",
                 "Assets/Amber.mat", "Library/AgentBridge/heartbeat.json"):
        path = root / name
        need(path.is_file() and path.resolve() == path, "Marked, unlinked North Pier lab required")
    app = args.binary.resolve(strict=True)
    out = args.out.resolve()
    need(root not in (out, *out.parents) and app.is_file() and os.access(app, os.X_OK)
         and 0 <= args.hold_ms <= 5000, "Use a development app, new evidence directory and 0–5000 ms hold")

    def attached():
        beat = json.loads((root / "Library/AgentBridge/heartbeat.json").read_text())
        need(beat["pid"] == args.pid and not beat.get("isPlaying")
             and Path(beat["projectPath"]).resolve(strict=True) == root, "Wrong Editor or project")

    attached()
    ping = call(root, "ping", {})
    need(ping["pid"] == args.pid and Path(ping["projectPath"]).resolve(strict=True) == root
         and ping["unityVersion"] == "6000.5.10f1" and ping["epoch"], "Wrong Unity version or PID")
    epoch = ping["epoch"]

    def read(card=None):
        attached()
        action = dict(action="snapshot") if card is None else dict(
            action="inspect", op="read", id=card["source"], revision=card["revision"],
            key=card["key"], page=0, propertyPage=card["page"])
        state = call(root, "editor_objects", dict(editorEpoch=epoch, **action))
        need(state["epoch"] == epoch and state["activeScene"] == SCENE and state["playing"] is False
             and state["componentInspector"] == 1, "Editor session changed")
        return state

    before = read()
    identity, _ = lantern(before)
    original = fingerprint(root)
    out.mkdir(parents=True, exist_ok=False)
    home = out / "home"
    home.mkdir()
    env = dict(PATH="/usr/bin:/bin", HOME=str(home), XDG_CONFIG_HOME=str(home / "config"),
               APPDATA=str(home / "preferences"), LANG="en_US.UTF-8", GIT_ALLOW_PROTOCOL="",
               GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1", MAGS_EDITOR="1",
               MAGS_EDITOR_LAB=str(root), MAGS_CHECK_DRAW="1", MAGS_CHECK_INPUT="components",
               MAGS_DISABLE_STREAM="1", MAGS_COMPONENT_DISPOSABLE="1", MAGS_COMPONENT_ID=identity,
               MAGS_COMPONENT_PID=str(args.pid), MAGS_COMPONENT_EPOCH=epoch,
               MAGS_COMPONENT_PREFAB="pier-lantern-v1", MAGS_COMPONENT_HOLD_MS=str(args.hold_ms))
    log = out / "input.log"
    try:
        with log.open("x") as f:
            subprocess.run([app], cwd=out, env=env, stdout=f, stderr=subprocess.STDOUT,
                           check=True, timeout=95)
        cards, times = check_trace(log.read_text(), before, bool(args.hold_ms))
        verify_selection(before, read(), cards)
        for card in cards:
            state = read(card)
            verify_selection(before, state, cards)
            verify_component(state, card)
        verify_selection(before, read(), cards)
    finally:
        final = fingerprint(root)
        (out / "hashes.json").write_text(json.dumps({"before": original, "after": final}, indent=2))
        need(original == final, "Project sources changed")
    result = dict(verified="live local", source="Pier Lantern", twinOrdinal=2, paintedTargets=7,
                  inheritedLight=True, removalDisabled=True, defaultPosition=True,
                  receiptsMs=times, edits=0, saved=False, dirty=False, sameSignatures=True, sourceUnchanged=True)
    (out / "result.json").write_text(json.dumps(result, indent=2))
    print(json.dumps(result))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("lab", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--pid", type=int, required=True)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--hold-ms", type=int, default=0, help="Pause on each card for local capture")
    run(parser.parse_args())
