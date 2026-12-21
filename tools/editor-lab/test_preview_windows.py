"""Synthetic receipts only. No native windows, IPC, commands or capture."""
import json
import unittest

import preview_windows as views


def sample(phase):
    lines = []
    layout = dict(version=1, active="Studio", ratios=[{"left": .19}]*3, tools=[{"below": False}]*3,
                  stacked=[False]*3, swapped=[False]*3, windows=[[None]*3]*3)
    places = [[12., 34., 742., 454.], [-680., 50., 644., 388.]]
    named = dict(version=1, rows=[dict(name="Two screens", mode="Studio", ratios=layout["ratios"][0],
                                       tool=layout["tools"][0], swapped=False, stacked=False,
                                       windows=[None]*3, previews=places)])
    images = [dict(title="Scene · saved still", detail="Saved capture · Offline · Read-only", image=True,
                   platform="MAGS · Scene preview"),
              dict(title="Game · offline", detail="Connect Unity to see Game", image=False,
                   platform="MAGS · Game preview")]
    for kind, value in views.expected(phase):
        if kind == "FOREGROUND":
            body = json.dumps(dict(phase=phase, window="main" if phase == "open" else "game",
                                   waitMs=0 if phase == "open" else 225))
        elif kind == "INPUT":
            body = value
        elif kind == "RESIZE":
            body = json.dumps({"window": ["ScenePreview", "GamePreview"][value],
                               "from": [850, 530], "to": places[value][2:]})
        elif kind == "PROBE":
            i, action = value
            body = json.dumps(dict(step=action, window=["ScenePreview", "GamePreview"][i],
                                   consumed=None if action in ("down", "up", "release", "zoom", "pan", "fit") else True,
                                   capture=False, connected=False, mask=0, center=[int(n/2) for n in places[i][2:]]))
        else:
            mask = (views.OPEN if phase == "open" else views.RESTART)[value]
            positions = [places[i] if flag == "1" else None for i, flag in enumerate(mask)]
            big = value == "magnified"
            panes = [dict(images[i], origin=places[i][:2], size=places[i][2:], viewport=places[i][2:],
                          zoom=2 if big else 1, offset=[36, 3.5] if big else [0, 0])
                     if flag == "1" else None for i, flag in enumerate(mask)]
            live = dict(layout)
            if any(positions):
                live["previews"] = [positions, [None]*2, [None]*2]
            body = json.dumps(dict(step=value, layout=live, panes=panes,
                                   saved=None if value == "initial" else live,
                                   named=named if phase == "restart" or value == "saved" else None))
        lines.append("MAGS_VIEWS_" + kind + " " + body)
    return "\n".join([*lines, "MAGS_VIEWS_DONE"])


