"""Offline, synthetic trace tests only. No native process is launched."""
import unittest

from layout_tool_column import SAVE, REOPEN, MENU, WRITE, MAIN, verify
from test_layout_asset_row import trace
from tool_drag import center

FIRST, SECOND = MENU


def fixture(phase):
    rows = []
    first = phase == FIRST
    stamp = 0 if first else 4
    steps = SAVE if first else REOPEN
    for i, step in enumerate(steps):
        stamp += int(i in WRITE[phase])
        active = not first or i >= 2
        preferred = (3 <= i < 12 or i >= 13) if first else (i < 30 or i >= 34)
        column = preferred and not (first and i == 10)
        leading = not first and 23 <= i <= 28
        console = 4 <= i <= 8 if first else 2 <= i < 29
        saved_console = not first and 23 <= i < 29
        move = MENU[phase].get(i)
        focus = ("main" if i in MAIN[phase] else "filter" if first and i in (5, 6, 7) else
                 "menu" if move else "palette" if steps[i-1] in ("ctrl-k", "layouts") else "name")
        state = dict(active="Studio", ratios=[dict(bottom=.30)], tools=[dict(side_fraction=.5, below=False)])
        if active:
            state["toolAssets"] = True
        if preferred:
            state["projectUnderTool"] = True
        if leading:
            state["tools"][0]["leading"] = True
        if saved_console:
            state["consoleFront"] = [True, False, False]
        width = 1080 if first and i == 10 else 1310
        rail = 210 if width == 1080 else 254
        x = rail if leading else width/2
        sx, ex = (x+width/2+5, width) if leading else (rail, width/2-5)
        lower = [x, 577, x+width/2, 835] if column else [0, 577, width, 835] if active else None
        lx = x if column else 0
        assets = dict(tool="lighting" if first else "materials", open=active, step=step,
                      column=column, preference=preferred, leading=leading,
                      console=console, filter={5: "", 6: "", 7: "Pier"}.get(i) if first else None,
                      ownsRow=(first and 4 <= i <= 13) or (not first and i in (1, 2)),
                      scene=[sx, 40, ex, 407], page=[x, 40, x+width/2, 572 if active else 835],
                      context=[sx, 40, ex, 835 if column or not active else 572],
                      button=[x+330, 42, x+400, 66], lower=lower,
                      control=[lx+220, 585, lx+310, 606] if active else None,
                      still="Saved capture · Offline · Read-only", bottom=.30, saved=state if stamp else None,
                      modified=str(stamp) if stamp else None)
        row = dict(phase=phase, assets=assets, active=True, step=step, index=i, panel=focus in ("name", "menu"),
                   mode="Studio", palette=focus == "palette", remove=None, floating=0, unsaved=False,
                   error=None, move=move, viewport=[width, 860], focus=focus, selected=0, below=False,
                   name="Panorama" if first and i == 17 else "", n=int(not first))
        if step in ("tool-assets-toggle", "tool-column-toggle"):
            row["hit"] = center(assets["button" if step == "tool-assets-toggle" else "control"])
        rows.append(row)
    return rows


class ToolColumnTests(unittest.TestCase):
    def check(self, save=None, reopen=None):
        save = fixture(FIRST) if save is None else save
        reopen = fixture(SECOND) if reopen is None else reopen
        state = verify(trace(FIRST, save), FIRST)
        return verify(trace(SECOND, reopen), SECOND, state)

    def test_width_recovery_placement_and_restart(self):
        self.assertTrue(self.check()["saved"]["projectUnderTool"])

    def test_earlier_owns_row_or_lost_filter(self):
        for i, key, value in [(0, "ownsRow", True), (5, "filter", None), (6, "filter", "j"),
                              (7, "filter", "Pi"), (10, "ownsRow", False), (11, "ownsRow", False)]:
            rows = fixture(FIRST)
            rows[i]["assets"][key] = value
            with self.subTest(i=i, key=key), self.assertRaises(ValueError):
                self.check(save=rows)

    def test_incorrect_reflow_or_loss_of_scene(self):
        for i, key, value in [(9, "context", [254, 40, 650, 572]), (9, "scene", [254, 40, 900, 407]),
                              (10, "column", True), (10, "preference", False),
                              (10, "lower", [540, 577, 1080, 835]), (10, "modified", "99"),
                              (11, "control", [89, 585, 145, 606]), (11, "lower", [0, 577, 1310, 835])]:
            rows = fixture(FIRST)
            rows[i]["assets"][key] = value
            with self.subTest(i=i, key=key), self.assertRaises(ValueError):
                self.check(save=rows)
        rows = fixture(FIRST)
        rows[10]["viewport"] = [1310, 860]
        with self.assertRaises(ValueError):
            self.check(save=rows)

    def test_changed_menu_stale_hit_no_undo_or_no_named_restore(self):
        for i, key, value in [(11, "move", "ToolAssets(false)"), (22, "move", "Tool(false)"),
                              (28, "move", "Stack(true)"), (29, "hit", [1100, 555]),
                              (30, "active", False), (33, "selected", 1)]:
            rows = fixture(SECOND)
            rows[i][key] = value
            with self.subTest(i=i, key=key), self.assertRaises(ValueError):
                self.check(reopen=rows)
        for i, key, value in [(0, "modified", "3"), (23, "leading", False),
                              (23, "lower", [655, 577, 1310, 835]), (29, "modified", "5"),
                              (34, "preference", False)]:
            rows = fixture(SECOND)
            rows[i]["assets"][key] = value
            with self.subTest(i=i, key=key), self.assertRaises(ValueError):
                self.check(reopen=rows)
        rows = fixture(SECOND)
        rows[23]["assets"]["saved"]["ratios"][0]["bottom"] = .33
        with self.assertRaises(ValueError):
            self.check(reopen=rows)


if __name__ == "__main__":
    unittest.main()
