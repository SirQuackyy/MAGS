"""Offline negative cases for the Build Log replay."""
import json
from pathlib import Path
import tempfile
import unittest

import build_receipt as lab


def trace(change=None):
    records = []
    for step, phase in enumerate(lab.PHASES):
        row = dict(phase=phase, target="webgl", step=step,
                   observed=lab.digest(lab.OTHER if step == 2 else lab.GOOD))
        if step:
            row.update(status="Unity succeeded", duration=1350, head="1" * 40,
                       warnings=2, errors=0, files=1, bytes=len(lab.GOOD), manifest=lab.manifest(),
                       development=True, runner=False,
                       notice="Output bytes or file list changed after the build." if step == 2
                       else "Git head and output contents matched at this check. Signing is separate.")
        if change and step == change[0]:
            row[change[1]] = change[2]
        records.append(lab.PREFIX + json.dumps(row))
    return records + [lab.DONE]


class BuildReceipt(unittest.TestCase):
    def test_full_replay(self):
        result = lab.verify("\n".join(trace()))
        self.assertEqual(result["painted"], ["ready", "Matched", "Changed", "Matched"])
        self.assertEqual(result["clicks"], 3)

    def test_same_length_change_and_actual_recovery(self):
        self.assertEqual(len(lab.GOOD), len(lab.OTHER))
        for change in [(1, "target", "ios"), (1, "head", ""), (2, "phase", "Matched"),
                       (2, "runner", True), (2, "bytes", 0), (2, "observed", lab.digest(lab.GOOD)),
                       (2, "manifest", "0" * 64), (3, "head", "2" * 40), (3, "phase", "Changed"),
                       (3, "observed", lab.digest(lab.OTHER)), (3, "status", "Unknown result"),
                       (3, "notice", "unverified"), (3, "errors", False)]:
            with self.subTest(change=change), self.assertRaises(ValueError):
                lab.verify("\n".join(trace(change)))

    def test_missing_duplicate_or_failure(self):
        rows = trace()
        for bad in (rows[:-1], rows[1:], rows + [lab.DONE], rows[:-1] + ["MAGS_LOG_REPLAY_FAILED"],
                    [rows[0], rows[1], rows[1], rows[3], rows[4]]):
            with self.assertRaises(ValueError):
                lab.verify("\n".join(bad))

    def test_capture_acknowledges_one_observation_once(self):
        with tempfile.TemporaryDirectory() as temp:
            out = Path(temp).resolve() / "out"
            lab.prepare(out)
            root = out / "Lab"
            rows = trace()
            for step in (1, 2):
                line = rows[step] + "\n"
                lab.acknowledge(root, step, line)
                ack = root / "Library" / f"receipt-{step}.ack"
                self.assertEqual(ack.read_text(), lab.digest(rows[step].encode()))
                with self.assertRaises(FileExistsError):
                    lab.acknowledge(root, step, rows[3] + "\n")
                self.assertEqual(ack.read_text(), lab.digest(rows[step].encode()))
            for step in (0, 3):
                with self.assertRaises(ValueError):
                    lab.acknowledge(root, step, rows[step] + "\n")

    def test_private_fixture_and_cleanup(self):
        with tempfile.TemporaryDirectory() as temp:
            out = Path(temp).resolve() / "out"
            env = lab.prepare(out)
            self.assertEqual(env["GIT_ALLOW_PROTOCOL"], "")
            self.assertEqual(env["MAGS_DISABLE_STREAM"], "1")
            self.assertFalse(any(key.endswith(("TOKEN", "PASS")) for key in env))
            lab.closed(out / "Lab")
            with self.assertRaises(FileExistsError):
                lab.prepare(out)
            (out / "Lab/run-last-leftover").mkdir()
            with self.assertRaises(ValueError):
                lab.closed(out / "Lab")
