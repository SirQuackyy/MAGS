"""Read-only GPUI Board material replay on an already attached North Pier lab.

Standard lab tests Browse and Back. For --paged, create a NEW Lab with create.py,
write 'board-materials-v1' (no newline) to .mags-nested-materials before first
launch and invoke PierNestedLab.Create. Wait for MAGS_NESTED_READY 25.
This runner never launches Unity or modifies a scene, asset or component.
"""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess

from check_components import SCENE, fingerprint, need
from probe import call

MARKER = ".mags-nested-materials"
OAK = "Asset · Oak (Material)"
IRON = "Asset · Iron (Material)"


def board(state):
    rows = state["rows"]
    need(state["limited"] is False and state["dirty"] is False
         and len({r["id"] for r in rows}) == len(rows), "Incomplete or ambiguous hierarchy")
    roots = [i for i, r in enumerate(rows) if r["scene"] == SCENE and r["name"] == "Planks"]
    need(len(roots) == 1 and rows[roots[0]]["depth"] == 0, "North Pier deck required")
    boards = [i for i, r in enumerate(rows) if r["scene"] == SCENE and r["name"] == "Board"]
    need(boards == list(range(roots[0] + 1, roots[0] + 25)) and all(
        rows[i]["depth"] == 1 and rows[i]["prefab"] is False
        and rows[i]["id"].startswith("GlobalObjectId_") for i in boards),
        "Expected exactly 24 ordered, saved Board siblings")
    return rows[boards[0]]["id"]


def check_trace(log, before, paged=False, capture=False):
    identity = board(before)
    size = 25 if paged else 1
    entries, times = [], []
    for line in log.splitlines():
        if line.startswith("MAGS_RECEIPT "):
            receipt = re.fullmatch(r'MAGS_RECEIPT "(select|inspect)" ok=true ms=(\d+)', line)
            need(receipt, "Unexpected or failed Unity command")
            entries.append((receipt[1], None))
            times.append(int(receipt[2]))
        elif line.startswith("MAGS_COMPONENT_CLICK "):
            entries.append(("click", line.split(" ", 1)[1]))
        elif line.startswith(("MAGS_COMPONENT_STEP ", "MAGS_NESTED_SOURCE ",
                              "MAGS_NESTED_PAGE ", "MAGS_NESTED_DONE ")):
            name, data = line.split(" ", 1)
            entries.append((name, json.loads(data)))
        elif line == "MAGS_NESTED_CAPTURE":
            entries.append(("capture", None))
        else:
            need(not line.startswith(("MAGS_COMPONENT_", "MAGS_NESTED_", "MAGS_INPUT_TIMEOUT")),
                 "Unexpected component action or aborted replay")
    sources = [d for kind, d in entries if kind == "MAGS_NESTED_SOURCE"]
    need(len(sources) == 1, "Expected one renderer")
    source = sources[0]
    page, sig, revision = source["page"], source["signature"], source["revision"]
    need(source["source"] == identity and source["key"].startswith(before["epoch"] + ".")
         and source["tree"] == before["treeRevision"] and revision >= before["revision"]
         and type(page) is int and 0 <= page < 80 and type(source["index"]) is int
         and 0 <= source["index"] < 12 and source["size"] == size
         and re.fullmatch("[a-f0-9]{64}", sig), "Wrong renderer or source page")
    expected = [("select", None)]

    def step(name, fields, dialog=False):
        expected.append(("MAGS_COMPONENT_STEP", dict(step=name, revision=revision,
                         propertyPage=fields, field=dialog, confirm=False, catalogPage=None)))

    def click(name, fields, dialog=False):
        expected.append(("click", name))
        if not dialog:
            expected.append(("inspect", None))
        step(name, fields, dialog)

    def window(name, fields):
        expected.append(("MAGS_NESTED_PAGE", dict(step=name, page=fields, count=min(12, size - 12 * fields),
                         last=IRON if fields == 2 else OAK, editable=False, signature=sig)))

    step("ctrl-3", None)
    click("component-read-renderer", 0)
    for i in range(1, page + 1):
        click("property-next", i)
    expected.append(("MAGS_NESTED_SOURCE", source))
    click("property-browse-materials", 0)
    window("browse", 0)
    if paged:
        for name, fields in [("property-next", 1), ("property-prev", 0),
                             ("property-last", 2), ("property-first", 0)]:
            click(name, fields)
            window(name, fields)
        click("property-jump", 0, True)
        step("index-refused", 0, True)
        expected.append(("inspect", None))
        step("index-accepted", 2)
        window("index-accepted", 2)
    if capture:
        expected.append(("capture", None))
    click("property-back", page)
    expected.append(("MAGS_NESTED_DONE", dict(source=identity, revision=revision,
                     tree=before["treeRevision"], signature=sig, page=page, size=size,
                     dirty=False, write=False)))
    # JSON equality here is typed. A numeric 0 must not stand in for false.
    need(json.dumps(entries, sort_keys=True) == json.dumps(expected, sort_keys=True),
         "Missing, duplicated, mistargeted or out-of-order read-only input")
    return source, times


def verify_after(before, state, source):
    need(board(state) == source["source"] and state["rows"] == before["rows"]
         and state["treeRevision"] == before["treeRevision"] and state["epoch"] == before["epoch"]
         and state["revision"] == source["revision"] and state["selection"]["id"] == source["source"]
         and state["selection"]["scene"] == SCENE and state["selection"]["dirty"] is False,
         "Selected board, hierarchy or dirty state changed")


