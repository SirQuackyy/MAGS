"""Check GPUI Lighting tab placement, Scene visibility and a cold restart in an isolated offline project."""
import argparse
from copy import deepcopy
import hashlib
import json
import math
import mmap
import os
from pathlib import Path
import struct
import subprocess
import time

from review_inputs import need

ORDERS = ("left", "right", "top", "bottom")
STEPS = [("right", "start")] + [(edge, step)
    for edge in ("cancel", "left", "top", "right", "bottom")
    for step in ("down", "grip", "activate", "hover", "release", "placed")]
NARROW_STEPS = [("bottom", "start")] + [s for s in STEPS[1:] if s[0] not in ("left", "right")]
REOPEN = [("bottom", "reopened")]
PREFS = Path("Library/Preferences/gamedev-studio")
ACTIVE = PREFS/"editor-layouts.json"
STILL = Path("Library/AgentBridge/shots/saved.png")


def geometry(values, count):
    return isinstance(values, list) and len(values) == count and all(
        type(x) in (float, int) and math.isfinite(x) for x in values)


def center(b):
    return [(b[0]+b[2])/2, (b[1]+b[3])/2]


def inside(b, p):
    return b[0] <= p[0] <= b[2] and b[1] <= p[1] <= b[3]


def valid_box(b, w, h, min_w, min_h):
    return (geometry(b, 4) and b[0] >= -1 and b[1] >= -1 and b[2] <= w+1 and b[3] <= h+1
            and b[2]-b[0] >= min_w and b[3]-b[1] >= min_h)


def check_paint(row, placement, where, tool="Lighting", narrow=False, tool_in_context=False):
    label = row["still"]
    need(row["active"] is True and row["tool"] == tool and isinstance(label, str)
         and all(s in label for s in ("Saved capture", "Offline", "Read-only")), f"Missing saved Scene at {where}")
    need(geometry(row["viewport"], 2), f"Invalid viewport at {where}")
    w, h = row["viewport"]
    need((800 <= w <= 880 if narrow else 1024 <= w <= 1600) and 600 <= h <= 1000, f"Insufficient room at {where}")
    panel, scene, title = row["panel"], row["scene"], row["title"]
    need(valid_box(panel, w, h, 120, 90) and valid_box(scene, w, h, 120, 72),
         f"Tool or saved Scene hidden at {where}")
    if title is not None or row["step"] in ("down", "start", "placed", "reopened"):
        need(valid_box(title, w, h, 12, 8)
             and inside(panel, center(title)) != tool_in_context
             and not inside(scene, center(title)), f"Title is outside {tool} at {where}")
    axis = 1 if placement in ("top", "bottom") else 0
    first, second = (panel, scene) if placement in ("left", "top") else (scene, panel)
    other = 1-axis
    overlap = min(panel[other+2], scene[other+2])-max(panel[other], scene[other])
    need(first[axis+2] <= second[axis]+1 and overlap >= 65, f"Wrong painted placement at {where}")
    edges = row["overlay"]
    need(isinstance(edges, list) and len(edges) == 4, f"Missing overlay measurements at {where}")
    active = sum(e is not None for e in edges)
    need(active in (0, 2 if narrow else 4), f"Partial overlay at {where}")
    if active and narrow:
        left, right, top, bottom = edges
        need(left is None and right is None and all(valid_box(e, w, h, 12, 10) for e in (top, bottom))
             and top[3] <= bottom[1], f"Invalid stacked drop targets at {where}")
    elif active:
        need(all(valid_box(e, w, h, 12, 10) for e in edges), f"Bad drop geometry at {where}")
        left, right, top, bottom = edges
        need(left[2] <= right[0]+1 and top[3] <= min(left[1], right[1])+1
             and max(left[3], right[3]) <= bottom[1]+1
             and all(b[0] <= center(left)[0] and b[2] >= center(right)[0] for b in (top, bottom))
             and all(not inside(panel, center(e)) for e in edges), f"Wrong edge assignment at {where}")
    return active


def check_layout(layout, placement, where):
    need(layout["active"] == "Studio" and layout["version"] == 1 and len(layout["tools"]) == 3,
         f"Unexpected workspace at {where}")
    tool = layout["tools"][0]
    need(tool["below"] is (placement in ("top", "bottom"))
         and tool.get("leading", False) is (placement in ("left", "top")),
         f"Stored edge or orientation changed at {where}")
    normalized = deepcopy(layout)
    normalized["tools"][0].pop("below")
    normalized["tools"][0].pop("leading", None)
    return normalized


