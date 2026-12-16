"""Receipt validation only. Never start a desktop or a project."""
import json
from pathlib import Path
import tempfile
import unittest

from run_last import checked_desktop, verify


def transcript():
    lines = []
    for step in ("none", "verified", "held", "composer", "replaced", "missing",
                 "wrong-kind", "foreign", "building", "failed", "restored"):
        lines.append("MAGS_RUN_INPUT " + json.dumps(dict(
            step=step, pane=step != "composer", composer=step == "composer", held=step == "held")))
        if step in ("verified", "restored"):
            lines.append('MAGS_RUN_OBSERVER {"owner":true,"exact":true,"empty":true,'
                         '"target":"macos","lastSelection":"webgl"}')
        warnings = [] if step in ("verified", "restored", "held", "composer") else [
            "no-build" if step in ("none", "building", "failed") else step]
        lines.append("MAGS_RUN_RESULT " + json.dumps(dict(
            step=step, warnings=warnings, hasOutput=step not in ("none", "building", "failed"),
            recordCurrent=step not in ("replaced", "none"))))
    return lines + ["MAGS_RUN_LAST_DONE"]


class RunLast(unittest.TestCase):
    def test_exact_replay(self):
        self.assertEqual(verify("\n".join(transcript()))["inputs"], 11)

    def test_every_missing_or_duplicate_event_fails(self):
        events = transcript()
        for index in range(len(events)):
            for replacement in ([], [events[index]] * 2):
                with self.subTest(index=index, count=len(replacement)), self.assertRaises(ValueError):
                    verify("\n".join(events[:index] + replacement + events[index + 1:]))

    def test_rejected_receipts(self):
        original = "\n".join(transcript())
        for key, bad in [
            ('"owner":true', '"owner":false'), ('"exact":true', '"exact":false'),
            ('"empty":true', '"empty":false'), ('"target":"macos"', '"target":"webgl"'),
            ('"lastSelection":"webgl"', '"lastSelection":"macos"'),
            ('"composer": true', '"composer": false'), ('"held": true', '"held": false'),
            ('"recordCurrent": false', '"recordCurrent": true'),
            ('["no-build"]', '[]'), ('["foreign"]', '["missing"]'),
            ('["replaced"]', '[]'), ('["wrong-kind"]', '[]'),
        ]:
            with self.subTest(key=key), self.assertRaises(ValueError):
                verify(original.replace(key, bad, 1))

    def test_side_effects_and_delayed_dispatch_fail(self):
        for extra in ("MAGS_RUN_LAST_BLOCKED build", "MAGS_RUN_LAST_FAILED owner",
                      "MAGS_RECEIPT build", "MAGS_RUN_OBSERVER {}"):
            with self.subTest(extra=extra), self.assertRaises(ValueError):
                verify("\n".join(transcript() + [extra]))

    def test_invalid_or_uninstrumented_desktop_rejected_without_launch(self):
        with tempfile.TemporaryDirectory() as tmp:
            candidate = Path(tmp) / "fixture"
            for data in (b"", b"not a desktop", b"\xcf\xfa\xed\xfeMAGS_RUN_OBSERVER"):
                candidate.write_bytes(data)
                candidate.chmod(0o700)
                with self.assertRaises(ValueError):
                    checked_desktop(candidate)
