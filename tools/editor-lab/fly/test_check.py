"""Strict synthetic checks only. Never launch a process or touch an actual lab."""
import json
import math
from pathlib import Path
import tempfile
import time
import unittest

import check


class Flight(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name).resolve() / "Lab"
        files = {
            ".mags-disposable": b"", "Assets/Editor/PierLab.cs": b"fixture",
            "ProjectSettings/ProjectVersion.txt": b"m_EditorVersion: 6000.5.10f1\n",
            check.NORTH: b"simulated input", check.NORTH+".meta": b"fixture metadata", check.VIEW: b"bridge",
        }
        for name, payload in files.items():
            path = self.root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(payload)
        self.work = self.root / check.RECORD
        self.pid = 1234

    def start(self, history=False):
        if history:
            (self.root / check.ALIGNMENT).write_bytes(b"bounded camera history")
        ticket = check.prepare(self.root, history)
        (self.work/"issued").write_text(ticket)
        self.now = time.time_ns() // 1_000_000
        self.first = dict(ticket=ticket, pid=self.pid, initialDirty=False, startedUtcMs=self.now,
                          sceneHash=check.digest(self.root/check.NORTH), reason="ready")
        (self.work/"ready.json").write_text(json.dumps(self.first))

    def row(self, tick=1, x=0, angle=0, session=1, **overrides):
        row = dict(tick=tick, utcMs=self.now+tick, elapsedMs=tick+.25, session=session, ack=tick,
                   seq=tick, p=[x, 0, 5], q=[0, math.sin(angle), 0, math.cos(angle)],
                   dirty=False, orthographic=False)
        return dict(row, **overrides)

    def end(self, rows):
        samples = self.work/"samples.jsonl"
        samples.write_text("".join(json.dumps(row) + "\n" for row in rows))
        receipt = dict(self.first, reason="stop", dirtySeen=False, finalDirty=False, count=len(rows),
                       samplesHash=check.digest(samples), sessions=rows[-1]["session"] if rows else 0,
                       ticks=50, endedUtcMs=self.now+60)
        (self.work/"closed.json").write_text(json.dumps(receipt))
        return receipt

    def test_unmarked_linked_locked_and_reused_destinations_fail_closed(self):
        marker = self.root / ".mags-disposable"
        marker.write_text("real project")
        with self.assertRaises(RuntimeError):
            check.prepare(self.root)
        marker.write_bytes(b"")
        lock = self.root / "Temp/UnityLockfile"
        lock.parent.mkdir()
        lock.touch()
        with self.assertRaises(RuntimeError):
            check.prepare(self.root)
        lock.unlink()
        (self.root/"Library").symlink_to(self.root/"Assets", target_is_directory=True)
        with self.assertRaises(RuntimeError):
            check.prepare(self.root)
        (self.root/"Library").unlink()
        self.start()
        with self.assertRaises(RuntimeError):
            check.prepare(self.root)
        with self.assertRaises(RuntimeError):
            check.stop(self.root, self.pid+1)
        self.assertFalse((self.work/"stop").exists())

    def test_only_real_overlapping_translation_and_rotation_in_one_session_count(self):
        self.start()
        rows = [self.row(), self.row(2, 1), self.row(3, 1, .1), self.row(4, 2, .2),
                self.row(14, 10, 0, 2, ack=0, seq=0), self.row(15, 10, math.pi, 2)]
        self.end(rows)
        result = check.verify(self.root, self.pid)
        self.assertEqual((result["moved"], result["rotated"], result["simultaneousUpdates"]), (2, 2, 1))
        self.assertEqual(result["sessions"], 2)
        (self.work/"samples.jsonl").write_text("[]")
        with self.assertRaises(RuntimeError):
            check.verify(self.root, self.pid)

    def test_invalid_pose_dirty_scene_missing_ticks_and_sequence_regression_are_rejected(self):
        self.start()
        for bad in (self.row(3), self.row(2, dirty=True), self.row(2, p=[math.nan,0,0]),
                    self.row(2, q=[0,0,0,0]), self.row(2, ack=0), self.row(2, seq=0),
                    self.row(2, utcMs=self.now-100), self.row(2, orthographic=True)):
            self.end([self.row(), bad])
            with self.assertRaises(RuntimeError):
                check.verify(self.root, self.pid)
        self.end([])
        with self.assertRaises(RuntimeError):
            check.verify(self.root, self.pid)

    def test_optional_per_capture_channel_binds_history_and_rejects_overwritten_ring_slots(self):
        self.start(history=True)
        sparse = [self.row(), self.row(2)]
        self.end(sparse)
        lease = check.read(self.work, "lease.json")
        def write_history(seq):
            history = self.work/"history.jsonl"
            rows = [dict(r, seq=i, observedMs=self.now+8, elapsedMs=r["tick"]) for r, i in zip(sparse, seq)]
            history.write_text("".join(json.dumps(row)+"\n" for row in rows))
            record = dict(self.first, reason="closed", dirtySeen=False, count=2, sessions=1,
                          alignment=lease["alignment"], history=lease["history"],
                          samplesHash=check.digest(history), endedUtcMs=self.now+10)
            (self.work/"history-closed.json").write_text(json.dumps(record))
        write_history([1, 2])
        self.assertEqual(check.verify(self.root, self.pid)["history"]["samples"], 2)
        write_history([1, 3])
        with self.assertRaises(RuntimeError):
            check.verify(self.root, self.pid)
        write_history([1, 2])
        (self.root/check.ALIGNMENT).write_bytes(b"changed source")
        with self.assertRaises(RuntimeError):
            check.verify(self.root, self.pid)

    def test_interval_uses_new_heading_and_excludes_transitions_outside_window(self):
        self.start()
        self.end([self.row(1, -100), self.row(2), self.row(3, 1, math.pi/4),
                  self.row(4, 1, math.pi/4), self.row(8, 1, math.pi/4, 2)])
        interval = check.verify(self.root, self.pid, (self.now + 2, self.now + 4))["interval"]
        self.assertEqual((interval["samples"], interval["moved"], interval["simultaneousUpdates"]), (3, 1, 1))
        self.assertAlmostEqual(interval["forwardWhileTurning"], 1)
        self.assertAlmostEqual(interval["rightWhileTurning"], 0)
        self.assertAlmostEqual(interval["turningDistance"], 1)
        with self.assertRaises(RuntimeError):
            check.verify(self.root, self.pid, (self.now, self.now + 8))
        with self.assertRaises(RuntimeError):
            check.verify(self.root, self.pid, (self.now + 8, self.now + 9))

    def test_a_dirty_interval_or_changed_saved_scene_cannot_pass_as_read_only(self):
        self.start()
        receipt = self.end([self.row()])
        (self.work/"closed.json").write_text(json.dumps(dict(receipt, dirtySeen=True)))
        with self.assertRaises(RuntimeError):
            check.verify(self.root, self.pid)
        self.end([self.row()])
        (self.root / check.NORTH).write_bytes(b"different content")
        with self.assertRaises(RuntimeError):
            check.verify(self.root, self.pid)


if __name__ == "__main__":
    unittest.main()
