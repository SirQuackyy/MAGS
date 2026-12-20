"""Receipt tests only. No app launch, preferences writes or project input."""
import json
import unittest

from layout_asset_row import SAVE, REOPEN, MENU, WRITE, MAIN, checked_rows, verify


def fixture(phase):
    first = phase == "assets-save"
    steps = SAVE if first else REOPEN
    stamp = 0 if first else 2
    rows = []
    for i, step in enumerate(steps):
        stamp += int(i in WRITE[phase])
        bottom = .30 + (31.5/860 if not first or i >= 12 else 0)
        wide = (i >= 10) if first else (i in (0, 1, 21) or 11 <= i <= 16)
        state = dict(active="Studio", ratios=[dict(bottom=bottom), dict(bottom=.25), dict(bottom=.18)])
        if wide:
            state["wideAssets"] = True
        console = i >= 11 if first else i == 21
        if (i >= 12 if first else i in (0, 1, 21)):
            state["consoleFront"] = [True, False, False]
        y = 835-860*bottom
        y2 = y-5 if wide else 835
        item = dict(step=step, wide=wide, bottom=bottom, console=console,
                    saved=state if stamp else None, modified=str(stamp) if stamp else None,
                    still="Saved capture · Offline · Read-only", lower=[0 if wide else 255, y, 1310 if wide else 965, 835],
                    tree=[0, 40, 250, y2], inspector=[970, 40, 1310, y2],
                    scene=[255, 105, 965, y-28], button=[850, y+3, 920, y+27])
        move = MENU[phase].get(i)
        focus = ("main" if i in MAIN[phase] else "menu" if move else
                 "palette" if steps[i-1] in ("ctrl-k", "layouts") else "name")
        row = dict(phase=phase, assets=item, active=True, step=step, index=i, panel=focus in ("name", "menu"),
                   mode="Studio", palette=focus == "palette", remove=None, floating=0, unsaved=False,
                   error=None, move=move, viewport=[1310, 860], focus=focus, selected=0,
                   name="Panorama" if first and i == 16 else "", n=int(not first))
        if step == "asset-row-span":
            row["hit"] = [885, y+15]
        if step == "resize-assets":
            row["hit"] = [655, y-2.5]
        rows.append(row)
    return rows


def trace(phase, rows):
    return checked_rows(phase, "\n".join("MAGS_LAYOUT " + json.dumps(r) for r in rows))


class LayoutAssetRowTests(unittest.TestCase):
    def setUp(self):
        self.save = fixture("assets-save")
        self.reopen = fixture("assets-reopen")

    def check(self):
        first = verify(trace("assets-save", self.save), "assets-save")
        return verify(trace("assets-reopen", self.reopen), "assets-reopen", first)

    def test_two_lifetimes(self):
        saved = self.check()["saved"]
        self.assertTrue(saved["wideAssets"])
        self.assertEqual(saved["consoleFront"], [True, False, False])

    def test_named_restore_must_show_the_saved_lower_tab(self):
        self.reopen[-1]["assets"]["console"] = False
        with self.assertRaises(ValueError):
            self.check()

    def test_stale_reordered_or_cancelled_menu(self):
        self.save[7]["move"] = "Undo"
        with self.assertRaises(ValueError):
            self.check()
        self.save = fixture("assets-save")
        self.save[9]["assets"]["modified"] = "1"
        with self.assertRaises(ValueError):
            self.check()

    def test_duplicated_step_and_inactive_start(self):
        self.save.insert(10, self.save[10])
        with self.assertRaises(ValueError):
            self.check()
        self.save = fixture("assets-save")
        self.reopen[0]["active"] = False
        with self.assertRaises(ValueError):
            self.check()

    def test_wrong_focus_and_missing_undo(self):
        self.reopen[10]["focus"] = "main"
        with self.assertRaises(ValueError):
            self.check()
        self.reopen = fixture("assets-reopen")
        self.reopen[16]["move"] = "WideAssets(false)"
        with self.assertRaises(ValueError):
            self.check()

    def test_overlay_or_clipped_panel(self):
        for key, idx, value in [("tree", 3, 830), ("inspector", 3, 830), ("scene", 2, 1100),
                                ("lower", 2, 1100), ("scene", 3, 108), ("button", 2, 1320)]:
            with self.subTest(key=key, idx=idx), self.assertRaises(ValueError):
                self.reopen = fixture("assets-reopen")
                self.reopen[-1]["assets"][key][idx] = value
                self.check()

    def test_wrong_header_or_divider(self):
        for index in (9, 11):
            self.save = fixture("assets-save")
            self.save[index]["hit"][1] += 4
            with self.assertRaises(ValueError):
                self.check()

    def test_reopen_lost_width_or_height(self):
        self.reopen[0]["assets"]["wide"] = False
        with self.assertRaises(ValueError):
            self.check()
        self.reopen = fixture("assets-reopen")
        self.reopen[0]["assets"]["bottom"] = .3
        with self.assertRaises(ValueError):
            self.check()

    def test_silent_rewrite_or_missing_commit(self):
        for index in (1, 2, 11, 17, 21):
            self.reopen = fixture("assets-reopen")
            self.reopen[index]["assets"]["modified"] = ("900" if index == 1
                                                       else self.reopen[index-1]["assets"]["modified"])
            with self.subTest(index=index), self.assertRaises(ValueError):
                self.check()

    def test_change_to_another_preset_on_move(self):
        for index in range(2, 11):
            self.reopen[index]["assets"]["saved"]["ratios"][1]["bottom"] = .27
        with self.assertRaises(ValueError):
            self.check()


if __name__ == "__main__":
    unittest.main()