class MonitorReceipts(unittest.TestCase):
    def setUp(self):
        self.open = sample("open")
        self.again = sample("restart")
        self.saved = views.verify(self.open, "open")["saved"]

    def test_multiple_displays_and_repeated_restoration(self):
        rows = views.verify(self.again, "restart", self.saved)
        self.assertEqual(rows["restored"]["layout"], self.saved["layout"])
        self.assertNotIn("previews", rows["finished"]["layout"])
        self.assertEqual(len(rows), 6)

    def reject(self, old, new, restart=False):
        raw = self.again if restart else self.open
        self.assertIn(old, raw)
        with self.assertRaises(ValueError):
            views.verify(raw.replace(old, new, 1), "restart" if restart else "open", self.saved if restart else None)

    def test_one_foreground_gate_per_launch_before_any_inputs(self):
        for restart in (False, True):
            raw = self.again if restart else self.open
            first, second = raw.splitlines()[:2]
            self.assertTrue(first.startswith("MAGS_VIEWS_FOREGROUND "))
            self.reject(first, "", restart)
            self.reject(first, first + "\n" + first, restart)
            self.reject(first + "\n" + second, second + "\n" + first, restart)
            self.reject("MAGS_VIEWS_DONE", "MAGS_VIEWS_ABORT external foreground\nMAGS_VIEWS_DONE", restart)
        self.reject('"window": "main"', '"window": "scene"')
        self.reject('"phase": "restart"', '"phase": "open"', True)
        self.reject('"window": "game"', '"window": "external"', True)
        for value in ("true", "-1", "3001", "0.5", "null"):
            self.reject('"waitMs": 225', '"waitMs": ' + value, True)

    def test_startup_grace_is_bounded_and_never_rearmed(self):
        within_deadline = self.again.replace('"waitMs": 225', '"waitMs": 3000')
        views.verify(within_deadline, "restart", self.saved)
        first = self.again.splitlines()[0]
        self.reject("MAGS_VIEWS_PROBE ", first + "\nMAGS_VIEWS_PROBE ", True)
        self.reject("MAGS_VIEWS_PROBE ", "MAGS_VIEWS_ABORT application lost foreground\nMAGS_VIEWS_PROBE ", True)

    def test_each_window_resizes_only_once_before_save(self):
        lines = [s for s in self.open.splitlines() if s.startswith("MAGS_VIEWS_RESIZE ")]
        self.assertEqual(len(lines), 2)
        for line in lines:
            self.reject(line, "")
            self.reject(line, line + "\n" + line)
            self.reject("MAGS_VIEWS_DONE", line + "\nMAGS_VIEWS_DONE", True)
        self.reject('"from": [850, 530]', '"from": [742, 454]')
        self.reject('"to": [742.0, 454.0]', '"to": [644.0, 388.0]')
        self.reject('"window": "ScenePreview"', '"window": "GamePreview"')

    def test_actual_window_and_paint_must_match_saved_geometry(self):
        for restart in (False, True):
            for old, new in [
                ('"origin": [12.0, 34.0]', '"origin": [13.0, 34.0]'),
                ('"origin": [-680.0, 50.0]', '"origin": [12.0, 34.0]'),
                ('"origin": [-680.0, 50.0]', '"origin": [true, 50.0]'),
                ('"viewport": [742.0, 454.0]', '"viewport": [850.0, 530.0]'),
                ('"size": [644.0, 388.0]', '"size": [644.0, 300.0]'),
                ('"size": [742.0, 454.0]', '"size": [742.0, 453.0]'),
                ('"origin": [12.0, 34.0]', '"origin": [NaN, 34.0]'),
            ]:
                self.reject(old, new, restart)

    def test_rejects_preview_windows_with_the_same_default_origin(self):
        overlap = self.open.replace("-680.0, 50.0", "12.0, 34.0")
        with self.assertRaisesRegex(ValueError, "Preview launch origins overlap"):
            views.verify(overlap, "open")

    def test_no_sentinel_even_if_preferences_and_snapshot_agree(self):
        zero = self.open.replace('[12.0, 34.0, 742.0, 454.0]', '[0, 0, 0, 0]')
        with self.assertRaises(ValueError):
            views.verify(zero, "open")

    def test_between_state_drift_including_at_named_restore(self):
        for phase, raw, step in (("open", self.open, "magnified"), ("restart", self.again, "restored")):
            rows = raw.splitlines()
            i = next(i for i, r in enumerate(rows) if f'"step": "{step}"' in r)
            rows[i] = rows[i].replace("12.0, 34.0", "15.0, 34.0")
            with self.assertRaises(ValueError):
                views.verify("\n".join(rows), phase, self.saved if phase == "restart" else None)

    def test_wrong_crop_stale_fit_and_unobserved_drag(self):
        self.reject('"zoom": 2', '"zoom": 1')
        self.reject('[36, 3.5]', '[0, 3.5]')
        self.reject('"step": "pan"', '"step": "up"')
        self.reject('"zoom": 1', '"zoom": 2', True)
        self.reject('"zoom": 1', '"zoom": true')

    def test_pixel_source_and_actual_platform_title(self):
        for old, new in [('saved still', 'camera preview'), ('Read-only', 'capturable'),
                         ('Game preview', 'Scene preview'), ('"image": false', '"image": true'),
                         ('"image": true', '"image": false'), ('Game \\u00b7 offline', 'Game \\u00b7 final frame')]:
            self.reject(old, new)

    def test_real_key_targets_and_no_game_capture(self):
        for old, new in [('game end', 'game home'), ('"capture": false', '"capture": true'),
                         ('"mask": 0', '"mask": 1'), ('"step": "release"', '"step": "w"'),
                         ('"consumed": true', '"consumed": false'), ('[371, 227]', '[371, 5]'),
                         ('"connected": false', '"connected": true')]:
            self.reject(old, new)

    def test_distinct_close_and_launch_order(self):
        for old, new in [('GamePreview', 'ScenePreview'), ('"step": "escape"', '"step": "release"'),
                         ('"step": "restored"', '"step": "restarted"'), ('restore restore', 'restore save'),
                         ('MAGS_VIEWS_DONE', 'MAGS_VIEWS_DONE\nMAGS_VIEWS_DONE')]:
            self.reject(old, new, True)
        with self.assertRaises(ValueError):
            views.verify(self.again, "restart")

    def test_cold_reopen_must_preserve_named_and_active_preferences(self):
        self.reject('Two screens', 'Empty')
        self.reject('Two screens', 'Empty', True)
        self.reject('742.0', '0.0', True)
        drift = self.again.replace('12.0, 34.0', '115.0, 34.0')
        with self.assertRaises(ValueError):
            views.verify(drift, "restart", self.saved)


if __name__ == "__main__":
    unittest.main()
