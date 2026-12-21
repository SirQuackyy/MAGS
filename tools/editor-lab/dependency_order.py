"""Trace staged file ordering in a disposable, disconnected GPUI window."""
import argparse
import hashlib
import io
import json
import math
import os
from pathlib import Path
import struct
import subprocess
import wave

from clip_grid import lift
from pinned_rgba import png
from review_inputs import need

PARENT = "_Staging/pier/models/Lantern.glb"
TEXTURE = "_Staging/pier/models/Lantern_reference.png"
SOUND = "_Staging/pier/models/Lantern_sound.wav"
CURRENT = "Assets/_Project/Art/Models/pier/Lantern_reference.png"


def inputs():
    buffer = io.BytesIO()
    with wave.open(buffer, "wb") as sound:
        sound.setnchannels(1)
        sound.setsampwidth(2)
        sound.setframerate(44100)
        sound.writeframes(b"".join(struct.pack("<h", round(4000 * math.sin(i / 14))) for i in range(22050)))
    return {PARENT: lift(), TEXTURE: png(1), SOUND: buffer.getvalue(), CURRENT: png(0)}


def sha(data):
    return hashlib.sha256(data).hexdigest()


def verify(trace, files):
    need("MAGS_ORDER_ABORT" not in trace and "panicked" not in trace, "Aborted review")
    events = [line for line in trace.splitlines() if line.startswith("MAGS_ORDER")]
    need(len(events) == 9 and events[1] == "MAGS_ORDER_CAPTURE sorted" and events[-1] == "MAGS_ORDER_DONE",
         "Expected one completed click sequence")
    rows = [json.loads(line.split(" ", 1)[1]) for line in events if line.startswith("MAGS_ORDER ")]
    need([row["step"] for row in rows] == ["initial", "sorted", "restored", "open", "sound", "back", "finish"],
         "Wrong selection or missed step")
    before = len(files[CURRENT])
    after = sum(len(files[path]) for path in [PARENT, TEXTURE, SOUND])
    sizes = f"{before} B → {after/1024:.1f} KiB (+{(after-before)/1024:.1f} KiB)"
    for i, row in enumerate(rows[:4] + rows[5:]):
        impact = i in (1, 3, 4)
        need(row["sha"] == sha(files[PARENT]) and type(row["button"]) is int and row["button"] == (1, 0, 1, 3, 0, 4)[i]
             and row["actions"] == ["Replace", "Add"] and row["impact"] is impact
             and row["order"] == ([1, 0] if impact else [0, 1]), "Unexpected sort or parent identity")
        image, sound = row["imageY"], row["soundY"]
        need(all(type(n) in (float, int) and 0 <= n < 5000 for n in (image, sound))
             and abs(image - sound) >= 25 and (sound < image) == impact, "Displayed order mismatch")
        need(row["summary"] == ["2 new · 1 replaced · 0 unchanged", sizes], "Wrong file size totals")
    attachment = dict(step="sound", sha=sha(files[SOUND]), file="Lantern_sound.wav", decision=False,
                      impact=True, order=[1, 0])
    need(json.dumps(rows[4], sort_keys=True) == json.dumps(attachment, sort_keys=True),
         "Wrong attachment or decision leak")
    return dict(observations=len(rows), actions=6, changedFiles=0, sizeSummary=sizes, sha=sha(files[PARENT]),
                scope="In-memory review and local test assets. No approval, Unity or cloud connection.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    exe = args.binary.resolve(strict=True)
    need(exe.is_file() and os.access(exe, os.X_OK), "Expected an executable desktop")
    out = args.out.absolute()
    out.mkdir(mode=0o700)
    root, home = out / "Project", out / "home"
    home.mkdir()
    files = inputs()
    for name, data in files.items():
        path = root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        with path.open("xb") as stream:
            stream.write(data)
    for name in (".mags-order", ".mags-disposable"):
        (root/name).touch(exist_ok=False)
    env = dict(HOME=str(home), XDG_CONFIG_HOME=str(home/"preferences"), LANG="en_US.UTF-8",
               PATH="/usr/bin:/bin:/usr/sbin:/sbin", GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1",
               MAGS_EDITOR="1", MAGS_EDITOR_LAB=str(root), MAGS_DISABLE_STREAM="1", MAGS_CHECK_DRAW="1",
               MAGS_CHECK_INPUT="outputs", MAGS_REVIEW_FIXTURE="1", MAGS_CHECK_DEPENDENCY_ORDER="1")
    log = out / "input.log"
    with log.open("x") as stream:
        subprocess.run([exe], cwd=root, env=env, check=True, stdout=stream, stderr=subprocess.STDOUT, timeout=95)
    observed = {}
    for folder in ("Assets", "_Staging"):
        for p in (root/folder).rglob("*"):
            need(not p.is_symlink(), "Unexpected link")
            if p.is_file():
                observed[str(p.relative_to(root))] = sha(p.read_bytes())
    need(observed == {k: sha(v) for k,v in files.items()}, "Review changed the project")
    report = verify(log.read_text(), files)
    (out/"result.json").write_text(json.dumps(report, indent=2, ensure_ascii=False)+"\n")
    print("PASS 7 GPUI observations, both sort directions, exact sound, retained order on return and 4 unchanged sources")


if __name__ == "__main__":
    main()
