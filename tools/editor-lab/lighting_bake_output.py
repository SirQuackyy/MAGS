"""One first-bake integration check. Never starts an Editor or reissues a decision.

Use 'prepare' for a new disposable Lab. Start the exact attached study with the
normal one-new-scene flags plus -magsBakeOutput draft-only. Run the separate
six-plan read-only verification first. Then 'run --bake-and-save-draft' binds
one new Baked/Draft review to the same Editor and clean scene. Reconcile only
reads sealed receipts and files. An incomplete outcome always needs inspection.
"""
import argparse
import json
import math
import os
from pathlib import Path
import time

import lighting_bake_close as close
import lighting_bake_scene as study
from lighting_bake import need

SOURCE = "Assets/Editor/MagsBakeOutputWitness.cs"
FLAG = ".mags-bake-output"
ARMED = "Library/MagsBakeOutputArmed"
SPENT = "Library/MagsBakeOutputSpent"
FINISH = "Library/MagsBakeOutputFinish.json"
SEALED = "Library/MagsBakeOutputSealed.json"
BEFORE = "Library/MagsBakeOutputCandidate.json"
RESULT = "Library/MagsBakeOutputReply.json"
OUTPUT = "Assets/Bake Study"
PLAN = study.preset("Baked", "Draft")


def prepare(root):
    result = study.prepare(root)
    nonce = study.read(root, study.FLAG)["nonce"]
    code = (study.HERE / "lighting-bake" / Path(SOURCE).name).read_bytes()
    with (root / SOURCE).open("xb") as f:
        f.write(code)
    with (root / FLAG).open("x") as f:
        f.write(nonce + ":" + study.sha(code))
    return dict(result, outputFlag="-magsBakeOutput draft-only")


def pinned(root, lease):
    code = study.checked(root, SOURCE, 65536).read_bytes()
    marker = lease["nonce"] + ":" + study.sha(code)
    need(code == (study.HERE / "lighting-bake" / Path(SOURCE).name).read_bytes() and
         all(study.checked(root, f, 128).read_text() == marker for f in (FLAG, ARMED)),
         "Output study was not armed before Editor startup")


def unused(root):
    need(not any(os.path.lexists(root / rel) for rel in
                 (BEFORE, SPENT, FINISH, SEALED, RESULT, study.CLOSE, study.CLOSING,
                  study.NATIVE, study.NATIVE_READ, study.NATIVE_PROOF, study.NATIVE_FINAL,
                  OUTPUT, OUTPUT + ".meta")), "Used, occupied or uncertain study")


def output_files(root, review, reply):
    """Hash real generated assets. Never join an unchecked reply path."""
    ticket = review["ticket"]
    need(study.valid_hex(ticket) and review["output"] == OUTPUT and
         review["settings"] == f"Assets/MAGS-{ticket}.lighting", "Invalid output paths")
    data = reply["data"]
    need(type(data) is str and data.startswith(OUTPUT + "/") and
         data == OUTPUT + "/" + Path(data).name and data.endswith(".asset") and
         not any(c in data for c in ("\\", ":", "\0", "\n", "\r")), "Unexpected lighting data")
    folder = root / OUTPUT
    need(folder.resolve(strict=True) == folder and folder.is_dir(), "Linked output directory")
    entries = [review["settings"], review["settings"] + ".meta", OUTPUT + ".meta"]
    for path in folder.iterdir():
        need(len(entries) < 100 and not path.name.startswith(".") and not path.is_symlink()
             and path.is_file(), "Unexpected or linked output")
        entries.append(path.relative_to(root).as_posix())
    need(data in entries and data + ".meta" in entries, "Missing lighting data")
    hashes = {}
    size = 0
    for rel in sorted(entries):
        p = study.checked(root, rel, 64 << 20)
        size += p.stat().st_size
        need(p.stat().st_size > 0 and size <= 200 << 20, "Empty or oversized bake output")
        hashes[rel] = study.sha(p.read_bytes())
    return hashes


def validate_result(review, reply):
    need(reply.get("review") == review and reply["completed"] is True and reply["setupSaved"] is True
         and type(reply["dirty"]) is bool and type(reply["lightmaps"]) is int
         and 0 < reply["lightmaps"] <= 16 and type(reply["seconds"]) in (int, float)
         and math.isfinite(reply["seconds"]) and 0 <= reply["seconds"] <= 1800,
         "Incomplete or mismatched bake receipt")


