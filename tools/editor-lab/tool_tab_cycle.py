"""Exercise actual saved tool tab shortcuts in two offline, disposable GPUI installs.

python3 -Bu tools/editor-lab/tool_tab_cycle.py STILL.png FRESH_OUTPUT --binary APP
"""
import argparse
import hashlib
import json
import mmap
import os
from pathlib import Path
import sys

import tool_drag as base
from tool_drag import center, geometry, inside, need, valid_box

PHASES = {"tabs-cycle": ["lighting", "materials", "vfx"],
          "tabs-remap": ["lighting", "vfx", "materials"]}
PROFILE = {"ctrl-pageup": "ctrl-alt-j", "ctrl-pagedown": "ctrl-alt-k"}
HITS = {"focus-scene": "tool-key-scene", "refocus-tab": "layout-open-lighting"}
CHORDS = {"held-right", "ime-right", "text-right", "scene-right", "old-next", "old-prev",
          "next", "previous", "wrap-next", "wrap-prev"}


def layout(phase):
    a, b, c = PHASES[phase]
    return dict(version=1, presetRevision=2, active="Studio",
                ratios=[dict(left=l, right=r, bottom=d)
                        for l, r, d in ((.19, .265, .3), (.205, .21, .31), (.16, .29, .36))],
                tools=[dict(tabs=pages, below=True, side_fraction=.5, lower_fraction=.48)
                       for pages in ([a, b, c], [b, a, c], [a, c, b])],
                swapped=[False]*3, stacked=[False]*3, windows=[[None]*3 for _ in range(3)])


def setup(root, phase):
    active = root/base.ACTIVE
    files = base.files(root)
    need(phase in PHASES and set(files) == {".mags-disposable", ".mags-tool-drag", str(base.STILL)}
         and files[".mags-disposable"] == files[".mags-tool-drag"] == hashlib.sha256(b"").hexdigest()
         and active.parent.resolve(strict=True) == active.parent and not any(active.parent.iterdir()),
         "Expected a new, empty marked project")
    (root/".mags-tool-tabs").touch(exist_ok=False)
    body = json.dumps(layout(phase), separators=(",", ":"))
    backup = {"version": 1, "sha256": hashlib.sha256(body.encode()).hexdigest(), "json": body}
    with active.open("x") as f:
        f.write(body)
    with active.with_suffix(".json.bak").open("x") as f:
        json.dump(backup, f)
    if phase == "tabs-remap":
        with active.with_name("editor-shortcuts.json").open("x") as f:
            json.dump(PROFILE, f)
    return str(active.stat().st_mtime_ns)


def sequence(phase):
    a, b, c = PHASES[phase]
    yield "initial", a, ()
    if phase == "tabs-remap":
        yield "unbound", a, ("old-next", "old-prev")
    yield "held", a, ("held-right",)
    yield "ime", a, ("ime-right",)
    yield "text", a, ("ctrl-k", "text-right", "dismiss-field")
    yield "scene", a, ("focus-scene", "scene-right", "refocus-tab")
    yield "cycle-2", b, ("next",)
    yield "cycle-3", c, ("next",)
    yield "cycle-first", a, ("wrap-next",)
    yield "cycle-last", c, ("wrap-prev",)
    yield "cycle-back", b, ("previous",)
    yield "cycle-menu", a, ("menu-previous",)
    yield "cycle-palette", b, ("ctrl-k", "query-tab", "invoke-tab")


def binding(phase, key):
    previous = key in ("previous", "wrap-prev", "old-prev")
    raw = "ctrl-pageup" if previous else "ctrl-pagedown"
    unbound = key.startswith("old-")
    if phase == "tabs-remap" and not unbound:
        raw = PROFILE[raw]
    if sys.platform == "darwin" and key.startswith("wrap-"):
        raw = raw.replace("ctrl-", "cmd-")
    return dict(step=key, key=raw, next=None if unbound else not previous)