def verify(rows, resumed=False, narrow=False):
    expected = REOPEN if resumed else NARROW_STEPS if narrow else STEPS
    edge_count = 2 if narrow else 4
    need(len(rows) == len(expected), "Missing or repeated tool drag event")
    placement = "bottom" if resumed or narrow else "right"
    initial = prior = pointer = None
    if narrow and rows[0]["saved"] is not None:
        saved_placement = "top" if rows[0]["saved"]["tools"][0].get("leading") else "bottom"
    else:
        saved_placement = "bottom" if resumed else "right"
    for row, (edge, step) in zip(rows, expected):
        where = f"{edge} {step}"
        need((row["edge"], row["step"]) == (edge, step), f"Expected {where}")
        dropped = step == "placed" and edge != "cancel"
        if dropped:
            placement = saved_placement = edge
        visible = check_paint(row, placement, where, narrow=narrow)
        current = check_layout(row["layout"], saved_placement, where)
        if initial is None:
            initial = current
        need(initial == current, f"Unrelated layout, splitter or workspace changed at {where}")
        saved = (row["saved"], row["modified"])
        if saved[0] is not None:
            need(saved[0] == row["layout"] and isinstance(saved[1], str) and saved[1].isdigit(),
                 f"Persisted layout does not match display at {where}")
        else:
            need(saved[1] is None and not resumed and saved_placement == "right" and not dropped,
                 f"Missing saved layout at {where}")
        if prior is not None:
            need((prior != saved) == dropped, f"Unexpected or missing preference write at {where}")
        prior = saved
        point = row["position"]
        if step in ("start", "placed", "reopened"):
            need(point is None and not visible, f"Unexpected input or lingering overlay at {where}")
            continue
        need(geometry(point, 2), f"Invalid hit point at {where}")
        if step == "down":
            need(not visible, f"Overlay visible before press at {where}")
            pointer = target = center(row["title"])
        elif step == "grip":
            target = [pointer[0]+8, pointer[1]]
            need(not visible and inside(row["title"], target), "Unexpected drag origin")
        elif step == "activate":
            need(visible == edge_count, f"No overlay after dragging the grip at {where}")
            target = center(row["scene"])
        else:
            need(visible == edge_count or step == "release" and edge == "cancel", f"Overlay absent at {where}")
            if edge == "cancel":
                target = pointer
                need(not inside(row["scene"], point)
                     and all(not b or not inside(b, point) for b in row["overlay"]), "Cancel inside a drop zone")
            else:
                target = center(row["overlay"][ORDERS.index(edge)])
            if step == "hover":
                hover = point
            else:
                need(point == hover, f"Pointer moved on release at {where}")
        need(all(abs(a-b) < .1 for a, b in zip(point, target)), f"Pointer missed target at {where}")
    return rows[-1]["saved"]


def verify_focus(rows, probe):
    """The first real left drop must still work after a stale release is rejected."""
    verify(rows)
    need([r["focusStep"] for r in probe] ==
         ["down", "grip", "activate", "hover", "blur", "return", "late-up", "unchanged"],
         "Missing or repeated pane focus transition")
    # Validate the held gesture against the same measured geometry as a valid drop.
    verify(rows[:7] + probe[:5] + rows[12:])
    before = rows[6]
    for i, row in enumerate(probe):
        need(row["focused"] is (i != 5) and row["edge"] == "left", "Unexpected pane focus")
        need(all(row[k] == before[k] for k in ("layout", "saved", "modified", "viewport")),
             "Preference changed during the canceled drag")
        if i >= 5:
            need(row["step"] == "placed" and not check_paint(row, "right", row["focusStep"])
                 and row["position"] is None, "Panel moved or overlay survived blur")
        need(("lateAt" in row) == (i == 6), "Unexpected mouse release")
    need(probe[6]["lateAt"] == probe[3]["position"], "Release missed the old drop target")


def parse(log):
    lines = [line for line in log.read_text(errors="replace").splitlines() if line.startswith("MAGS_TOOL_DRAG")]
    need(lines and lines[-1] == "MAGS_TOOL_DRAG_DONE"
         and all(line.startswith("MAGS_TOOL_DRAG ") for line in lines[:-1]), "Tool drag aborted or incomplete")
    return [json.loads(line.removeprefix("MAGS_TOOL_DRAG ")) for line in lines[:-1]]


