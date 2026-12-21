"""Drive one GPUI comparison against the opt-in MagsCameraFixture Editor."""
import argparse
import hashlib
import json
import math
import mmap
import os
from pathlib import Path
import re
import subprocess
import sys
import threading

from animator_attached import Refusal, need, unique_object
from storyboard.camera_fixture import check as fixture

STEPS = (("open", 8), ("compare", 3), ("blocked-save", "ctrl-s"), ("reject", 4), ("back", 2),
         ("refresh", 3), ("next", 3), ("accept", 4), ("undo", "ctrl-z"), ("redo", "ctrl-shift-z"),
         ("save", 19), ("reopen", 8), ("close", "escape"))
SAVED = fixture.SOURCE.replace(b'id = "pier"',
    b'camera_keys = [{ t = 0.0, offset = [3.0, 3.0, 10.0] }, { t = 2.0, offset = [2.0, 4.0, 11.0] }]\nid = "pier"')


CUE_STEPS = (("voice", 30), ("open", 0), ("compare", 26), ("blocked-save", "ctrl-s"),
             ("reject", 27), ("back", 6), ("refresh", 26), ("accept", 27), ("undo", "ctrl-z"),
             ("redo", "ctrl-shift-z"), ("save", 7), ("reselect", 30), ("reopen", 0), ("close", "escape"))
PAIR_STEPS = (("voice", 30), ("open", 0), ("compare", 26), ("unresolved", 27),
              ("line-before", 1), ("blocked-save", "ctrl-s"), ("reject", 27), ("back", 6),
              ("refresh", 26), ("voice-after", 2), ("line-after", 1), ("choose-voice", 2),
              ("accept", 27), ("undo", "ctrl-z"), ("redo", "ctrl-shift-z"),
              ("save", 7), ("reselect", 30), ("reopen", 0), ("close", "escape"))
CUE_SAVED = fixture.CUE_SOURCE.replace(b"at = 0.3,", b"at = 0.875,")


def expected_cue(step, before, after):
    reviewing = step in ("compare", "blocked-save", "reject", "refresh")
    applied = step in ("accept", "redo")
    saved = step in ("save", "reselect", "reopen", "close")
    closed = step in ("voice", "save", "reselect", "close")
    changed = step == "refresh"
    proposed = 0.875 if changed else 0.625
    start = 0.875 if applied or saved else 0.3
    review = dict(marker=0.3, clip=proposed, start=proposed, offset=proposed)
    return dict(step=step, selected="reply", voice=start, line=start, review=review if reviewing else None,
                source=after if applied or changed else before if reviewing else None,
                undo=None if closed else int(applied), redo=None if closed else int(step == "undo"),
                stale=step == "reject", disk="saved" if saved else "original")


def expected_pair(step, before, after):
    # The first monitored choice is Line. Only Voice changes in the Editor,
    # which must still invalidate the entire proposed edit.
    alias = {"unresolved": "compare", "line-before": "compare",
             "voice-after": "refresh", "line-after": "refresh", "choose-voice": "refresh"}.get(step, step)
    row = expected_cue(alias, before, after)
    clip = .875 if alias in ("refresh", "accept", "redo") else .625
    row.update(step=step, preview=None, witness=[.475, clip] if row["source"] else None)
    if row["review"]:
        chosen = None if step in ("compare", "unresolved", "refresh") else (
            .875 if step in ("voice-after", "choose-voice") else .475)
        row["review"] = dict(marker=.475, clip=clip, start=chosen, offset=chosen)
        row["preview"] = .3 if chosen is None else chosen
    return row


def keys(first):
    a, b = ([0., 2.5, 10.], [0., 2.5, 10.]) if first == 0 else ([float(first), 3., 10.], [2., 4., 11.])
    return [dict(t=0., offset=a), dict(t=2., offset=b)]


