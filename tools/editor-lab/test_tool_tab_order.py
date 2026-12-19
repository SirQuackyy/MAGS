"""Offline control, hit geometry and persistence tests. Does not launch MAGS."""
from copy import deepcopy
import json
import unittest

import tool_tab_order as order
from test_tool_tabs import make, verify


def fixture():
    prior = verify(*make())
    current = deepcopy(prior)
    normal = ["lighting", "materials"]
    swapped = ["materials", "lighting"]
    hits = deepcopy(prior["tabs"])
    logs = {}
    for cold in (False, True):
        phase = "tabs-order-cold" if cold else "tabs-order"
        lines = []
        visit = 1
        page = "lighting"

        def event(step, change=False, hit=None):
            if change:
                current["modified"] = str(int(current["modified"]) + 1)
                for name in ("layout", "saved"):
                    current[name]["tools"][0]["tabs"].reverse()
                    if step == "restored" or current[name]["tools"][0]["tabs"][0] == "materials":
                        active = "materials" if step == "restored" else "lighting"
                        current[name]["frontTabs"] = [[active] + [None]*6, [None]*7, [None]*7]
                    else:
                        current[name].pop("frontTabs", None)
            row = deepcopy(current)
            row.update(phase=phase, edge="tabs", step=step, visit=visit, page=page, tool=page.title(),
                       tabs=hits if row["layout"]["tools"][0]["tabs"] == normal else hits[2:]+hits[:2],
                       position=None)
            if hit is not None:
                row["id"] = order.tabs.MARKS[hit]
                row["position"] = order.center(row["tabs"][hit])
            lines.append("MAGS_TOOL_DRAG " + json.dumps(row))

        def key(step, target=None):
            if target is not None:
                preview = dict(step=step, before=current["layout"]["tools"][0]["tabs"],
                               after=target, modified=current["modified"])
                lines.append("MAGS_TOOL_ORDER_PREVIEW " + json.dumps(preview))
            lines.append("MAGS_TOOL_TAB_KEY " + step)

        def open_dialog():
            for step in ("ctrl-k", "query", "open"):
                key(step)

        event("initial")
        if cold:
            event("switch-materials", hit=2)
            visit, page = 2, "materials"
            event("visited")
            open_dialog()
            key("restore")
            event("restored", True)
            event("switch-lighting", hit=0)
            visit, page = 3, "lighting"
            event("returned")
        else:
            for step, select, action in (("cancelled", "right", "cancel-tab"), ("moved", "left", "move-tab"),
                                         ("undone", "end", "undo-tab"), ("reordered", "right", "move-tab")):
                open_dialog()
                key("tab")
                key(select, swapped if action == "undo-tab" else normal)
                key(action, normal if action == "undo-tab" else swapped)
                if step == "cancelled":
                    key("dismiss")
                event(step, step != "cancelled")
        logs[phase] = "\n".join(lines + ["MAGS_TOOL_DRAG_DONE"])
    return prior, logs


def patch(raw, step, change):
    lines = raw.splitlines()
    for i, line in enumerate(lines):
        if not line.startswith(("MAGS_TOOL_DRAG ", "MAGS_TOOL_ORDER_PREVIEW ")):
            continue
        tag, data = line.split(" ", 1)
        row = json.loads(data)
        if row["step"] == step:
            change(row)
            lines[i] = tag + " " + json.dumps(row)
            return "\n".join(lines)
    raise AssertionError("Missing test step")


class ToolTabOrder(unittest.TestCase):
    def setUp(self):
        self.previous, logs = fixture()
        self.first = logs["tabs-order"]
        self.cold = logs["tabs-order-cold"]
        self.moved = order.verify(self.first, "tabs-order", self.previous)

    def test_move_undo_reopen_and_named_restore_preserve_scene_and_routes(self):
        self.assertEqual(self.moved["page"], "lighting")
        self.assertEqual(self.moved["saved"]["tools"][0]["tabs"], ["materials", "lighting"])
        restored = order.verify(self.cold, "tabs-order-cold", self.moved)
        self.assertEqual(restored["layout"], self.previous["layout"])
        self.assertEqual(restored["page"], "lighting")
        self.assertEqual(restored["visit"], 3)
        self.assertEqual(self.first.count("MAGS_TOOL_ORDER_PREVIEW "), 8)
        self.assertEqual((self.first+self.cold).count("MAGS_TOOL_TAB_KEY "), 29)

    def test_refuse_missing_duplicate_or_unexpected_decisions(self):
        for command in ["left", "right", "cancel-tab", "move-tab", "end", "undo-tab", "dismiss"]:
            line = "MAGS_TOOL_TAB_KEY " + command
            self.assertIn(line, self.first)
            for replacement in ["", line + "\n" + line, "MAGS_TOOL_TAB_KEY enter"]:
                with self.subTest(command=command, replacement=replacement), self.assertRaises(ValueError):
                    order.verify(self.first.replace(line, replacement, 1), "tabs-order", self.previous)

    def test_stale_preview_cancellation_and_undo(self):
        for step, mutation in [
            ("cancel-tab", lambda r: r.update(modified="990")),
            ("move-tab", lambda r: r["after"].reverse()),
            ("undo-tab", lambda r: r["before"].reverse()),
            ("cancelled", lambda r: r.update(modified="992")),
            ("moved", lambda r: r.update(page="materials")),
            ("reordered", lambda r: r.update(visit=2)),
            ("undone", lambda r: r["layout"]["tools"][0]["tabs"].reverse()),
            ("moved", lambda r: r["saved"]["tools"][0].update(below=False)),
            ("reordered", lambda r: r.update(scene=r["panel"])),
            ("moved", lambda r: r.update(tabs=r["tabs"][2:]+r["tabs"][:2])),
        ]:
            with self.subTest(step=step), self.assertRaises(ValueError):
                order.verify(patch(self.first, step, mutation), "tabs-order", self.previous)

    def test_cold_launch_cannot_interchange_the_two_saved_tabs_or_share_hit_targets(self):
        for step, mutation in [
            ("initial", lambda r: r["layout"]["tools"][0]["tabs"].reverse()),
            ("initial", lambda r: r["named"]["rows"][0]["tool"]["tabs"].reverse()),
            ("initial", lambda r: r.update(modified="101")),
            ("switch-materials", lambda r: r.update(position=order.center(r["tabs"][0]))),
            ("switch-lighting", lambda r: r.update(id="layout-open-materials")),
            ("restored", lambda r: r.update(tabs=r["tabs"][:2]*2)),
            ("returned", lambda r: r.update(active=False)),
        ]:
            with self.subTest(step=step), self.assertRaises(ValueError):
                order.verify(patch(self.cold, step, mutation), "tabs-order-cold", self.moved)


if __name__ == "__main__":
    unittest.main()
