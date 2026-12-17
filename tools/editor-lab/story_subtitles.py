"""Exercise local subtitle switching with a verified, closed Timeline motion sample. No Unity launch."""
import argparse
import json
import mmap
import os
from pathlib import Path
import subprocess
import time

from review_inputs import need
from story_camera import near, revision
from story_scrub import prepare, snapshot
from storyboard.camera_fixture import check as motion, close

ASSETS = {
    motion.TIMELINE: "timelineHash", motion.TIMELINE+".meta": "timelineMeta",
    motion.ANIMATION: "animationHash", motion.ANIMATION+".meta": "animationMeta",
}
LINES = b'''dialogue = [
    { line = "lamp", at = 0.317, speaker = "Keeper", text = "Light the pier.", audio = "Assets/Cue.wav" },
    { line = "bell", at = 0.875, speaker = "Mara", text = "Listen." },
]
'''
FR = "Éclairez le quai,\npuis attendez la cloche."
SHEET = f'\ufeffKey,en,French(fr),ja\nlamp,Light the pier.,"{FR}",桟橋を照らす\nbell,Listen.,,聞いて。\n'.encode()
STEPS = ("voice", "captions", "english", "french", "preview", "second", "fallback", "reload",
         "previous", "first", "arm", "move", "draft-language", "undo", "redo", "discard",
         "return", "close", "finish")
LANGUAGES = (None, None, None, "en", "fr", "fr", "fr", "ja", "ja", "fr", "fr", "fr", "fr",
             "en", "en", "en", "en", None, None)


def artist_sample(root):
    # No live project, arbitrary file, Timeline interpretation or YAML rewriting.
    need(root.name == "Lab" and root.resolve(strict=True) == root
         and close.checked(root, ".mags-disposable").is_file() and not os.path.lexists(root/"Temp/UnityLockfile")
         and not os.path.lexists(root/".git"), "Use a closed marked motion fixture")
    work = close.checked(root, motion.RECORD)
    receipt, original, intent = (close.read(work, s+".json") for s in ("changed", "ready", "prepared"))
    status = close.reconcile(root, receipt["pid"])
    need(not status["recoveredDirtyScene"] and intent["motion"] is True
         and intent["cue"] is False and intent["curve"] is False
         and receipt["ticket"] == original["ticket"] == intent["ticket"]
         and receipt["pid"] == original["pid"] and receipt["clean"] is original["clean"] is True
         and receipt["artistTrack"] is original["artistTrack"] is True
         and receipt["startMillis"] == original["startMillis"] == 400
         and original["motionMillis"] == 825 and receipt["motionMillis"] == 750
         and receipt["timelineHash"] != original["timelineHash"]
         and receipt["timelineMeta"] == original["timelineMeta"]
         and receipt["sceneHash"] == original["sceneHash"] == close.digest(close.checked(root, motion.SCENE)),
         "Unverified artist-track fixture")
    sample = {}
    for rel, key in ASSETS.items():
        src = close.checked(root, rel)
        need(src.is_file() and 0 < src.stat().st_size < 512*1024 and close.digest(src) == receipt[key],
             "Artist sample or metadata changed")
        sample[rel] = revision(src)
    document = close.checked(root, motion.DOCUMENT)
    need(document.is_file() and document.stat().st_size < 16384, "Expected the small saved motion script")
    sample[motion.DOCUMENT] = revision(document)
    need(sample[motion.DOCUMENT][-1] == motion.MOTION_SOURCE.replace(b"0.60", b"0.75"),
         "Use the verified motion script after its one reviewed save")
    return sample


def install(args, original):
    binary, out, root, script, env = prepare(args)
    for rel in ASSETS:
        dst = root/rel
        dst.parent.mkdir(parents=True, exist_ok=True)
        # Opaque copies only. Verify the original fixture and every copy.
        body = original[rel][-1]
        with dst.open("xb") as target:
            target.write(body)
        need(revision(dst)[-1] == original[rel][-1], "Fixture asset copy mismatch")
    script.rename(root/motion.DOCUMENT)
    script = root/motion.DOCUMENT
    script.write_bytes(original[motion.DOCUMENT][-1]+LINES)
    boards = script.with_suffix("")/"storyboard"
    boards.mkdir(parents=True)
    (script.parent/"pier-lights/storyboard/approach.png").rename(boards/"pier.png")
    table = root/"Docs/Localization/Dialog.csv"
    table.parent.mkdir(parents=True)
    with table.open("xb") as output:
        output.write(SHEET)
    for name in (".mags-trim-test", ".mags-subtitle-test"):
        (root/name).touch(exist_ok=False)
    env.update(MAGS_STORY_TRIM="1", MAGS_STORY_SUBTITLES="1", MAGS_CHECK_DRAW="1",
               MAGS_SUBTITLE_HOLD=str(args.hold_seconds))
    need(artist_sample(args.motion) == original, "Source changed while copying")
    return binary, out, root, env


