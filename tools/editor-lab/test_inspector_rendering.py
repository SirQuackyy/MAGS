"""Offline only. No application, project or Editor launch."""
import json
from pathlib import Path
import tempfile
import unittest

from inspector_rendering import RenderingPeer, run_peer, verify
from inspector_enum import EPOCH, KEY, SOURCE
from inspector_gradient import expected


class RenderingReplay(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.peer = RenderingPeer(Path(folder.name))
        self.trace = ["MAGS_RENDERING " + json.dumps(row) for row in expected()]
        self.request({}, "ping")
        state = self.request(dict(action="snapshot", editorEpoch=EPOCH))
        self.assertTrue(state["renderingFixture"])
        self.assertNotIn("gradientFixture", state)
        self.args = dict(action="inspect", op="read", id=SOURCE, editorEpoch=EPOCH, key=KEY, page=0,
                         propertyPage=0, revision=1)

    def request(self, args, command="editor_objects"):
        return self.peer.request(dict(protocol=1, id=str(len(self.peer.seen)), command=command,
                                      role="studio", timeoutMs=6000, args=args), "\n".join(self.trace[:2]))

    def test_sparse_and_unnamed_high_slots_with_incomplete_neighbor(self):
        valid, bad = self.request(self.args)["inspector"]["detail"]["properties"]
        self.assertFalse(valid["editable"] or bad["editable"])
        self.assertNotIn("layerMaskEdit", valid)
        data = valid["renderingMaskPreview"]
        self.assertEqual(len(data["slots"]), 32)
        self.assertEqual([(i, name) for i, name in enumerate(data["slots"]) if (1 << i) & data["mask"]],
                         [(0, "World"), (15, "Rim"), (31, "")])
        self.assertEqual(len(bad["renderingMaskPreview"]["slots"]), 31)
        with self.assertRaises(ValueError):
            self.request(self.args)
        log = "\n".join(self.trace[:2] + ['MAGS_RECEIPT "inspect" ok=true ms=11'] + self.trace[2:]
                        + ["MAGS_RENDERING_DONE"])
        self.assertEqual(verify(self.peer, log), expected())
        for wrong in [log.replace('"painted": 3', '"painted": 2'), log.replace("ok=true", "ok=false"),
                      log.replace('"hover": true', '"hover": false'), log + "\nMAGS_CURVE_DONE",
                      log.replace("MAGS_RENDERING", "MAGS_GRADIENT")]:
            with self.assertRaises(ValueError):
                verify(self.peer, wrong)

    def test_culling_layer_actions_and_competing_fixture_flags_are_rejected(self):
        for patch in ({"op": "set", "kind": "LayerMask"}, {"key": "another"}, {"revision": 2}):
            with self.assertRaises(ValueError):
                self.request({**self.args, **patch})
        self.assertEqual(self.peer.reads, [])
        self.peer.marker.write_text("gone")
        with self.assertRaises(ValueError):
            self.request(self.args)
        for other in ("curve", "layers", "gradient"):
            with self.assertRaises(ValueError):
                run_peer(None, None, 0, RenderingPeer, verify, attached=False, rendering=True, **{other: True})


if __name__ == "__main__":
    unittest.main()
