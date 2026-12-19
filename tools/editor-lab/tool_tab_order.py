"""Check direct keys or the layout dialog after the real center-tab replay."""
from copy import deepcopy
import json

import tool_drag as base
import tool_tabs as tabs
from tool_drag import center, geometry, inside, need, valid_box

DIALOG = ("ctrl-k", "query", "open")
MOVES = DIALOG + ("tab",)
PHASES = {
    "tabs-order": [
        ("initial", ()),
        ("cancelled", MOVES + ("right", "cancel-tab", "dismiss")),
        ("moved", MOVES + ("left", "move-tab")),
        ("undone", MOVES + ("end", "undo-tab")),
        ("reordered", MOVES + ("right", "move-tab")),
    ],
    "tabs-order-cold": [
        ("initial", ()), ("switch-materials", ()), ("visited", ()),
        ("restored", DIALOG + ("restore",)), ("switch-lighting", ()), ("returned", ()),
    ],
}
DIRECT = {
    "tabs-keys": [
        ("initial", ()), ("first-edge", ("at-start",)),
        ("held", ("held-right",)), ("ime", ("ime-right",)),
        ("text", ("ctrl-k", "text-right", "dismiss-field")),
        ("scene", ("focus-scene", "scene-right", "refocus-tab")),
        ("key-moved", ("key-right",)), ("last-edge", ("at-end",)),
        ("key-back", ("key-left",)), ("menu-moved", ("menu-right",)),
        ("undone", MOVES + ("end", "undo-tab")),
        ("palette-moved", ("ctrl-k", "query-tab", "invoke-tab")),
    ],
    "tabs-keys-cold": [("initial", ()), ("restored", DIALOG + ("restore",))],
}
PREVIEWS = ("left", "right", "end", "cancel-tab", "move-tab", "undo-tab")
CHANGES = ("moved", "undone", "reordered", "restored", "key-moved", "key-back", "menu-moved", "palette-moved")


def check_tabs(row, order, where):
    boxes = row["tabs"]
    need(type(boxes) is list and len(boxes) == 4, "Expected four tab controls")
    right = 0
    for page in order:
        first = 2*tabs.IDS.index(page)
        for index in (first, first+1):
            box = boxes[index]
            need(valid_box(box, *row["viewport"], 7, 8)
                 and inside(row["panel"], center(box)) and not inside(row["scene"], center(box))
                 and box[0]+1 >= right, f"Clipped, obscured or reordered {tabs.MARKS[index]} at {where}")
            right = box[2]


