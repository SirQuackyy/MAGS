"""Drive the marked, disconnected Mac multi-window replay, including a cold restart."""
import argparse
import json
import mmap
import os
from pathlib import Path
import subprocess
import sys

from review_inputs import need
from tool_drag import ACTIVE, PREFS, STILL, digest, files, geometry, prepare

SHELF = PREFS / "editor-named-layouts.json"
NAME = "Two screens"
STEPS = ["down", "up", "w", "release", "ctrl-k", "shift-escape"]
DISPLAYS = ("Scene", "Game")
SIZES = ([742, 454], [644, 388])
OPEN = {"initial": "00", "scene": "10", "magnified": "10", "scene-keys": "10", "pair": "11",
        "game-keys": "11", "saved": "11"}
RESTART = {"restarted": "11", "game-closed": "10", "both-closed": "00",
           "restored": "11", "scene-closed": "01", "finished": "00"}


def layout_keys(action):
    ending = {"save": ["name", "save"], "restore": ["restore"]}.get(action, ["tab", "end", "up", "open"])
    return [("INPUT", action + " " + key) for key in ["ctrl-k", "layouts", "palette-enter", *ending]]


def expected(phase):
    def state(name):
        return [("STATE", name)]

    def probes(i, actions):
        return [("PROBE", (i, action)) for action in actions]

    ready = [("FOREGROUND", phase)]
    if phase == "open":
        return (ready + state("initial") + layout_keys("scene") + [("RESIZE", 0)] + state("scene")
                + probes(0, ["zoom", "down", "pan", "up"]) + state("magnified") + probes(0, ["fit"]) + probes(0, STEPS)
                + state("scene-keys") + layout_keys("game") + [("RESIZE", 1)] + state("pair") + probes(1, STEPS)
                + state("game-keys") + layout_keys("save") + state("saved"))
    need(phase == "restart", "Wrong phase")
    return (ready + state("restarted") + probes(1, ["escape"]) + state("game-closed") + probes(0, ["waiting-escape"])
            + state("both-closed") + layout_keys("restore") + state("restored") + probes(0, ["escape"])
            + state("scene-closed") + probes(1, ["escape"]) + state("finished"))


def visible(pane, index, place):
    window = DISPLAYS[index]
    need(type(pane) is dict and pane.get("platform") == "MAGS · " + window + " preview", "Wrong native title")
    origin, viewport, size = pane.get("origin"), pane.get("viewport"), pane.get("size")
    need(geometry(origin, 2) and all(abs(x) <= 65536 for x in origin)
         and geometry(viewport, 2) and geometry(size, 2)
         and viewport == size == SIZES[index], f"Clipped or unresized {window} monitor")
    need(geometry(place, 4) and place == origin + viewport,
         f"Physical {window} bounds differ from saved placement")
    if index == 0:
        need(pane["title"] == "Scene · saved still" and pane["image"] is True and
             all(label in pane["detail"] for label in ("Saved capture", "Offline", "Read-only")),
             "Expected a rendered and labeled saved Scene")
    else:
        need(pane["title"] == "Game · offline" and pane["image"] is False and
             pane["detail"] == "Connect Unity to see Game", "Offline Game borrowed or mislabeled pixels")


def check_named(layout, shelf):
    need(type(shelf) is dict and shelf["version"] == 1 and len(shelf["rows"]) == 1, "Wrong layout shelf")
    need(shelf["rows"][0] == dict(name=NAME, mode="Studio", ratios=layout["ratios"][0],
         tool=layout["tools"][0], swapped=layout["swapped"][0], stacked=layout["stacked"][0],
         windows=[None]*3, previews=layout["previews"][0]), "Named snapshot lost a monitor or changed the layout")


