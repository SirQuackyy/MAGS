"""Exercise identity recovery and legacy project pins in a new, offline GPUI lab."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import time

from review_inputs import need


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def run(args):
    sample = args.sample.resolve(strict=True)
    binary = args.binary.resolve(strict=True)
    need((sample / ".mags-disposable").is_file(), "Use only an imported disposable Unity lab")
    # Copy two local fixture pairs as opaque files. Unity wrote both sidecars.
    sources = []
    for file in sorted((sample / "Assets").glob("*.glb")):
        sidecar = file.with_suffix(".glb.meta")
        if file.is_symlink() or sidecar.is_symlink() or not sidecar.is_file():
            continue
        if not 0 < file.stat().st_size < 1_000_000 or sidecar.stat().st_size > 250_000:
            continue
        match = re.search(rb"^guid: ([0-9a-f]{32})\s*$", sidecar.read_bytes()[:1024], re.M)
        if match:
            sources.append((file, sidecar, match[1].decode()))
        if len(sources) == 2:
            break
    need(len(sources) == 2 and sources[0][2] != sources[1][2], "Use two different imported lab models")
    out = args.out.resolve()
    out.mkdir()
    lab = out / "Project"
    assets = lab / "Assets"
    prefs = out / "prefs"
    config = prefs / "gamedev-studio"
    config.mkdir(parents=True)
    assets.mkdir(parents=True)
    (lab / ".mags-disposable").touch()
    key = hashlib.sha256(os.fsencode(lab)).hexdigest()
    settings = config / f"assets-{key}.json"
    original, moved, other = "Assets/Lantern.glb", "Assets/Dock/Light.glb", "Assets/Copy.glb"
    guid = sources[0][2]
    env = dict(PATH="/usr/bin:/bin", HOME=str(out), XDG_CONFIG_HOME=str(prefs),
               APPDATA=str(prefs), LANG="en_US.UTF-8", MAGS_EDITOR="1", MAGS_EDITOR_LAB=str(lab),
               MAGS_DISABLE_STREAM="1", MAGS_CHECK_INPUT="asset-dock",
               GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull)
    if os.environ.get("MAGS_CHECK_DRAW") == "1":
        env["MAGS_CHECK_DRAW"] = "1"

    expected = {}

    def place(source, name):
        for path, suffix in zip(sources[source][:2], ("", ".meta")):
            dest = lab / (name + suffix)
            dest.parent.mkdir(exist_ok=True)
            shutil.copyfile(path, dest)
            expected[dest] = sha(path)

    def remove(name):
        for suffix in ("", ".meta"):
            path = lab / (name + suffix)
            need(sha(path) == expected.pop(path), "Unexpected source edit")
            path.unlink()

    def launch(name, mode, shown, count, restore=False):
        log = out / (name + ".log")
        with log.open("x") as stream:
            process = subprocess.Popen([binary], cwd=out, env=dict(env, MAGS_CHECK_BOOKMARKS=mode),
                                       stdout=stream, stderr=subprocess.STDOUT)
            try:
                start = time.monotonic()
                while process.poll() is None:
                    need(time.monotonic() - start < 32, "GPUI timed out")
                    if restore and "MAGS_GRID before=restore " in log.read_text():
                        place(0, moved)
                        restore = False
                    time.sleep(.05)
                need(process.returncode == 0, "Desktop stopped unexpectedly")
            finally:
                if process.poll() is None:
                    process.terminate()
                    process.wait(timeout=10)
        rows = [json.loads(line[len("MAGS_BOOKMARK "):]) for line in log.read_text().splitlines()
                if line.startswith("MAGS_BOOKMARK ")]
        need(len(rows) == (5 if mode == "retry" else 3) and rows[-1]["step"] == "finish", "Missing inputs")
        need(all(r["offline"] and not r["scanning"] for r in rows), "Unexpected connection or scan")
        last = rows[-1]
        need(last["only"] and last["shown"] == shown and last["count"] == count, f"{name} displayed {last}")
        if mode == "retry":
            need(not restore and not rows[2]["shown"] and rows[3]["shown"] == shown, "Recheck missed recovery")
        if shown:
            need(last["selected"] == shown[0] and last["preview"] == "mesh", "Incorrect model selected")
        else:
            need(not last["selected"] and not last["verified"], "Wrong asset inherited pin")
        need({p: sha(p) for p in assets.rglob("*") if p.is_file()} == expected, "Unexpected project write")
        print(name, len(rows), "observations", shown, count, flush=True)
        return json.loads(settings.read_text())

    pin = dict(favorites=[], unity={guid: original}, scale="Medium")
    settings.write_text(json.dumps(pin))
    place(1, original)
    place(0, moved)
    place(0, other)
    need(launch("ambiguous", "open", [], 1) == pin, "Duplicate was persisted")
    remove(other)
    pin["unity"][guid] = moved
    need(launch("moved", "open", [moved], 1) == pin, "Move lost on disk")
    remove(moved)
    need(launch("missing", "retry", [moved], 1, restore=True) == pin, "Recheck changed identity")
    remove(moved)
    need(not launch("forget", "forget", [], 0)["unity"], "Unpin did not persist")
    legacy = dict(favorites=[original], scale="Medium")
    settings.write_text(json.dumps(legacy))
    need(launch("legacy", "open", [original], 1) == legacy, "Legacy path was silently converted")
    remove(original)
    need(not launch("gone", "forget", [], 0)["favorites"], "Legacy unpin failed")
    print("PASS duplicate, moved, path reuse, restore, missing, unpin and legacy with byte checks")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("sample", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, default=Path("target/release/gamedev-studio"))
    run(parser.parse_args())
