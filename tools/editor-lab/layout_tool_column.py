"""Independent checks for side-tool Project placement and width fallback."""
from copy import deepcopy

from tool_drag import center, geometry, inside, need, valid_box

SAVE = ("ctrl-shift-alt-j tool-assets-toggle ctrl-shift-alt-j ctrl-shift-c ctrl-f ctrl-shift-alt-j "
        "asset-query escape ctrl-5 column-narrow column-wide tool-column-toggle ctrl-shift-alt-j "
        "ctrl-k layouts enter draft enter finish").split()
REOPEN = ("ctrl-5 ctrl-shift-c ctrl-k layouts enter tab end up up-to-keep-tab up up escape escape ctrl-k layouts "
          "enter tab down down down down down enter ctrl-k layouts enter tab end enter tool-column-toggle "
          "ctrl-k layouts enter enter finish").split()
START = "Window(Hierarchy, true)"
MENU = {
    "tools-column-save": {},
    "tools-column-reopen": {
        6: START, 7: "Window(GamePreview, true)", 8: "Window(ScenePreview, true)",
        9: "KeepTab(Materials, true)", 10: "ToolAssets(false)", 11: "ToolColumn(false)",
        17: START, 18: "Window(Inspector, true)", 19: "Window(Assets, true)", 20: "Tool(true)",
        21: "Stack(true)", 22: "LeadingTool(false)", 27: START, 28: "Undo",
    },
}
WRITE = {"tools-column-save": {2, 3, 12, 13}, "tools-column-reopen": {23, 29, 30, 34}}
MAIN = {"tools-column-save": {*range(5), *range(8, 14), 18}, "tools-column-reopen": {0, 1, 2, 13, 23, 29, 30, 34}}


def painted(row, width, column, leading):
    item = row["assets"]
    page, scene, context, lower = (item[key] for key in ("page", "scene", "context", "lower"))
    button, control = item["button"], item["control"]
    w, h = row["viewport"]
    need(all(valid_box(box, w, h, 220, 140) for box in (page, scene, context))
         and valid_box(button, w, h, 12, 12) and inside(page, center(button)),
         "Missing tool, Scene, context or Project toggle")
    need(abs(context[0]-scene[0]) < 2 and abs(context[2]-scene[2]) < 2 and abs(context[1]-scene[1]) < 2
         and abs(context[1]-page[1]) < 2 and scene[3]+85 < context[3], "Scene or details hidden")
    left, right = (page, context) if leading else (context, page)
    need(abs(left[2]+5-right[0]) < 2 and abs(page[2]-page[0]-width*.5) < 2,
         "Tool changed side, splitter or width")
    if item["open"]:
        need(valid_box(lower, w, h, 510, 135) and lower[3] >= h-30 and abs(page[3]+5-lower[1]) < 2
             and abs(lower[3]-lower[1]-h*item["bottom"]) < 2
             and valid_box(control, w, h, 12, 12)
             and inside(lower, control[:2]) and inside(lower, control[2:]), "Missing lower pane or control")
        if column:
            need(abs(page[0]-lower[0]) < 2 and abs(page[2]-lower[2]) < 2
                 and abs(lower[3]-context[3]) < 2 and page[2]-page[0] >= 580,
                 "Project did not stay below the side tool with full-height Scene")
        else:
            need(lower[0] <= 1 and lower[2] >= w-1 and abs(context[3]-page[3]) < 2,
                 "Shared row failed to span the window")
    else:
        need(lower is None and control is None and page[3] >= h-30 and context[3] >= h-30,
             "Hidden row still occupies space")
    hit = {"tool-assets-toggle": button, "tool-column-toggle": control}.get(row["step"])
    if hit is not None:
        need(geometry(row.get("hit"), 2) and all(abs(a-b) < .1 for a, b in zip(row["hit"], center(hit))),
             "Wrong target for a placement click")
    else:
        need("hit" not in row, "Unrequested pointer input")