def verify(raw, phase, saved=None):
    events = [s.removeprefix("MAGS_VIEWS_") for s in raw.splitlines() if s.startswith("MAGS_VIEWS_")]
    actions = expected(phase)
    need(len(events) == len(actions) + 1 and events[-1] == "DONE", "Incomplete or repeated replay")
    need((phase == "open") == (saved is None), "Wrong launch history")
    states = {}
    placements = [None, None] if saved is None else saved["layout"]["previews"][0].copy()
    base = None
    for event, (kind, value) in zip(events, actions):
        actual, _, body = event.partition(" ")
        need(actual == kind, f"Wrong event at {value}")
        if kind == "INPUT":
            need(body == value, "Wrong layout key or text")
            continue
        row = json.loads(body)
        if kind == "FOREGROUND":
            owners = ("main",) if phase == "open" else ("main", "scene", "game")
            need(type(row) is dict and set(row) == {"phase", "window", "waitMs"}
                 and row["phase"] == phase and row["window"] in owners
                 and type(row["waitMs"]) is int and 0 <= row["waitMs"] <= 3000,
                 "Invalid initial foreground owner or expired wait")
            continue
        if kind == "RESIZE":
            need(type(row) is dict and row.get("window") == DISPLAYS[value] + "Preview"
                 and geometry(row.get("from"), 2) and row["from"] == [850, 530]
                 and geometry(row.get("to"), 2) and row["to"] == SIZES[value],
                 "Unexpected resize target, initial bounds or dimensions")
            continue
        if kind == "PROBE":
            i, action = value
            need(row["window"] == DISPLAYS[i] + "Preview" and row["step"] == action and
                 row["capture"] is False and row["connected"] is False and type(row["mask"]) is int and
                 row["mask"] == 0 and row["consumed"] is (None if action in ("down", "up", "release", "zoom", "pan", "fit") else True),
                 f"Monitor input was delivered to the wrong panel at {action}")
            size = last["panes"][i]["size"]
            need(geometry(row["center"], 2) and all(abs(c*2-n) <= 1 for c, n in zip(row["center"], size)),
                 "Wrong monitor body click")
            continue
        mask = (OPEN if phase == "open" else RESTART)[value]
        layout = row["layout"]
        need(row["step"] == value and layout["active"] == "Studio" and layout["version"] == 1
             and layout["windows"] == [[None]*3]*3 and len(row["panes"]) == 2, "Wrong workspace")
        need(layout == row["saved"] or value == "initial" and row["saved"] is None, "Unsaved active layout")
        stable = dict(layout)
        previews = stable.pop("previews", [[None]*2]*3)
        need(len(previews) == 3 and previews[1:] == [[None]*2]*2 and len(previews[0]) == 2,
             "Monitor leaked into another workspace")
        base = base or stable
        need(stable == base, "Unrelated layout control changed")
        for i, flag in enumerate(mask):
            pane, place = row["panes"][i], previews[0][i]
            if flag == "1":
                visible(pane, i, place)
                if placements[i] is None:
                    placements[i] = place
                need(place == placements[i], f"{DISPLAYS[i]} moved at {value}")
                enlarged = value == "magnified"
                need(geometry(pane["offset"], 2) and type(pane["zoom"]) in (float, int)
                     and pane["zoom"] == (2 if enlarged else 1)
                     and abs(pane["offset"][0] - (36 if enlarged else 0)) < 0.1
                     and abs(pane["offset"][1]) <= (4 if enlarged else 0),
                     "Missing pan, zoom escaped its window or Fit did not reset")
            else:
                need(place is None and pane is None, "Closed monitor remained open")
        if value == "saved":
            need(placements[0][:2] != placements[1][:2], "Preview launch origins overlap")
            check_named(layout, row["named"])
        elif phase == "open":
            need(row["named"] is None, "Premature save")
        else:
            need(row["named"] == saved["named"], "Named snapshot changed")
            if value in ("restarted", "restored"):
                need(layout == saved["layout"], "Cold launch or named restore changed window placement")
        states[value] = last = row
    return states


