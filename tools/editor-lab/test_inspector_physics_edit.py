"""Offline BoxCollider fixture tests. Never starts a desktop or a Unity project."""
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from inspector_enum import EPOCH, KEY, SOURCE, run_peer
from inspector_physics_edit import AFTER, BEFORE, EXCLUDE, INCLUDE, PhysicsPeer, expected, pair, verify


class PhysicsReplay(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.peer = PhysicsPeer(Path(temp.name))
        self.log = ["MAGS_ENUM " + json.dumps(row) for row in expected()]
        self.ref = dict(action="inspect", id=SOURCE, key=KEY, page=0, propertyPage=0, editorEpoch=EPOCH)
        table = [""] * 32
        table[0], table[5] = "Default", "UI"
        self.change = dict(**self.ref, revision=2, op="set", path=INCLUDE, kind="LayerMask", value=-2147483615,
                           previousMask=-2147483647, layerTable=table, signature="2" * 64,
                           physicsOverride=dict(version=1, path=INCLUDE, include=BEFORE, exclude=AFTER, priority=7))
        self.ask({}, 0, "ping")
        self.ask(dict(action="snapshot", editorEpoch=EPOCH), 0)

    def ask(self, args, index, command="editor_objects"):
        req = dict(id=str(len(self.peer.seen)), role="studio", protocol=1, timeoutMs=6000, command=command, args=args)
        return self.peer.request(req, "\n".join(self.log[:index]))

    def review(self):
        panel = self.ask(dict(**self.ref, revision=1, op="read"), 2)["inspector"]
        a, b, priority = panel["detail"]["properties"]
        self.assertEqual((a["displayValues"], b["displayValues"], priority["value"]), ([BEFORE], [BEFORE], 3))
        self.assertEqual(b["physicsOverride"]["path"], EXCLUDE)
        self.assertEqual((a["layerMaskEdit"], b["layerMaskEdit"]), (2, 2))
        self.ask(dict(action="status", editorEpoch=EPOCH, componentOverview=True), 10)
        with self.assertRaises(ValueError):
            self.ask(self.change, 11)
        fresh = self.ask(dict(**self.ref, revision=2, op="read"), 13)["inspector"]
        include, exclude, priority = fresh["detail"]["properties"]
        self.assertEqual(a["displayValues"], include["displayValues"])
        self.assertEqual(a["layerTable"], include["layerTable"])
        self.assertEqual((exclude["displayValues"], priority["value"]), ([AFTER], 7))
        self.assertFalse(self.peer.sets)

    def test_only_authorized_side_changes_once_and_both_high_bits_survive(self):
        self.review()
        panel = self.ask(self.change, 16)["inspector"]
        a, b, priority = panel["detail"]["properties"]
        self.assertEqual((a["displayValues"], b["displayValues"], priority["value"]), ([AFTER], [AFTER], 7))
        self.assertEqual(BEFORE ^ AFTER, 32)
        self.assertEqual(self.peer.sets, [AFTER])
        receipts = self.log.copy()
        for index in (16, 13, 2):
            receipts.insert(index, 'MAGS_RECEIPT "inspect" ok=true ms=2')
        receipts.append("MAGS_ENUM_DONE")
        self.assertEqual(verify(self.peer, "\n".join(receipts)), expected())
        for changed in (receipts[:-1], receipts + [receipts[2]],
                        [r.replace('"priority": 7', '"priority": 3') for r in receipts],
                        [r.replace(INCLUDE, EXCLUDE) for r in receipts]):
            with self.assertRaises(ValueError):
                verify(self.peer, "\n".join(changed))
        with self.assertRaises(ValueError):
            self.ask(self.change, 16)

    def test_equal_masks_cannot_retarget_and_mixed_or_dropped_reviews_fail(self):
        self.review()
        for key, value in [("physicsOverride", pair(1)), ("physicsOverride", pair(2, EXCLUDE)),
                           ("physicsOverride", {**pair(2), "priority": 3}),
                           ("physicsOverride", {**pair(2), "exclude": BEFORE}),
                           ("renderingReview", pair(2)), ("path", EXCLUDE), ("kind", "RenderingLayerMask"),
                           ("layerTable", [""] * 32), ("value", 33), ("propertyPage", 1), ("revision", 1)]:
            with self.assertRaises(ValueError, msg=key):
                self.ask({**self.change, key: value}, 16)
        with self.assertRaises(ValueError):
            self.ask({k: v for k, v in self.change.items() if k != "physicsOverride"}, 16)
        self.assertFalse(self.peer.sets)

    def test_identity_and_mutually_exclusive_replay_gate(self):
        self.peer.marker.write_text("another fixture")
        with self.assertRaises(ValueError):
            self.ask(dict(**self.ref, revision=1, op="read"), 2)
        with patch("inspector_enum.subprocess.Popen") as spawn:
            for other in ("layers", "flags", "render_edit", "rendering"):
                with self.assertRaises(ValueError):
                    run_peer(self.peer.root, Path(__file__), 0, PhysicsPeer, verify, attached=False,
                             physics=True, **{other: True})
            spawn.assert_not_called()


if __name__ == "__main__":
    unittest.main()
