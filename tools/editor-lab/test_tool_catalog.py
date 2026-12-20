"""Reject incomplete, misdirected or stale catalog evidence."""
import json
import unittest

from tool_catalog import catalog, verify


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