def launch(binary, root, phase, hold, prior=None):
    out = root.parent
    prefs = str(root / "Library/Preferences")
    env = dict(PATH=os.defpath, HOME=str(out), XDG_CONFIG_HOME=prefs, APPDATA=prefs,
               LANG="en_US.UTF-8", MAGS_EDITOR="1", MAGS_EDITOR_LAB=str(root), MAGS_DISABLE_STREAM="1",
               MAGS_CHECK_DRAW="1", MAGS_EDITOR_START="lighting", MAGS_CHECK_INPUT="preview-windows",
               MAGS_VIEWS_PHASE=phase, MAGS_VIEWS_HOLD=str(hold), GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull)
    log = out / f"{phase}.log"
    with log.open("x") as stream:
        app = subprocess.Popen([binary], cwd=out, env=env, stdout=stream, stderr=subprocess.STDOUT)
        try:
            with (out/f"{phase}.pid").open("x") as stamp:
                stamp.write(f"{app.pid}\n")
            app.wait(timeout=80)
            need(app.returncode == 0, "Preview replay exited abnormally")
        finally:
            if app.poll() is None:
                app.terminate()
                try:
                    app.wait(timeout=4)
                except subprocess.TimeoutExpired:
                    app.kill()
                    app.wait(timeout=4)
    rows = verify(log.read_text(errors="replace"), phase, prior)
    last = rows["saved" if phase == "open" else "finished"]
    for path, value in [(root/ACTIVE, last["layout"]), (root/SHELF, last["named"])]:
        need(not path.is_symlink() and path.stat().st_size < 16_384 and json.loads(path.read_bytes()) == value,
             "A preference changed while the application was closing")
    return last


def run(args):
    need(sys.platform == "darwin" and 1 <= args.hold_seconds <= 8, "Use the Mac lab with a 1–8 second hold")
    binary = args.binary.resolve(strict=True)
    with binary.open("rb") as stream, mmap.mmap(stream.fileno(), 0, access=mmap.ACCESS_READ) as image:
        need(all(image.find(v) >= 0 for v in (b"MAGS_VIEWS_DONE", b"MAGS_VIEWS_PROBE", b"MAGS_VIEWS_STATE",
             b".mags-preview-windows", b"MAGS_VIEWS_PHASE", b"MAGS_VIEWS_RESIZE", b"MAGS_VIEWS_FOREGROUND")), "Use the instrumented development binary")
    need(not os.path.lexists(args.output), "Choose a fresh, private output directory")
    out = args.output.resolve()
    root = prepare(out, args.still)
    (root/".mags-preview-windows").touch(exist_ok=False)
    before, exe = files(root), digest(binary)
    saved = launch(binary, root, "open", args.hold_seconds)
    need(files(root) == before and digest(binary) == exe, "Project or binary changed")
    shelf = digest(root/SHELF)
    launch(binary, root, "restart", args.hold_seconds, saved)
    need(files(root) == before and digest(binary) == exe and digest(root/STILL) == digest(args.still)
         and digest(root/SHELF) == shelf, "Project, binary, source still or saved layout changed")
    with (out/"result.json").open("x") as stream:
        json.dump(dict(scope="Mac GPUI, disconnected Studio with saved Scene and offline Game",
                       windows=2, states=13, inputProbes=21, escapeCloses=4, namedLayout=NAME, coldRestart=True,
                       resizedWindows=2, distinctDefaultOrigins=True, verifiedBounds=saved["layout"]["previews"][0],
                       noGameInput=True, closedWhileAwaitingProject=True,
                       unchangedProject=True, binary=exe, namedSHA256=shelf), stream, indent=2)
    print("Verified two resized preview windows and physical placements, input isolation, four Escape closes, cold restart and named restore")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("still", type=Path)
    cli.add_argument("output", type=Path)
    cli.add_argument("--binary", type=Path, required=True)
    cli.add_argument("--hold-seconds", type=int, default=4)
    run(cli.parse_args())
