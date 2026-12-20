"""Guarded Studio Project + Console row placement and named restore in an offline GUI lab."""
import argparse
from copy import deepcopy
import json
import mmap
import os
from pathlib import Path
import subprocess

from layout_library import checked_rows
from tool_drag import ACTIVE, STILL, center, digest, files, geometry, inside, need, prepare, valid_box

SAVE = ("ctrl-k layouts enter tab end up up escape escape asset-row-span ctrl-shift-c "
        "resize-assets ctrl-k layouts enter draft enter finish").split()
REOPEN = ("ctrl-5 asset-row-span ctrl-k layouts enter tab end up up up enter "
          "ctrl-k layouts enter tab end enter ctrl-k layouts enter enter finish").split()
CHOICES = ["Window(Hierarchy, true)", "Window(GamePreview, true)",
           "Window(ScenePreview, true)", "WideAssets(true)"]
MENU = {"assets-save": dict(enumerate(CHOICES, 4)),
        "assets-reopen": {6: CHOICES[0], 7: "Undo", 8: CHOICES[1], 9: CHOICES[2],
                          10: CHOICES[3], 15: CHOICES[0], 16: "Undo"}}
MAIN = {"assets-save": {0, 9, 10, 11, 12, 17}, "assets-reopen": {0, 1, 2, 11, 17, 21}}
WRITE = {"assets-save": {10, 12}, "assets-reopen": {2, 11, 17, 21}}


def painted(row):
    item, (width, height) = row["assets"], row["viewport"]
    need(geometry(row["viewport"], 2) and abs(width-1310) < 2 and abs(height-860) < 2, "Unexpected viewport")
    lower, tree, inspector, scene, button = (item[k] for k in ("lower", "tree", "inspector", "scene", "button"))
    need(all(valid_box(box, width, height, 100, 90) for box in (lower, tree, inspector, scene))
         and valid_box(button, width, height, 10, 10) and inside(lower, center(button)), "Missing pane or button")
    need(tree[2] <= scene[0]+1 and scene[2] <= inspector[0]+1 and scene[3] <= lower[1]+1,
         "A pane covers the Scene")
    need(abs((lower[3]-lower[1])-height*item["bottom"]) <= 2, "Divider ratio does not match paint")
    if item["wide"]:
        need(lower[0] <= 1 and lower[2] >= width-1
             and max(tree[3], inspector[3]) < lower[1], "Project and Console do not span the window")
    else:
        need(tree[2] < lower[0] and lower[2] < inspector[0]
             and min(tree[3], inspector[3]) >= lower[3]-1, "Expected centered lower pane")
    step = row["step"]
    if step in ("resize-assets", "asset-row-span"):
        expected = [center(lower)[0], lower[1]-2.5] if step == "resize-assets" else center(button)
        need(geometry(row.get("hit"), 2) and all(abs(a-b) < .1 for a, b in zip(row["hit"], expected)),
             "Wrong button or divider hit")
    else:
        need("hit" not in row, "Unexpected click")


def unaffected(saved):
    rest = deepcopy(saved)
    rest.pop("wideAssets", None)
    rest.pop("consoleFront", None)
    rest["ratios"][0].pop("bottom")
    return rest


def verify(rows, phase, previous=None):
    first = phase == "assets-save"
    steps = SAVE if first else REOPEN
    need(phase in MENU and len(rows) == len(steps) and first == (previous is None), "Wrong phase or input count")
    prior = previous
    for i, (r, step) in enumerate(zip(rows, steps)):
        item = r["assets"]
        wide = i >= 10 if first else i in (0, 1, 21) or 11 <= i <= 16
        need(r["step"] == item["step"] == step and r["phase"] == phase and r["index"] == i
             and r["active"] is True and r["mode"] == "Studio" and r["floating"] == 0
             and r["error"] is None and r["unsaved"] is False and r["move"] == MENU[phase].get(i),
             f"Unexpected move state at {phase} {i}")
        console = i >= 11 if first else i == 21
        saved_console = i >= 12 if first else i in (0, 1, 21)
        need(item["wide"] is wide and item["console"] is console
             and all(t in item["still"] for t in ("Saved capture", "Offline", "Read-only")),
             f"Wrong group or Scene state at {phase} {i}")
        expected = ("main" if i in MAIN[phase] else "menu" if i in MENU[phase] else
                    "palette" if steps[i-1] in ("ctrl-k", "layouts") else "name")
        need(r["focus"] == expected and r["remove"] is None, "Unexpected focus")
        need(geometry([item["bottom"]], 1) and .14 <= item["bottom"] <= .55, "Invalid row height")
        if i in MAIN[phase]:
            painted(r)
        saved, stamp = item["saved"], item["modified"]
        if saved is not None:
            need(saved["active"] == "Studio" and saved.get("wideAssets", False) is wide
                 and saved.get("consoleFront", [False]*3) == [saved_console, False, False]
                 and abs(saved["ratios"][0]["bottom"] - item["bottom"]) < 1e-6 and type(stamp) is str and stamp.isdigit(),
                 "Stale active preferences")
        else:
            need(first and i < 10 and stamp is None, "Missing saved layout")
        if prior is not None:
            need((prior["modified"] != stamp) == (i in WRITE[phase]), "Missing or unrequested preferences write")
            if saved is not None and prior["saved"] is not None:
                need(unaffected(saved) == unaffected(prior["saved"]), "Unrelated settings changed")
            if not (first and i == 12):
                need(abs(item["bottom"]-prior["bottom"]) < .0001, "Unexpected height change")
            if i not in WRITE[phase]:
                need(saved == prior["saved"], "Silent preset change")
        if not first:
            need(abs(item["bottom"]-previous["bottom"]) < .0001, "Reopen lost custom group height")
        prior = item
    if first:
        delta = (rows[12]["assets"]["bottom"] - rows[11]["assets"]["bottom"]) * rows[12]["viewport"][1]
        need(26 <= delta <= 36 and rows[16]["name"] == "Panorama", "Resize or name not confirmed")
    else:
        need(rows[20]["selected"] == 0 and rows[20]["n"] == 1 and prior["saved"] == previous["saved"],
             "Named restore or original geometry lost")
    return prior


