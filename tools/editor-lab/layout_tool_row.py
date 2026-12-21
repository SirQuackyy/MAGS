"""Validate placement and routing for two distinct tool pages on one saved Studio layout."""
from tool_drag import center, geometry, inside, need, valid_box

SAVE = ("ctrl-k layouts enter tab end up up-to-keep-tab up escape escape tool-assets-toggle ctrl-shift-c "
        "ctrl-f asset-query escape ctrl-5 ctrl-k layouts enter draft enter finish").split()
REOPEN = ("ctrl-5 ctrl-shift-c tool-assets-toggle ctrl-k layouts enter tab end up up up-to-keep-tab up enter "
          "ctrl-k layouts enter tab end enter ctrl-k layouts enter enter finish").split()
CHOICES = ["Window(Hierarchy, true)", "Window(GamePreview, true)", "Window(ScenePreview, true)"]
MENU = {
    "tools-save": {**dict(enumerate(CHOICES, 4)), 7: "KeepTab(Lighting, true)", 8: "ToolAssets(true)"},
    "tools-reopen": {7: CHOICES[0], 8: "Undo", 9: CHOICES[1], 10: CHOICES[2], 11: "KeepTab(Materials, true)",
                     12: "ToolAssets(true)", 17: CHOICES[0], 18: "Undo"},
}
MAIN = {"tools-save": {0, 10, 11, 12, 15, 16, 21}, "tools-reopen": {0, 1, 2, 3, 13, 19, 23}}
WRITE = {"tools-save": {11}, "tools-reopen": {3, 13, 19, 23}}


def painted(r):
    item = r["assets"]
    page, scene, button, lower = (item[k] for k in ("page", "scene", "button", "lower"))
    need(geometry(r["viewport"], 2), "Missing viewport")
    w, h = r["viewport"]
    need(abs(w-1310) < 2 and abs(h-860) < 2, "Wrong lab viewport")
    need(all(valid_box(box,w,h,170,130) for box in (page, scene))
         and valid_box(button,w,h,12,12) and inside(page,center(button)), "Clipped tool, Scene or row toggle")
    need(scene[2] <= page[0]+1 and abs(scene[1]-page[1]) < 2, "Scene no longer beside the tool")
    if item["open"]:
        need(valid_box(lower,w,h,100,135) and lower[0] <= 1 and lower[2] >= w-1
             and max(page[3],scene[3]) < lower[1] and abs(page[3]-lower[1]+5) < 2
             and abs(lower[3]-lower[1]-h*item["bottom"]) <= 2, "Project row hidden, clipped or overlaid")
    else:
        need(lower is None and page[3] >= h-27, "Hidden row still consumes space")
    if r["step"] == "tool-assets-toggle":
        need(geometry(r.get("hit"), 2) and all(abs(a-b) < .1 for a, b in zip(r["hit"],center(button))),
             "Stale or wrong row toggle")
    else:
        need("hit" not in r, "Unrequested click")


def verify(rows,phase,previous=None):
    first = phase == "tools-save"
    steps = SAVE if first else REOPEN
    tool = "lighting" if first else "materials"
    need(phase in MENU and len(rows)==len(steps) and first == (previous is None), "Wrong tool phase or count")
    prior = previous
    for i,(r,step) in enumerate(zip(rows,steps)):
        item = r["assets"]
        active = i >= 11 if first else i in (0,1,2,23) or 13 <= i <= 18
        console = 12 <= i <= 15 if first else 2 <= i < 23
        saved_console = not first and 3 <= i < 23
        focus = ("main" if i in MAIN[phase] else "filter" if first and i in (13,14)
                 else "menu" if i in MENU[phase] else "palette" if steps[i-1] in ("ctrl-k","layouts") else "name")
        need(r["step"] == item["step"] == step and r["phase"] == phase and r["index"] == i
             and r["active"] is True and r["mode"] == "Studio" and r["floating"] == 0
             and r["error"] is None and r["unsaved"] is False and r["move"] == MENU[phase].get(i)
             and r["focus"] == focus and r["remove"] is None, f"Unconfirmed input at {phase} {i}")
        need(item["tool"] == tool and item["open"] is active and item["console"] is console
             and all(t in item["still"] for t in ("Saved capture","Offline","Read-only"))
             and geometry([item["bottom"]],1) and abs(item["bottom"]-.30) < .0001,
             f"Tool, Scene or lower pane mismatch at {phase} {i}")
        need(item["filter"] == ({13:"",14:"Pier"}.get(i) if first else None), "Wrong filter text or dismissal")
        if (first and 12 <= i <= 16) or (not first and i in (1,2)):
            need(item["ownsRow"] is True, "Owner changed after lower shortcut")
        if not active:
            need(item["ownsRow"] is False, "Hidden Project panel intercepts input")
        if focus in ("main","filter"):
            painted(r)
        saved,stamp = item["saved"],item["modified"]
        if saved is None:
            need(first and i < 11 and stamp is None,"Missing Studio layout")
        else:
            need(saved["active"] == "Studio" and saved.get("toolAssets",False) is active
                 and "wideAssets" not in saved
                 and saved.get("consoleFront", [False]*3) == [saved_console, False, False]
                 and type(stamp) is str and stamp.isdigit(),
                 "Wrong saved placement")
        if prior is not None:
            need((stamp!=prior["modified"]) == (i in WRITE[phase]), "Unrequested or missing save")
            if prior["saved"] is not None:
                expected = dict(prior["saved"])
                expected.pop("toolAssets",None)
                if active:
                    expected["toolAssets"] = True
                expected.pop("consoleFront", None)
                if saved_console:
                    expected["consoleFront"] = [True, False, False]
                need(saved==expected, "Unrelated preferences changed")
        prior=item
    if first:
        need(rows[20]["name"]=="Panorama","New preset name missing")
    else:
        need(rows[22]["selected"]==0 and rows[22]["n"]==1 and prior["saved"]==previous["saved"],
             "Wrong saved layout after Undo and restore")
    return prior