def digest(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def files(root):
    need(root.name == "Project" and root.resolve(strict=True) == root
         and not any(os.path.lexists(root/name) for name in (".git", "ProjectSettings", "Library/AgentBridge/heartbeat.json"))
         and not any(p.is_symlink() for p in root.rglob("*")), "Changed or linked lab")
    return {str(p.relative_to(root)): digest(p) for p in root.rglob("*")
            if p.is_file() and not p.is_relative_to(root/"Library/Preferences")}


def prepare(out, still):
    need(not os.path.lexists(out), "Use a fresh output")
    need(still.is_file() and not still.is_symlink() and 32 < still.stat().st_size <= 16*1024*1024,
         "Use a bounded local PNG")
    body = still.read_bytes()
    need(body[:8] == b"\x89PNG\r\n\x1a\n" and body[12:16] == b"IHDR" and
         all(1 <= n <= 4096 for n in struct.unpack(">II", body[16:24])), "Unsupported Scene image")
    out.mkdir(mode=0o700)
    root = out/"Project"
    for folder in (root/STILL.parent, root/PREFS, root/"Assets"):
        folder.mkdir(parents=True)
    for marker in (".mags-disposable", ".mags-tool-drag"):
        (root/marker).touch(exist_ok=False)
    with (root/STILL).open("xb") as target:
        target.write(body)
    return root


def launch(args, binary, out, root, phase, *, preserve_shelf=False):
    shelf = root/PREFS/"editor-named-layouts.json"
    shelf_before = digest(shelf) if preserve_shelf and shelf.is_file() else None
    prefs = str(root/"Library/Preferences")
    env = dict(PATH=os.defpath, HOME=str(out), XDG_CONFIG_HOME=prefs, APPDATA=prefs,
               LANG="en_US.UTF-8", MAGS_EDITOR="1", MAGS_EDITOR_LAB=str(root),
               MAGS_DISABLE_STREAM="1", MAGS_CHECK_DRAW="1", MAGS_EDITOR_START="lighting",
               MAGS_CHECK_INPUT="tool-drag", MAGS_TOOL_DRAG_PHASE=phase,
               MAGS_TOOL_DRAG_HOLD=str(args.hold_seconds), GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull)
    if phase == "tabs-pair":
        env["MAGS_EDITOR_START"] = "materials"
    if phase.startswith("tabs-lower"):
        env["MAGS_LAYOUT_PHASE"] = "tools-reopen"
    log = out/f"{phase}.log"
    with log.open("x") as stream:
        app = subprocess.Popen([binary], cwd=out, env=env, stdout=stream, stderr=subprocess.STDOUT)
        try:
            with (out/f"{phase}.pid").open("x") as f:
                f.write(f"{app.pid}\n")
            app.wait(timeout=60)
            need(app.returncode == 0, "Application exited abnormally")
        finally:
            if app.poll() is None:
                app.terminate()
                try:
                    app.wait(timeout=4)
                except subprocess.TimeoutExpired:
                    app.kill()
                    app.wait(timeout=4)
    rows = parse(log)
    if phase in ("tabs", "tabs-pair", "tabs-cold", "tabs-order", "tabs-order-cold", "tabs-keys", "tabs-keys-cold", "tabs-cycle", "tabs-remap", "tabs-pointer", "tabs-pointer-cold", "tabs-cross", "tabs-cross-cold", "tabs-cross-restored", "tabs-cross-keys", "tabs-lower", "tabs-lower-cold", "tabs-lower-restored", "tabs-lower-resize", "tabs-split-edit", "tabs-split-cold", "tabs-split-drop", "tabs-group-edit", "tabs-group-cold", "tabs-group-drop", "tabs-tab-edge", "tabs-tab-edge-cold"):
        return rows
    if phase == "move-blur":
        probe = [json.loads(line.removeprefix("MAGS_DOCK_FOCUS ")) for line in log.read_text().splitlines()
                 if line.startswith("MAGS_DOCK_FOCUS ")]
        verify_focus(rows, probe)
    saved = verify(rows, phase.startswith("reopen"), phase.endswith("narrow"))
    shelf_unchanged = (
        shelf.is_file() and digest(shelf) == shelf_before if shelf_before is not None
        else not os.path.lexists(shelf)
    )
    need((root/ACTIVE).stat().st_size < 16384 and json.loads((root/ACTIVE).read_bytes()) == saved
         and shelf_unchanged, "Final layout or shelf mismatch")
    return rows


def run(args):
    need(1 <= args.hold_seconds <= 12, "Use a 1–12 second capture interval")
    need(not (getattr(args, "tab_order", False) and getattr(args, "tab_keys", False)),
         "Tab order and direct keys each require a fresh output")
    if any(getattr(args, flag, False) for flag in ("tab_order", "tab_keys", "tab_pointer", "tab_cross", "tab_cross_keys", "tab_lower")):
        args.tabs = True
    binary = args.binary.resolve(strict=True)
    with binary.open("rb") as stream, mmap.mmap(stream.fileno(), 0, access=mmap.ACCESS_READ) as image:
        need(all(image.find(k) >= 0 for k in (b"MAGS_TOOL_DRAG_DONE", b".mags-tool-drag",
             b"tool-drag-title", b"tool-drag-scene", b"tool-drag-panel", b"tool-edge-left")),
             "Use the integrated development binary with measured tool dock targets")
        # Optimized binaries may inline short phase comparisons. Check emitted
        # diagnostics here and verify the actual cold runs in tool_tab_order.
        if getattr(args, "tab_keys", False):
            need(all(image.find(k) >= 0 for k in (b"MAGS_TOOL_TAB_FOCUS", b"tool-key-scene",
                 b"Move active tool tab right", b"ctrl-shift-alt-right")), "Missing direct tab key rehearsal")
        if getattr(args, "tab_order", False):
            need(all(image.find(k) >= 0 for k in (b"MAGS_TOOL_TAB_KEY", b"MAGS_TOOL_ORDER_PREVIEW")),
                 "Missing the keyboard tab movement rehearsal")
        if getattr(args, "tabs", False):
            need(all(image.find(k) >= 0 for k in (b"MAGS_TOOL_TAB_KEY", b".mags-tool-tabs",
                 b"tool-edge-center", b"tool-edge-kept", b"layout-open-materials", b"layout-forget-materials")),
                 "Missing the saved-tab rehearsal")
    need(not os.path.lexists(args.output), "Choose a fresh output")
    out = args.output.resolve()
    root = prepare(out, args.still)
    if getattr(args, "tabs", False):
        (root/".mags-tool-tabs").touch(exist_ok=False)
    before = files(root)
    exe = digest(binary)
    blur = getattr(args, "focus_loss", False)
    narrow = getattr(args, "narrow", False)
    need(not narrow or not (blur or args.tabs), "Use a separate narrow replay")
    moved = launch(args, binary, out, root, "move-narrow" if narrow else "move-blur" if blur else "move")
    need(before == files(root) and exe == digest(binary), "Project or binary changed while dragging")
    pref = root/ACTIVE
    prior = (pref.stat().st_mtime_ns, digest(pref))
    with (out/"moves.json").open("x") as receipt:
        json.dump(dict(moves=2 if narrow else 4, canceled=1, observed=len(moved), saved="bottom", activeSHA256=prior[1]), receipt)
    again = launch(args, binary, out, root, "reopen-narrow" if narrow else "reopen")
    need(again[0]["saved"] == moved[-1]["saved"] and prior == (pref.stat().st_mtime_ns, digest(pref))
         and files(root) == before and digest(binary) == exe and digest(root/STILL) == digest(args.still),
         "Relaunch did not restore the same project, layout and build")
    extra = {"heldFocusCancellation": True} if blur else {}
    if getattr(args, "tabs", False):
        import tool_tabs
        extra["center"] = tool_tabs.run(args, binary, out, root, again[0], exe, before)
    with (out/"result.json").open("x") as receipt:
        json.dump(dict(scope="disconnected Lighting with saved Scene", inputSteps=len(moved), freshProcess=True,
                       canceledOutside=True, drops=["top", "bottom"] if narrow else ["left", "top", "right", "bottom"], reopened="bottom",
                       sameToolAndScene=True, unchangedProject=True, binary=exe, activeSHA256=digest(pref), **extra), receipt, indent=2)
    print(f"Passed {2 if narrow else 4} Lighting drops, outside cancellation, saved Scene visibility and a cold restart")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("still", type=Path)
    cli.add_argument("output", type=Path)
    cli.add_argument("--binary", type=Path, required=True)
    cli.add_argument("--hold-seconds", type=int, default=4)
    cli.add_argument("--focus-loss", action="store_true",
                     help="Blur and refocus a held panel before releasing over a former drop target")
    cli.add_argument("--tabs", action="store_true", help="Also rehearse center drops, saved tabs and named restore")
    cli.add_argument("--narrow", action="store_true", help="Use the 850-point stacked layout")
    cli.add_argument("--tab-keys", action="store_true", help="Include --tabs then exercise direct tab shortcuts, wrong focus, menu, Undo and restart")
    cli.add_argument("--tab-cross-keys", action="store_true", help="Preview and transfer a tab through Manage layouts")
    cli.add_argument("--tab-lower", action="store_true", help="Drag to the Lower dock and rehearse restart and named restore")
    cli.add_argument("--tab-cross", action="store_true", help="Move between dock panels and verify named and cold restore")
    cli.add_argument("--tab-pointer", action="store_true", help="Reorder tabs by pointer, reject release after blur and reopen")
    cli.add_argument("--tab-order", action="store_true", help="Include --tabs then move a tab, cancel, undo, reopen and restore")
    run(cli.parse_args())
