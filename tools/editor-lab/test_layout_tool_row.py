"""Tool-row trace checks. Synthetic inputs only, never launch the desktop."""
import unittest
from layout_tool_row import SAVE, REOPEN, MENU, WRITE, MAIN, verify
from test_layout_asset_row import trace


def fixture(phase):
    rows = []
    first = phase == "tools-save"
    stamp = 0 if first else 1
    steps = SAVE if first else REOPEN
    for i, step in enumerate(steps):
        stamp += int(i in WRITE[phase])
        active = i >= 11 if first else i in (0,1,2,23) or 13 <= i <= 18
        console = 12 <= i <= 15 if first else 2 <= i < 23
        move = MENU[phase].get(i)
        focus = ("main" if i in MAIN[phase] else "filter" if first and i in (13,14) else
                 "menu" if move else "palette" if steps[i-1] in ("ctrl-k","layouts") else "name")
        state = dict(active="Studio", ratios=[dict(bottom=.30)])
        if active:
            state["toolAssets"] = True
        if not first and 3 <= i < 23:
            state["consoleFront"] = [True, False, False]
        assets = dict(tool="lighting" if first else "materials", open=active, step=step,
                      console=console, filter={13:"",14:"Pier"}.get(i) if first else None,
                      ownsRow=(first and 12 <= i <= 16) or (not first and i in (1,2)),
                      scene=[255,40,660,408], page=[665,40,1310,572 if active else 835],
                      button=[1010,42,1100,66], lower=[0,577,1310,835] if active else None,
                      still="Saved capture · Offline · Read-only", bottom=.30, saved=state if stamp else None,
                      modified=str(stamp) if stamp else None)
        row = dict(phase=phase, assets=assets, active=True, step=step, index=i, panel=focus in ("name","menu"),
                   mode="Studio", palette=focus=="palette", remove=None, floating=0, unsaved=False,
                   error=None, move=move, viewport=[1310,860], focus=focus, selected=0,
                   name="Panorama" if first and i==20 else "", n=int(not first))
        if step=="tool-assets-toggle":
            row["hit"] = [1055,54]
        rows.append(row)
    return rows


class ToolRowTests(unittest.TestCase):
    def check(self, save=None, reopen=None):
        save = fixture("tools-save") if save is None else save
        reopen = fixture("tools-reopen") if reopen is None else reopen
        state = verify(trace("tools-save", save), "tools-save")
        return verify(trace("tools-reopen", reopen), "tools-reopen", state)

    def test_two_tools_and_filter(self):
        self.assertTrue(self.check()["saved"]["toolAssets"])

    def test_early_write_lost_tool_or_stale_query(self):
        for index,key,value in [(9,"modified","42"), (13,"filter",None), (14,"filter",""),
                                (15,"ownsRow",False), (16,"tool","home"), (16,"console",True)]:
            rows = fixture("tools-save")
            rows[index]["assets"][key] = value
            with self.subTest(index=index,key=key), self.assertRaises(ValueError):
                self.check(save=rows)

    def test_hidden_lower_steals_focus_or_covers_tool(self):
        for index,key,value in [(3,"ownsRow",True), (3,"lower",[0,577,1310,835]),
                                (13,"page",[665,40,1310,800]), (0,"scene",[255,40,770,408]),
                                (0,"lower",None), (23,"button",[160,35,250,70])]:
            rows = fixture("tools-reopen")
            rows[index]["assets"][key] = value
            with self.subTest(index=index,key=key), self.assertRaises(ValueError):
                self.check(reopen=rows)

    def test_menu_identity_and_input_count(self):
        for index,key,value in [(7,"move","Undo"), (11,"move","KeepTab(Lighting, true)"),
                                (12,"move","ToolAssets(false)"), (2,"hit",[1000,99]), (0,"active",False)]:
            rows = fixture("tools-reopen")
            rows[index][key] = value
            with self.subTest(index=index,key=key), self.assertRaises(ValueError):
                self.check(reopen=rows)
        with self.assertRaises(ValueError):
            self.check(reopen=fixture("tools-reopen")[:-1])

    def test_unintended_preferences_or_stale_restore(self):
        rows = fixture("tools-reopen")
        rows[13]["assets"]["saved"]["wideAssets"] = True
        with self.assertRaises(ValueError):
            self.check(reopen=rows)
        rows = fixture("tools-reopen")
        rows[-1]["assets"]["modified"] = rows[-2]["assets"]["modified"]
        with self.assertRaises(ValueError):
            self.check(reopen=rows)


if __name__ == "__main__":
    unittest.main()