def verify_component(state, source, nested):
    view = state["inspector"]
    detail = view["detail"]
    need(state["revision"] == source["revision"] and state["selection"]["id"] == source["source"]
         and state["dirty"] is False and state["selection"]["dirty"] is False
         and state["treeRevision"] == source["tree"] and view["signature"] == source["signature"]
         and detail["key"] == source["key"] and state.get("componentEdited") is not True
         and [row["key"] for row in view["components"]
              if row["type"] == "UnityEngine.MeshRenderer"] == [source["key"]],
         "Renderer identity, selection or content changed")
    if nested is None:
        field = detail["properties"][source["index"]]
        need(detail["page"] == source["page"] and "nested" not in detail
             and field["kind"] == "array" and field["path"] == "m_Materials"
             and field["elementCount"] == source["size"] and field["editable"] is False
             and field["browseChildren"] is True, "Back returned to the wrong field")
    else:
        last = source["size"] - 1
        field = detail["properties"][0]
        need(detail["parentPath"] == "m_Materials" and detail["page"] == last // 12
             and detail["nested"] == nested and detail["elementCount"] == source["size"]
             and len(detail["properties"]) == 1 and field["editable"] is False
             and field["path"] == f"m_Materials.Array.data[{last}]" and field["referenceStatus"] == "asset"
             and field["value"] == (IRON if last else OAK) and "targetId" not in field,
             "Unity could not confirm the final material slot")


def run(args):
    root = args.lab.resolve(strict=True)
    need(root.name == "Lab" and not (root / ".git").exists() and args.pid > 0,
         "Use an isolated Lab with the exact Unity PID")
    files = [".mags-disposable", SCENE, "Assets/Editor/PierLab.cs", "Assets/Lantern.prefab",
             "Assets/Oak.mat", "Library/AgentBridge/heartbeat.json"]
    if args.paged:
        files += [MARKER, "Assets/Editor/PierNestedLab.cs", "Assets/Iron.mat"]
    for name in files:
        path = root / name
        need(path.is_file() and path.resolve() == path, "Marked North Pier lab required")
    marker = root / MARKER
    need((args.paged and marker.read_bytes() == b"board-materials-v1")
         or (not args.paged and not marker.exists() and not marker.is_symlink()), "Wrong material fixture")
    app = args.binary.resolve(strict=True)
    out = args.out.resolve()
    need(root not in (out, *out.parents) and app.is_file() and os.access(app, os.X_OK)
         and 0 <= args.hold_ms <= 5000, "Use a new evidence folder, development app and 0–5000 ms hold")

    def attached():
        heartbeat = json.loads((root / "Library/AgentBridge/heartbeat.json").read_text())
        need(heartbeat["pid"] == args.pid and not heartbeat.get("isPlaying")
             and Path(heartbeat["projectPath"]).resolve(strict=True) == root, "Wrong Editor session")

    attached()
    ping = call(root, "ping", {})
    need(ping["pid"] == args.pid and Path(ping["projectPath"]).resolve(strict=True) == root
         and ping["unityVersion"] == "6000.5.10f1" and ping["epoch"], "Wrong Editor or version")
    epoch = ping["epoch"]

    def read(**fields):
        attached()
        action = dict(action="inspect", op="read", **fields) if fields else dict(action="snapshot")
        state = call(root, "editor_objects", dict(editorEpoch=epoch, **action))
        need(state["epoch"] == epoch and state["activeScene"] == SCENE and state["playing"] is False
             and state["componentInspector"] == 1, "Editor context changed")
        return state

    before = read()
    identity = board(before)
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
               MAGS_COMPONENT_NESTED="board25" if args.paged else "board",
               MAGS_COMPONENT_HOLD_MS=str(args.hold_ms))
    log = out / "input.log"
    try:
        with log.open("x") as f:
            subprocess.run([app], cwd=out, env=env, stdout=f, stderr=subprocess.STDOUT,
                           check=True, timeout=95)
        source, times = check_trace(log.read_text(), before, args.paged, bool(args.hold_ms))
        verify_after(before, read(), source)
        query = dict(id=identity, key=source["key"], revision=source["revision"], page=0)
        verify_component(read(**query, propertyPage=source["page"]), source, None)
        route = dict(signature=source["signature"], sourcePage=source["page"],
                     index=source["index"], trail=[])
        verify_component(read(**query, nested=route, propertyPage=(source["size"] - 1) // 12), source, route)
        verify_after(before, read(), source)
    finally:
        final = fingerprint(root)
        (out / "hashes.json").write_text(json.dumps({"before": original, "after": final}, indent=2))
        need(original == final, "Project source files changed")
    result = dict(verified="live local", source="First Board of 24", field="m_Materials",
                  count=source["size"], parentPage=source["page"], back=True, edits=0,
                  directIndex=24 if args.paged else None, refusedIndex=25 if args.paged else None,
                  receiptsMs=times, saved=False, dirty=False, sameSignature=True, sourceUnchanged=True)
    (out / "result.json").write_text(json.dumps(result, indent=2))
    print(json.dumps(result))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("lab", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--pid", type=int, required=True)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--paged", action="store_true", help="Require the dedicated 25-slot lab")
    parser.add_argument("--hold-ms", type=int, default=0, help="Pause before Back for local capture")
    run(parser.parse_args())
