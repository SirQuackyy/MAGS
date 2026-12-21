"""One-use matched URP capture on a marked North Pier clone. No Editor launch or save."""
import argparse
import hashlib
import io
import json
import math
import os
from pathlib import Path
import re
import time

from PIL import Image, ImageChops
from probe import call

NORTH = "Assets/North Pier.unity"
COMMAND = "Packages/com.studio.agentbridge/Editor/Commands/LightingStudy.cs"
BUNDLE = Path(__file__).resolve().parents[2] / "crates/studio-templates/bundle"
SUN = dict(enabled=True, rotation=[7, 65, 0], color=[1, .46, .13, 1], intensity=3.5,
           shadows="soft", shadowStrength=.75)


def need(value, issue):
    if not value:
        raise RuntimeError(issue)


def checked(root, name):
    p = root / name
    need(not p.is_symlink() and p.is_relative_to(root) and p.resolve(strict=True) == p, "Nonlocal input")
    return p


def digest(p):
    need(p.is_file() and p.stat().st_nlink == 1, "Linked or invalid fixture input")
    with p.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def guard(root, pid):
    need(root.is_absolute() and root.resolve(strict=True) == root and root.name == "Lab" and
         not os.path.lexists(root/".git") and checked(root, ".mags-disposable").stat().st_size == 0 and
         checked(root, "Assets/Editor/PierLab.cs").is_file() and checked(root, NORTH).is_file() and
         digest(checked(root, COMMAND)) == digest(BUNDLE/COMMAND), "Use a marked North Pier lab and current bridge")
    for subdir in ["inbox", "outbox", "shots"]:
        need(checked(root, "Library/AgentBridge/" + subdir).is_dir(), "Unsafe bridge folder")
    h = json.loads(checked(root,"Library/AgentBridge/heartbeat.json").read_text())
    need(type(pid) is int and pid > 0 and h["pid"] == pid and h["protocol"] == 1
         and h["unityVersion"] == "6000.5.10f1" and Path(h["projectPath"]).resolve(strict=True) == root
         and all(h[k] is False for k in ("isCompiling", "isPlaying", "isUpdating"))
         and h["busyJobId"] is None and -1000 < time.time_ns()//1_000_000 - h["utcMs"] < 5000,
         "Wrong Editor, Play Mode or stale heartbeat")


def compare(root, result, epoch, out):
    ticket = result["ticket"]
    need(re.fullmatch("[0-9a-f]{32}", ticket) and result["epoch"] == epoch and result["scene"] == NORTH
         and result["camera"] == "Main Camera" and result["sun"] == "Evening sun"
         and result["fixedExposure"] is True and result["meshes"] > 20 and result["reason"] == ""
         and math.isclose(result["from"], 1.7, abs_tol=1e-4) and result["to"] == 3.5, "Wrong camera or sun")
    images = []
    for index, label in enumerate(("before", "after")):
        path = checked(root, f"Library/AgentBridge/shots/{ticket}-{'ab'[index]}.png")
        need(path.stat().st_size < 3_000_000 and digest(path) == result[label], "Invalid capture digest")
        data = path.read_bytes()
        with Image.open(io.BytesIO(data)) as image:
            need(image.format == "PNG" and image.size == (960, 540), "Wrong image dimensions")
            images.append(image.convert("RGB"))
        with (out / (label+".png")).open("xb") as f:
            f.write(data)
    heat = ImageChops.difference(*images).convert("L")
    changed = sum(heat.histogram()[9:])
    need(changed > 2500, "No meaningful visible change at the matched camera")
    return dict(camera=result["camera"], sun=result["sun"], meshes=result["meshes"], skipped=result["skipped"],
                before=result["before"], after=result["after"], changedPixels=changed, fixedExposure=True)


def fingerprint(state, identity):
    def read(**args):
        s = state()
        need(s["selection"]["id"] == identity, "Other object selected during lighting readback")
        return state("inspect", op="read", id=identity, revision=s["revision"], **args)["inspector"]
    rows = read()["components"]
    result = {}
    for name in ("UnityEngine.Transform", "UnityEngine.Light"):
        row, = [row for row in rows if row["type"] == name and row["key"] and not row["hidden"]]
        panel = read(key=row["key"])
        need(panel["detail"]["key"] == row["key"] and re.fullmatch(r"[a-f0-9]{64}",panel["signature"]),
             "Unexpected Inspector readback")
        result[name] = panel["signature"]
    return result


