"""Exercise Project clicks or keyboard selection in an offline native GPUI lab."""
import argparse
import json
import os
from pathlib import Path
import subprocess

from review_inputs import need


def verify_keys(rows):
    """Each observation is taken just before the named GPUI input."""
    steps = (
        "ctrl-5 held-all right repeat-right up down right ctrl-a f2 left right cmd-a escape "
        "ctrl-1 ctrl-a select-action ctrl-5 ctrl-k ctrl-a select-action find-select enter escape "
        "select-action escape ctrl-f match cmd-a replace-other click:1 ctrl-a escape escape "
        "ctrl-f missing ctrl-a escape finish"
    ).split()
    need([r["step"] for r in rows] == steps, "Incomplete Project keyboard replay")
    files = list(range(86))
    evens, odds = files[::2], files[1::2]
    up = rows[5]["primary"]
    need(isinstance(up, int) and 0 <= up < 79, "Up did not move to the preceding grid row")
    singles = {3: 0, 4: 79, 5: up, 6: 79, 7: 80, 10: 79, 11: 80, 30: 1}
    for i, row in enumerate(rows):
        primary = singles.get(i)
        selected = [] if primary is None else [primary]
        if i in (8, 9, 12, 22, 24):
            # Ctrl, Cmd, palette and Edit action all preserve the same preview.
            selected, primary = files, 80
        elif i in (31, 32):
            selected, primary = odds, 1
        need(row["i"] == i and row["selected"] == selected and row["primary"] == primary,
             f"Wrong Project selection before {i} {row['step']}")
        need(row["group"] == (len(selected) > 1) and row["move"] == (len(selected) <= 1),
             f"Move guard changed before {i}")
        need(row["preview"] == ("text" if selected else None), f"Wrong primary preview at {i}")
        need(row["tab"] == "Home" and not any(row[k] for k in ("form", "rename", "busy", "dirty")),
             f"Unexpected transition or operation before {i}")
        need(row["palette"] == (18 <= i <= 21), f"Wrong palette state at {i}")
        if i:
            need(row["panel"] == ("Scene" if 14 <= i <= 16 else "Project"), f"Wrong focus at {i}")
        query = {26: "", 27: "match", 28: "match", 29: "other", 30: "other", 31: "other",
                 34: "", 35: "missing", 36: "missing"}.get(i)
        need(row["filter"] == query, f"Project filter lost text selection at {i}")
        matches = {"match": evens, "other": odds, "missing": []}.get(query, files)
        need(row["count"] == len(matches), f"Wrong filtered asset count at {i}")
        if i in (4, 5, 6, 7, 8, 9, 10, 11, 12, 22, 24, 27, 29, 31, 35):
            expected_page = matches[80:] if i in (7, 8, 9, 11, 12, 22, 24) else matches[:80]
            need(row["page"] == expected_page, f"Wrong rendered Project page at {i}")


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
    for i in range(86 if args.keys else 6):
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
    if args.keys:
        env["MAGS_PROJECT_SELECTION_KEYS"] = "1"
    log = out / "input.log"
    with log.open("x") as stream:
        subprocess.run([binary], cwd=out, env=env, stdout=stream, stderr=subprocess.STDOUT,
                       timeout=90, check=True)
    rows = [json.loads(line.removeprefix("MAGS_PROJECT_SELECTION "))
            for line in log.read_text().splitlines() if line.startswith("MAGS_PROJECT_SELECTION ")]
    need(contents() == before and not (root / ".git").exists(), "Unexpected file changes")
    if args.keys:
        verify_keys(rows)
        print("PASS 38 GPUI observations, 86 files, paging, Ctrl/Cmd+A, Edit action, palette, filter and focus guards")
        return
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
    print("PASS 28 GPUI observations, Project range, toggle, filtered order, preview, review and move guards")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--keys", action="store_true", help="Exercise two pages of keyboard selection")
    run(parser.parse_args())
