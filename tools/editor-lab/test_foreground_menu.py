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


def events(stream=71):
    def event(i):
        step, angle, dirty = fg.STATES[i]
        return record("MAGS_FOREGROUND", step=step, angle=angle, dirty=dirty, revision=20+i,
                      id=fg.TARGET, active=True, stream=stream, seq=10+10*i, projection=2+i, age=50)
    return [event(0), record("MAGS_FOREGROUND_RING", seq=14, age=80, axis=1, stream=stream, projection=2, x=420, y=305),
            'MAGS_RECEIPT "begin" ok=true ms=4',
            *[f"MAGS_PROPOSAL 2 1 {120+i}" for i in range(50)],
            record("MAGS_FOREGROUND_RELEASE", moves=50, axis=1, active=True, value=25., preview=True, revision=20, previewAck=168),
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
    def test_pose_requires_a_fresh_matching_scene_paint(self):
        for idx, key, value in [(0, "seq", 15), (1, "projection", 1), (1, "seq", True),
                                (55, "seq", 14), (56, "seq", 20), (57, "age", 251), (59, "age", -1),
                                (55, "projection", 2), (56, "projection", 3), (57, "projection", 4),
                                (59, "projection", 5), (57, "age", 0.0), (59, "seq", None)]:
            lines = events()
            prefix, payload = lines[idx].split(" ", 1)
            row = json.loads(payload)
            row[key] = value
            lines[idx] = record(prefix, **row)
            with self.subTest(idx=idx, key=key, value=value), self.assertRaises(ValueError):
                verify(lines)

    def test_preview_acknowledgement_must_match_a_unique_proposal(self):
        for invalid in ('null', 'true', '0', '119', '168.0', '170'):
            with self.subTest(ack=invalid), self.assertRaises(ValueError):
                verify([v.replace('"previewAck": 168', '"previewAck": ' + invalid) for v in events()])
        for bad in ('0', '120', '119', str(2**64)):
            with self.subTest(stamp=bad), self.assertRaises(ValueError):
                verify([v.replace('MAGS_PROPOSAL 2 1 121', 'MAGS_PROPOSAL 2 1 ' + bad) for v in events()])

    def test_all_real_receipts_required(self):
        lines = events()
        self.assertEqual([r["action"] for r in verify(lines)["receipts"]], ["begin", "commit", "save"])
        for i in range(len(lines)):
            with self.subTest(removed=i), self.assertRaises(ValueError):
                verify(lines[:i]+lines[i+1:])
            with self.subTest(duplicate=i), self.assertRaises(ValueError):
                verify(lines[:i]+[lines[i]]+lines[i:])

    def test_camera_generation_zero_through_u64_max(self):
        for generation in (0, 1, 2**64 - 1):
            result = verify(events(generation))
            self.assertEqual(result["ring"]["stream"], generation)
            self.assertEqual([r["stream"] for r in result["records"]], [generation] * len(fg.STATES))

    def test_every_camera_generation_must_be_the_same_u64(self):
        for bad in (False, True, 0.0, 1.0, -1, 2**64, "0", None):
            with self.subTest(all_records=bad), self.assertRaises(ValueError):
                verify(events(bad))
        for i, line in enumerate(events(0)):
            if '"stream": 0' not in line:
                continue
            for replacement in ('1', 'false', '0.0', '-1', str(2**64), 'null'):
                lines = events(0)
                lines[i] = line.replace('"stream": 0', '"stream": ' + replacement)
                with self.subTest(changed=i, replacement=replacement), self.assertRaises(ValueError):
                    verify(lines)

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

    def wait_fixture(self, samples, elapsed, *, changed=None, epoch="a"):
        peer = object.__new__(fg.Peer)
        peer.root, peer.pid, peer.steps, peer.epoch = Path("/Lab"), 3701, ["ping", "select"], "a"
        receipt = dict(epoch=epoch, selection=dict(id=fg.TARGET, name=fg.LANTERN, scene=fg.SCENE, parent=fg.PIER,
                       dirty=False, prefab=True, light=3, overrides=False, position=[1.4, 1.6, .9],
                       rotation=[0, 0, 0], scale=[.7, 1, .45]))
        beats = [dict(protocol=1, pid=peer.pid, projectPath="/Lab", unityVersion="6000.5.10f1", utcMs=s,
                      isPlaying=False, isCompiling=False, isUpdating=False, busyJobId=None) for s in samples]
        if changed:
            beats[-1].update(changed)
        with patch.object(fg, "guarded"), patch.object(fg, "read", side_effect=[json.dumps(b).encode() for b in beats]), \
             patch.object(Path, "resolve", lambda path, **kw: path), patch.object(fg.time, "sleep"), \
             patch.object(fg.time, "monotonic", side_effect=[0, *[v/1000 for v in elapsed], 31]), \
             patch.object(fg.time, "time_ns", side_effect=[0, *[v*10**6 for v in elapsed]]), \
             patch.object(fg, "call", side_effect=AssertionError("Selection wait dispatched a command")):
            return peer.selection_idle(receipt)

    def test_selection_wait_requires_fresh_post_stall_beats_without_replay(self):
        ticks = [0, 1000, 1000, 1000, 11000, 12000, 13000]
        self.assertEqual(self.wait_fixture(ticks, [0, 1001, 1200, 10000, 11000, 12000, 13000]),
                         [11000, 12000, 13000])
        self.assertEqual(self.wait_fixture([1000, 2000, 7500, 8610, 9700], [1000, 2000, 7500, 8610, 9700]),
                         [7500, 8610, 9700])
        with self.assertRaises(TimeoutError):
            self.wait_fixture([0, 0, 0], [1, 12000, 29000])

    def test_selection_wait_fails_on_changed_editor_or_reload(self):
        for patch_data in (dict(pid=7), dict(projectPath="/other"), dict(isPlaying=True), dict(isCompiling=True),
                           dict(isUpdating=True), dict(busyJobId="elsewhere"), dict(protocol=2),
                           dict(unityVersion="6000.5.9f1"), dict(utcMs=900), dict(utcMs=9999), dict(utcMs=True)):
            with self.subTest(patch_data=patch_data), self.assertRaises(ValueError):
                self.wait_fixture([1000, 2000, 3000], [1000, 2000, 3000], changed=patch_data)
        with self.assertRaises(ValueError):
            self.wait_fixture([], [], epoch="b")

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
