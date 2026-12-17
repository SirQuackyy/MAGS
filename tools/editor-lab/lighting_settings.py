"""Explicit full-preset save and in-memory RenderSettings restore, one disposable Pier lab only."""
import argparse
import hashlib
import io
import json
import math
import os
from pathlib import Path
import re
import time

from PIL import Image, ImageChops, ImageStat

from lighting_sun import BUNDLE, NORTH, SUN, call, checked, digest, guard, need

PROFILE = "Assets/_Project/Lighting/PierReview_Volume.asset"
VOLUME = "Studio Lighting Volume"
APPLY = "lighting_apply_reviewed"
RESTORE = "lighting_restore_reviewed"
UNCHANGED = ("Assets/Lantern.prefab", "Assets/PierRenderer.asset", "Assets/PierPipeline.asset", "Assets/Oak.mat")
SOURCES = ("Commands/LightingCommands.cs", "Commands/LightingReview.cs", "Commands/LightingProbes.cs",
           "Commands/LightingStudy.cs", "Commands/LightingMatched.cs")
PLAN = dict(name="Pier Review", save=True, sun=SUN,
            ambient=dict(mode="trilight", sky=[.83, .3, .4, 1], equator=[.5, .2, .1, 1], ground=[.1, .2, .3, 1]),
            fog=dict(enabled=True, mode="linear", color=[.24, .51, .6, 1], start=6.125, end=90.25, density=.0367),
            reflection=dict(intensity=.438125, bounces=3),
            volume=dict(enabled=True, name=VOLUME, profilePath=PROFILE,
                        components=[{"type": "ColorAdjustments", "params": {"contrast": 14.0}}]))


def volume_receipts(root, count, previous=frozenset()):
    directory = checked(root, "Library/AgentBridge")
    proofs = set()
    for entry in directory.glob("owned-volume-*"):
        token = entry.name.removeprefix("owned-volume-")
        need(re.fullmatch("[0-9a-f]{64}", token) and not entry.is_symlink() and entry.is_file()
             and entry.stat().st_nlink == 1 and entry.stat().st_size == 64
             and entry.read_bytes() == token.encode("ascii"), "Invalid Volume ownership receipt")
        proofs.add(token)
    need(len(proofs) == count and previous <= proofs, "Missing or replaced Volume ownership receipt")
    return proofs


def verify_apply(staged, result, epoch, profile=PROFILE, intensity=.438125):
    need(re.fullmatch("[0-9a-f]{32}", staged["ticket"]) and staged["epoch"] == epoch
         and staged["scene"] == NORTH and result["scene"] == NORTH and result["epoch"] == epoch
         and result["ticket"] == staged["ticket"] and result["restoreTicket"] != staged["ticket"]
         and re.fullmatch("[0-9a-f]{32}", result["restoreTicket"]) and result["saved"] is True
         and len(result["assets"]) == 2 and set(result["assets"]) == {NORTH, profile}, "Missing or mismatched preset save")
    need(result["name"] == PLAN["name"] and result["sun"] == {"object": "Evening sun", "created": False}
         and result["volume"]["profile"] == profile and result["volume"]["object"] == VOLUME
         and result["volume"]["cameraPostProcessing"] is True
         and result["volume"]["overrides"] == ["ColorAdjustments (1)"]
         and result["warnings"] == [], "Unexpected sun or post profile")
    current = result["settings"]
    need(current != staged["settings"] and current["ambientMode"] == "Trilight"
         and current["fog"] is True and current["fogMode"] == "Linear" and current["fogStart"] == 6.125
         and current["fogEnd"] == 90.25 and math.isclose(current["reflectionIntensity"], intensity, abs_tol=1e-6)
         and current["reflectionBounces"] == 3 and len(current["ambientSky"]) == 4
         and all(math.isclose(a, b, abs_tol=1e-6) for a,b in zip(current["ambientSky"], PLAN["ambient"]["sky"])),
         "Preset did not reach scene RenderSettings")


def verify_frame(root, frame, review, side, camera=None):
    ticket = review["ticket"] if side == "before" else review["restoreTicket"]
    need(side in ("before","after") and re.fullmatch("[0-9a-f]{32}", ticket)
         and frame["ticket"] == ticket and frame["side"] == side and frame["epoch"] == review["epoch"]
         and frame["scene"] == NORTH and review["scene"] == NORTH
         and re.fullmatch("[0-9a-f]{64}", frame["camera"]) and (camera is None or frame["camera"] == camera)
         and re.fullmatch("[0-9a-f]{64}", frame["sha256"]) and "path" not in frame,
         "Wrong lighting camera, side, receipt or epoch")
    path = checked(root, f"Library/AgentBridge/shots/{ticket}-{side}.png")
    need(path.is_file() and path.stat().st_nlink == 1 and path.stat().st_size <= 3_000_000,
         "Unexpected comparison file")
    with path.open("rb") as f:
        data = f.read(3_000_001)
    need(len(data) <= 3_000_000 and hashlib.sha256(data).hexdigest() == frame["sha256"],
         "Unverified comparison pixels")
    with Image.open(io.BytesIO(data)) as image:
        need(image.format == "PNG" and image.size == (960,540), "Unexpected comparison dimensions")
        image.load()
    return data


