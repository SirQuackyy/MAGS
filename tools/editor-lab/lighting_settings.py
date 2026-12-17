"""Explicit full-preset save and in-memory RenderSettings restore, one disposable Pier lab only."""
import argparse
import json
import math
import os
from pathlib import Path
import re
import time

from lighting_sun import BUNDLE, NORTH, SUN, call, checked, digest, guard, need

PROFILE = "Assets/_Project/Lighting/PierReview_Volume.asset"
VOLUME = "Studio Lighting Volume"
APPLY = "lighting_apply_reviewed"
RESTORE = "lighting_restore_reviewed"
UNCHANGED = ("Assets/Lantern.prefab", "Assets/PierRenderer.asset", "Assets/PierPipeline.asset", "Assets/Oak.mat")
SOURCES = ("Commands/LightingCommands.cs", "Commands/LightingReview.cs")
PLAN = dict(name="Pier Review", save=True, sun=SUN,
            ambient=dict(mode="trilight", sky=[.83, .3, .4, 1], equator=[.5, .2, .1, 1], ground=[.1, .2, .3, 1]),
            fog=dict(enabled=True, mode="linear", color=[.24, .51, .6, 1], start=6.125, end=90.25, density=.0367),
            reflection=dict(intensity=.438125, bounces=3),
            volume=dict(enabled=True, name=VOLUME, profilePath=PROFILE,
                        components=[{"type": "ColorAdjustments", "params": {"contrast": 14.0}}]))


def verify_apply(staged, result, epoch):
    need(re.fullmatch("[0-9a-f]{32}", staged["ticket"]) and staged["epoch"] == epoch
         and staged["scene"] == NORTH and result["scene"] == NORTH and result["epoch"] == epoch
         and result["ticket"] == staged["ticket"] and result["restoreTicket"] != staged["ticket"]
         and re.fullmatch("[0-9a-f]{32}", result["restoreTicket"]) and result["saved"] is True
         and set(result["assets"]) == {NORTH, PROFILE}, "Missing or mismatched preset save")
    need(result["name"] == PLAN["name"] and result["sun"] == {"object": "Evening sun", "created": False}
         and result["volume"]["profile"] == PROFILE and result["volume"]["object"] == VOLUME
         and result["volume"]["cameraPostProcessing"] is True
         and result["volume"]["overrides"] == ["ColorAdjustments (1)"]
         and result["warnings"] == [], "Unexpected sun or post profile")
    current = result["settings"]
    need(current != staged["settings"] and current["ambientMode"] == "Trilight"
         and current["fog"] is True and current["fogMode"] == "Linear" and current["fogStart"] == 6.125
         and current["fogEnd"] == 90.25 and math.isclose(current["reflectionIntensity"], .438125, abs_tol=1e-6)
         and current["reflectionBounces"] == 3 and len(current["ambientSky"]) == 4
         and all(math.isclose(a, b, abs_tol=1e-6) for a,b in zip(current["ambientSky"], PLAN["ambient"]["sky"])),
         "Preset did not reach scene RenderSettings")


def verify_restore(staged, applied, restored):
    need(restored["saved"] is False and restored["restored"] is True and restored["scene"] == NORTH
         and restored["ticket"] == applied["restoreTicket"] and restored["epoch"] == staged["epoch"]
         and restored["settings"] == staged["settings"], "Restore changed or saved the wrong values")


def sealed(root, pid):
    # A profile asset import can briefly suspend the heartbeat. Never resend the command.
    deadline = time.monotonic()+30
    while True:
        h = json.loads(checked(root, "Library/AgentBridge/heartbeat.json").read_text())
        need(h["pid"] == pid and not h["isPlaying"] and not h["isCompiling"] and not h["busyJobId"],
             "Editor changed during preset test")
        if not h["isUpdating"] and time.time_ns()//1_000_000 - h["utcMs"] < 5000:
            break
        need(time.monotonic() < deadline, "Import did not settle")
        time.sleep(.15)
    guard(root, pid)
    for name in SOURCES:
        rel = "Packages/com.studio.agentbridge/Editor/" + name
        need(digest(checked(root,rel)) == digest(BUNDLE/rel), "Install current lighting bridge in a fresh clone")


