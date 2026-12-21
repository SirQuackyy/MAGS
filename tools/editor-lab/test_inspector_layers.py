"""Offline checks. No desktop, Editor, helper process, service or project."""
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from inspector_layers import AFTER, BEFORE, EPOCH, KEY, SOURCE, LayerPeer, expected, names, run_peer, verify


class LayerFixture(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.peer = LayerPeer(Path(tmp.name))
        self.count = 0
        self.lines = ["MAGS_ENUM " + json.dumps(row) for row in expected()]
        self.ref = dict(action="inspect", id=SOURCE, key=KEY, page=0, propertyPage=0, editorEpoch=EPOCH)
        self.edit = dict(**self.ref, op="set", revision=2, path="m_CullingMask", kind="LayerMask",
                         value=AFTER, previousMask=BEFORE, layerTable=names(2), signature="2" * 64)
        self.ask({}, 0, "ping")
        self.ask(dict(action="snapshot", editorEpoch=EPOCH), 0)

    def ask(self, args, n, command="editor_objects"):
        self.count += 1
        req = dict(id=str(self.count), role="studio", protocol=1, timeoutMs=6000, command=command, args=args)
        return self.peer.request(req, "\n".join(self.lines[:n]))

    def review(self):
        first = self.ask(dict(**self.ref, revision=1, op="read"), 2)
        mask, old = first["inspector"]["detail"]["properties"]
        self.assertEqual(mask["layerNames"], ["Default", ""])
        self.assertNotIn("layerMaskEdit", old)
        self.ask(dict(action="status", editorEpoch=EPOCH, componentOverview=True), 10)
        fresh = self.ask(dict(**self.ref, revision=2, op="read"), 13)
        self.assertEqual(fresh["inspector"]["detail"]["properties"][0]["layerTable"][5], "Overlay")

    def test_one_in_memory_mask_edit_and_ordered_receipts(self):
        self.review()
        result = self.ask(self.edit, 16)
        row = result["inspector"]["detail"]["properties"][0]
        self.assertEqual(row["displayValues"], [-(1 << 31) + 33])
        self.assertEqual(row["layerNames"], ["Default", "Overlay", ""])
        receipt = 'MAGS_RECEIPT "inspect" ok=true ms=1'
        trace = self.lines.copy()
        for i in (16, 13, 2):
            trace.insert(i, receipt)
        trace.append("MAGS_ENUM_DONE")
        self.assertEqual(verify(self.peer, "\n".join(trace)), expected())
        for broken in (trace[:-1], trace + [receipt], [trace[2], *trace[:2], *trace[3:]],
                       [line.replace("Overlay", "UI") for line in trace],
                       [line.replace('"dirty": true', '"dirty": 1') for line in trace]):
            with self.assertRaises(ValueError):
                verify(self.peer, "\n".join(broken))
        with self.assertRaises(ValueError):
            self.ask(self.edit, 16)

    def test_rejects_wrong_target_table_receipt_and_signed_integer(self):
        self.review()
        for key, value in [("id", "different"), ("key", "wrong"), ("path", "legacyMask"),
                           ("revision", 1), ("layerTable", names(1)), ("previousMask", 1),
                           ("value", 33), ("value", True), ("signature", "1" * 64),
                           ("propertyPage", False), ("editorEpoch", "fresh")]:
            with self.assertRaises(ValueError, msg=key):
                self.ask({**self.edit, key: value}, 16)
        with self.assertRaises(ValueError):
            self.ask(self.edit, 15)
        self.assertFalse(self.peer.sets)

    def test_cancel_stale_attempt_and_swapped_lab_cannot_write(self):
        self.ask(dict(**self.ref, revision=1, op="read"), 2)
        with self.assertRaises(ValueError):
            self.ask(self.edit, 7)
        self.ask(dict(action="status", editorEpoch=EPOCH, componentOverview=True), 10)
        with self.assertRaises(ValueError):
            self.ask(self.edit, 11)
        self.peer.marker.write_text("replaced")
        with self.assertRaises(ValueError):
            self.ask(dict(**self.ref, revision=2, op="read"), 13)
        self.assertFalse(self.peer.sets)

    def test_refuses_mixed_replay_switches_before_start(self):
        with patch("inspector_enum.subprocess.Popen") as spawn:
            for conflict in (dict(attached=True), dict(gradient=True, attached=False)):
                with self.assertRaises(ValueError):
                    run_peer(self.peer.root, Path(__file__), 0, LayerPeer, verify, layers=True, **conflict)
            spawn.assert_not_called()


if __name__ == "__main__":
    unittest.main()
