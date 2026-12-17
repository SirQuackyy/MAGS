"""Synthetic receipts only. No native windows, IPC, commands or capture."""
import json
import unittest

import preview_windows as views


def sample(phase):
    lines = []
    layout = dict(version=1, active="Studio", ratios=[{"left": .19}]*3, tools=[{"below": False}]*3,
                  stacked=[False]*3, swapped=[False]*3, windows=[[None]*3]*3)
    place = [12., 34., 850., 530.]
    named = dict(version=1, rows=[dict(name="Two screens", mode="Studio", ratios=layout["ratios"][0],
                                       tool=layout["tools"][0], swapped=False, stacked=False,
                                       windows=[None]*3, previews=[place]*2)])
    images = [dict(title="Scene · saved still", detail="Saved capture · Offline · Read-only", image=True,
                   size=[850, 530], platform="MAGS · Scene preview"),
              dict(title="Game · offline", detail="Connect Unity to see Game", image=False,
                   size=[850, 530], platform="MAGS · Game preview")]
    for kind, value in views.expected(phase):
        if kind == "INPUT":
            body = value
        elif kind == "PROBE":
            i, action = value
            body = json.dumps(dict(step=action, window=["ScenePreview", "GamePreview"][i],
                                   consumed=None if action in ("down", "up", "release", "zoom", "pan", "fit") else True,
                                   capture=False, connected=False, mask=0, center=[425, 265]))
        else:
            mask = (views.OPEN if phase == "open" else views.RESTART)[value]
            positions = [place if flag == "1" else None for flag in mask]
            big = value == "magnified"
            panes = [dict(images[i], zoom=2 if big else 1, offset=[36, 3.5] if big else [0, 0])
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
                         ('"consumed": true', '"consumed": false'), ('[425, 265]', '[425, 5]'),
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
        self.reject('850.0', '0.0', True)
        drift = self.again.replace('12.0, 34.0', '115.0, 34.0')
        with self.assertRaises(ValueError):
            views.verify(drift, "restart", self.saved)


if __name__ == "__main__":
    unittest.main()
