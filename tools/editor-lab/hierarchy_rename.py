"""One-shot native hierarchy rename in an attached, disposable North Pier fixture."""
import argparse
import json
import os
from pathlib import Path
import subprocess

from probe import call
from review_inputs import need


def run(args):
    root = args.lab.resolve(strict=True)
    need((root / ".mags-disposable").is_file() and (root / "Assets/North Pier.unity").is_file()
         and (root / "Assets/Lantern.prefab").is_file(), "Use a disposable North Pier lab")
    binary = args.binary.resolve(strict=True)
    out = args.out.resolve()
    out.mkdir(exist_ok=False, parents=True)
    ping = call(root, "ping", {})
    need(ping["pid"] == args.pid and Path(ping["projectPath"]).resolve() == root
         and ping["unityVersion"] == "6000.5.10f1", "Wrong Editor")
    epoch = ping["epoch"]

    def snapshot():
        result = call(root, "editor_objects", dict(action="snapshot", editorEpoch=epoch))
        need(result["activeScene"] == "Assets/North Pier.unity" and result["playing"] is False
             and result["objectRename"] and not result["limited"], "Requires a complete Edit Mode snapshot")
        return result

    before = snapshot()
    selected = before["selection"]
    need(selected and selected["prefab"] and selected["name"] == "Pier Lantern"
         and selected["scene"] == before["activeScene"], "Select one saved Pier Lantern")
    identity = selected["id"]
    twins = [row["id"] for row in before["rows"] if row["name"] == selected["name"]]
    need(identity in twins and len(set(twins)) == 2, "Requires both fixture twins")
    marker = root / "Library/rename-fixture"
    prefs = root / "Library/Preferences"
    prefs.mkdir(exist_ok=True)
    need(not prefs.is_symlink() and prefs.resolve().is_relative_to(root), "Unsafe preferences")
    env = dict(PATH="/usr/bin:/bin", HOME=str(out), LANG="en_US.UTF-8", MAGS_EDITOR="1",
               MAGS_EDITOR_LAB=str(root), MAGS_DISABLE_STREAM="1", MAGS_CHECK_DRAW="1",
               MAGS_CHECK_INPUT="hierarchy-rename", MAGS_RENAME_LAB_ID=identity,
               MAGS_RENAME_LAB_EPOCH=epoch, XDG_CONFIG_HOME=str(prefs), APPDATA=str(prefs),
               GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1")
    body = f"{epoch}\n{identity}"
    log = out / "input.log"
    with marker.open("x") as f:
        f.write(body)
    try:
        with log.open("x") as f:
            subprocess.run([binary], cwd=out, env=env, stdout=f, stderr=subprocess.STDOUT,
                           timeout=65, check=True)
    finally:
        if marker.is_file() and not marker.is_symlink() and marker.read_text() == body:
            marker.unlink()
    after = snapshot()
    records = [json.loads(line.removeprefix("MAGS_RENAME ")) for line in log.read_text().splitlines()
               if line.startswith("MAGS_RENAME ")]
    need(len(records) == 12 and records[-1]["step"] == "finish", "Incomplete replay. Inspect Unity before retrying.")
    need(len({r["revision"] for r in records[:9]}) == 1, "Editing or cancelling wrote through")
    need([r["name"] for r in records[-3:]] == ["North Signal 灯", "Pier Lantern", "North Signal 灯"],
         "Undo or Redo targeted a different change")
    expected = [dict(row, name="North Signal 灯") if row["id"] == identity else row for row in before["rows"]]
    original = {k:v for k,v in selected.items() if k not in ("name","overrides","dirty")}
    need(after["rows"] == expected and after["dirty"] and after["selection"]["overrides"]
         and all(after["selection"][k] == v for k,v in original.items()), "Unexpected sibling or transform change")
    print("PASS 12 GPUI steps, one attached prefab rename, native Undo and Redo, sibling unchanged")
    print("Scene remains dirty. Saving and reopening require separate checks.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("lab", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--pid", type=int, required=True)
    parser.add_argument("--binary", type=Path, required=True)
    run(parser.parse_args())
