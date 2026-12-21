"""Opt-in verification for layout_library.py --recovery [--floating].

Only replace two generated preferences in the parent runner's newly created,
marked scratch project. No Unity project, account, network, or global keys.
"""
import hashlib
import json
import os
from pathlib import Path
import tempfile


def check(condition, message):
    if not condition:
        raise ValueError(message)


def backup(path):
    side = path.with_suffix(".json.bak")
    check(side.is_file() and not side.is_symlink(), "Missing regular backup")
    raw = side.read_bytes()
    doc = json.loads(raw)
    encoded = doc["json"].encode()
    check(doc["version"] == 1 and hashlib.sha256(encoded).hexdigest() == doc["sha256"],
          "Unverified backup")
    return raw, json.loads(encoded)


def damage(lab, path):
    check(path.parent == lab / "Library/Preferences/gamedev-studio"
          and path.name in ("editor-layouts.json", "editor-named-layouts.json")
          and path.resolve(strict=True) == path and path.is_file()
          and path.stat().st_nlink == 1 and (lab / ".mags-disposable").is_file()
          and not (lab / "ProjectSettings").exists()
          and not path.with_suffix(".json.damaged").exists(),
          "Refusing to alter anything outside the isolated preferences fixture")
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as tmp:
        tmp.write(b'{"version":1,"cut')
        tmp.flush()
        os.fsync(tmp.fileno())
    os.replace(tmp.name, path)


def verify(replay, lab: Path, named: Path, floating: bool):
    presets = named.with_name("editor-layouts.json")
    move, names = replay("move")
    check(len(move) == 37 and all(not s["error"] and not s["unsaved"] for s in move),
          "Unexpected move trace or unsaved layout")
    check(move[0]["treeX"] < move[0]["inspectorX"] and not move[0]["swap"]
          and move[8]["move"] == "Rails(true)" and move[9]["move"] is None
          and move[9]["name"] == "Panorama" and not move[9]["swap"],
          "Move panel did not cancel back to the same name draft")
    check(move[13]["move"] == "Rails(true)" and move[14]["swap"]
          and move[14]["name"] == "Panorama" and move[14]["panel"]
          and move[15]["treeX"] > move[15]["inspectorX"] and not move[15]["panel"],
          "The painted rails did not swap or the draft was lost")
    check(move[15]["split"] < move[16]["split"] and move[15]["right"] == move[16]["right"]
          and move[16]["treeX"] < move[15]["treeX"] and move[16]["previous"]
          and move[21]["move"] == "Undo" and move[22]["split"] == move[15]["split"]
          and move[22]["treeX"] == move[15]["treeX"] and not move[22]["previous"],
          "Swapped divider, outside-picker undo or real pane bounds failed")
    check(move[30]["move"] == "Tool(true)" and move[31]["below"]
          and names == [("Panorama", "Studio"), ("Movement", "Studio")],
          "Tool placement or named snapshots failed")
    active = json.loads(presets.read_bytes())
    check(active["version"] == 1 and active["presetRevision"] == 2 and active["swapped"][0]
          and active["tools"][0]["below"] and str(lab) not in json.dumps(active),
          "Active preset did not persist safely")
    copies = {p: backup(p) for p in (presets, named)}
    check(copies[presets][1]["swapped"][0] and not copies[presets][1]["tools"][0]["below"]
          and [r["name"] for r in copies[named][1]["rows"]] == ["Panorama"],
          "Wrong backup generation")
    for path in copies:
        damage(lab, path)
    repair, names = replay("repair")
    check(len(repair) == 9 and repair[0]["presetsRecovery"] and repair[0]["swap"]
          and repair[0]["treeX"] > repair[0]["inspectorX"] and not repair[0]["below"]
          and repair[3]["namedRecovery"] and repair[3]["n"] == 1
          and not repair[4]["presetsRecovery"] and repair[7]["namedRecovery"]
          and names == [("Panorama", "Studio")], "Failed to load or repair the previous good copies")
    for path, (raw, expected) in copies.items():
        check(path.with_suffix(".json.damaged").read_bytes() == b'{"version":1,"cut'
              and backup(path)[0] == raw and json.loads(path.read_bytes()) == expected,
              "Repair changed a backup, lost the original, or restored different data")
    restart, names = replay("check")
    check(len(restart) == 5 and restart[3]["n"] == 1 and names == [("Panorama", "Studio")]
          and not restart[3]["presetsRecovery"] and not restart[3]["namedRecovery"]
          and restart[3]["treeX"] > restart[3]["inspectorX"] and restart[3]["swap"],
          "The recovery did not survive restart")
    print("PASS keyboard moves, painted rail swap, mirrored pointer drag, layout Undo, tool dock,"
          " both verified backups, damaged originals, repair and restart")
    if floating:
        detach, _ = replay("float")
        check(len(detach) == 6 and detach[4]["move"] == "Window(Hierarchy, true)"
              and detach[-1]["floating"] == 1, "Hierarchy did not open a window")
        dock, _ = replay("dock")
        check(len(dock) == 7 and dock[0]["floating"] == 1
              and dock[5]["move"] == "Window(Hierarchy, false)"
              and dock[-1]["floating"] == 0 and dock[-1]["swap"]
              and dock[-1]["treeX"] > dock[-1]["inspectorX"], "Hierarchy did not redock")
        print("PASS real floating window, restored on restart and redocked by keyboard")
