"""No native process. Verify the exact protocol and proof checker."""
import json
from pathlib import Path
import tempfile
import unittest

from inspector_gradient import EPOCH, KEY, SOURCE, GradientPeer, expected, verify


class GradientReplay(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.peer = GradientPeer(Path(tmp.name))
        self.rows = ["MAGS_GRADIENT " + json.dumps(row) for row in expected()]
        self.log = "\n".join(self.rows[:2])
        self.request({}, "ping")
        self.request(dict(action="snapshot", editorEpoch=EPOCH))
        self.args = dict(action="inspect", op="read", id=SOURCE, editorEpoch=EPOCH, key=KEY, page=0,
                         propertyPage=0, revision=1)

    def request(self, args, command="editor_objects"):
        return self.peer.request(dict(protocol=1, id=str(len(self.peer.seen)), command=command,
                                      role="studio", timeoutMs=6000, args=args), self.log)

    def test_native_signal_and_rejected_partial_sample_window(self):
        valid, invalid = self.request(self.args)["inspector"]["detail"]["properties"]
        samples = valid["gradientPreview"]["samples"]
        self.assertEqual(len(samples), 17)
        self.assertEqual(samples[8], [.75, 0, .5, .625])
        self.assertEqual(len(invalid["gradientPreview"]["samples"]), 16)
        self.assertFalse(valid["editable"] or invalid["editable"])
        with self.assertRaises(ValueError):
            self.request(self.args)
        log = "\n".join(self.rows[:2] + ['MAGS_RECEIPT "inspect" ok=true ms=120'] + self.rows[2:]
                        + ["MAGS_GRADIENT_DONE"])
        self.assertEqual(verify(self.peer, log), expected())
        for wrong in [log.replace('"painted": 3', '"painted": 2'), log.replace("ok=true", "ok=false"),
                      log.replace('"hover": true', '"hover": false'), log+"\nMAGS_GRADIENT_DONE",
                      log.replace('"revision": 1', '"revision": true')]:
            with self.assertRaises(ValueError):
                verify(self.peer, wrong)

    def test_rejects_writes_stale_fields_and_lost_challenge(self):
        for patch in ({"op": "set"}, {"revision": 2}, {"key": "twin"}, {"action": "select"}):
            with self.assertRaises(ValueError):
                self.request({**self.args, **patch})
        self.assertEqual(self.peer.reads, [])
        self.peer.marker.write_text("retired")
        with self.assertRaises(ValueError):
            self.request(self.args)


if __name__ == "__main__":
    unittest.main()
