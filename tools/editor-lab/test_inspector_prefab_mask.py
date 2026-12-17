"""Replay-contract checks only. No GUI, Editor or project."""
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from inspector_prefab_mask import BEFORE, EPOCH, FIELD, KEY, SAVED, SOURCE, PrefabMaskPeer, expected, pair, run_peer, verify


class PrefabReview(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.peer = PrefabMaskPeer(Path(temp.name))
        self.count = 0
        self.lines = ["MAGS_ENUM " + json.dumps(x) for x in expected()]
        self.ref = dict(action="inspect", id=SOURCE, key=KEY, page=0, propertyPage=0, editorEpoch=EPOCH)
        self.edit = dict(**self.ref, op="revert", revision=2, path=FIELD, proof="2" * 64,
                         signature="1" * 64, layerReview=pair(2))
        self.ask({}, 0, "ping")
        self.ask(dict(action="snapshot", editorEpoch=EPOCH), 0)

    def ask(self, args, count, command="editor_objects"):
        self.count += 1
        req = dict(id=str(self.count), role="studio", protocol=1, timeoutMs=6000, command=command, args=args)
        return self.peer.request(req, "\n".join(self.lines[:count]))

    def refresh(self):
        first = self.ask(dict(**self.ref, op="read", revision=1), 2)["inspector"]
        self.assertEqual(first["detail"]["properties"][0]["displayValues"], [BEFORE])
        self.assertEqual(first["detail"]["properties"][0]["revert"]["layerReview"], pair(1))
        self.assertNotIn("layerReview", first["detail"]["properties"][1]["revert"])
        self.ask(dict(action="status", editorEpoch=EPOCH, componentOverview=True), 6)
        current = self.ask(dict(**self.ref, op="read", revision=2), 8)["inspector"]
        self.assertEqual(first["signature"], current["signature"])
        self.assertEqual(current["detail"]["properties"][0]["revert"]["layerReview"], pair(2))

    def test_confirm_once_after_cancel_and_renamed_layer_on_same_component(self):
        self.refresh()
        result = self.ask(self.edit, 11)
        row = result["inspector"]["detail"]["properties"][0]
        self.assertEqual(row["displayValues"], [SAVED])
        self.assertEqual(row["layerNames"], ["Default", "Overlay"])
        self.assertEqual(row["prefabOrigin"], "inherited")
        self.assertNotIn("revert", row)
        self.assertTrue(result["componentEdited"])
        self.assertTrue(result["inspector"]["components"][0]["override"])
        sibling = result["inspector"]["detail"]["properties"][1]
        self.assertTrue(sibling["override"])
        self.assertEqual(sibling["displayValues"], [-1])
        with self.assertRaises(ValueError):
            self.ask(self.edit, 11)
        trace = self.lines.copy()
        receipt = 'MAGS_RECEIPT "inspect" ok=true ms=3'
        for i in (11, 8, 2):
            trace.insert(i, receipt)
        trace.append("MAGS_ENUM_DONE")
        self.assertEqual(verify(self.peer, "\n".join(trace)), expected())
        for bad in (trace[:-1], trace + [receipt], [trace[2], *trace[:2], *trace[3:]],
                    [r.replace("Overlay", "UI") for r in trace], [r.replace("Disable 1", "Enable 1") for r in trace],
                    [r.replace('"retired": true', '"retired": 1') for r in trace], trace[:6] + ["MAGS_ENUM_FAILED"] + trace[6:]):
            with self.assertRaises(ValueError):
                verify(self.peer, "\n".join(bad))

    def test_no_direct_set_older_pair_or_stale_grant(self):
        self.refresh()
        wrong = pair(2)
        wrong["layerTable"][29] = "Unselected name"
        for key, v in [("proof", "1" * 64), ("key", "other"), ("path", "legacyMask"), ("op", "set"),
                       ("revision", 1), ("editorEpoch", "changed"), ("layerReview", pair(1)),
                       ("layerReview", wrong), ("layerReview", dict(pair(2), previousMask=1)),
                       ("layerReview", dict(pair(2), sourceMask=True)), ("propertyPage", False),
                       ("signature", "2" * 64), ("value", SAVED), ("layerReview", None)]:
            with self.subTest(key=key, replacement=v), self.assertRaises(ValueError):
                self.ask({**self.edit, key: v}, 11)
        with self.assertRaises(ValueError):
            self.ask(self.edit, 10)
        self.assertFalse(self.peer.sets)

    def test_candidate_requires_own_challenge_and_foreground(self):
        self.ask(dict(**self.ref, op="read", revision=1), 2)
        with self.assertRaises(ValueError):
            self.ask(self.edit, 4)
        self.lines[5] = self.lines[5].replace('"pane"', '"text"')
        with self.assertRaises(ValueError):
            self.ask(dict(action="status", editorEpoch=EPOCH, componentOverview=True), 6)
        self.peer.marker.write_text("changed")
        with self.assertRaises(ValueError):
            self.ask(dict(action="status", editorEpoch=EPOCH, componentOverview=True), 6)
        self.assertEqual(self.peer.revision, 1)
        self.assertFalse(self.peer.sets)

    def test_switches_are_exclusive_before_any_app_can_start(self):
        with patch("inspector_enum.subprocess.Popen") as spawn:
            for conflict in (dict(attached=True), dict(attached=False, layers=True), dict(attached=False, physics=True)):
                with self.assertRaises(ValueError):
                    run_peer(self.peer.root, Path(__file__), 0, PrefabMaskPeer, verify, prefab_mask=True, **conflict)
            spawn.assert_not_called()


if __name__ == "__main__":
    unittest.main()
