"""Evidence-only checks for the managed North Pier inclusion run."""
import json
import re
import uuid

from attached_inclusion import (CHECK, CHANGE, STATUS, GUID, REFUSAL, VERSION, SETTINGS,
                                exact_json, profile, scene_inventory)
from prepare_inclusion import digest, exact, need, read, sha

HIERARCHY = "fca3fed8e883b3d6d82fc07bf5a5dbccc4a33e9e74ca5faeadbc91b2945a6418"
KNOWN_WARNING = "d7749d400f27f3c5d3bbe9bbd61c55209e8983c37312c3045c7863c540ffbe6d"
STEPS = ("include", "stale", "wrong-guid", "restore")


def snapshot(state, epoch):
    need(state["epoch"] == epoch and state["dirty"] is False and state["playing"] is False
         and state["limited"] is False and state["activeScene"] == "Assets/North Pier.unity"
         and type(state["sceneDocuments"]) is int and state["sceneDocuments"] == 1
         and GUID.fullmatch(state["sceneSet"]) and len(state["rows"]) == 47
         and digest(state["rows"]) == HIERARCHY, "Unexpected scene, domain, document set or hierarchy")
    return dict(epoch=epoch, sceneSet=state["sceneSet"], rows=47, rowsSha256=HIERARCHY)


def console(entries):
    need(type(entries) is list and len(entries) < 2000, "Incomplete console")
    warning_hashes = [sha(e["message"].encode()) for e in entries if e["level"] == "warning"]
    return dict(legacyInputWarnings=warning_hashes.count(KNOWN_WARNING),
                otherWarnings=[s for s in warning_hashes if s != KNOWN_WARNING],
                errors=[sha(e["message"].encode()) for e in entries if e["level"] != "warning"])


def strict_object(pairs):
    need(len(dict(pairs)) == len(pairs), "Duplicate evidence fields")
    return dict(pairs)


def load(path):
    return json.loads(read(path), object_pairs_hook=strict_object)


def verify_wire(events, pid, epoch):
    identity = dict(editorEpoch=epoch, target="macos")
    status = dict(editorEpoch=epoch, action="status")
    snap = dict(editorEpoch=epoch, action="snapshot")
    messages = dict(minLevel="warning", limit=2000)
    script = [("ping", {}), (STATUS, snap), ("console", messages), (CHECK, identity),
              ("ping", {}), (STATUS, status), (CHECK, identity)]
    for step in STEPS:
        script.extend([(STATUS, status), (CHANGE, step), (STATUS, status), (CHECK, identity)])
    script.extend([(STATUS, status), ("console", messages), ("ping", {}), (CHECK, identity),
                   (STATUS, snap), (STATUS, status)])
    need(len(events) == len(script), "Extra or missing command")
    seen = set()
    prior = 0
    mutations = {}
    for event, (command, args) in zip(events, script):
        ident = event["id"]
        ok = command != CHANGE or args in ("include", "restore")
        need(type(event["pid"]) is int and event["pid"] == pid and event["command"] == command
             and event["ok"] is ok and ident not in seen and str(uuid.UUID(ident)) == ident
             and uuid.UUID(ident).version == 4 and type(event["dispatch"]) is int
             and type(event["received"]) is int and 0 < event["dispatch"] and prior <= event["dispatch"]
             and event["dispatch"] <= event["received"] and "observedJob" not in event,
             "Incorrect, duplicate or reordered wire response")
        if command == CHANGE:
            mutations[args] = event["requestSha256"]
        else:
            need(event["requestSha256"] == digest(args), "Unexpected read arguments")
        seen.add(ident)
        prior = event["received"]
    return mutations


def audit(folder, pid, bridge, initial, events):
    root = folder/"Lab"
    proof = folder/"inclusion-proof"
    exact(proof, True)
    names = {"source", "passed", "initial-readback"}
    for i, step in enumerate(STEPS):
        names.update({step+"-intent", step+"-readback", step+("-refusal" if i in (1, 2) else "-receipt")})
    need({p.name for p in proof.iterdir()} == {n+".json" for n in names}, "Missing or extra proof file")
    records = {name: load(proof/(name+".json")) for name in names}
    epoch, scope = initial["epoch"], initial["sceneSet"]
    requests = verify_wire(events, pid, epoch)
    guids, files = scene_inventory(root)
    exact_json(records["source"], dict(pid=pid, epoch=epoch, unityVersion=VERSION, files=files,
                                      bridge=bridge), "Source no longer matches the run")
    off, on = (profile(epoch, guids, enabled) for enabled in (False, True))
    baseline = sha(read(root/SETTINGS))
    middle = records["include-readback"]["settingsSha256"]
    need(re.fullmatch("[0-9a-f]{64}", middle), "Invalid settings hash")
    exact_json(records["initial-readback"], dict(profile=off, sceneSet=scope, settingsSha256=baseline),
               "Initial state differs from final disk identity or owner")
    for index, step in enumerate(STEPS):
        request = dict(editorEpoch=epoch, target="macos", op="setEnabled", slot=1, enabled=index == 0,
                       stamp=(off if index <= 1 else on)["sceneInventory"]["stamp"],
                       guid=guids[2 if index == 2 else 1])
        exact_json(records[step+"-intent"], request, "Contradictory intent")
        need(requests[step] == digest(request), "Sent a different request")
        expected = off if index == 3 else on
        if index in (1, 2):
            exact_json(records[step+"-refusal"], dict(error=REFUSAL), "Rejection was not specific")
        else:
            exact_json(records[step+"-receipt"], expected, "Unexpected receipt")
        exact_json(records[step+"-readback"],
                   dict(profile=expected, sceneSet=scope, settingsSha256=baseline if index == 3 else middle),
                   "Stale or contradictory readback")
    exact_json(records["passed"], dict(verified=True, writes=2, refused=2, automaticRetries=0,
                                      settingsSha256=baseline, epoch=epoch, sceneSet=scope,
                                      sourceFilesUnchanged=True, sameStamp=True), "Wrong terminal receipt")
    return dict(proofSha256=digest(records), wireSha256=digest(events), settingsSha256=baseline,
                intermediateDiskChangeObserved=baseline != middle, sceneSha256=digest(files),
                requests=len(events), writes=2, refused=2, rows=47, pid=pid, epochSha256=sha(epoch.encode()))
