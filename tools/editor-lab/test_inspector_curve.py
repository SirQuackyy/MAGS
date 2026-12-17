"""Check replay protocol, isolation, hover requirements and malformed sample handling without a native process."""
import json
from pathlib import Path
import tempfile
import unittest

from inspector_curve import CurvePeer, run_peer, verify
from inspector_enum import EPOCH, KEY, SOURCE
from inspector_gradient import expected


class CurveReplay(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.peer = CurvePeer(Path(tmp.name))
        self.rows = ["MAGS_CURVE " + json.dumps(row) for row in expected()]
        self.before = "\n".join(self.rows[:2])
        self.request({}, "ping")
        state = self.request(dict(action="snapshot", editorEpoch=EPOCH))
        self.assertTrue(state["curveFixture"])
        self.assertNotIn("gradientFixture", state)
        self.args = dict(action="inspect", op="read", id=SOURCE, editorEpoch=EPOCH, key=KEY, page=0,
                         propertyPage=0, revision=1)

    def request(self, args, command="editor_objects"):
        return self.peer.request(dict(protocol=1, id=str(len(self.peer.seen)), command=command,
                                      role="studio", timeoutMs=6000, args=args), self.before)

    def test_synthetic_keys_complete_samples_and_broken_neighbor(self):
        valid, broken = self.request(self.args)["inspector"]["detail"]["properties"]
        self.assertFalse(valid["editable"] or broken["editable"])
        points = valid["curvePreview"]["samples"]
        self.assertEqual(len(points), 33)
        self.assertEqual(points[::16], [[0., 1.], [1., 4.], [2., 1.]])
        self.assertEqual(broken["curvePreview"]["samples"], points[:-1])
        with self.assertRaises(ValueError):
            self.request(self.args)

    def test_three_painted_targets_and_hover_hits_are_mandatory(self):
        self.request(self.args)
        log = "\n".join(self.rows[:2] + ['MAGS_RECEIPT "inspect" ok=true ms=120'] + self.rows[2:]
                        + ["MAGS_CURVE_DONE"])
        self.assertEqual(verify(self.peer, log), expected())
        for wrong in [log.replace('"painted": 3', '"painted": 2'), log.replace("ok=true", "ok=false"),
                      log.replace('"hover": true', '"hover": false'), log+"\nMAGS_CURVE_DONE",
                      log.replace("MAGS_CURVE", "MAGS_GRADIENT"), log.replace('"revision": 1', '"revision": true'),
                      log.replace("MAGS_CURVE_DONE", "MAGS_ENUM_FAILED late")]:
            with self.assertRaises(ValueError):
                verify(self.peer, wrong)

    def test_no_mutations_ambiguous_modes_stale_pages_or_changed_challenge(self):
        for patch in ({"op": "set"}, {"revision": 2}, {"key": "twin"}, {"action": "select"}, {"propertyPage": 1}):
            with self.assertRaises(ValueError):
                self.request({**self.args, **patch})
        self.assertEqual(self.peer.reads, [])
        self.peer.marker.write_text("retired")
        with self.assertRaises(ValueError):
            self.request(self.args)
        with self.assertRaises(ValueError):
            run_peer(None, None, 0, CurvePeer, verify, attached=False, gradient=True, curve=True)


if __name__ == "__main__":
    unittest.main()