def expected(step, before, after):
    old = step in ("compare", "blocked-save", "reject")
    new = step in ("refresh", "next")
    applied = step in ("accept", "redo")
    saved = step in ("save", "reopen", "close")
    closed = step in ("save", "close")
    return dict(step=step, keys=None if closed else keys(3 if applied or saved else 0),
                review=keys(1) if old else keys(3) if new else None,
                selected=0 if old or step == "refresh" else 1 if step == "next" else None,
                source=before if old else after if new or applied else None,
                undo=None if closed else int(applied), redo=None if closed else int(step == "undo"),
                stale=step == "reject", disk="saved" if saved else "original", plan=keys(3 if applied or saved else 0))


CURVE_STEPS = tuple(pair for pair in STEPS if pair[0] != "next")
CURVE_SAVED = fixture.CURVE_SOURCE.replace(b'id = "pier"', b'camera_interpolation = "hold"\nid = "pier"')


def expected_curve(step, before, after):
    row = expected(step, before, after)
    reviewing = row["review"] is not None
    proposed = ("hold" if step == "refresh" else "linear") if reviewing else None
    active = step in ("accept", "redo", "save", "reopen", "close")
    opened = row["keys"] is not None
    mode = "hold" if active else "auto"
    midpoint = [3., 3., 10.] if (proposed or mode) == "hold" else [2.5, 3.5, 10.5]
    return dict(row, keys=keys(3) if opened else None, plan=keys(3), planMode=mode,
                draftMode=mode if opened else None, reviewMode=proposed, review=keys(3) if reviewing else None,
                keyChanges=0 if reviewing else None, midpoint=midpoint if opened else None,
                proofMode=proposed or ("hold" if step in ("accept", "redo") else None))


MOTION_STEPS = (("motion", 31), ("open", 0), ("length", 1), ("compare", 26), ("blocked-save", "ctrl-s"),
                ("reject", 27), ("back", 6), ("refresh", 26), ("accept", 27), ("undo", "ctrl-z"),
                ("redo", "ctrl-shift-z"), ("save", 7), ("reselect", 31), ("reopen", 0),
                ("reopen-length", 1), ("close", "escape"))
MOTION_PART_STEPS = (MOTION_STEPS[:4] + (("start-before", 2),) + MOTION_STEPS[4:8] +
                    (("start-after", 2), ("both", 1), ("length-only", 3)) + MOTION_STEPS[8:])
MOTION_SAVED = fixture.MOTION_SOURCE.replace(b"duration = 0.60", b"duration = 0.75")


def expected_motion(step, before, after):
    old = step in ("compare", "blocked-save", "reject")
    applied = step in ("accept", "redo")
    saved = step in ("save", "reselect", "reopen", "reopen-length", "close")
    closed = step in ("motion", "save", "reselect", "close")
    active = .75 if applied or saved else .6
    proposed = .825 if old else .75 if step == "refresh" else None
    motion = dict(time=.4, duration=active, target="Lantern", clip=fixture.ANIMATION, shot="pier")
    return dict(step=step, selected="Lantern", motion=motion, draft=None if closed else [.40000001, active],
                lengthMode=None if closed else step not in ("open", "reopen"),
                review=dict(start=.4, offset=.40000001, duration=proposed) if proposed else None,
                source=before if old else after if applied or step == "refresh" else None,
                verifiedLength=.75 if applied else proposed,
                undo=None if closed else int(applied), redo=None if closed else int(step == "undo"),
                stale=step == "reject", disk="saved" if saved else "original")


def expected_motion_parts(step, before, after):
    # The second save in the lab changes only the omitted right edge.
    alias = {"start-before": "compare", "start-after": "refresh",
             "both": "refresh", "length-only": "refresh"}.get(step, step)
    row = expected_motion(alias, before, after)
    row.update(step=step, verifiedStart=.625 if row["source"] else None, preview=None)
    if row["review"]:
        row["review"].update(start=.625, offset=.625)
        if step in ("start-before", "blocked-save", "reject", "start-after"):
            row["preview"] = [.625, .6]
        elif step == "length-only":
            row["preview"] = [.40000001, .75]
        else:
            row["preview"] = [.625, row["verifiedLength"]]
    return row


def documents(cue, curve, motion=False):
    need(sum((cue, curve, motion)) <= 1, "Conflicting check modes")
    return fixture.document(cue, curve, motion), CUE_SAVED if cue else CURVE_SAVED if curve else MOTION_SAVED if motion else SAVED