def verify(raw, phase, previous):
    records = [line for line in raw.splitlines() if line.startswith("MAGS_TOOL_")]
    plan = DIRECT if phase in DIRECT else PHASES
    need(phase in plan and records and records[-1] == "MAGS_TOOL_DRAG_DONE", "Incomplete tab move run")
    events = iter(records[:-1])

    def take(prefix):
        line = next(events, "")
        need(line.startswith(prefix + " "), f"Expected exactly one {prefix} here")
        return line[len(prefix)+1:]

    layout = deepcopy(previous["saved"])
    shelf = previous["named"]
    order = layout["tools"][0]["tabs"]
    original = deepcopy(layout)
    original["tools"][0]["tabs"] = tabs.IDS.copy()
    need(shelf == tabs.named(original) and order == (tabs.IDS if phase in ("tabs-order", "tabs-keys") else tabs.IDS[::-1]),
         "Wrong active preset or named pair before launch")
    stamp = previous["modified"]
    page, visit = "lighting", 1
    row = previous
    for step, keys in plan[phase]:
        where = phase + " " + step
        for key in keys:
            if key in ("focus-scene", "refocus-tab"):
                focus = json.loads(take("MAGS_TOOL_TAB_FOCUS"))
                expected = "tool-key-scene" if key == "focus-scene" else tabs.MARKS[0]
                bounds = focus["bounds"]
                need(focus["id"] == expected and valid_box(bounds, *row["viewport"], 10, 8)
                     and geometry(focus["position"], 2)
                     and all(abs(a-b) < .1 for a, b in zip(focus["position"], center(bounds))),
                     f"Stale Scene or tab hit at {where}")
            if key in PREVIEWS:
                preview = json.loads(take("MAGS_TOOL_ORDER_PREVIEW"))
                after = order[::-1] if key in ("cancel-tab", "move-tab", "undo-tab") else order
                need(preview == dict(step=key, before=order, after=after, modified=stamp),
                     f"Wrong menu selection or a preview wrote preferences at {where}")
            need(take("MAGS_TOOL_TAB_KEY") == key, f"Unexpected keyboard input at {where}")
        row = json.loads(take("MAGS_TOOL_DRAG"))
        if step in ("visited", "returned"):
            page = "materials" if step == "visited" else "lighting"
            visit += 1
        if step == "restored":
            restored = shelf["rows"][0]["activeTool"]
            if page != restored:
                page = restored
                visit += 1
        need((row["phase"], row["edge"], row["step"], row["page"]) == (phase, "tabs", step, page)
             and type(row["visit"]) is int and row["visit"] == visit, f"Wrong tool or visit at {where}")
        if step in CHANGES:
            order.reverse()
            tabs.expect_front(layout, page)
        changed = row["modified"] != stamp
        need(type(row["modified"]) is str and row["modified"].isdigit()
             and changed == (step in CHANGES), f"Missing or unexpected preference write at {where}")
        stamp = row["modified"]
        need(row["layout"] == row["saved"] == layout and row["named"] == shelf,
             f"Tool order, split, saved state or named shelf changed at {where}")
        base.check_layout(layout, "bottom", where)
        need(base.check_paint(row, "bottom", where, page.title()) == 0
             and row["center"] is None and row["kept"] is None, f"Covered Scene at {where}")
        check_tabs(row, order, where)
        hit = tabs.HITS.get(step)
        if hit is None:
            need("id" not in row and row["position"] is None, f"Unexpected pointer action at {where}")
        else:
            target = center(row["tabs"][hit])
            need(row.get("id") == tabs.MARKS[hit] and geometry(row["position"], 2)
                 and all(abs(a-b) < .1 for a, b in zip(target, row["position"])), f"Stale tab hit at {where}")
    need(next(events, None) is None, "Extra layout or navigation input")
    return row


def run(args, binary, out, root, previous, exe, before, direct=False):
    shelf = root/tabs.SHELF
    sealed = (base.digest(shelf), shelf.stat().st_mtime_ns)
    plan = DIRECT if direct else PHASES
    for phase in plan:
        base.launch(args, binary, out, root, phase)
        previous = verify((out/f"{phase}.log").read_text(errors="replace"), phase, previous)
        need(base.files(root) == before and base.digest(binary) == exe
             and base.digest(root/base.STILL) == base.digest(args.still), "Source, binary or lab changed")
        need((base.digest(shelf), shelf.stat().st_mtime_ns) == sealed, "Named shelf was rewritten")
        active = root/base.ACTIVE
        need(active.stat().st_size < 16_384 and json.loads(active.read_bytes()) == previous["saved"]
             and str(active.stat().st_mtime_ns) == previous["modified"], "Last placement changed at exit")
    if direct:
        print("Verified tool tab shortcuts, focus and boundaries, menu, palette, layout Undo and cold restart")
        return dict(steps=sum(map(len, DIRECT.values())),
                    actions=sum(len(keys) for phase in DIRECT.values() for _, keys in phase),
                    disabled=["first", "last", "held", "character input", "palette text", "Scene"],
                    menu=True, palette=True, layoutUndo=True, coldOrder=tabs.IDS[::-1],
                    restoredOrder=tabs.IDS, sceneVisible=True)
    print("Verified preview, cancellation, layout Undo, cold tab order, named restore and visible Scene")
    return dict(steps=sum(map(len, PHASES.values())), keys=sum(len(keys) for phase in PHASES.values()
                for _, keys in phase), cancelled=True, layoutUndo=True, coldOrder=tabs.IDS[::-1],
                restoredOrder=tabs.IDS, sceneVisible=True)