def run(root, pid, out, exercise=False):
    guard(root,pid)
    need(not out.resolve().is_relative_to(root) and not os.path.lexists(out), "Use a fresh evidence folder outside Lab")
    out.mkdir(mode=0o700)
    ping = call(root,"ping",{})
    epoch = ping["epoch"]
    need(epoch and {"lighting_study","editor_objects"} <= set(ping["commands"]), "Current attached bridge required")
    def send(command,**args):
        guard(root,pid)
        return call(root,command,dict(args,editorEpoch=epoch))
    def state(action="status", **args):
        result = send("editor_objects",action=action,**args)
        need(result["activeScene"] == NORTH and result["epoch"] == epoch and not result["playing"],
             "The active North Pier scene changed")
        return result
    originals = {p.name:digest(p) for p in (checked(root,NORTH), checked(root,"Assets/Lantern.prefab"))}
    first = state("snapshot")
    need(not first["dirty"] and sum(r["name"]=="Pier Lantern" for r in first["rows"]) == 2, "Wrong or dirty lab")
    sun, = [r for r in first["rows"] if r["name"] == "Evening sun" and r["depth"] == 0 and r["scene"] == NORTH]
    camera, = [r for r in first["rows"] if r["name"] == "Main Camera" and r["depth"] == 0 and r["scene"] == NORTH]
    if exercise:
        stamp = root/"Library/MagsSunStudyIssued"
        need(not os.path.lexists(stamp), "A previous study was issued. Use another clone.")
        with stamp.open("x") as f:
            f.write(epoch)
        state("select", revision=first["revision"], id=camera["id"])
    before = state()
    result = send("lighting_study",op="compare",sun=SUN)
    after = state()
    need(not before["dirty"] and not after["dirty"] and before["selection"] == after["selection"]
         and before["revision"] == after["revision"], "Preview touched the scene or selection")
    proof = compare(root,result,epoch,out)
    proof.update(exercised=False, previewClean=True, originalScene=originals["North Pier.unity"])
    if exercise:
        need(result["selection"] is True, "Selected scene camera did not drive the study")
        def check(intensity):
            s = state()
            need(s["selection"]["id"] == sun["id"] and
                 math.isclose(s["selection"]["light"],intensity,abs_tol=1e-4), "Wrong sun or intensity")
            return s
        def refused(op,ticket):
            try:
                send("lighting_study",op=op,ticket=ticket)
            except RuntimeError as e:
                need("review changed" in str(e), "Unexpected refusal")
                return
            raise RuntimeError("Stale lighting receipt was accepted")
        def undo(value):
            state("undo",revision=state()["revision"])
            return check(value)
        # The selected sun uses the same unique MainCamera as the study.
        state("select", revision=after["revision"], id=sun["id"])
        initial = check(1.7)
        need(not initial["dirty"], "Selecting the sun dirtied the scene")
        original = initial["selection"]["rotation"]
        clean = fingerprint(state,sun["id"])
        applied = send("lighting_study",op="apply",ticket=result["ticket"])
        need(applied["saved"] is False and applied["op"] == "apply" and applied["scene"] == NORTH
             and applied["epoch"] == epoch and applied["ticket"] == result["ticket"]
             and re.fullmatch("[0-9a-f]{32}",applied["restore"]), "Unverified apply")
        changed = check(3.5)
        need(changed["dirty"] and changed["selection"]["rotation"] != original, "Rotation not changed")
        edited = fingerprint(state,sun["id"])
        need(all(edited[k]!=clean[k] for k in clean), "Both serialized components must change")
        refused("apply",result["ticket"])
        started = state("begin",revision=check(3.5)["revision"],id=sun["id"])
        state("commit",revision=started["revision"],id=sun["id"],gesture=started["gesture"],field="light",axis=0,value=5.)
        check(5)
        refused("restore",applied["restore"])
        check(5)
        undo(3.5)
        need(fingerprint(state,sun["id"]) == edited, "Competing edit Undo lost sun data")
        restored = send("lighting_study",op="restore",ticket=applied["restore"])
        need(restored["saved"] is False and restored["op"] == "restore" and restored["epoch"] == epoch
             and restored["ticket"] == applied["restore"] and restored["restore"] == "" and
             check(1.7)["selection"]["rotation"] == original,"Wrong restore")
        refused("restore",applied["restore"])
        undo(3.5)
        need(fingerprint(state,sun["id"]) == edited, "Restore Undo lost sun data")
        end = undo(1.7)
        final = fingerprint(state,sun["id"])
        refreshed = state()
        with (out/"undo.json").open("x") as f:
            json.dump(dict(initial=clean, edited=edited, final=final,
                           undoDirty=end["dirty"], finalDirty=refreshed["dirty"]), f, indent=2)
        need(end["selection"]["rotation"] == original and final == clean,
             "Undo failed to restore the serialized Transform or Light")
        need(not refreshed["dirty"], "Scene remained dirty after all study edits were undone")
        proof.update(exercised=True, selectedCamera=True, staleRestoreRefused=True, appliedAndRestored=True,
                     singleUndoPerAction=True, exactUndo=True, finalDirty=refreshed["dirty"])
    need(originals == {p.name:digest(p) for p in (checked(root,NORTH), checked(root,"Assets/Lantern.prefab"))},
         "Scene or prefab saved during the test")
    with (out/"verified.json").open("x") as f:
        json.dump(proof,f,indent=2)
    return proof


if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("root", type=Path)
    p.add_argument("--pid", type=int, required=True)
    p.add_argument("--out", type=Path, required=True)
    p.add_argument("--exercise", action="store_true", help="One deliberate apply, competing edit, restore and Undo in the lab only")
    args=p.parse_args()
    print(json.dumps(run(args.root.absolute(),args.pid,args.out,args.exercise)))
