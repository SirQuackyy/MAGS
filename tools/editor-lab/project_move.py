"""Replay an approved Unity move in a fresh, opted-in Pier lab on macOS."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import time

from probe import call
from review_inputs import need

HERE = Path(__file__).resolve().parent
SOURCE = "Assets/Amber.mat"
TARGET = "Assets/Lighting/Pier Glow.mat"
SCENE = "Assets/North Pier.unity"
PREFAB = "Assets/Lantern.prefab"


def run(args):
    project = args.project.resolve(strict=True)
    library = project / "Library"
    output = args.output.resolve()
    desktop = args.binary.resolve(strict=True)
    script = project / "Assets/Editor/PierAssetChecks.cs"
    need(
        sys.platform == "darwin"
        and project.name == "Lab"
        and (project / ".mags-disposable").is_file()
        and not (project / ".git").exists()
        and not library.is_symlink()
        and not (project / TARGET).exists()
        and not (project / (TARGET + ".meta")).exists()
        and script.read_bytes() == (HERE / "asset-move/PierAssetChecks.cs").read_bytes(),
        "Use an isolated, marked Pier lab with the opt-in test observer",
    )
    need(not output.is_relative_to(project), "Keep evidence outside the lab")
    output.mkdir()
    ping = call(project, "ping", {})
    epoch = ping["epoch"]

    def objects(action, **args):
        return call(project, "editor_objects", dict(action=action, editorEpoch=epoch, **args))

    def snapshot():
        state = objects("snapshot")
        need(
            state.get("assetReceipt") == 2
            and state["activeScene"] == SCENE
            and not state["dirty"]
            and not state["playing"],
            "Unexpected Unity state",
        )
        rows = [r for r in state["rows"] if r["name"] == "Pier Lantern"]
        need(len(rows) == 2 and all(r["prefab"] for r in rows), "Prefab links missing")
        return sorted(r["id"] for r in rows)

    def observe(action):
        result = library / "fixture-asset-result"
        request = library / "fixture-asset-check"
        need(not request.exists(), "A previous observer request is outstanding")
        result.unlink(missing_ok=True)
        tmp = request.with_suffix(".tmp")
        with tmp.open("x") as handle:
            handle.write(action)
        tmp.rename(request)
        for _ in range(200):
            if result.is_file():
                info = result.read_text().split("|")
                need(info[2:5] == ["2", "False", SCENE], "Scene or references changed")
                return info
            time.sleep(0.05)
        raise RuntimeError("Observer reply unknown. Inspect the lab before another action.")

    def sha(path):
        return hashlib.sha256((project / path).read_bytes()).hexdigest()

    ids = snapshot()
    observe("folder")
    original = observe("save-fixture")
    need(original[0] == SOURCE and original[1] == original[5], "Unexpected starting material")
    guid = original[1]
    before = (sha(SCENE), sha(PREFAB))
    time.sleep(1)
    # Exercise the same bridge with a referenced prefab. No scene serialization.
    other = "Assets/Lighting/Lantern.prefab"
    need(not (project / other).exists(), "Expected a free destination")
    prefab_guid = re.search(r"^guid: ([a-f0-9]{32})$", (project / (PREFAB + ".meta")).read_text(), re.M)[
        1
    ]
    retained_importer = sha(PREFAB + ".meta")
    for old, new in ((PREFAB, other), (other, PREFAB)):
        plan = objects("assetPlan", source=old, destination=new, guid=prefab_guid, sha256=before[1])
        moved = objects("assetMove", **plan)
        need(
            moved["path"] == new
            and moved["guid"] == prefab_guid
            and moved["sha256"] == sha(new) == before[1]
            and plan["plan"]["importer"] == retained_importer == sha(new + ".meta")
            and moved.get("importer", retained_importer) == retained_importer
            and not (project / old).exists() and not (project / (old + ".meta")).exists()
            and snapshot() == ids
            and sha(SCENE) == before[0],
            "Prefab or scene mismatch",
        )

    env = {k: v for k, v in os.environ.items() if not k.startswith(("MAGS_", "STUDIO_", "GIT_"))}
    env.update(
        HOME=str(output),
        XDG_CONFIG_HOME=str(output / "preferences"),
        GIT_CONFIG_NOSYSTEM="1",
        GIT_CONFIG_GLOBAL=os.devnull,
        MAGS_EDITOR="1",
        MAGS_EDITOR_LAB=str(project),
        MAGS_CHECK_INPUT="asset-move",
    )
    if args.keys:
        env["MAGS_MOVE_KEYS"] = "1"
    flag = library / "allow-pier-move-check"
    for key in ("first", "reopen"):
        if key == "reopen":
            env["MAGS_CHECK_FAVORITES"] = "1"
        log = output / (key + ".log")
        flag.touch(exist_ok=False)
        try:
            with log.open("x") as stream, subprocess.Popen(
                [desktop], env=env, cwd=output, stdout=stream, stderr=subprocess.STDOUT
            ) as app:
                try:
                    deadline = time.monotonic() + 70
                    moved_back = False
                    while app.poll() is None:
                        need(time.monotonic() < deadline, "Timed out. Inspect the result in Unity.")
                        if key == "reopen" and not moved_back and '"step":"external"' in log.read_text():
                            moved_back = True
                            need(observe("aside")[:2] == [TARGET, guid], "Replacement changed references")
                            need(observe("external")[:2] == [SOURCE, guid], "External move failed")
                        time.sleep(0.06)
                    need(app.returncode == 0, "Desktop exited unexpectedly")
                finally:
                    if app.poll() is None:
                        app.terminate()
        finally:
            flag.unlink(missing_ok=True)
        rows = [
            json.loads(line.removeprefix("MAGS_MOVE "))
            for line in log.read_text().splitlines()
            if line.startswith("MAGS_MOVE ")
        ]
        trace = {r["step"]: r for r in rows}
        need(
            len(rows) == len(trace) and all(r["connected"] and not r["dirty"] for r in rows),
            "Invalid replay",
        )
        expected = SOURCE if key == "reopen" else TARGET
        need(
            trace["finish"]["verified"] == [expected]
            and trace["finish"]["path"] == expected
            and trace["finish"]["preview"] == "unity",
            "Favorite or thumbnail was lost",
        )
        if key == "first":
            if args.keys:
                focus = {
                    r["step"]: r for r in (
                        json.loads(line.removeprefix("MAGS_MOVE_FOCUS "))
                        for line in log.read_text().splitlines() if line.startswith("MAGS_MOVE_FOCUS ")
                    )
                }
                need(
                    trace["review-escape"]["ready"]
                    and not trace["reselect"]["form"]
                    and trace["reselect"]["path"] == SOURCE
                    and trace["retype"]["form"]
                    and all(focus[step]["pane"] and not focus[step]["editing"]
                            for step in ("again", "review-escape", "reselect", "commit"))
                    and all(focus[step]["editing"] and not focus[step]["pane"]
                            for step in ("cancel", "type", "review", "retype", "recheck")),
                    "Move review lost keyboard focus or Esc cleared the selected asset",
                )
            need(
                trace["cancel"]["form"]
                and not trace["again"]["form"]
                and trace["commit"]["ready"]
                and trace["moved"]["message"] == "Moved to " + TARGET,
                "No reviewed receipt",
            )
            need(observe("verify")[:2] == [TARGET, guid], "Wrong material moved")
            new = observe("replace")
            need(new[:2] == [TARGET, guid] and new[5] and new[5] != guid, "Old path was not reused")
        else:
            need(
                trace["select"]["shown"] == 1
                and trace["select"]["favorites"]
                and trace["external"]["path"] == TARGET,
                "Replacement inherited favorite",
            )
        need(snapshot() == ids and before == (sha(SCENE), sha(PREFAB)), "Scene or prefab changed")
        print(key, len(rows), "observations passed. Both prefab links, GUID and file hashes verified.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("project", type=Path, nargs="?", help="Existing marked Pier lab, omitted with --offline")
    parser.add_argument("--offline", action="store_true", help="Use a new local fixture and synthetic peer, without Unity")
    parser.add_argument("--drift", action="store_true", help="Simulate an importer change after the approved move")
    parser.add_argument("output", type=Path)
    parser.add_argument("--keys", action="store_true", help="Use F2, Escape and Return, then replace only the selected name stem")
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--folder-drop", action="store_true", help="Drag to a folder and cancel the draft (offline only)")
    parser.add_argument("--capture", type=Path, help="Capture the folder move draft with a native window helper")
    parser.add_argument("--pivot-image", type=Path, help="Test the local origin guide with a copied PNG")
    args = parser.parse_args()
    if args.pivot_image and (not args.offline or args.folder_drop or args.drift):
        parser.error("--pivot-image needs --offline without --folder-drop or --drift")
    if args.capture and not args.folder_drop:
        parser.error("--capture needs --folder-drop")
    if args.folder_drop and (not args.offline or args.drift):
        parser.error("--folder-drop requires --offline without --drift")
    if args.offline:
        if args.project or args.keys:
            parser.error("--offline creates its own fixture and exercises both pointer and keyboard input")
        from project_move_peer import run as run_offline
        run_offline(args.output, args.binary, args.drift, args.folder_drop, args.pivot_image, args.capture)
    elif not args.project or args.drift:
        parser.error("Provide a marked Pier lab or use --offline with a new output folder")
    else:
        run(args)
