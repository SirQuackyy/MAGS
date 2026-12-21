"""Synthetic event, paint and disk evidence only."""
from copy import deepcopy
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

import tool_tabs as tabs
from test_tool_drag import rows as edges


def make():
    prior = edges()[-1]
    layout = prior["saved"]
    layout.update(stacked=[False]*3, swapped=[False]*3, windows=[[None]*3]*3)
    prior["layout"] = deepcopy(layout)
    state = deepcopy(layout)
    modified = int(prior["modified"])
    named = None
    result = {}
    overlay = [[250, 160, 440, 345], [790, 160, 990, 345], [250, 90, 990, 155], [250, 350, 990, 435]]
    center = [445, 160, 785, 345]
    hits = [[250, 490, 320, 512], [320, 490, 338, 512], [338, 490, 418, 512], [418, 490, 436, 512]]
    for phase in ("tabs", "tabs-pair", "tabs-cold"):
        page = "materials" if phase == "tabs-pair" else "lighting"
        visit = 1
        trace = []
        for edge, step in tabs.script(phase):
            if step in ("returned", "visited", "restored"):
                visit += 1
                page = "lighting" if page == "materials" else "materials"
            if edge == "center" and step == "placed":
                state["tools"][0].setdefault("tabs", []).append(page)
                modified += 1
            if step == "saved":
                named = deepcopy(tabs.named(state))
            if step == "removed":
                state["tools"][0]["tabs"].remove("materials")
                modified += 1
            if step == "restored":
                state["tools"][0]["tabs"].append("materials")
                modified += 1
            if state["tools"][0].get("tabs") == ["lighting", "materials"]:
                state["frontTabs"] = [["materials"] + [None]*6, [None]*7, [None]*7]
            else:
                state.pop("frontTabs", None)
            shown = step in ("activate", "hover", "release")
            n = len(state["tools"][0].get("tabs", []))*2
            row = deepcopy(prior)
            press = tabs.center(row["title"])
            targets = {"down": press, "grip": [press[0]+8, press[1]], "activate": tabs.center(row["scene"]),
                       "hover": tabs.center(center), "release": tabs.center(center)}
            row.update(step=step, edge=edge, page=page, phase=phase, tool=page.title(), visit=visit,
                       layout=deepcopy(state), saved=deepcopy(state), named=deepcopy(named), modified=str(modified),
                       tabs=hits[:n]+[None]*(4-n), position=targets.get(step), overlay=overlay if shown else [None]*4,
                       center=center if edge == "center" and shown else None,
                       kept=center if edge == "duplicate" and shown else None)
            if step in ("saved", "restored"):
                row["frontTabs"] = deepcopy(named["rows"][0]["frontTabs"])
            if step in tabs.HITS:
                i = tabs.HITS[step]
                row.update(id=tabs.MARKS[i], position=tabs.center(hits[i]))
            trace.append(row)
        result[phase] = trace
    return prior, result


def verify(initial, phases):
    for phase, rows in phases.items():
        initial = tabs.verify(phase, rows, initial, tabs.KEYS[phase])
    return initial


