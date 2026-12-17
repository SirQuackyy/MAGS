"""No GUI. Prove that the folder drop fixture cannot accept a commit."""
import json
from pathlib import Path
import tempfile
import unittest

from project_move_peer import FolderPeer

TRACE = "\n".join("MAGS_MOVE_OFFLINE " + json.dumps(dict(step=step, active=True, dirty=False, focus="pane"))
                  for step in ("ctrl-5", "select")) + "\nMAGS_FOLDER_DROP draft Props/01 Amber.png\nMAGS_FOLDER_DROP cancelled"


class TestFolderDrop(unittest.TestCase):
    def setUp(self):
        root = tempfile.TemporaryDirectory()
        self.addCleanup(root.cleanup)
        self.peer = FolderPeer(Path(root.name))
        self.peer.snapshots = 1

    def test_draft_has_no_authority(self):
        for action in ("assetPlan", "assetMove", "unknown"):
            with self.assertRaises((AssertionError, RuntimeError, ValueError)):
                self.peer.request(dict(command="editor_objects", args=dict(action=action)), TRACE)
        self.assertEqual(self.peer.verify_drop(TRACE)["unchanged"], 6)

    def test_refuses_wrong_folder_missing_escape_duplicate_and_importer_drift(self):
        for trace in (TRACE.replace("Props", "Things"), TRACE.rsplit("\n", 1)[0], TRACE + "\n" + TRACE):
            with self.assertRaises((AssertionError, RuntimeError, ValueError)):
                self.peer.verify_drop(trace)
        (self.peer.root / "Assets/01 Amber.png.meta").write_bytes(b"changed")
        with self.assertRaises((AssertionError, RuntimeError, ValueError)):
            self.peer.verify_drop(TRACE)
