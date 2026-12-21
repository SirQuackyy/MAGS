"""Strict optional center-tab verification for tool_drag.py --tabs."""
from copy import deepcopy
import json
import os

import tool_drag as base
from tool_drag import center, geometry, inside, need, valid_box

IDS = ["lighting", "materials"]
MARKS = ["layout-open-lighting", "layout-forget-lighting", "layout-open-materials", "layout-forget-materials"]
HITS = {"switch-lighting": 0, "switch-materials": 2, "remove-materials": 3}
DRAG = ("down", "grip", "activate", "hover", "release", "placed")
KEYS = {"tabs": [], "tabs-pair": ["ctrl-k", "query", "open", "name", "save"],
        "tabs-cold": ["ctrl-k", "query", "open", "restore"]}
SHELF = base.PREFS / "editor-named-layouts.json"


def script(phase):
    initial = [("tabs", "initial")]
    pin = [("center", s) for s in DRAG]
    if phase == "tabs":
        return initial + pin + [("duplicate", s) for s in DRAG]
    if phase == "tabs-pair":
        return initial + pin + [("tabs", s) for s in ("switch-lighting", "visited", "switch-materials",
                                                        "returned", "saved")]
    need(phase == "tabs-cold", "Unknown center phase")
    return initial + [("tabs", s) for s in ("remove-materials", "removed", "restored", "switch-lighting", "visited")]


def expect_front(layout, tool):
    ids = layout["tools"][0].get("tabs", [])
    if tool in ids[1:]:
        layout["frontTabs"] = [[tool] + [None]*6, [None]*7, [None]*7]
    else:
        layout.pop("frontTabs", None)


def named(layout):
    return dict(version=1, rows=[dict(name="Art desk", mode="Studio", activeTool="materials", ratios=layout["ratios"][0],
                tool=layout["tools"][0], swapped=layout["swapped"][0], stacked=layout["stacked"][0],
                windows=layout["windows"][0], frontTabs=["materials"] + [None]*6)])


def check_restored_front(row, shelf):
    need(row["frontTabs"] == shelf["rows"][0]["frontTabs"],
         "Named restore did not restore the front tabs")


