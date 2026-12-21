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

    def test_current_run_rejects_earlier_counts_and_incomplete_results(self):
        clean = dict(mode="EditMode", passed=125, failed=0, skipped=0, inconclusive=0, failures=[])
        chain.verify_result(clean, chain.CURRENT_CASES)
        for change in (dict(passed=121), dict(passed=124), dict(mode="PlayMode"), dict(failed=1),
                       dict(skipped=1), dict(inconclusive=1), dict(failures=[{"message": "error"}])):
            with self.subTest(change=change), self.assertRaises(RuntimeError):
                chain.verify_result({**clean, **change}, chain.CURRENT_CASES)

    def test_earlier_receipt_requires_its_original_source_and_never_dispatches(self):
        (self.root / ".mags-disposable").touch()
        (self.root / chain.STAMP).write_text(chain.PLAN_DIGEST)
        code = self.root / chain.MEDIA / "Editor/TimelineOwnershipTests.cs"
        code.parent.mkdir(parents=True)
        code.write_bytes(b"archive")
        folder = self.root.parent / "test100"
        folder.mkdir()
        (folder / "verified.exit").write_text("0")
        report = folder / "EditMode.json"
        result = dict(mode="EditMode", passed=121, failed=0, skipped=0, inconclusive=0)
        report.write_text(json.dumps(result))
        with patch.object(chain, "session", side_effect=AssertionError("must stay offline")), \
                patch.object(chain, "HISTORICAL_OWNERSHIP", chain.sha(b"archive")):
            self.assertEqual(chain.archive(self.root)["passed"], 121)
            report.write_text(json.dumps({**result, "passed": 125}))
            with self.assertRaises(RuntimeError):
                chain.archive(self.root)
            report.write_text(json.dumps(result))
            code.write_bytes(b"other")
            with self.assertRaises(RuntimeError):
                chain.archive(self.root)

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
