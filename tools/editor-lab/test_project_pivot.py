import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from project_move_peer import PivotPeer, png


class PivotTests(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name)
        img = root / "sample.png"
        img.write_bytes(png(125))
        self.peer = PivotPeer(root, img)
        self.peer.snapshots = 1
        self.trace = "\n".join("MAGS_PIVOT " + json.dumps(dict(step=k, value=v)) for k, v in [
            ("project-pivot", None), ("pivot-image", [.5, .5]), ("pivot-feet", [.25, .75]),
            ("pivot-center", [.5, 0]), ("pivot-done", [.5, .5]), ("closed", None)])

    def test_correct_and_inverted(self):
        self.assertEqual(self.peer.verify_pivot(self.trace)["unchanged"], 4)
        for s in (self.trace.replace("0.75", "0.25"), self.trace.rsplit("\n", 1)[0], self.trace.replace("0.25", "NaN")):
            with self.assertRaises(ValueError):
                self.peer.verify_pivot(s)

    def test_no_writes_or_importer(self):
        with self.assertRaises(ValueError):
            self.peer.request({"command": "editor_objects", "args": {"action": "assetMove"}}, self.trace)
        (self.peer.root / "Assets/extra.txt").write_text("drift")
        with self.assertRaises(ValueError):
            self.peer.verify_pivot(self.trace)