class ToolTabs(unittest.TestCase):
    def test_both_tools_and_named_restore(self):
        initial, phases = make()
        self.assertEqual(sum(map(len, phases.values())), 31)
        final = verify(initial, phases)
        self.assertEqual(final["named"]["rows"][0]["tool"]["tabs"], ["lighting", "materials"])
        self.assertEqual(final["page"], "lighting")
        self.assertEqual(final["named"]["rows"][0]["activeTool"], "materials")
        self.assertEqual(final["named"]["rows"][0]["name"], "Art desk")

    def test_missing_front_on_disk_even_when_named_snapshot_is_intact(self):
        for phase, step in [("tabs-pair", "placed"), ("tabs-cold", "initial"), ("tabs-cold", "restored")]:
            with self.subTest(phase=phase, step=step), self.assertRaises(ValueError):
                initial, phases = make()
                row = next(r for r in phases[phase] if r["step"] == step)
                for field in ("layout", "saved"):
                    del row[field]["frontTabs"]
                verify(initial, phases)

    def test_stale_tab_and_press_identity(self):
        for phase, step, patch in [
            ("tabs-pair", "hover", {"visit": 2}), ("tabs", "grip", {"page": "materials"}),
            ("tabs-pair", "returned", {"visit": 1}), ("tabs-cold", "visited", {"page": "materials"}),
            ("tabs-cold", "switch-lighting", {"id": "layout-open-materials"}),
            ("tabs-cold", "remove-materials", {"id": "layout-open-materials"}),
            ("tabs-pair", "switch-lighting", {"position": [700, 555]}),
            ("tabs-cold", "restored", {"tabs": [None]*4}),
            ("tabs-cold", "restored", {"frontTabs": ["lighting"] + [None]*6}),
        ]:
            with self.subTest(phase=phase, step=step), self.assertRaises(ValueError):
                initial, phases = make()
                next(r for r in phases[phase] if r["step"] == step).update(patch)
                verify(initial, phases)

    def test_duplicate_or_overlapping_target_never_counts_as_add(self):
        for edge in ("duplicate", "center"):
            for step in ("activate", "hover", "release"):
                with self.subTest(edge=edge, step=step), self.assertRaises(ValueError):
                    initial, phases = make()
                    hit = next(r for r in phases["tabs"] if (r["step"], r["edge"]) == (step,edge))
                    hit["kept" if edge == "duplicate" else "center"] = hit["overlay"][0]
                    verify(initial, phases)
        initial, phases = make()
        phases["tabs"][-1]["modified"] = "880"
        with self.assertRaises(ValueError):
            verify(initial, phases)

    def test_cold_launch_or_shelf_may_not_reorder_tabs(self):
        for step in ("initial", "removed", "restored"):
            with self.subTest(step=step), self.assertRaises(ValueError):
                initial, phases = make()
                row = next(r for r in phases["tabs-cold"] if r["step"] == step)
                row["named"]["rows"][0]["tool"]["tabs"].reverse()
                verify(initial, phases)

    def test_save_and_restore_require_the_intended_tool_context(self):
        for phase, origin in (("tabs-pair", "returned"), ("tabs-cold", "removed")):
            keys = "\n".join("MAGS_TOOL_TAB_KEY " + key for key in tabs.KEYS[phase])
            prior = 'MAGS_TOOL_DRAG {"step":"' + origin + '"}\n'
            self.assertEqual(tabs.read_keys(phase, prior + keys), tabs.KEYS[phase])
            for invalid in (keys, prior + keys + "\n" + keys, prior.replace(origin, "visited") + keys):
                with self.assertRaises(ValueError):
                    tabs.read_keys(phase, invalid)

    def test_paired_preview_requires_one_completed_toggle_and_unchanged_preferences(self):
        with TemporaryDirectory() as folder:
            active = Path(folder)/"layout.json"
            active.write_text('{"version":1}')
            modified = str(active.stat().st_mtime_ns)
            start = 'MAGS_TOOL_DRAG {"step":"placed"}'
            opened = 'MAGS_PAIRED_PREVIEW opening'
            done = 'MAGS_TOOL_DRAG_DONE'
            def verify(*lines):
                tabs.verify_paired_preview("\n".join(lines), active, {"version": 1}, modified)
            verify(start, opened, done)
            for bad in [(start, done), (start, opened), (start, opened, opened, done),
                        (opened, start, done), (start, done, opened)]:
                with self.assertRaises(ValueError):
                    verify(*bad)
            with self.assertRaises(ValueError):
                tabs.verify_paired_preview("\n".join([start, opened, done]), active, {"version": 1}, "0")
            active.write_text('{"version":2}')
            modified = str(active.stat().st_mtime_ns)
            with self.assertRaises(ValueError):
                verify(start, opened, done)

    def test_no_extra_layout_mutation_or_menu_action(self):
        initial, phases = make()
        with self.assertRaises(ValueError):
            tabs.verify("tabs-pair", phases["tabs-pair"], phases["tabs"][-1], tabs.KEYS["tabs-cold"])
        for r in phases["tabs-pair"]:
            for key in ("saved", "layout"):
                r[key]["tools"][1]["below"] = True
        with self.assertRaises(ValueError):
            verify(initial, phases)


if __name__ == "__main__":
    unittest.main()
