"""Synthetic saved tool cycle receipts and file guards, no app launches."""
from copy import deepcopy
import json
from pathlib import Path
import sys
import tempfile
import unittest

import tool_tab_cycle as cycle
from test_tool_tab_order import patch
from test_tool_tabs import make, verify


def sample(phase):
    remap = phase == "tabs-remap"
    second, third = ("vfx", "materials") if remap else ("materials", "vfx")
    base = verify(*make())
    base.update(phase=phase, page="lighting", tool="Lighting", visit=1, modified="88",
                layout=cycle.layout(phase), saved=cycle.layout(phase), named=None,
                vfx=[[440, 490, 497, 512], [497, 490, 515, 512]])
    if remap:
        base["tabs"][2:], base["vfx"] = base["vfx"], base["tabs"][2:]
    lines = []

    def event(step, page="lighting", keys=""):
        for key in keys.split():
            if key in ("next", "held-right", "ime-right", "old-next", "scene-right", "text-right",
                       "wrap-next", "previous", "wrap-prev", "old-prev"):
                bound = not key.startswith("old-")
                nxt = key not in ("previous", "old-prev", "wrap-prev")
                raw = "ctrl-pagedown" if nxt else "ctrl-pageup"
                if bound and remap:
                    raw = "ctrl-alt-k" if nxt else "ctrl-alt-j"
                if sys.platform == "darwin" and key.startswith("wrap-"):
                    raw = raw.replace("ctrl-", "cmd-")
                evidence = dict(step=key, key=raw, next=nxt if bound else None)
                lines.append("MAGS_TOOL_CYCLE_BINDING " + json.dumps(evidence))
            if key in ("focus-scene", "refocus-tab"):
                ident, box = (("tool-key-scene", [250, 100, 313, 124])
                              if key == "focus-scene" else ("layout-open-lighting", base["tabs"][0]))
                lines.append("MAGS_TOOL_TAB_FOCUS " + json.dumps(
                    dict(id=ident, bounds=box, position=cycle.center(box))))
            lines.append("MAGS_TOOL_TAB_KEY " + key)
        if page != base["page"]:
            base["visit"] += 1
        base.update(step=step, page=page, tool=page.title())
        lines.append("MAGS_TOOL_DRAG " + json.dumps(base))

    event("initial")
    if remap:
        event("unbound", keys="old-next old-prev")
    event("held", keys="held-right")
    event("ime", keys="ime-right")
    event("text", keys="ctrl-k text-right dismiss-field")
    event("scene", keys="focus-scene scene-right refocus-tab")
    event("cycle-2", second, "next")
    event("cycle-3", third, "next")
    event("cycle-first", "lighting", "wrap-next")
    event("cycle-last", third, "wrap-prev")
    event("cycle-back", second, "previous")
    event("cycle-menu", "lighting", "menu-previous")
    event("cycle-palette", second, "ctrl-k query-tab invoke-tab")
    return "\n".join(lines + ["MAGS_TOOL_DRAG_DONE"])


class SavedCycle(unittest.TestCase):
    def test_default_keys_and_remap_shared_inactive_slots(self):
        for phase in ("tabs-cycle", "tabs-remap"):
            remap = phase == "tabs-remap"
            checked = cycle.verify(sample(phase), phase, "88")
            self.assertEqual(checked["tabs"][1], "vfx" if remap else "materials")
            self.assertEqual(checked["observations"], 13 if remap else 12)
            self.assertEqual(checked["actions"], 19 if remap else 17)
            self.assertEqual(checked["visits"], 8)

    def test_another_profile_or_duplicate_input_cannot_pass(self):
        for phase in ("tabs-cycle", "tabs-remap"):
            full = sample(phase)
            for line in full.splitlines():
                if not line.startswith(("MAGS_TOOL_CYCLE_BINDING", "MAGS_TOOL_TAB_KEY", "MAGS_TOOL_TAB_FOCUS")):
                    continue
                with self.subTest(line=line, phase=phase), self.assertRaises(ValueError):
                    cycle.verify(full.replace(line, line+"\n"+line, 1), phase, "88")
            swapped = full.replace("ctrl-pagedown", "ctrl-alt-k") if phase == "tabs-cycle" else full.replace("ctrl-alt-k", "ctrl-pagedown")
            with self.assertRaises(ValueError):
                cycle.verify(swapped, phase, "88")
            with self.assertRaises(ValueError):
                cycle.verify(full.replace('"next": true', '"next": 1', 1), phase, "88")

    def test_stale_offscreen_changed_preset_or_replayed_visit(self):
        for phase in ("tabs-cycle", "tabs-remap"):
            full = sample(phase)
            for step, change in [
                ("scene", lambda r: r.update(visit=2)),
                ("held", lambda r: r.update(modified="99")),
                ("cycle-2", lambda r: r.update(visit=1)),
                ("cycle-3", lambda r: r.update(page="lighting")),
                ("cycle-first", lambda r: r.update(vfx=r["tabs"][2:])),
                ("cycle-last", lambda r: r.update(visit=False)),
                ("cycle-back", lambda r: r["layout"]["tools"][1]["tabs"].reverse()),
                ("cycle-menu", lambda r: r.update(scene=r["panel"])),
                ("cycle-palette", lambda r: r.update(active=False)),
            ]:
                with self.subTest(step=step, phase=phase), self.assertRaises(ValueError):
                    cycle.verify(patch(full, step, change), phase, "88")

    def test_only_new_local_preferences_and_exact_file_identities(self):
        with tempfile.TemporaryDirectory() as d:
            folder = Path(d).resolve()
            source = folder/"detached.png"
            source.write_bytes(b"\x89PNG\r\n\x1a\n" + b"\0"*4 + b"IHDR" + (1).to_bytes(4, "big")*2 + b"test header")
            root = cycle.base.prepare(folder/"offline", source)
            cycle.setup(root, "tabs-remap")
            seal = cycle.seal(root)
            self.assertEqual(set(seal), {"editor-layouts.json", "editor-layouts.json.bak", "editor-shortcuts.json"})
            with self.assertRaises(ValueError):
                cycle.setup(root, "tabs-cycle")
            path = root/cycle.base.ACTIVE
            original = deepcopy(json.loads(path.read_bytes()))
            path.write_text(json.dumps(original))
            self.assertNotEqual(seal, cycle.seal(root))
            self.assertEqual(original, json.loads(path.read_bytes()))


if __name__ == "__main__":
    unittest.main()
