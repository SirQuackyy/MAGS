"""Direct tab keyboard traces, generated offline without the app or a project."""
from copy import deepcopy
import json
import unittest

import tool_tab_order as order
from test_tool_tab_order import patch
from test_tool_tabs import make, verify


def sample():
    prior = verify(*make())
    current = deepcopy(prior)
    hits = prior["tabs"]
    logs = {}
    for cold in (False, True):
        phase = "tabs-keys-cold" if cold else "tabs-keys"
        lines = []

        def event(step, keys="", change=False):
            for key in keys.split():
                if key in ("focus-scene", "refocus-tab"):
                    ident, box = (("tool-key-scene", [250, 100, 313, 124])
                                  if key == "focus-scene" else ("layout-open-lighting", hits[0]))
                    lines.append("MAGS_TOOL_TAB_FOCUS " + json.dumps(
                        dict(id=ident, bounds=box, position=order.center(box))))
                if key in ("end", "undo-tab"):
                    before = current["layout"]["tools"][0]["tabs"]
                    preview = dict(step=key, before=before, after=before[::-1] if key == "undo-tab" else before,
                                   modified=current["modified"])
                    lines.append("MAGS_TOOL_ORDER_PREVIEW " + json.dumps(preview))
                lines.append("MAGS_TOOL_TAB_KEY " + key)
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
            first = row["layout"]["tools"][0]["tabs"][0] == "lighting"
            page = "materials" if step == "restored" else "lighting"
            row.update(phase=phase, edge="tabs", step=step, visit=2 if step == "restored" else 1, page=page, tool=page.title(),
                       tabs=hits if first else hits[2:]+hits[:2], position=None)
            lines.append("MAGS_TOOL_DRAG " + json.dumps(row))

        event("initial")
        if cold:
            event("restored", "ctrl-k query open restore", True)
        else:
            event("first-edge", "at-start")
            event("held", "held-right")
            event("ime", "ime-right")
            event("text", "ctrl-k text-right dismiss-field")
            event("scene", "focus-scene scene-right refocus-tab")
            event("key-moved", "key-right", True)
            event("last-edge", "at-end")
            event("key-back", "key-left", True)
            event("menu-moved", "menu-right", True)
            event("undone", "ctrl-k query open tab end undo-tab", True)
            event("palette-moved", "ctrl-k query-tab invoke-tab", True)
        logs[phase] = "\n".join(lines + ["MAGS_TOOL_DRAG_DONE"])
    return prior, logs


class DirectTabInput(unittest.TestCase):
    def setUp(self):
        self.previous, logs = sample()
        self.first = logs["tabs-keys"]
        self.cold = logs["tabs-keys-cold"]
        self.moved = order.verify(self.first, "tabs-keys", self.previous)

    def test_complete_keys_menu_and_palette_reopen_named_snapshot(self):
        self.assertEqual(self.moved["saved"]["tools"][0]["tabs"], ["materials", "lighting"])
        restored = order.verify(self.cold, "tabs-keys-cold", self.moved)
        self.assertEqual(restored["saved"], self.previous["saved"])
        self.assertEqual(restored["page"], "materials")
        self.assertEqual(restored["visit"], 2)
        self.assertEqual((self.first+self.cold).count("MAGS_TOOL_DRAG "), 14)
        self.assertEqual((self.first+self.cold).count("MAGS_TOOL_TAB_KEY "), 26)

    def test_missing_or_duplicate_focus_key_or_menu_cannot_pass(self):
        for line in self.first.splitlines():
            if line.startswith(("MAGS_TOOL_TAB_KEY ", "MAGS_TOOL_TAB_FOCUS ")):
                for replacement in ("", line + "\n" + line):
                    with self.subTest(line=line), self.assertRaises(ValueError):
                        order.verify(self.first.replace(line, replacement, 1), "tabs-keys", self.previous)
        for before, after in [("tool-key-scene", "layout-open-lighting"), ("[281.5, 112.0]", "[0, 0]")]:
            self.assertIn(before, self.first)
            with self.assertRaises(ValueError):
                order.verify(self.first.replace(before, after), "tabs-keys", self.previous)

    def test_wrong_focus_and_boundary_cannot_write_even_if_order_matches(self):
        for step in ("first-edge", "last-edge", "held", "ime", "text", "scene"):
            with self.subTest(step=step), self.assertRaises(ValueError):
                order.verify(patch(self.first, step, lambda r: r.update(modified="999")), "tabs-keys", self.previous)

    def test_stale_layout_wrong_visit_covered_scene_and_cold_restart(self):
        for step, change in [
            ("key-moved", lambda r: r.update(visit=2)),
            ("key-back", lambda r: r.update(page="materials")),
            ("menu-moved", lambda r: r.update(active=False)),
            ("undone", lambda r: r.update(scene=r["panel"])),
            ("undo-tab", lambda r: r["after"].reverse()),
            ("palette-moved", lambda r: r.update(tabs=self.previous["tabs"])),
        ]:
            with self.subTest(step=step), self.assertRaises(ValueError):
                order.verify(patch(self.first, step, change), "tabs-keys", self.previous)
        for step, change in [
            ("initial", lambda r: r["saved"]["tools"][0]["tabs"].reverse()),
            ("restored", lambda r: r.update(named={})),
        ]:
            with self.subTest(step=step), self.assertRaises(ValueError):
                order.verify(patch(self.cold, step, change), "tabs-keys-cold", self.moved)


if __name__ == "__main__":
    unittest.main()
