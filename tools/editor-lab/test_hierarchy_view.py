"""Offline Hierarchy peer and receipt checks. No native process or Unity project."""
import json
from pathlib import Path
import tempfile
import time
import unittest
from unittest.mock import patch

from hierarchy_view import Peer, SCENE, SCOPE, SOURCE, TWIN, expected, run, verify


class HierarchyPeer(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.peer = Peer(self.root)
        self.serial = 0
        self.trace = ""
        self.request({}, command="ping")
        state = self.request(dict(action="snapshot", editorEpoch=self.peer.nonce))
        self.assertEqual([r["id"] for r in state["rows"]], [SOURCE, TWIN])
        self.assertEqual(state["rows"][0]["name"], state["rows"][1]["name"])

    def request(self, args, *, role="studio", command="editor_objects", request_id=None):
        self.serial += 1
        return self.peer.request(dict(protocol=1, role=role, command=command, timeoutMs=6000,
                                      id=request_id or str(self.serial), args=args), self.trace)

    def observation(self):
        row = expected(self.peer.nonce, len(self.peer.writes))
        self.trace += "MAGS_VIEW " + json.dumps(row) + "\n"
        return row

    def intent(self, field, value):
        return dict(action="hierarchyView", id=SOURCE, field=field, value=value,
                    editorEpoch=self.peer.nonce, expectedEpoch=self.peer.nonce, treeRevision=9,
                    revision=1+len(self.peer.writes), sceneSet=SCOPE, scene=SCENE,
                    expected=self.peer.state()["hierarchyView"], issuedMs=time.time_ns()//10**6)

    def complete(self):
        for field, value in [("hidden", True), ("pickingDisabled", True), ("hidden", False),
                             ("pickingDisabled", False), ("hidden", True)]:
            self.observation()
            result = self.request(self.intent(field, value))
            self.assertTrue(result["hierarchyViewChanged"])
            self.trace += 'MAGS_RECEIPT "hierarchyView" ok=true ms=24\n'
            poll = self.request(dict(action="status", editorEpoch=self.peer.nonce, componentOverview=True))
            self.assertEqual(poll["hierarchyView"], result["hierarchyView"])
        self.observation()
        self.trace += "MAGS_VIEW_DONE\n"

    def test_distinct_target_and_no_reissue_after_contradiction(self):
        self.complete()
        self.assertEqual(len(verify(self.peer, self.trace)), 6)
        self.assertTrue(self.peer.writes[-1]["value"])
        self.assertFalse(self.peer.state()["hierarchyView"]["hidden"])
        with self.assertRaises(ValueError):
            self.request(self.intent("hidden", True))

    def test_wrong_target_permission_generation_or_time_is_never_applied(self):
        intent = self.intent("hidden", True)
        with self.assertRaises(ValueError):
            self.request(intent)  # no painted click
        self.observation()
        with self.assertRaises(ValueError):
            self.request(intent, role="artist")
        with self.assertRaises(ValueError):
            self.request(intent, request_id="1")
        for key, value in [("editorEpoch", "stale"), ("expectedEpoch", "old"), ("scene", "Other"),
                           ("id", TWIN), ("revision", True), ("value", 1), ("sceneSet", "other"),
                           ("field", "activeSelf"), ("issuedMs", True), ("issuedMs", intent["issuedMs"]-3000),
                           ("issuedMs", intent["issuedMs"]+3000), ("treeRevision", 10),
                           ("expected", dict(intent["expected"], generation=10)),
                           ("expected", dict(intent["expected"], pickingDisabled=True))]:
            with self.subTest(key=key, value=value), self.assertRaises(ValueError):
                self.request({**intent, key: value})
        self.assertEqual(self.peer.writes, [])

    def test_foreign_project_or_reconnect_refused(self):
        with self.assertRaises(ValueError):
            self.request({}, command="ping")
        with self.assertRaises(ValueError):
            self.request(dict(action="snapshot", editorEpoch=self.peer.nonce))
        (self.peer.root / "ProjectSettings").mkdir()
        with self.assertRaises(ValueError):
            self.request(dict(action="status", editorEpoch=self.peer.nonce, componentOverview=True))

    def test_reject_receipt_drift_omissions_and_false_confidence(self):
        self.complete()
        for wrong in [self.trace.replace("ok=true", "ok=false", 1),
                      self.trace.replace("MAGS_VIEW_DONE", ""),
                      self.trace.replace("Scene flag unconfirmed.", "Hidden in Unity Scene."),
                      self.trace.replace('"dirty": false', '"dirty": 0', 1),
                      self.trace.replace(SOURCE, TWIN, 1),
                      self.trace + 'MAGS_RECEIPT "hierarchyView" ok=true ms=1\n',
                      "MAGS_VIEW_FAILED lost selection\n" + self.trace]:
            with self.assertRaises(ValueError):
                verify(self.peer, wrong)

    def test_existing_output_never_launches(self):
        import sys
        with patch("hierarchy_view.subprocess.Popen") as start, self.assertRaises(FileExistsError):
            run(self.root, Path(sys.executable), 0)
        start.assert_not_called()


if __name__ == "__main__":
    unittest.main()
