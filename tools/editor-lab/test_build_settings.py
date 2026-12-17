"""Offline negative cases for the GPUI Build Profiles verifier."""
import json
from pathlib import Path
import tempfile
import unittest

import build_settings as driver


class TestBuildSettings(unittest.TestCase):
    def trace(self, change=None):
        rows = [driver.expected(i) for i in range(len(driver.STEPS))]
        if change:
            i, key, value = change
            rows[i][key] = value
        return [driver.PREFIX + json.dumps(item) for item in rows] + [driver.DONE]

    def test_receipt(self):
        result = driver.verify("\n".join(self.trace()))
        self.assertEqual((result["states"], result["clicks"], result["savedReads"]), (8, 7, 2))

    def test_wrong_source_or_preview(self):
        for bad in [(0, "checked", True), (1, "changed", False), (1, "output", "apk"),
                    (2, "warning", "Signing"), (3, "detail", "Signing"), (4, "bundle", False),
                    (5, "warning", None), (6, "fresh", False), (6, "pending", True),
                    (6, "target", "ios"), (7, "draftBundle", False), (7, "alias", True),
                    (2, "remote", True), (2, "studio", True), (2, "connected", True),
                    (2, "keystore", True), (2, "fresh", 0)]:
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                driver.verify("\n".join(self.trace(bad)))

    def test_incomplete_or_extra(self):
        rows = self.trace()
        for bad in (rows[:-1], rows + [driver.DONE], rows[1:], list(reversed(rows)),
                    rows[:-1] + ["MAGS_BUILD_SETTINGS_FAILED timeout"]):
            with self.assertRaises(ValueError):
                driver.verify("\n".join(bad))

    def test_new_input_only_no_inherited_environment(self):
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp).resolve() / "proof"
            env, before = driver.prepare(out)
            self.assertFalse(any(k.endswith(("TOKEN", "KEY", "PASS")) for k in env))
            self.assertEqual(env["GIT_ALLOW_PROTOCOL"], "")
            self.assertEqual(env["MAGS_DISABLE_STREAM"], "1")
            root = out / "Lab"
            self.assertEqual(driver.snapshot(root), before)
            with self.assertRaises(FileExistsError):
                driver.prepare(out)
            file = root / ".gamedev-agent/project.toml"
            original = file.read_bytes()
            file.rename(out / "original")
            file.write_bytes(original)
            self.assertNotEqual(driver.snapshot(root), before)
            file.unlink()
            file.symlink_to(out / "original")
            with self.assertRaises(ValueError):
                driver.snapshot(root)

    def test_unexpected_project_output(self):
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp).resolve() / "proof"
            driver.prepare(out)
            (out / "Lab/Builds").mkdir()
            with self.assertRaises(ValueError):
                driver.snapshot(out / "Lab")