def verify(output, log, advance, disk, cue=False, curve=False, motion=False, motion_parts=False, cue_pair=False):
    need(not cue_pair or cue, "Expected a voice and line pair")
    need(not motion_parts or motion, "Expected both animation edges")
    steps = PAIR_STEPS if cue_pair else MOTION_PART_STEPS if motion_parts else CUE_STEPS if cue else CURVE_STEPS if curve else MOTION_STEPS if motion else STEPS
    source, saved = documents(cue, curve, motion)
    events = (s.rstrip("\r\n") for s in output if s.startswith("MAGS_"))
    def event(tag, step):
        header, _, body = next(events, "").partition(" ")
        need(header == "MAGS_CAMERA_READ_" + tag, f"Expected {tag} at {step}")
        try:
            row = json.loads(body, object_pairs_hook=unique_object)
        except (ValueError, TypeError):
            raise Refusal(f"Invalid receipt at {step}") from None
        need(type(row) is dict and row.get("step") == step, f"Out-of-order receipt at {step}")
        return row
    before = after = None
    for step, action in steps:
        click = event("INPUT", step)
        if isinstance(action, str):
            need(click == dict(step=step, key=action), f"Wrong keyboard input at {step}")
        else:
            need(set(click) == {"step", "slot", "x", "y", "viewport"} and type(click["slot"]) is int
                 and click["slot"] == action and type(click["viewport"]) is list and len(click["viewport"]) == 4,
                 f"Wrong camera control at {step}")
            left, top, right, bottom = click["viewport"]
            x, y = click["x"], click["y"]
            need(all(type(v) in (int, float) and math.isfinite(v) for v in (x,y,left,top,right,bottom))
                 and x > 0 and y > 0 and left+4 < x < right-4 and top+4 < y < bottom-4, f"Missed target at {step}")
        print("MAGS_CAMERA_READ_INPUT", json.dumps(click), file=log, flush=True)
        row = event("STATE", step)
        if step in ("compare", "refresh"):
            revision = row.get("source")
            need(type(revision) is str and re.fullmatch("[0-9a-f]{64}", revision), f"No Unity revision at {step}")
            if step == "compare":
                before = revision
            else:
                after = revision
                need(before != after, "A changed playable reused the first receipt")
        expectation = (expected_pair if cue_pair else expected_motion_parts if motion_parts else expected_cue if cue else
                       expected_curve if curve else expected_motion if motion else expected)
        wanted = expectation(step, before, after)
        need(json.dumps(row, sort_keys=True) == json.dumps(wanted, sort_keys=True),
             f"Wrong track, draft, history or receipt at {step}")
        need(disk() == (saved if wanted["disk"] == "saved" else source),
             f"Wrong script contents at {step}")
        print("MAGS_CAMERA_READ_STATE", json.dumps(row), file=log, flush=True)
        if step == "blocked-save":
            advance()
    need(next(events, "") == "MAGS_CAMERA_READ_DONE" and next(events, None) is None,
         "Unexpected activity or missing completion")
    print("MAGS_CAMERA_READ_DONE", file=log)
    return dict(observations=len(steps), clicks=sum(type(a) is int for _,a in steps),
                firstRevision=before, acceptedRevision=after, staleRefused=True, observedSaves=1)


def fingerprint(root):
    result = {}
    for folder in ("Assets", "Design"):
        base = fixture.checked(root, folder)
        for file in base.rglob("*"):
            need(not file.is_symlink(), "Linked source entry")
            rel = file.relative_to(root).as_posix()
            if rel in (fixture.TIMELINE, fixture.TIMELINE + ".meta", fixture.DOCUMENT):
                continue
            if file.is_dir():
                result[rel] = None
            else:
                st = file.stat()
                result[rel] = (st.st_dev, st.st_ino, st.st_mtime_ns, st.st_ctime_ns, fixture.digest(file))
    return result