def matched_frame(root, frame, review, side, camera, projection=None):
    verify_frame(root, frame, review, side, camera)
    fixed = frame["matched"]
    need(fixed["version"] == 1 and fixed["pipeline"] == "URP" and fixed["postProcessing"] is False
         and type(fixed["postExposure"]) is int and fixed["postExposure"] == 0
         and fixed["camera"] == camera and fixed["view"] == "Main Camera" and fixed["selected"] is True
         and fixed["sourcePost"] is (side == "after") and re.fullmatch("[0-9a-f]{64}", fixed["projection"])
         and (projection is None or projection == fixed["projection"])
         and re.fullmatch("[0-9a-f]{64}", fixed["sha256"]) and "path" not in fixed,
         "Wrong source camera, projection, post processing or exposure")
    path = checked(root, "Library/AgentBridge/shots/" + frame["ticket"] + "-fixed-" + side + ".png")
    need(path.is_file() and path.stat().st_nlink == 1 and path.stat().st_size <= 3000000, "Invalid matched frame")
    with path.open("rb") as f:
        data = f.read(3_000_001)
    need(len(data) <= 3_000_000 and hashlib.sha256(data).hexdigest() == fixed["sha256"], "Changed matched preview")
    with Image.open(io.BytesIO(data)) as image:
        need(image.format == "PNG" and image.size == (960, 540), "Invalid matched preview dimensions")
        image.load()
    return data


def exposure_evidence(a, b, fixed_a, fixed_b):
    def decode(frame):
        with Image.open(io.BytesIO(frame)) as image:
            return image.convert("L")
    source, result, before, after = map(decode, (a, b, fixed_a, fixed_b))
    need(all(ImageStat.Stat(i).stddev[0] > 4 for i in (source, result, before, after)), "Flat lighting frame")
    stable = sum(ImageChops.difference(source, before).histogram()[:9]) / (960 * 540)
    changed = sum(ImageChops.difference(before, after).histogram()[9:])
    post = ImageStat.Stat(result).mean[0] - ImageStat.Stat(after).mean[0]
    need(stable > .90 and changed > 2500 and post > 5, "Unmatched baseline, static pair or no measured post effect")
    return dict(baselineWithinEight=stable, changedPixels=changed, brighterWithPost=post)


def verify_repeat(previous, staged, result, epoch):
    target = result["volume"]["profile"]
    need(staged["isolatedProfiles"] is True and staged["settings"] == previous["settings"]
         and staged["ticket"] not in (previous["ticket"], previous["restoreTicket"])
         and re.fullmatch(re.escape(PROFILE[:-6]) + "_[0-9a-f]{32}\\.asset", target),
         "No independent profile for repeated Apply")
    verify_apply(staged, result, epoch, target, .7625)
    return target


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


