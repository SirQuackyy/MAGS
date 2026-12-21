"""Scoped offline tests. No Editor process or status invocation."""
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import lighting_bake_close as close
import lighting_bake_scene as study
from test_lighting_bake_scene import EPOCH, PID, fixture, hierarchy


class ExitChecks(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve() / "Lab"
        for name in ["inbox", "jobs"]:
            (self.root / "Library/AgentBridge" / name).mkdir(parents=True)
        self.ready = fixture()
        self.files = {study.SCENE: self.ready["sceneHash"], study.SCENE + ".meta": self.ready["metaHash"]}
        self.proof = study.revision(EPOCH, study.scene_state(hierarchy(), EPOCH), self.ready, self.files)
        self.lease = dict(nonce=self.ready["nonce"])
        self.witness = dict(self.ready, observations=42)
        for name, obj in [(study.READY, self.ready), (study.FINAL, self.witness), (study.VERIFIED, self.proof)]:
            (self.root / name).write_text(json.dumps(obj))
        (self.root / study.STOP).write_text(self.ready["nonce"])
        for attr, result in [("launch", self.lease), ("identity", self.lease), ("assets", self.files)]:
            target = patch.object(study, attr, return_value=result)
            target.start()
            self.addCleanup(target.stop)

    def test_stale_revision_refuses_exit_before_publication(self):
        for snapshot in (dict(hierarchy(), revision=8), dict(hierarchy(), sceneSet="9" * 32),
                         dict(hierarchy(), selection={"id": "third"}), dict(hierarchy(), dirty=True)):
            with patch.object(study, "call", side_effect=[dict(running=False), snapshot]), self.assertRaises(RuntimeError):
                close.close(self.root, PID)
            self.assertFalse((self.root / study.CLOSE).exists())

    def test_only_exact_session_once_then_reconcile_without_ipc(self):
        def exit_reply(_):
            self.assertEqual((self.root / study.CLOSE).read_text(), close.intent(self.ready))
            (self.root / study.CLOSING).write_text(json.dumps(self.witness))
        with patch.object(study, "call", side_effect=[dict(running=False), hierarchy()]), \
                patch.object(close.time, "sleep", side_effect=exit_reply), patch.object(close, "gone", return_value=True):
            result = close.close(self.root, PID)
        original = (self.root / study.CLOSE).stat().st_mtime_ns
        with patch.object(study, "call", side_effect=AssertionError("unexpected dispatch")), \
                patch.object(close, "gone", return_value=True):
            self.assertEqual(close.reconcile(self.root, PID), result)
            with self.assertRaises(RuntimeError):
                close.close(self.root, PID)
            self.assertEqual((self.root / study.CLOSE).stat().st_mtime_ns, original)
            with self.assertRaises(RuntimeError):
                close.reconcile(self.root, PID + 1)
            (self.root / "Temp").mkdir()
            (self.root / "Temp/UnityLockfile").touch()
            with self.assertRaises(RuntimeError):
                close.reconcile(self.root, PID)

    def test_unfinished_native_activity_or_stale_ticket_never_closes(self):
        (self.root / study.NATIVE).write_text("{}")
        with patch.object(study, "call", side_effect=[dict(running=False), hierarchy()]), self.assertRaises(RuntimeError):
            close.close(self.root, PID)
        self.assertFalse((self.root / study.CLOSE).exists())
        (self.root / study.CLOSE).write_text("wrong")
        (self.root / study.CLOSING).write_text(json.dumps(self.witness))
        with self.assertRaises(RuntimeError):
            close.reconcile(self.root, PID)

    def test_pending_editor_jobs_and_broken_close_links_are_busy(self):
        (self.root / "Library/AgentBridge/jobs/pending.json").touch()
        with patch.object(study, "call", side_effect=[dict(running=False), hierarchy()]), self.assertRaises(RuntimeError):
            close.close(self.root, PID)
        (self.root / study.CLOSE).symlink_to("missing")
        with patch.object(study, "call", side_effect=AssertionError("unexpected dispatch")), self.assertRaises(RuntimeError):
            close.close(self.root, PID)


if __name__ == "__main__":
    unittest.main()
