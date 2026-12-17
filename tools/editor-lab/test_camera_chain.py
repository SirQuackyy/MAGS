"""Safety checks for the optional camera handoff. No Editor or app is launched."""
import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent / "storyboard"))
import camera_chain as chain


class CameraHandoff(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name).resolve() / "Lab"
        self.root.mkdir()
        self.plan = self.root / chain.PLAN
        self.files = {self.plan: b"verified", self.root / "Fixture.cs": b"fixture"}

    def test_all_paths_verified_before_install(self):
        occupied = self.root / "Fixture.cs"
        occupied.write_bytes(b"other")
        with self.assertRaises(RuntimeError):
            chain.install(self.root, self.files)
        self.assertFalse(self.plan.exists())
        self.assertEqual(occupied.read_bytes(), b"other")

    def test_no_links_or_open_editor(self):
        (self.root / "Temp").mkdir()
        lock = self.root / "Temp/UnityLockfile"
        lock.touch()
        with self.assertRaises(RuntimeError):
            chain.install(self.root, self.files)
        lock.unlink()
        (self.root / "Library").symlink_to(self.root.parent, target_is_directory=True)
        with self.assertRaises(RuntimeError):
            chain.install(self.root, self.files)
        self.assertFalse((self.root.parent / self.plan.name).exists())

    def test_changed_native_script_or_plan_is_refused(self):
        script = self.root / chain.SCRIPT
        script.parent.mkdir(parents=True)
        script.write_bytes(b"original")
        receipt = {"scope": "native disconnected GPUI", "observations": 19, "observedSaves": 1,
                   "sourcesUnchanged": True, "savedShot": "approach", "scriptSha256": chain.sha(b"original")}
        (self.root / "result.json").write_text(json.dumps(receipt))
        request = self.root / "wrong.json"
        request.write_text('{"save":true}')
        with self.assertRaisesRegex(RuntimeError, "plan differs"):
            chain.validate_input(self.root, request)
        script.write_bytes(b"modified")
        with self.assertRaisesRegex(RuntimeError, "verified camera replay"):
            chain.validate_input(self.root, request)

    def test_lost_receipt_cannot_dispatch_twice(self):
        chain.install(self.root, self.files)
        for item in [chain.SCENE, chain.TIMELINE]:
            file = self.root / item
            file.parent.mkdir(parents=True, exist_ok=True)
            file.write_bytes(b"original")
        calls = []

        def send(command, args):
            calls.append(command)
            raise TimeoutError("uncertain")

        with patch.object(chain, "verify_sources"), patch.object(chain, "snapshot"), \
                patch.object(chain, "session", return_value=(send, 42)):
            with self.assertRaises(TimeoutError):
                chain.run(self.root, self.files, 123)
            with self.assertRaises(FileExistsError):
                chain.run(self.root, self.files, 123)
        self.assertEqual(calls, ["run_tests"])


if __name__ == "__main__":
    unittest.main()