def verify(raw, phase, modified):
    need(phase in PHASES and type(modified) is str and modified.isdigit(), "Invalid cycle identity")
    lines = iter(l for l in raw.splitlines() if l.startswith("MAGS_TOOL_"))

    def take(tag):
        line = next(lines, "")
        need(line.startswith(tag+" "), f"Missing, duplicate or out of order {tag}")
        return line[len(tag)+1:]

    saved = layout(phase)
    visit = actions = 0
    prior = None
    for step, page, inputs in sequence(phase):
        for key in inputs:
            actions += 1
            if key in CHORDS:
                got = json.loads(take("MAGS_TOOL_CYCLE_BINDING"))
                expected = binding(phase, key)
                need(got == expected and got["next"] is expected["next"], f"Wrong key owner at {step}")
            if key in HITS:
                focus = json.loads(take("MAGS_TOOL_TAB_FOCUS"))
                box = focus["bounds"]
                need(focus["id"] == HITS[key] and valid_box(box, *prior["viewport"], 10, 8)
                     and geometry(focus["position"], 2)
                     and all(abs(a-b) < .1 for a, b in zip(center(box), focus["position"])),
                     "Stale focus hit")
            need(take("MAGS_TOOL_TAB_KEY") == key, f"Missing input at {step}")
        row = json.loads(take("MAGS_TOOL_DRAG"))
        if prior is None or prior["page"] != page:
            visit += 1
        need([row[k] for k in ("phase", "edge", "step", "page")] == [phase, "tabs", step, page]
             and type(row["visit"]) is int and row["visit"] == visit, f"Wrong page or stale visit at {step}")
        need(row["saved"] == row["layout"] == saved and row["modified"] == modified and row["named"] is None,
             f"Preset, saved order or preferences changed at {step}")
        need(not any(row[k] is not None for k in ("position", "kept", "center")) and "id" not in row
             and base.check_paint(row, "bottom", step, page.title()) == 0, f"Scene obscured at {step}")
        need(len(row["tabs"]) == 4 and len(row["vfx"]) == 2, "Missing saved controls")
        boxes = dict(lighting=row["tabs"][:2], materials=row["tabs"][2:], vfx=row["vfx"])
        right = 0
        for tab in PHASES[phase]:
            for box in boxes[tab]:
                need(valid_box(box, *row["viewport"], 7, 8) and inside(row["panel"], center(box))
                     and not inside(row["scene"], center(box)) and box[0]+1 >= right,
                     f"Wrong or hidden {tab} hit at {step}")
                right = box[2]
        prior = row
    need(next(lines, "") == "MAGS_TOOL_DRAG_DONE" and next(lines, None) is None, "Missing or extra tab actions")
    return dict(visits=visit, actions=actions, observations=len(list(sequence(phase))),
                tabs=PHASES[phase], sceneVisible=True, preferencesUnchanged=True)


def seal(root):
    active = root/base.ACTIVE
    names = [active, active.with_suffix(".json.bak"), active.with_name("editor-shortcuts.json"),
             active.with_name("editor-named-layouts.json"), active.with_name("editor-named-layouts.json.bak")]
    result = {}
    for p in names:
        if os.path.lexists(p):
            need(p.is_file() and not p.is_symlink() and p.stat().st_size <= 16384, "Unsafe preferences")
            s = p.stat()
            result[p.name] = (s.st_ino, s.st_mtime_ns, base.digest(p))
    return result


def run(args):
    binary = args.binary.resolve(strict=True)
    with binary.open("rb") as f, mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ) as image:
        need(all(image.find(k) >= 0 for k in (b"MAGS_TOOL_CYCLE_BINDING", b"tabs-remap", b"layout-open-vfx",
             b"Previous saved tool tab", b"Next saved tool tab", b"MAGS_TOOL_DRAG_DONE")),
             "Expected the GPUI saved-tool cycle development binary")
    need(not os.path.lexists(args.output), "Use a fresh output directory")
    out = args.output.resolve()
    out.mkdir(mode=0o700)
    exe = base.digest(binary)
    result = {}
    for phase in PHASES:
        folder = out/phase
        root = base.prepare(folder, args.still)
        modified = setup(root, phase)
        before = (base.files(root), seal(root))
        need(before[0][str(base.STILL)] == base.digest(args.still) and base.digest(binary) == exe,
             "Changed source or binary")
        base.launch(args, binary, folder, root, phase)
        result[phase] = verify((folder/f"{phase}.log").read_text(errors="replace"), phase, modified)
        need(before == (base.files(root), seal(root)) and base.digest(binary) == exe
             and base.digest(root/base.STILL) == base.digest(args.still), "Changed project, preferences or binary")
    with (out/"verified.json").open("x") as f:
        json.dump(dict(binarySHA256=exe, phases=result), f, indent=2)
    print(json.dumps(result))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("still", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    parser.set_defaults(hold_seconds=1)
    run(parser.parse_args())
