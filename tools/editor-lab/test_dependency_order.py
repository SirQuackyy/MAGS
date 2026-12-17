"""Check the native verifier without launching GPUI, Unity or audio."""
import json
import unittest
from unittest.mock import patch
from dependency_order import inputs, sha, PARENT, SOUND, verify


class DependencyOrder(unittest.TestCase):
    def setUp(self):
        self.files = inputs()
        self.rows = []
        for i, step in enumerate(("initial", "sorted", "restored", "open")):
            active = i % 2 == 1
            self.rows.append(dict(step=step, impact=active, button=[1, 0, 1, 3][i],
                                  order=[1, 0] if active else [0, 1],
                                  imageY=376 if active else 311, soundY=311 if active else 376,
                                  sha=sha(self.files[PARENT]), actions=["Replace", "Add"],
                                  summary=["2 new · 1 replaced · 0 unchanged", "588 B → 74.2 KiB (+73.6 KiB)"]))
        self.rows.append(dict(step="sound", file="Lantern_sound.wav", decision=False,
                              sha=sha(self.files[SOUND]), impact=True, order=[1, 0]))
        self.rows.append(dict(self.rows[1], step="back", button=0))
        self.rows.append(dict(self.rows[0], step="finish", button=4))

    def trace(self):
        lines = ["MAGS_ORDER " + json.dumps(r) for r in self.rows]
        lines.insert(1, "MAGS_ORDER_CAPTURE sorted")
        return "\n".join(lines + ["MAGS_ORDER_DONE"])

    def test_sorted_and_restored(self):
        self.assertEqual(verify(self.trace(), self.files)["observations"], 7)

    def test_stale_pixels_even_if_internal_order_changed(self):
        self.rows[1].update(imageY=311, soundY=376)
        with self.assertRaises(ValueError):
            verify(self.trace(), self.files)

    def test_exact_sound_required_without_decision(self):
        for key, value in [("sha", sha(self.files[PARENT])), ("decision", True), ("file", "other.wav")]:
            with self.subTest(key=key), patch.dict(self.rows[4], {key:value}), self.assertRaises(ValueError):
                verify(self.trace(), self.files)

    def test_duplicate_or_missing_transition_rejected(self):
        for i in range(7):
            with self.subTest(i=i):
                extra = self.rows.pop(i)
                with self.assertRaises(ValueError):
                    verify(self.trace(), self.files)
                self.rows[i:i] = [extra, extra]
                with self.assertRaises(ValueError):
                    verify(self.trace(), self.files)
                self.rows.pop(i)

    def test_return_keeps_displayed_order_and_exact_parent(self):
        for i, change in [(4, {"order": [0, 1]}), (5, {"sha": "a"*64}),
                          (5, {"impact": False}), (5, {"imageY": 311, "soundY": 376}),
                          (6, {"impact": True}), (4, {"decision": 0})]:
            with self.subTest(i=i), patch.dict(self.rows[i], change), self.assertRaises(ValueError):
                verify(self.trace(), self.files)

    def test_size_includes_all_files_once(self):
        self.rows[2]["summary"][1] = "588 B → 29.0 KiB (+28.4 KiB)"
        with self.assertRaises(ValueError):
            verify(self.trace(), self.files)