def run(root, pid, out, allow_disposable_save=False, repeat_profile=False, matched_exposure=False):
    need(allow_disposable_save is True, "Requires explicit --allow-disposable-save")
    guard(root,pid)
    sealed(root,pid)
    need(not out.resolve().is_relative_to(root) and not os.path.lexists(out), "Choose a fresh evidence folder")
    need(not os.path.lexists(root/"Assets/_Project") and not os.path.lexists(root/"Assets/_Project.meta"),
         "Use an unmodified lab without a project lighting folder")
    dirs = [checked(root, "Assets"), checked(root, "Library")]
    need(all(p.is_dir() for p in dirs), "Missing isolated lab directories")
    volume_receipts(root, 0)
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
    plan = PLAN
    if matched_exposure:
        selected = state("select", id=camera["id"], revision=state()["revision"])
        need(selected["selection"]["id"] == camera["id"] and not selected["dirty"], "Cannot select the clean camera")
        plan = dict(PLAN, volume=dict(PLAN["volume"], components=[
            {"type":"ColorAdjustments","params":{"postExposure":1.5}}]))
    old = send("lighting_snapshot", reviewPlan=plan)
    staged = send("lighting_snapshot", reviewPlan=plan)
    if matched_exposure:
        need(staged["matchedExposureVersion"] == 1, "Use a URP Editor with matched preset frames")
    need(old["ticket"] != staged["ticket"] and old["settings"] == staged["settings"], "Stale plan was reused")
    need(staged["isolatedProfiles"] is True, "Updated lighting bridge required")
    refused(APPLY, "lighting changed", ticket=old["ticket"])
    refused("lighting_snapshot", "lighting changed", reviewFrame="before", ticket=old["ticket"])
    first = send("lighting_snapshot", reviewFrame="before", ticket=staged["ticket"],
                 includeMatchedExposure=matched_exposure)
    first_pixels = verify_frame(root, first, staged, "before")
    if matched_exposure:
        fixed_a = matched_frame(root, first, staged, "before", first["camera"])
        need(state()["selection"]["id"] == camera["id"], "Reading the first frame changed selection")
    refused("lighting_snapshot", "already captured", reviewFrame="before", ticket=staged["ticket"])
    need(state()["dirty"] is False and digest(checked(root,NORTH)) == before
         and not os.path.lexists(root/"Assets/_Project"), "Review or stale request changed the scene")
    applied = send(APPLY, ticket=staged["ticket"])
    verify_apply(staged,applied,epoch)
    proofs = volume_receipts(root, 1)
    saved, profile = digest(checked(root,NORTH)), digest(checked(root,PROFILE))
    applied_state = state("snapshot")
    need(before != saved and not applied_state["dirty"] and
         sum(r["name"]==VOLUME for r in applied_state["rows"]) == 1, "Apply did not save exactly one lighting Volume")
    # A same-frame save can look clean until the end-of-frame Undo flush.
    # Observe again after the Editor has processed a separate update.
    time.sleep(.4)
    need(state()["dirty"] is False and saved==digest(checked(root,NORTH))
         and profile==digest(checked(root,PROFILE)), "A deferred edit dirtied the saved preset")
    second = send("lighting_snapshot", reviewFrame="after", ticket=applied["restoreTicket"],
                  includeMatchedExposure=matched_exposure)
    second_pixels = verify_frame(root, second, applied, "after", first["camera"])
    need(first["sha256"] != second["sha256"], "The saved preset did not change any capture bytes")
    for side, pixels in (("before",first_pixels), ("after",second_pixels)):
        with (out/f"{side}.png").open("xb") as f:
            f.write(pixels)
    measurement = None
    if matched_exposure:
        fixed_b = matched_frame(root, second, applied, "after", first["camera"], first["matched"]["projection"])
        for side, pixels in (("before", fixed_a), ("after", fixed_b)):
            with (out / f"fixed-{side}.png").open("xb") as f:
                f.write(pixels)
        measurement = exposure_evidence(first_pixels, second_pixels, fixed_a, fixed_b)
        measurement.update(projection=first["matched"]["projection"], selectedCamera=True,
                           fixedBefore=first["matched"]["sha256"], fixedAfter=second["matched"]["sha256"])
        observed = state()
        need(observed["selection"]["id"] == camera["id"] and not observed["dirty"] and
             digest(checked(root, NORTH)) == saved and digest(checked(root, PROFILE)) == profile,
             "Matched frame changed selection, saved profile or scene")
    refused("lighting_snapshot","lighting changed",reviewFrame="after",ticket=staged["ticket"])
    refused(APPLY,"plan expired",ticket=staged["ticket"])
    refused(RESTORE,"lighting changed",ticket=staged["ticket"])
    profile_meta = digest(checked(root, PROFILE + ".meta"))
    original_saved = saved
    copy_hash = copy_meta = copy_path = None
    if repeat_profile:
        updated = dict(PLAN, reflection=dict(PLAN["reflection"],intensity=.7625),
                       volume=dict(PLAN["volume"],components=[
                           {"type":"ColorAdjustments","params":{"contrast":27.0}}]))
        previous = applied
        staged = send("lighting_snapshot",reviewPlan=updated)
        applied = send(APPLY, ticket=staged["ticket"])
        copy_path = verify_repeat(previous, staged, applied, epoch)
        proofs = volume_receipts(root, 2, proofs)
        time.sleep(.4)
        saved = digest(checked(root, NORTH))
        copy_hash = digest(checked(root, copy_path))
        copy_meta = digest(checked(root, copy_path+".meta"))
        repeated = state("snapshot")
        need(not repeated["dirty"] and sum(r["name"]==VOLUME for r in repeated["rows"]) == 1
             and saved != original_saved and copy_hash != profile and copy_meta != profile_meta
             and profile == digest(checked(root, PROFILE)) and profile_meta == digest(checked(root,PROFILE+".meta")),
             "Repeated Apply overwrote its source or did not save a new profile")
        refused(RESTORE, "lighting changed", ticket=previous["restoreTicket"])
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
         and profile_meta == digest(checked(root,PROFILE+".meta"))
         and (not repeat_profile or (copy_hash == digest(checked(root,copy_path)) and
                                    copy_meta == digest(checked(root,copy_path+".meta"))))
         and protected == {name:digest(checked(root,name)) for name in UNCHANGED},
         "Restore overwrote a file or an unrelated asset changed")
    volume_receipts(root, len(proofs), proofs)
    proof = dict(scene=NORTH, before=before, saved=saved, profile=profile, stagedClean=True, volumeReceipts=len(proofs),
                 matchedExposure=measurement, firstSaved=original_saved, comparisonCamera=first["camera"], beforeFrame=first["sha256"],
                 afterFrame=second["sha256"], repeatedProfile=copy_hash, originalProfileUnchanged=repeat_profile,
                 staleFrameRefused=True, duplicateFrameRefused=True,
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
    p.add_argument("--repeat-profile", action="store_true", help="Apply a second preset version, verify both profile assets and restore the earlier settings")
    p.add_argument("--matched-exposure", action="store_true",
                   help="Compare the selected URP camera at 0 EV with post effects off and as applied")
    args = p.parse_args()
    print(json.dumps(run(args.root.absolute(),args.pid,args.out,args.allow_disposable_save,args.repeat_profile,args.matched_exposure)))