def verify(rows):
    need(len(rows) == len(STEPS), "Wrong Subtitle observation count")
    for i, (step, language, row) in enumerate(zip(STEPS, LANGUAGES, rows)):
        need(row["before"] == step and row["scene"] is True, f"Missing Scene at {step}")
        second = 6 <= i <= 9
        voice = .350 if i in (12, 13, 15) else .317
        t = .875 if second else voice if i else 0
        lane = "Dialogue" if second else "Voice" if i else None
        need(row["lane"] == lane and type(row["frame"]) is int and row["frame"] == int(t*30)
             and near(row["time"], t) and row["draft"] is (11 <= i <= 15), f"Selection or clock at {step}")
        need(near(row["voice"], voice) and near(row["line"], voice) and near(row["other"], .875)
             and near(row["motion"], .400) and near(row["duration"], .75),
             f"Unexpected track edits at {step}")
        need(row["locale"] == language, f"Wrong locale at {step}")
        if 2 <= i <= 17:
            fallback = second and language == "fr"
            source = "Missing translation · Using script" if fallback else (
                "CSV snapshot · Dialog.csv" if language else "Saved script")
            value = ("聞いて。" if language == "ja" else "Listen.") if second else (
                FR if language == "fr" else "Light the pier.")
            who = "Mara · bell" if second else "Keeper · lamp"
            need(row["caption"] == dict(heading=f"{who} · {t:.3f} s", text=value,
                                        source=source, warning=fallback), f"Wrong subtitle paint at {step}")
        else:
            need(row["caption"] is None, f"Unexpected subtitle at {step}")
        w, h = row["viewport"]
        need(720 <= w <= 8192 and 500 <= h <= 8192, f"Invalid window at {step}")
        if step in ("preview", "move", "undo", "redo", "discard", "finish"):
            need(row["position"] is None, f"Extra pointer input at {step}")
        else:
            x, y = row["position"]
            need(8 <= x <= w-8 and 12 <= y <= h-40, f"Off-screen input at {step}")


def run(args):
    need(not os.path.lexists(args.output) and 1 <= args.hold_seconds <= 12, "Choose a fresh destination and 1–12 s hold")
    need(not args.output.resolve().is_relative_to(args.motion.resolve()), "Use an independent output")
    original = artist_sample(args.motion)
    with args.binary.open("rb") as f, mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ) as binary:
        need(all(binary.find(m) >= 0 for m in (b"MAGS_STORY_CC_DONE", b".mags-subtitle-test", b"MAGS_STORY_CC_ABORT")),
             "Use a development build with the dedicated subtitle lab")
    binary, out, root, env = install(args, original)
    files = [root/key for key in (*original, "Docs/Localization/Dialog.csv", "Assets/Cue.wav")]
    before = snapshot(root)
    sources = [revision(p) for p in files]
    log = out/"input.log"
    with log.open("x") as stream:
        app = subprocess.Popen([binary], env=env, cwd=out, stdout=stream, stderr=subprocess.STDOUT)
        try:
            (out/"app.pid").write_text(f"{app.pid}\n")
            deadline = time.monotonic()+50
            while app.poll() is None:
                need(time.monotonic() < deadline and sources == [revision(p) for p in files],
                     "Timeout or unexpected subtitle/track write")
                time.sleep(.1)
            need(app.returncode == 0, "Subtitle lab exited abnormally")
        finally:
            if app.poll() is None:
                app.terminate()
                try:
                    app.wait(timeout=4)
                except subprocess.TimeoutExpired:
                    app.kill()
                    app.wait(timeout=4)
    lines = [s for s in log.read_text(errors="replace").splitlines() if s.startswith("MAGS_STORY_CC")]
    need(lines and lines[-1] == "MAGS_STORY_CC_DONE" and all(
        r.startswith("MAGS_STORY_CC ") for r in lines[:-1]), "Aborted or incomplete subtitle run")
    verify([json.loads(s.removeprefix("MAGS_STORY_CC ")) for s in lines[:-1]])
    need(not any(p.is_symlink() for p in root.rglob("*")) and before == snapshot(root)
         and original == artist_sample(args.motion) and sources == [revision(p) for p in files],
         "Subtitle review changed a fixture")
    report = dict(scope="disconnected GPUI with historical Unity asset copies", observations=len(STEPS),
                  captureStep="preview", languages=["script","en","fr","ja"], switchedAtMs=[317,875,350],
                  artistPlayable=close.digest(root/motion.TIMELINE), unchanged=True, unityLaunched=False)
    with (out/"result.json").open("x") as output:
        print(json.dumps(report, indent=2), file=output)
    print(f"Passed {len(STEPS)} native subtitles checks and verified artist asset bytes")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    for name in ("approach", "beacon", "output"):
        cli.add_argument(name, type=Path)
    cli.add_argument("--motion", required=True, type=Path)
    cli.add_argument("--binary", type=Path, required=True)
    cli.add_argument("--hold-seconds", type=int, default=4)
    run(cli.parse_args())