def run(root, pid, out, allow_disposable_save=False):
    need(allow_disposable_save is True, "Requires explicit --allow-disposable-save")
    guard(root,pid)
    sealed(root,pid)
    need(not out.resolve().is_relative_to(root) and not os.path.lexists(out), "Choose a fresh evidence folder")
    need(not os.path.lexists(root/"Assets/_Project") and not os.path.lexists(root/"Assets/_Project.meta"),
         "Use an unmodified lab without a project lighting folder")
    dirs = [checked(root, "Assets"), checked(root, "Library")]
    need(all(p.is_dir() for p in dirs), "Missing isolated lab directories")
    before = digest(checked(root, NORTH))
    protected = {name:digest(checked(root,name)) for name in UNCHANGED}
    out.mkdir(mode=0o700)
    ping = call(root, "ping", {})
    epoch = ping["epoch"]
    need(epoch and {APPLY, RESTORE, "editor_objects", "lighting_snapshot"} <= set(ping["commands"]),
         "Missing current reviewed lighting commands")

    def send(command, **args):
        sealed(root,pid)
        return call(root, command, dict(editorEpoch=epoch, **args), timeout=90)
    def state(action="status", **args):
        s = send("editor_objects", action=action, **args)
        need(s["epoch"] == epoch and s["activeScene"] == NORTH and not s["playing"], "Wrong scene")
        return s
    def refused(command, expected, **args):
        try:
            send(command, **args)
        except RuntimeError as e:
            need(expected in str(e), f"Unexpected refusal from {command}")
            return
        raise RuntimeError("Accepted a stale, invalid or replayed receipt")

    initial = state("snapshot")
    need(not initial["dirty"] and sum(r["name"]=="Pier Lantern" for r in initial["rows"]) == 2
         and all(r["name"]!=VOLUME for r in initial["rows"]), "Expected the untouched North Pier scene")
    sun, = [r for r in initial["rows"] if r["name"]=="Evening sun" and r["depth"]==0]
    camera, = [r for r in initial["rows"] if r["name"]=="Main Camera" and r["depth"]==0]
    need(sun["scene"] == NORTH and camera["scene"] == NORTH, "Wrong lighting targets")
    stamp = root/"Library/MagsSettingsIssued"
    need(not os.path.lexists(stamp), "Use a fresh clone for each test")
    with stamp.open("x") as f:
        f.write(epoch)

    # No caller-supplied replacement scene, restore payload or misnamed object.
    refused("lighting_snapshot","explicit full preset", reviewPlan=dict(PLAN,scenePath="Assets/Harbour.unity"))
    refused("lighting_snapshot","explicit full preset", reviewPlan=dict(PLAN,restore={"fog": True}))
    refused("lighting_snapshot","Unexpected lighting Volume",
            reviewPlan=dict(PLAN,volume=dict(PLAN["volume"], name="Pier", enabled=False)))
    old = send("lighting_snapshot", reviewPlan=PLAN)
    staged = send("lighting_snapshot", reviewPlan=PLAN)
    need(old["ticket"] != staged["ticket"] and old["settings"] == staged["settings"], "Stale plan was reused")
    refused(APPLY, "lighting changed", ticket=old["ticket"])
    need(state()["dirty"] is False and digest(checked(root,NORTH)) == before
         and not os.path.lexists(root/"Assets/_Project"), "Review or stale request changed the scene")
    applied = send(APPLY, ticket=staged["ticket"])
    verify_apply(staged,applied,epoch)
    saved, profile = digest(checked(root,NORTH)), digest(checked(root,PROFILE))
    applied_state = state("snapshot")
    need(before != saved and not applied_state["dirty"] and
         sum(r["name"]==VOLUME for r in applied_state["rows"]) == 1, "Apply did not save exactly one lighting Volume")
    # A same-frame save can look clean until the end-of-frame Undo flush.
    # Observe again after the Editor has processed a separate update.
    time.sleep(.4)
    need(state()["dirty"] is False and saved==digest(checked(root,NORTH))
         and profile==digest(checked(root,PROFILE)), "A deferred edit dirtied the saved preset")
    refused(APPLY,"plan expired",ticket=staged["ticket"])
    refused(RESTORE,"lighting changed",ticket=staged["ticket"])
    selected = state("select", id=sun["id"], revision=state()["revision"])
    need(selected["selection"]["light"]==3.5 and not selected["dirty"], "Sun or selection changed")
    gesture = state("begin", id=sun["id"], revision=selected["revision"])
    competing = state("commit", id=sun["id"], revision=gesture["revision"], gesture=gesture["gesture"],
                      field="light", axis=0, value=4.5)
    need(competing["dirty"] and competing["selection"]["light"]==4.5, "Missing competing edit")
    refused(RESTORE,"finish other edits",ticket=applied["restoreTicket"])
    need(state()["selection"]["light"]==4.5, "Restore overwrote a competing change")
    state("undo",revision=state()["revision"])
    clean = state()
    need(not clean["dirty"] and clean["selection"]["light"]==3.5, "Undo did not reach the saved state")
    restored = send(RESTORE, ticket=applied["restoreTicket"])
    verify_restore(staged,applied,restored)
    refused(RESTORE,"finish other edits",ticket=applied["restoreTicket"])
    final = state("snapshot")
    need(final["dirty"] and final["selection"]["light"] == 3.5 and
         sum(r["name"]==VOLUME for r in final["rows"]) == 1, "Restore unexpectedly saved or changed sun or Volume")
    need(saved == digest(checked(root,NORTH)) and profile == digest(checked(root,PROFILE))
         and protected == {name:digest(checked(root,name)) for name in UNCHANGED},
         "Restore overwrote a file or an unrelated asset changed")
    proof = dict(scene=NORTH, before=before, saved=saved, profile=profile, stagedClean=True,
                 appliedSaved=True, appliedDirty=False, cleanAfterUpdate=True, changedSun=True, createdVolume=True, staleApplyRejected=True,
                 dirtyRestoreRejected=True, oneUndoToSaved=True, restoredExactly=True,
                 restoreSaved=False, finalDirty=True, unaffectedAssets=len(protected))
    with (out/"verified.json").open("x") as f:
        json.dump(proof, f, indent=2)
    return proof


if __name__=="__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("root", type=Path)
    p.add_argument("--pid", required=True, type=int)
    p.add_argument("--out", required=True, type=Path)
    p.add_argument("--allow-disposable-save", action="store_true", required=True)
    args = p.parse_args()
    print(json.dumps(run(args.root.absolute(),args.pid,args.out,args.allow_disposable_save)))