def marks(row, ids, where):
    w, h = row["viewport"]
    hits = row["tabs"]
    need(len(hits) == 4, f"Wrong hit counter at {where}")
    right = 0
    for i, box in enumerate(hits):
        if IDS[i//2] not in ids:
            need(box is None, f"Retired tab is still clickable at {where}")
        else:
            need(valid_box(box, w, h, 7, 8) and inside(row["panel"], center(box))
                 and not inside(row["scene"], center(box)) and box[0]+1 >= right,
                 f"Misplaced or reordered {MARKS[i]} at {where}")
            right = box[2]


def verify(phase, rows, previous, keys):
    steps = script(phase)
    need(len(rows) == len(steps) and keys == KEYS[phase], "Missing, doubled or out-of-order center inputs")
    prior = (previous["saved"], previous["modified"])
    ids = list(previous["saved"]["tools"][0].get("tabs", []))
    need(ids == IDS[:list(KEYS).index(phase)], "Wrong input preset")
    stable = deepcopy(previous["saved"])
    stable["tools"][0].pop("tabs", None)
    shelf = previous.get("named")
    page = "materials" if phase == "tabs-pair" else "lighting"
    visit = 1
    for row, (edge, step) in zip(rows, steps):
        where = f"{phase} {edge} {step}"
        need((row["phase"], row["edge"], row["step"]) == (phase, edge, step), f"Reordered input at {where}")
        if step in ("visited", "returned", "restored"):
            page = "lighting" if page == "materials" else "materials"
            visit += 1
        need(row["page"] == page and type(row["visit"]) is int and row["visit"] == visit,
             f"Stale tab context at {where}")
        add = edge == "center" and step == "placed"
        if add:
            ids.append(page)
        if step == "removed":
            ids.remove("materials")
        if step == "restored":
            ids.append("materials")
        need(ids == IDS[:len(ids)], f"Repeated or reordered tab at {where}")
        visible = base.check_paint(row, "bottom", where, page.title())
        base.check_layout(row["layout"], "bottom", where)
        marks(row, ids, where)
        layout = deepcopy(stable)
        if ids:
            layout["tools"][0]["tabs"] = list(ids)
        expect_front(layout, "materials")
        if step == "saved":
            shelf = named(layout)
        if step in ("saved", "restored"):
            check_restored_front(row, shelf)
        need(row["named"] == shelf and row["layout"] == row["saved"] == layout,
             f"Unexpected change to the layout, saved IDs or shelf at {where}")
        stamp = row["modified"]
        changed = add or step in ("removed", "restored")
        need(isinstance(stamp, str) and stamp.isdigit() and (prior[1] != stamp) == changed,
             f"Early, duplicate or missing write at {where}")
        prior = (layout, stamp)
        on = step in ("activate", "hover", "release")
        need(visible == (4 if on else 0), f"Wrong overlay at {where}")
        active, kept = row["center"], row["kept"]
        if on:
            box = active if edge == "center" else kept
            left, right, above, below = row["overlay"]
            need((kept if edge == "center" else active) is None
                 and valid_box(box, *row["viewport"], 12, 10)
                 and left[2] <= box[0]+1 and box[2] <= right[0]+1 and above[3] <= box[1]+1
                 and box[3] <= below[1]+1 and not inside(row["panel"], center(box)),
                 f"Center did not match the enabled or kept target at {where}")
        else:
            need(active is None and kept is None, f"Stale target at {where}")
        desired = None
        if step in HITS:
            index = HITS[step]
            need(row["id"] == MARKS[index], f"Wrong tab ID at {where}")
            desired = center(row["tabs"][index])
        else:
            need("id" not in row, f"Unexpected extra click at {where}")
        if step == "down":
            press = desired = center(row["title"])
        elif step == "grip":
            desired = [press[0]+8, press[1]]
            need(inside(row["title"], desired), "Grip moved")
        elif step == "activate":
            desired = center(row["scene"])
        elif step in ("hover", "release"):
            desired = center(box)
            if step == "hover":
                hover = desired
            else:
                need(desired == hover, "Release moved after hover")
        pos = row["position"]
        need(pos is None if desired is None else geometry(pos, 2) and
             all(abs(a-b) < .1 for a, b in zip(pos, desired)), f"Missed or extra pointer input at {where}")
    return rows[-1]


def read_keys(phase, raw):
    """Reject an out-of-place dialog even if the final shelf looks correct."""
    fence = {"tabs": None, "tabs-pair": "returned", "tabs-cold": "removed"}[phase]
    prior = None
    seen = []
    for line in raw.splitlines():
        if line.startswith("MAGS_TOOL_DRAG "):
            prior = json.loads(line.removeprefix("MAGS_TOOL_DRAG "))["step"]
        elif line.startswith("MAGS_TOOL_TAB_KEY"):
            need(fence and prior == fence, "Layout dialog outside its saved tab context")
            seen.append(line.removeprefix("MAGS_TOOL_TAB_KEY "))
    need(seen == KEYS[phase], "Missing or repeated layout inputs")
    return seen


def run(args, binary, out, root, previous, exe, before):
    count = 0
    for phase in KEYS:
        rows = base.launch(args, binary, out, root, phase)
        log = (out/f"{phase}.log").read_text(errors="replace")
        if phase == "tabs-cold":
            fronts = [json.loads(line.split(" ", 1)[1]) for line in log.splitlines()
                      if line.startswith("MAGS_COLD_FRONTS ")]
            need(fronts == [["materials"] + [None]*6], "Cold launch lost the pinned Materials page")
        keys = read_keys(phase, log)
        previous = verify(phase, rows, previous, keys)
        count += len(rows)
        need(base.files(root) == before and base.digest(binary) == exe and
             base.digest(root/base.STILL) == base.digest(args.still), "Lab identity or source changed")
        active = root/base.ACTIVE
        need(active.stat().st_size < 16_384 and json.loads(active.read_bytes()) == previous["saved"]
             and str(active.stat().st_mtime_ns) == previous["modified"], "Active preferences changed after close")
        shelf = root/SHELF
        need(not os.path.lexists(shelf) if phase == "tabs" else shelf.stat().st_size < 16_384 and
             json.loads(shelf.read_bytes()) == previous["named"], "Wrong named layout after exit")
    print("Passed two center drops, duplicate rejection, saved-tab routing and named layout restoration")
    result = dict(steps=count, keys=sum(map(len, KEYS.values())), tabs=IDS, placement="bottom",
                  rejectedDuplicate=True, coldReopen=True, restored="Art desk", restoredActiveTool="materials", namedSHA256=base.digest(root/SHELF))
    if getattr(args, "tab_keys", False):
        import tool_tab_order
        result["direct"] = tool_tab_order.run(args, binary, out, root, previous, exe, before, direct=True)
    if getattr(args, "tab_order", False):
        import tool_tab_order
        result["order"] = tool_tab_order.run(args, binary, out, root, previous, exe, before)
    if getattr(args, "tab_pointer", False):
        result["pointer"] = pointer_reorder(args, binary, out, root, previous, exe, before)
    if getattr(args, "tab_cross", False):
        result["cross"] = pointer_reorder(args, binary, out, root, previous, exe, before, cross=True)
    if getattr(args, "tab_lower", False):
        result["lower"] = pointer_reorder(args, binary, out, root, previous, exe, before, cross=True, lower=True)
    if getattr(args, "tab_cross_keys", False):
        result["crossKeys"] = keyboard_transfer(args, binary, out, root, previous, exe, before)
    return result


def keyboard_transfer(args, binary, out, root, previous, exe, before):
    phase = "tabs-cross-keys"
    rows = base.launch(args, binary, out, root, phase)
    need([row["step"] for row in rows] == ["initial", "transfer-canceled", "transferred"],
         "Missing native keyboard transfer stages")
    before_layout = previous["saved"]
    after_layout = deepcopy(before_layout)
    after_layout["tools"][0]["tabs"] = ["materials"]
    after_layout["tools"][0]["contextTabs"] = ["lighting"]
    expect_front(after_layout, "lighting")
    prefix = "MAGS_TOOL_TRANSFER_PREVIEW "
    previews = [json.loads(line.removeprefix(prefix))
                for line in (out/f"{phase}.log").read_text().splitlines() if line.startswith(prefix)]
    need([row["step"] for row in previews] == ["cancel-transfer", "apply-transfer"],
         "Missing or repeated transfer preview")
    for row in previews:
        need(row["change"] == dict(before=before_layout["tools"][0], after=after_layout["tools"][0]),
             "Transfer preview does not match the destination")
    for i, row in enumerate(rows):
        need(row["saved"] == row["layout"] == (after_layout if i == 2 else before_layout),
             "Unexpected write during keyboard transfer")
        need((row["modified"] != previous["modified"]) == (i == 2), "Unexpected save at keyboard transfer")
        base.check_paint(row, "bottom", phase, tool_in_context=i == 2)
    cold = base.launch(args, binary, out, root, "tabs-cross-cold")
    need(len(cold) == 1 and cold[0]["saved"] == after_layout and cold[0]["modified"] == rows[-1]["modified"],
         "Keyboard transfer did not reopen unchanged")
    verify_paired_preview((out/"tabs-cross-cold.log").read_text(), root/base.ACTIVE, after_layout, rows[-1]["modified"])
    restored = base.launch(args, binary, out, root, "tabs-cross-restored")
    need([row["step"] for row in restored] == ["initial", "restored"]
         and restored[-1]["saved"] == before_layout and restored[-1]["named"] == previous["named"]
         and restored[-1]["page"] == previous["named"]["rows"][0]["activeTool"],
         "Keyboard restore changed the saved layout")
    check_restored_front(restored[-1], previous["named"])
    need(base.files(root) == before and base.digest(binary) == exe, "Project or build changed")
    print("Passed keyboard transfer preview, cancellation, apply, restart and named restore")
    return dict(canceled=True, applied=True, coldReopen=True, namedRestore=True)


def verify_paired_preview(log, active, saved, modified):
    # The native replay checks both pane bounds, clicks Hide preview and
    # checks the active tool and window before it can report DONE.
    stages = [line for line in log.splitlines()
              if line.startswith(("MAGS_PAIRED_PREVIEW", "MAGS_TOOL_DRAG"))]
    need(len(stages) == 3 and stages[0].startswith("MAGS_TOOL_DRAG ")
         and stages[1:] == ["MAGS_PAIRED_PREVIEW opening", "MAGS_TOOL_DRAG_DONE"],
         "Missing, duplicate or interrupted paired preview")
    need(active.is_file() and not active.is_symlink() and active.stat().st_size < 16_384
         and str(active.stat().st_mtime_ns) == modified and json.loads(active.read_bytes()) == saved,
         "Preview changed the active layout")


def pointer_reorder(args, binary, out, root, previous, exe, before, cross=False, lower=False):
    name = "tabs-lower" if lower else "tabs-cross" if cross else "tabs-pointer"
    phases = {name: "down grip hover blur refocus late-release unchanged down grip hover commit reordered",
              f"{name}-cold": "cold"}
    old = previous["saved"]
    start = previous["modified"]
    destination = "lowerTabs" if lower else "contextTabs"
    for phase, expected in phases.items():
        rows = base.launch(args, binary, out, root, phase)
        prefix = "MAGS_TOOL_POINTER "
        events = [json.loads(line.removeprefix(prefix))
                  for line in (out/f"{phase}.log").read_text().splitlines() if line.startswith(prefix)]
        need([row["step"] for row in events] == expected.split() and len(rows) == len(events),
             "Missing pointer drag observations")
        if lower and phase == name:
            active = events[0]["modified"]
            need(active != start, "Enabling the lower row did not persist")
            start = active
        for row, event in zip(rows, events):
            reordered = event["step"] in ("reordered", "cold")
            layout = deepcopy(old)
            if lower:
                layout["toolAssets"] = True
            if reordered:
                layout["tools"][0]["tabs"] = ["materials"] if cross else list(reversed(IDS))
                if cross:
                    layout["tools"][0][destination] = ["lighting"]
            if lower or reordered:
                expect_front(layout, "lighting")
            need(row["layout"] == row["saved"] == event["layout"] == layout, "Unexpected layout write")
            need(event["tabs"] == layout["tools"][0]["tabs"], "Changed tab order")
            need((event["modified"] != start) == reordered, "Unexpected save during drag")
            base.check_paint(row, "bottom", phase, tool_in_context=cross and reordered)
        final = events[-1]
        if phase == name:
            committed = final["modified"]
        else:
            need(final["modified"] == committed, "Restart rewrote tab order")
            if phase == "tabs-cross-cold":
                verify_paired_preview((out/f"{phase}.log").read_text(), root/base.ACTIVE, final["layout"], committed)
        need(base.files(root) == before and base.digest(binary) == exe, "Project or executable changed")
    if cross:
        restored = base.launch(args, binary, out, root, f"{name}-restored")
        need([row["step"] for row in restored] == ["initial", "restored"], "Incomplete named restore")
        need(restored[0]["saved"] == final["layout"] and restored[-1]["saved"] == old,
             "Named restore lost or rewrote a dock group")
        need(restored[-1]["named"] == previous["named"] and base.files(root) == before
             and restored[-1]["page"] == previous["named"]["rows"][0]["activeTool"],
             "Named restore changed its source or the project")
        check_restored_front(restored[-1], previous["named"])
        print("Passed cross-panel drag, stale release, cold reopen and named restore")
        group = "lower" if lower else "context"
        return dict(tool=final["tabs"], rejectedLateRelease=True, coldReopen=True, namedRestore=True,
                    **{group: final["layout"]["tools"][0][destination]},
                    **({} if lower else {"pairedPreview": "materials"}))
    print("Passed tab drag, stale release after blur, and restart")
    return dict(order=final["tabs"], rejectedLateRelease=True, coldReopen=True)
