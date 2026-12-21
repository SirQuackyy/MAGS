"""Reject incomplete, misdirected or stale catalog evidence."""
import json
import unittest

from tool_catalog import CONDITIONAL, catalog, verify


class CatalogTests(unittest.TestCase):
    def test_current_inventory(self):
        routes = catalog()
        self.assertEqual((len(routes), len(set(routes.values()))), (191, 56))
        self.assertEqual(routes["lighting_bake"], "lighting")

    def test_complete(self):
        self.assertEqual(set(verify([self.row(), "MAGS_CATALOG_DONE"], self.expected)), {"bake"})

    expected = {"bake": "lighting"}

    def row(self, **overrides):
        return "MAGS_CATALOG " + json.dumps(dict(
            dict(id="bake", page="lighting", still=True, pinPainted=True), **overrides))

    def test_bad_destinations_and_incomplete_runs(self):
        done = "MAGS_CATALOG_DONE"
        good = self.row()
        for lines in [[good], [done], [good, good, done], [good, done, done],
                      [done, good], [good, done, "MAGS_CATALOG_ABORT unsafe"],
                      [good, done, "MAGS_CHECK_FAILED lost focus"],
                      [self.row(id="other"), done], [self.row(page="home"), done],
                      [self.row(still=False), done], [self.row(pinPainted=False), done]]:
            with self.subTest(lines=lines), self.assertRaises(ValueError):
                verify(lines, self.expected)

    def test_conditional_states_are_ordered_and_require_fresh_paint(self):
        steps = [
            "MAGS_CATALOG_CONDITIONAL " + json.dumps(dict(
                target=target, path=path, canPreview=ready, shown=shown, still=True
            ))
            for target, path, ready, shown in CONDITIONAL
        ]
        done = "MAGS_CATALOG_DONE"
        good = [self.row(), *steps, done]
        verify(good, self.expected, conditional=True)
        with self.assertRaises(ValueError):
            verify(good, self.expected)
        for bad in (
            [self.row(), *steps[:-1], done],
            [self.row(), steps[1], steps[0], *steps[2:], done],
            [*good, steps[0]],
            [self.row(), steps[0], steps[1], steps[2].replace('"path": false', '"path": true'),
             *steps[3:], done],
        ):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                verify(bad, self.expected, conditional=True)