def verify(rows, phase, previous=None):
    first = phase == "tools-column-save"
    steps = SAVE if first else REOPEN
    tool = "lighting" if first else "materials"
    need(phase in MENU and len(rows) == len(steps) and first == (previous is None), "Wrong column phase or count")
    prior = previous
    for i, (row, step) in enumerate(zip(rows, steps)):
        label = f"{phase} {i}"
        item = row["assets"]
        active = not first or i >= 2
        preferred = (i >= 3 and i != 12) if first else not 30 <= i <= 33
        leading = not first and 23 <= i <= 28
        width = 1080 if first and i == 10 else 1310
        column = preferred and width == 1310
        console = 4 <= i <= 8 if first else 2 <= i < 29
        saved_console = not first and 23 <= i < 29
        focus = ("main" if i in MAIN[phase] else "filter" if first and i in (5, 6, 7)
                 else "menu" if i in MENU[phase] else "palette" if steps[i-1] in ("ctrl-k", "layouts") else "name")
        need(row["step"] == item["step"] == step and row["phase"] == phase and row["index"] == i
             and row["active"] is True and row["mode"] == "Studio" and row["floating"] == 0
             and row["error"] is None and row["unsaved"] is False and row["move"] == MENU[phase].get(i)
             and row["focus"] == focus and row["remove"] is None and row["below"] is False,
             f"Unexpected command or keyboard owner at {label}")
        need(item["tool"] == tool and item["open"] is active and item["console"] is console
             and item["preference"] is preferred and item["column"] is column and item["leading"] is leading
             and isinstance(item["still"], str) and all(t in item["still"] for t in ("Saved capture", "Offline", "Read-only"))
             and geometry([item["bottom"]], 1) and abs(item["bottom"]-.30) < .0001,
             f"Unexpected placement, tool, saved Scene or ratio at {label}")
        need(geometry(row["viewport"], 2) and abs(row["viewport"][0]-width) < 2
             and abs(row["viewport"][1]-860) < 2, f"Missing physical width change at {label}")
        need(item["filter"] == ({5: "", 6: "", 7: "Pier"}.get(i) if first else None),
             f"Filter state changed at {label}")
        if (first and 4 <= i <= 13) or (not first and i in (1, 2)):
            need(item["ownsRow"] is True, f"Lost lower panel ownership at {label}")
        if not active:
            need(item["ownsRow"] is False, f"Hidden row stole input at {label}")
        if focus in ("main", "filter"):
            painted(row, width, column, leading)
        else:
            need("hit" not in row, f"Click during keyboard preview at {label}")

        saved, stamp = item["saved"], item["modified"]
        if active:
            need(isinstance(saved, dict) and saved["active"] == "Studio" and saved.get("toolAssets") is True
                 and saved.get("projectUnderTool", False) is preferred and "wideAssets" not in saved
                 and saved["tools"][0].get("leading", False) is leading and saved["tools"][0]["below"] is False
                 and abs(saved["tools"][0]["side_fraction"]-.5) < .0001
                 and saved.get("consoleFront", [False]*3) == [saved_console, False, False]
                 and type(stamp) is str and stamp.isdigit(), f"Saved placement lost at {label}")
        else:
            need(saved is None and stamp is None, f"Hidden shortcut wrote preferences at {label}")
        if prior is not None:
            need((stamp != prior["modified"]) == (i in WRITE[phase]), f"Unexpected write or missed save at {label}")
            if prior["saved"] is not None:
                expected = deepcopy(prior["saved"])
                expected.pop("projectUnderTool", None)
                if preferred:
                    expected["projectUnderTool"] = True
                expected["tools"][0].pop("leading", None)
                if leading:
                    expected["tools"][0]["leading"] = True
                expected.pop("consoleFront", None)
                if saved_console:
                    expected["consoleFront"] = [True, False, False]
                need(saved == expected, f"Unrelated setting changed at {label}")
        prior = item
    if first:
        need(rows[17]["name"] == "Panorama", "Wrong saved layout name")
        for i in (9, 11):
            need(rows[i]["assets"]["context"] == rows[3]["assets"]["context"],
                 "Wide Scene did not recover its exact rectangle")
    else:
        need(rows[33]["selected"] == 0 and rows[33]["n"] == 1
             and prior["saved"] == previous["saved"] and prior["context"] == previous["context"],
             "Restore lost the original Scene placement")
    return prior