def run(args):
    if args.column:
        from layout_tool_column import MENU as phases, verify as check
        feature = "projectUnderTool"
    elif args.tools:
        from layout_tool_row import MENU as phases, verify as check
        feature = "toolAssets"
    else:
        phases, check, feature = MENU, verify, "wideAssets"
    observations = 0
    binary = args.binary.resolve(strict=True)
    with binary.open("rb") as f, mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ) as image:
        # Phase literals can be optimized into comparisons. Require the lab's
        # marker, capture controls and trace prefix, then verify each phase's
        # exact trace after it runs.
        need(all(image.find(k) >= 0 for k in (b"MAGS_ASSET_ROW_HOLD", b"asset-row-span",
             b"asset-row-scene", b".mags-asset-row", b"MAGS_LAYOUT ")),
             "Use the development Studio asset row binary")
        if args.column:
            need(all(image.find(k) >= 0 for k in (b"tool-column-toggle", b"tool-row-context", b"projectUnderTool")), "Use the development Studio tool column binary")
        if args.tools or args.column:
            need(all(image.find(k) >= 0 for k in (b"tool-assets-toggle", b"tool-row-page",
                 b"tool-row-camera", b"tool-row-lower")), "Use the development Studio tool row binary")
    need(not os.path.lexists(args.output) and 0 <= args.hold_seconds <= 8, "Choose fresh output and 0–8 seconds")
    out = args.output.resolve()
    root = prepare(out, args.still)
    (root/".mags-asset-row").touch(exist_ok=False)
    before, exe = files(root), digest(binary)
    prefs = str(root/"Library/Preferences")
    env = dict(PATH=os.defpath, HOME=str(out), XDG_CONFIG_HOME=prefs, APPDATA=prefs,
               LANG="en_US.UTF-8", MAGS_EDITOR="1", MAGS_EDITOR_LAB=str(root), MAGS_DISABLE_STREAM="1",
               MAGS_CHECK_DRAW="1", MAGS_CHECK_INPUT="layout-library", GIT_CONFIG_NOSYSTEM="1",
               GIT_CONFIG_GLOBAL=os.devnull, MAGS_ASSET_ROW_HOLD=str(args.hold_seconds))
    active = root/ACTIVE
    shelf = active.with_name("editor-named-layouts.json")
    prior = frozen = None
    for phase in phases:
        if args.tools or args.column:
            env["MAGS_EDITOR_START"] = "lighting" if phase.endswith("-save") else "materials"
        log = out/f"{phase}.log"
        with log.open("x") as stream:
            subprocess.run([binary], env=dict(env, MAGS_LAYOUT_PHASE=phase), cwd=out, timeout=60,
                           check=True, stdout=stream, stderr=subprocess.STDOUT)
        rows = checked_rows(phase, log.read_text(errors="replace"))
        prior = check(rows, phase, prior)
        observations += len(rows)
        need(before == files(root) and digest(binary) == exe and digest(root/STILL) == digest(args.still),
             "Changed source or binary")
        need(active.stat().st_size < 16384 and json.loads(active.read_bytes()) == prior["saved"]
             and str(active.stat().st_mtime_ns) == prior["modified"], "Late layout write")
        need(shelf.stat().st_size < 65536, "Oversized named copy")
        names = json.loads(shelf.read_bytes())["rows"]
        need(len(names) == 1 and names[0]["name"] == "Panorama" and names[0][feature] is True
             and names[0]["ratios"] == prior["saved"]["ratios"][0], "Named layout mismatch")
        need(names[0].get("consoleFront", False) is (not args.tools and not args.column),
             "Named layout lost the selected lower tab")
        if args.column:
            need(names[0].get("toolAssets") is True and names[0].get("tool") == prior["saved"]["tools"][0],
                 "The named layout did not save the matching side tool and Project row")
        identity = (digest(shelf), shelf.stat().st_mtime_ns, shelf.stat().st_ino)
        need(frozen in (None, identity), "Named layout rewritten")
        frozen = identity
        print(f"Verified {phase} with {len(rows)} observations", flush=True)
    result = dict(observations=observations, feature=feature, savedAndReopened=True, undo=True, cancelled=True,
                  sourceSHA256=digest(root/STILL), binarySHA256=exe, namedSHA256=frozen[0], activeSHA256=digest(active))
    with (out/"verified.json").open("x") as f:
        json.dump(result, f, indent=2)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("still", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--hold-seconds", type=int, default=0)
    modes = parser.add_mutually_exclusive_group()
    modes.add_argument("--column", action="store_true", help="Place Project under either side tool, resize and verify restore")
    modes.add_argument("--tools", action="store_true", help="Keep Project and Console below Lighting, then reopen on Materials")
    run(parser.parse_args())