def start_once(root, pid):
    unused(root)
    lease, proof, ready, files = close.unchanged(root, pid)
    pinned(root, lease)
    epoch = proof["epoch"]
    need(lease["expires"] - study.now() > 750000, "Insufficient lease for one run")
    review = study.call(root, study.COMMAND, dict(editorEpoch=epoch, op="review", plan=PLAN), timeout=20)
    study.check_review(review, PLAN, epoch, ready, proof["scope"], set(), None)
    need(close.unchanged(root, pid) == (lease, proof, ready, files), "Inputs changed during review")
    pinned(root, lease)
    unused(root)
    study.publish(root, BEFORE, json.dumps(dict(review=review, proof=proof, files=files)))
    # The only write request in this tool. The ticket is spent before IPC, even
    # if the process exits or loses its acknowledgement. No automatic retry.
    study.publish(root, SPENT, lease["nonce"] + ":" + review["ticket"])
    need(study.identity(root, pid) == lease and study.assets(root) == files, "Editor changed before start")
    reply = study.call(root, study.COMMAND, dict(editorEpoch=epoch, op="start", review=review), timeout=600)
    study.publish(root, RESULT, json.dumps(reply))
    validate_result(review, reply)
    # The reply can precede the next idle heartbeat. Read that file only.
    deadline = time.monotonic() + 15
    while True:
        pulse = study.read(root, "Library/AgentBridge/heartbeat.json", 16384)
        need(pulse["pid"] == pid and pulse["isPlaying"] is False, "Editor changed after bake")
        if not any(pulse[k] for k in ("isUpdating", "isCompiling", "busyJobId")) and -500 < study.now()-pulse["utcMs"] < 3000:
            break
        need(time.monotonic() < deadline, "No idle heartbeat after bake")
        time.sleep(.2)
    need(study.identity(root, pid) == lease, "Session changed during bake")
    hashes = output_files(root, review, reply)
    scene = study.sha(study.checked(root, study.SCENE).read_bytes())
    need(scene != ready["sceneHash"], "No saved setup")
    end = time.monotonic() + 45
    intent = dict(nonce=lease["nonce"], pid=pid, ticket=review["ticket"], sceneHash=scene,
                  data=reply["data"], maps=reply["lightmaps"])
    study.publish(root, FINISH, json.dumps(intent))
    while time.monotonic() < end and not (close.gone(pid) and close.released(root)):
        time.sleep(.25)
    receipt = reconcile(root, pid)
    need(hashes == receipt["files"], "Output changed during shutdown")
    return receipt


def reconcile(root, pid):
    need(close.gone(pid) and close.released(root), "Editor still active or uncertain")
    lease = study.launch(root, pid, active=False)
    pinned(root, lease)
    before = study.read(root, BEFORE, 1 << 20)
    proof, review = before["proof"], before["review"]
    ready = study.read(root, study.READY)
    study.witness(ready, pid, lease["nonce"], before["files"])
    need(proof == study.read(root, study.VERIFIED) and proof["scene"] == ready["sceneHash"]
         and proof["nonce"] == lease["nonce"] and proof["pid"] == pid, "Study changed")
    study.check_review(review, PLAN, proof["epoch"], ready, proof["scope"], set(), None)
    reply = study.read(root, RESULT, 65536)
    validate_result(review, reply)
    sealed = study.read(root, SEALED)
    intent = study.read(root, FINISH)
    need(study.checked(root, SPENT, 128).read_text() == lease["nonce"] + ":" + review["ticket"]
         and all(sealed[k] == intent[k] == v for k, v in dict(nonce=lease["nonce"], pid=pid,
                 ticket=review["ticket"], maps=reply["lightmaps"], data=reply["data"]).items())
         and sealed["clean"] is True and sealed["starts"] == sealed["completions"] == 1
         and sealed["saves"] in (1, 2) and sealed["sceneHash"] != ready["sceneHash"]
         and sealed["sceneHash"] == study.sha(study.checked(root, study.SCENE).read_bytes()),
         "No matching clean one-bake seal")
    for name, digest in before["files"].items():
        if name != study.SCENE and digest != "folder":
            need(study.sha(study.checked(root, name).read_bytes()) == digest, "Another input changed")
    return dict(plan=PLAN, oneStart=True, completed=True, cleanExit=True, saves=sealed["saves"],
                scene=sealed["sceneHash"], lightmaps=reply["lightmaps"], seconds=reply["seconds"],
                files=output_files(root, review, reply))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    ops = parser.add_subparsers(dest="op", required=True)
    ops.add_parser("prepare").add_argument("root", type=Path)
    for mode in ("run", "reconcile"):
        op = ops.add_parser(mode)
        op.add_argument("root", type=Path)
        op.add_argument("--pid", required=True, type=int)
        if mode == "run":
            op.add_argument("--bake-and-save-draft", action="store_true", required=True)
    args = parser.parse_args()
    need(__debug__, "Python checks must be enabled")
    path = args.root.absolute()
    if args.op == "prepare":
        result = prepare(path)
    else:
        result = (start_once if args.op == "run" else reconcile)(path, args.pid)
    print(json.dumps(result, sort_keys=True))