def run(lab, pid, binary, out, preview_seconds, cue=False, curve=False, motion=False, motion_parts=False, cue_pair=False):
    cue = cue or cue_pair
    extra = {"cue_pair": True} if cue_pair else {}
    motion = motion or motion_parts
    source, saved = documents(cue, curve, motion)
    need(sys.platform == "darwin" and not lab.is_symlink() and not os.path.lexists(out), "Expected a new Mac lab run")
    lab, binary = lab.resolve(strict=True), binary.resolve(strict=True)
    out = out.parent.resolve(strict=True) / out.name
    need(not out.is_relative_to(lab) and not binary.is_relative_to(lab) and binary.is_file()
         and os.access(binary, os.X_OK), "Keep the development app and results outside the project")
    with binary.open("rb") as f:
        need(f.read(4) in (b"\xcf\xfa\xed\xfe", b"\xca\xfe\xba\xbe", b"\xca\xfe\xba\xbf"), "Expected a Mac binary")
        with mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ) as data:
            for marker in (b"MAGS_CAMERA_READ_DONE", b"MAGS_CAMERA_READ_BLOCKED", b"MAGS_CAMERA_READ_PID",
                           b"MAGS_CAMERA_READ_STATE", b"story-camera-read"):
                need(data.find(marker) >= 0, "Missing guarded readback replay")
            if cue:
                need(data.find(b"MAGS_CAMERA_READ_CUE") >= 0 and data.find(b"cutscene_cue_read") >= 0,
                     "Missing attached cue controls")
            if cue_pair:
                need(data.find(b"MAGS_CAMERA_READ_CUE_PAIR") >= 0 and data.find(b"choose-voice") >= 0,
                     "Missing the split voice review controls")
            if curve:
                need(data.find(b"MAGS_CAMERA_READ_CURVE") >= 0 and data.find(b"readInterpolation") >= 0,
                     "Missing attached position curve controls")
            if motion:
                need(data.find(b"MAGS_CAMERA_READ_MOTION") >= 0 and data.find(b"readDuration") >= 0,
                     "Missing attached animation trim controls")
            if motion_parts:
                need(data.find(b"MAGS_CAMERA_READ_MOTION_PARTS") >= 0 and data.find(b"start-before") >= 0,
                     "Missing partial animation review controls")
            binary_sha = hashlib.sha256(data).hexdigest()
    first = fixture.verify(lab,pid,cue=cue,curve=curve,motion=motion,motion_parts=motion_parts, **extra)
    need(not os.path.lexists(lab / ".mags-workspace.json"), "Unexpected workspace")
    folder = fixture.checked(lab, ".gamedev-studio")
    if folder.exists():
        need(folder.is_dir(), "Unexpected Studio storage")
        for p in folder.rglob("*"):
            need(not p.is_symlink() and (p.is_dir() or (p.is_file() and p.stat().st_nlink == 1)), "Linked Studio state")
    originals = fingerprint(lab)
    work = fixture.checked(lab,fixture.RECORD)
    out.mkdir(mode=0o700)
    env = dict(PATH="/usr/bin:/bin:/usr/sbin:/sbin", LANG="en_US.UTF-8", HOME=str(out),
               XDG_CONFIG_HOME=str(out/"prefs"), XDG_DATA_HOME=str(out/"data"),
               GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull, GIT_ALLOW_PROTOCOL="",
               GIT_CEILING_DIRECTORIES=str(out), GIT_TERMINAL_PROMPT="0",
               MAGS_EDITOR="1", MAGS_EDITOR_LAB=str(lab), MAGS_EDITOR_START="storyboard",
               MAGS_CHECK_INPUT="story-camera-read", MAGS_CHECK_DRAW="1", MAGS_DISABLE_STREAM="1",
               MAGS_CAMERA_READ_PID=str(pid), MAGS_CAMERA_PREVIEW_SECONDS=str(preview_seconds))
    if cue:
        env["MAGS_CAMERA_READ_CUE"] = "1"
    if cue_pair:
        env["MAGS_CAMERA_READ_CUE_PAIR"] = "1"
    if curve:
        env["MAGS_CAMERA_READ_CURVE"] = "1"
    if motion:
        env["MAGS_CAMERA_READ_MOTION"] = "1"
    if motion_parts:
        env["MAGS_CAMERA_READ_MOTION_PARTS"] = "1"
    def disk():
        p = fixture.checked(lab, fixture.DOCUMENT)
        need(p.is_file() and p.stat().st_nlink == 1 and p.stat().st_size <= 4096, "Wrong source file")
        return p.read_bytes()
    def advance():
        need(fixture.digest(fixture.checked(lab, fixture.TIMELINE)) == first["timelineHash"]
             and disk() == source, "Fixture drift before injection")
        pending = fixture.fresh(work, "advance.tmp")
        with pending.open("x") as f:
            f.write(first["ticket"])
        os.link(pending, fixture.fresh(work,"advance"))
        pending.unlink()
    with fixture.fresh(work,"replay").open("x") as intent:
        intent.write(first["ticket"])
    log_path = out / "input.log"
    with log_path.open("x") as log, subprocess.Popen([binary], cwd=out, env=env, stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT, encoding="utf-8", errors="replace") as child:
        timer = threading.Timer(100, child.kill)
        timer.start()
        try:
            result = verify(child.stdout, log, advance, disk, cue=cue, curve=curve,
                            motion=motion, motion_parts=motion_parts, **extra)
            need(child.wait() == 0, "Desktop did not exit successfully")
        finally:
            timer.cancel()
            if child.poll() is None:
                child.kill()
    final = fixture.verify(lab,pid,changed=True,cue=cue,curve=curve,motion=motion,motion_parts=motion_parts, **extra)
    need(fingerprint(lab) == originals and disk() == saved and
         (lab/".gamedev-studio/studio.db").is_file(), "Unrelated asset, script or Studio state changed")
    scope = "Attached Unity voice start into a linked line and voice GPUI draft" if cue else (
        "Attached Unity camera XYZ into a reviewed Mac GPUI draft")
    if cue:
        result.update(markerMillis=final["markerMillis"], originalVoiceMillis=first["voiceMillis"],
                      verifiedVoiceMillis=final["voiceMillis"], savedScriptMillis=875)
    if cue_pair:
        scope = "Split Unity line and voice reviewed together. Only the linked script timing was saved."
        result.update(unresolvedRefused=True, unselectedVoiceChangeRefused=True, selectedVoiceMillis=875)
    if curve:
        scope = "Attached Unity position curve only into a reviewed GPUI draft"
        result.update(firstCurve=first["curveMode"], savedCurve=final["curveMode"],
                      unchangedPositionAxes=final["checkedAxes"])
    if motion:
        scope = "Attached Unity right-edge animation trim into a reviewed GPUI timing draft"
        result.update(firstTrimMillis=first["motionMillis"], savedTrimMillis=final["motionMillis"],
                      startMillis=final["startMillis"], animation=final["animationHash"],
                      animationMeta=final["animationMeta"])
    if motion_parts:
        scope = "Attached Unity start and length reviewed separately, only length saved to script"
        result.update(savedScriptOffset=.40000001, omittedStartMillis=625, rejectedHiddenLengthChange=True)
    result.update(scope=scope, pid=pid,
                  initialPlayable=first["timelineHash"], editedPlayable=final["timelineHash"],
                  scene=final["sceneHash"], script=fixture.digest(lab/fixture.DOCUMENT), binary=binary_sha,
                  inputLog=fixture.digest(log_path), otherSourcesUnchanged=True, artistTrackPreserved=True)
    with (out/"verified.json").open("x") as stream:
        json.dump(result, stream, indent=2)
    return result


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    for key in ("lab", "binary", "out"):
        p.add_argument("--"+key, type=Path, required=True)
    p.add_argument("--pid", type=int, required=True)
    mode = p.add_mutually_exclusive_group()
    mode.add_argument("--cue", action="store_true")
    mode.add_argument("--cue-pair", action="store_true")
    mode.add_argument("--curve", action="store_true")
    mode.add_argument("--motion", action="store_true")
    mode.add_argument("--motion-parts", action="store_true")
    p.add_argument("--preview-seconds", type=int, choices=range(7), default=0)
    try:
        print(json.dumps(run(**vars(p.parse_args()))))
    except Refusal as error:
        sys.exit(str(error))
    except (RuntimeError, ValueError, TypeError, OSError, KeyError, OverflowError):
        sys.exit("Could not verify the disposable camera readback fixture.")
