"""Synthetic receipt tests. A passing test is not a native replay."""
import copy
import hashlib
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

import file_report as report


class FileReport(unittest.TestCase):
    def setUp(self):
        home = TemporaryDirectory()
        self.addCleanup(home.cleanup)
        self.lab = Path(home.name) / "lab"
        report.create(self.lab)

        def row(step, review, path=None, kind=None):
            data = (self.lab / path).read_bytes() if path else None
            digest = hashlib.sha256(data).hexdigest() if data else None
            image = path == report.PHOTO
            return {
                "before": step, "review": review, "pending": review is not None,
                "source": "Included file" if image else "Review" if review else "Project",
                "digest": digest, "bytes": len(data) if data else None,
                "paint": {"kind": kind, "size": f"{len(data)} bytes", "visible": True,
                          "localActions": False, "reason": report.REASONS[path],
                          "lines": [digest[:32], digest[32:]]} if kind else None,
                "blocked": None if data else step, "includedButton": path == report.PRIMARY,
                "rendered": [128, 64] if image else None, "verified": review == 1,
                "message": data is None, "canvas": image, "returnButton": image,
            }
        self.rows = [
            row("report", 1, report.PRIMARY, "3D source  ·  BLEND"),
            row("image", 1, report.PHOTO),
            row("restored", 1, report.PRIMARY, "3D source  ·  BLEND"),
            row("changed", 2), row("missing", 3),
            row("unknown", None, report.UNKNOWN, "File  ·  BANK"),
            row("finish", 1, report.PRIMARY, "3D source  ·  BLEND"),
        ]

    def log(self, rows=None):
        return "MAGS_REPORT_CAPTURE 8000\n" + "".join(
            f"MAGS_REPORT_ROW {json.dumps(r)}\n" for r in (self.rows if rows is None else rows))

    def test_synthetic_round_trip(self):
        result = report.check(self.lab, self.log())
        self.assertEqual(result["observations"], 7)
        self.assertEqual(result["captureHoldMs"], 8000)
        source, replacement = [(self.lab / p).read_bytes() for p in (report.PRIMARY, report.CHANGED)]
        self.assertEqual(len(source), 70000)
        self.assertEqual(source[:-1], replacement[:-1])
        self.assertNotEqual(source[-1], replacement[-1])
        with self.assertRaises(FileExistsError):
            report.create(self.lab)

    def test_reject_wrong_display_or_handoff(self):
        for key, value in [("visible", False), ("localActions", True), ("lines", ["f" * 64]),
                           ("size", "69 KB"), ("kind", "Unity"), ("reason", ""),
                           ("lines", self.rows[5]["paint"]["lines"])]:
            with self.subTest(field=key), self.assertRaises(ValueError):
                rows = copy.deepcopy(self.rows)
                rows[2]["paint"][key] = value
                report.check(self.lab, self.log(rows))

    def test_reject_stale_selection_and_incomplete_blocks(self):
        for index, key, value in [
                (0, "review", True), (0, "verified", False), (1, "review", 2),
                (1, "returnButton", False), (1, "rendered", [64, 128]), (1, "canvas", False),
                (1, "digest", self.rows[0]["digest"]), (2, "bytes", 70001),
                (3, "paint", self.rows[0]["paint"]), (3, "includedButton", True),
                (3, "blocked", "missing"), (4, "message", False), (4, "verified", True),
                (4, "digest", self.rows[1]["digest"]), (5, "pending", True),
                (5, "includedButton", True), (6, "source", "Project")]:
            with self.subTest(index=index, field=key), self.assertRaises(ValueError):
                rows = copy.deepcopy(self.rows)
                rows[index][key] = value
                report.check(self.lab, self.log(rows))

    def test_reject_malformed_or_extra_receipts(self):
        log = self.log()
        for bad in [
                self.log(self.rows[:-1]), self.log(self.rows[::-1]), log + log,
                log.replace("8000", "15001", 1), log.replace("MAGS_REPORT_CAPTURE 8000\n", ""),
                log.replace('"review": 1', '"review": 99, "review": 1', 1),
                log + "MAGS_REPORT_BLOCKED window", log + "MAGS_REPORT_EXTRA file",
                log + "MAGS_RECEIPT 1", log + "MAGS_PIN_SINK #FFF", log + "panicked at step"]:
            with self.assertRaises(ValueError):
                report.check(self.lab, bad)

    def test_reject_changed_missing_or_linked_files(self):
        for path, contents in report.files().items():
            target = self.lab / path
            with self.subTest(asset=path), self.assertRaises(ValueError):
                target.write_bytes(contents[:-1] + bytes([contents[-1] ^ 1]))
                report.check(self.lab, self.log())
            target.write_bytes(contents)
        restored = self.lab / report.MODELS / "Missing.blend"
        restored.touch()
        with self.assertRaises(ValueError):
            report.check(self.lab, self.log())
        restored.unlink()
        image = self.lab / report.PHOTO
        moved = self.lab / "other.png"
        image.rename(moved)
        with self.assertRaises(ValueError):
            report.check(self.lab, self.log())
        image.symlink_to(moved)
        with self.assertRaises(ValueError):
            report.check(self.lab, self.log())


if __name__ == "__main__":
    unittest.main()
