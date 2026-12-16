"""Exercise Project Shift, Ctrl and Cmd selection in an offline native GPUI lab."""
import argparse
import json
import os
from pathlib import Path
import subprocess

from review_inputs import need


def run(args):
    binary = args.binary.resolve(strict=True)
    out = args.out.resolve()
    out.mkdir()
    root = out / "Lab"
    prefs = root / "Library/Preferences"
    prefs.mkdir(parents=True)
    assets = root / "Assets"
    assets.mkdir()
    (root / ".mags-disposable").touch()
    for i in range(6):
        name = f"{i:02d}-{'other' if i % 2 else 'match'}.txt"
        (assets / name).write_text(f"Selection fixture {i}\n")

    def contents():
        return {p.name: p.read_bytes() for p in assets.iterdir()}

    before = contents()
    env = dict(PATH="/usr/bin:/bin", HOME=str(out), XDG_CONFIG_HOME=str(prefs),
               APPDATA=str(prefs), LANG="en_US.UTF-8", MAGS_EDITOR="1",
               MAGS_EDITOR_LAB=str(root), MAGS_DISABLE_STREAM="1",
               MAGS_CHECK_INPUT="project-selection", MAGS_CHECK_DRAW="1",
               GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull)
    log = out / "input.log"
    with log.open("x") as stream:
        subprocess.run([binary], cwd=out, env=env, stdout=stream, stderr=subprocess.STDOUT,
                       timeout=90, check=True)
    rows = [json.loads(line.removeprefix("MAGS_PROJECT_SELECTION "))
            for line in log.read_text().splitlines() if line.startswith("MAGS_PROJECT_SELECTION ")]
    need(len(rows) == 28 and rows[-1]["step"] == "finish", "Incomplete GPUI replay")
    expected = [
        ([], None), ([], None), ([0], 0), ([0, 1, 2], 2), ([0, 1], 1),
        ([0, 1, 2], 2), ([0, 2], 2), ([0], 0), ([], None), ([2], 2),
        ([0, 1, 2], 0), *[([0, 1, 2], 1)] * 5,
        ([2], 2), ([0, 2], 0), ([0], 0), ([0, 2], 2),
        ([], None), ([], None), ([], None), ([0], 0), ([0, 2, 4], 4),
        ([0, 2, 4], 4), ([], None), ([], None),
    ]
    for i, (row, (paths, primary)) in enumerate(zip(rows, expected, strict=True)):
        need(row["i"] == i and row["selected"] == paths and row["primary"] == primary,
             f"Wrong selection before {i} {row['step']}")
        need(row["tab"] == ("Review" if i == 14 else "Home") and
             not row["rename"] and not row["form"] and not row["busy"] and not row["dirty"],
             f"Unexpected operation before {i}")
        need(row["group"] == (len(paths) > 1) and row["move"] == (len(paths) <= 1),
             f"Group does not guard Project moves at {i}")
        need(row["preview"] == ("text" if paths else None), f"Missing primary preview at {i}")
        need(row["count"] == (3 if 22 <= i <= 26 else 6), f"Wrong filter before {i}")
    need(contents() == before and not (root / ".git").exists(), "Unexpected file changes")
    print("PASS 28 GPUI observations, Project range, toggle, filtered order, preview, review and move guards")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    run(parser.parse_args())
