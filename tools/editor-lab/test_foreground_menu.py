"""Offline trace, session and serialization checks. No app, Unity or project writes."""
import copy
import json
import math
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import foreground_menu as fg


def record(prefix, **data):
    return prefix + " " + json.dumps(data)


def events():
    def event(i):
        step, angle, dirty = fg.STATES[i]
        return record("MAGS_FOREGROUND", step=step, angle=angle, dirty=dirty, revision=20+i,
                      id=fg.TARGET, active=True, stream=71)
    return [event(0), record("MAGS_FOREGROUND_RING", seq=14, age=80, axis=1, stream=71, projection=2, x=420, y=305),
            'MAGS_RECEIPT "begin" ok=true ms=4',
            *[f"MAGS_PROPOSAL 2 1 {120+i}" for i in range(50)],
            record("MAGS_FOREGROUND_RELEASE", moves=50, axis=1, active=True, value=25., preview=True, revision=20),
            'MAGS_RECEIPT "commit" ok=true ms=32', event(1), event(2), event(3),
            'MAGS_RECEIPT "save" ok=true ms=90', event(4)]


def verify(lines):
    trace = fg.Trace()
    for line in lines:
        trace.accept(line)
    return trace.complete()


def scalar_pair(angle, owner=664965552):
    lines = [f"--- !u!1001 &{owner}\n"]
    for axis, v in zip("wy", (math.cos(math.radians(angle/2)), math.sin(math.radians(angle/2)))):
        lines += ["    - target: {fileID: 1328058863711288659, guid: 6a8c4895aa17e4ae7b376a368eb7f204, type: 3}\n",
                  "      propertyPath: m_LocalRotation." + axis + "\n", f"      value: {v:.8g}\n"]
    return "".join(lines).encode()


class ForegroundTests(unittest.TestCase):
    def test_all_real_receipts_required(self):
        lines = events()
        self.assertEqual([r["action"] for r in verify(lines)["receipts"]], ["begin", "commit", "save"])
        for i in range(len(lines)):
            with self.subTest(removed=i), self.assertRaises(ValueError):
                verify(lines[:i]+lines[i+1:])
            with self.subTest(duplicate=i), self.assertRaises(ValueError):
                verify(lines[:i]+[lines[i]]+lines[i:])

    def test_focus_stream_target_and_revision(self):
        for index, old, new in [
            (0, fg.TARGET, fg.OTHER), (0, '"active": true', '"active": false'),
            (1, '"age": 80', '"age": 251'), (1, '"axis": 1', '"axis": 0'),
            (10, '2 1', '2 0'), (53, '"active": true', '"active": false'),
            (54, 'ok=true', 'ok=false'), (55, fg.TARGET, fg.OTHER), (56, '"dirty": false', '"dirty": true'),
            (56, '"revision": 22', '"revision": 21'), (57, '"stream": 71', '"stream": 72'),
            (58, '"save"', '"undo"'), (59, '"active": true', '"active": false'),
        ]:
            lines = events()
            self.assertIn(old, lines[index])
            lines[index] = lines[index].replace(old, new)
            with self.subTest(index=index), self.assertRaises(ValueError):
                verify(lines)

    def test_only_target_rotation_saved(self):
        fg.exact_delta(scalar_pair(0), scalar_pair(25))
        for a, b in [(scalar_pair(0), scalar_pair(24)), (scalar_pair(0), scalar_pair(0)),
                     (scalar_pair(0, 237581290), scalar_pair(25, 237581290)),
                     (scalar_pair(0)+b"note", scalar_pair(25)+b"other")]:
            with self.assertRaises(ValueError):
                fg.exact_delta(a, b)

    def test_console_keeps_known_warning_separate(self):
        entry = {"level": "warning", "message": "known"}
        with patch.object(fg, "KNOWN_INPUT_WARNING", fg.sha(b"known")):
            result = fg.console_report([entry, dict(entry, message="unknown"), dict(entry, level="error")])
            self.assertEqual(result, dict(knownInputManagerWarnings=1, otherWarningHashes=[fg.sha(b"unknown")],
                                          errors=[fg.sha(b"known")], limited=False))

    def test_empty_markers_and_no_repo(self):
        with tempfile.TemporaryDirectory() as where:
            root = Path(where).resolve() / "Lab"
            (root / "Library").mkdir(parents=True)
            (root / ".mags-disposable").touch()
            with self.assertRaises(FileNotFoundError):
                fg.guarded(root)
            (root / ".mags-foreground-menu").touch()
            fg.guarded(root)
            (root / ".git").touch()
            with self.assertRaises(ValueError):
                fg.guarded(root)

    def test_menu_refuses_late_identity_before_request(self):
        with tempfile.TemporaryDirectory() as where:
            peer = object.__new__(fg.Peer)
            peer.root, peer.steps = Path(where), []
            expected = dict(revision=2, treeRevision=4, selection={"id": fg.TARGET}, dirty=True, sceneSet="1")
            for changed in ("revision", "treeRevision", "selection", "sceneSet"):
                actual = copy.deepcopy(expected)
                actual[changed] = None
                with patch.object(peer, "obj", return_value=actual), self.assertRaises(ValueError):
                    peer.menu("Undo", expected)
                self.assertEqual(peer.steps, [])


if __name__ == "__main__":
    unittest.main()
