"""No Editor, game, live mailbox or native app is used by these fixture checks."""
import json
import re
from pathlib import Path
import tempfile
import time
import unittest
from unittest.mock import patch

from inspector import check


class Probe(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.root = Path(work.name).resolve() / "Lab"
        self.files = {
            ".mags-disposable": b"",
            check.SCENE: b"unchanged",
            "Assets/Editor/PierLab.cs": b"public static class PierLab",
            "Assets/PierWalk.cs": b"class PierWalk {}",
            "Assets/Lantern.prefab": b"lantern",
            "Assets/Tests/Pier.Tests.asmdef": b'{"name":"Pier.Tests"}',
            "ProjectSettings/ProjectVersion.txt": b"m_EditorVersion: 6000.5.10f1\n",
            "Library/AgentBridge/heartbeat.json": json.dumps(dict(
                pid=37, projectPath=str(self.root), utcMs=time.time_ns() // 1_000_000,
                protocol=1, isPlaying=False)).encode(),
        }
        bundle = check.HERE.parents[2] / "crates/studio-templates/bundle"
        self.files.update({name: (bundle / name).read_bytes() for name in check.BRIDGE})
        for name, data in self.files.items():
            path = self.root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(data)
        self.requests = []
        self.expected_request = dict(mode="EditMode", assemblies=["Pier.Tests"], filter="MagsInspectorProbeTests")
        self.changed = {}
        self.transient = []
        self.before = {}
        pause = patch.object(check.time, "sleep")
        self.pause = pause.start()
        self.addCleanup(pause.stop)
        self.result = dict(mode="EditMode", failures=[], **check.COUNTS)
        mock = patch.object(check, "call", self.peer)
        mock.start()
        self.addCleanup(mock.stop)

    def peer(self, root, command, args, timeout):
        self.assertEqual(root, self.root)
        self.requests.append(command)
        if command == "ping":
            return dict(pid=37, epoch="original", unityVersion="6000.5.10f1", projectPath=str(root),
                        isPlaying=False, commands=["editor_objects", "run_tests"])
        if command == "editor_objects":
            self.assertEqual(args, {"action": "snapshot", "editorEpoch": "original"})
            snapshot = dict(epoch="original", activeScene=check.SCENE, dirty=False, playing=False,
                            componentInspector=1, limited=False, selection=None,
                            rows=[dict(id=i, name="Pier Lantern") for i in (1, 2)])
            if "run_tests" in self.requests:
                snapshot.update(self.transient.pop(0) if self.transient else self.changed)
            else:
                snapshot.update(self.before)
            return snapshot
        self.assertEqual(command, "run_tests")
        self.assertEqual(args, self.expected_request)
        self.assertTrue((root / check.RECORD / "issued.json").is_file())
        if self.result is None:
            raise TimeoutError("unknown")
        if self.result.get("drift"):
            (root / check.SCENE).write_bytes(b"changed")
        if self.result.get("drawerChanged"):
            (root / check.COMMANDS / "EditorInspectorDrawers.cs").write_bytes(b"changed during test")
        return self.result

    def matching_scripts(self):
        for name in check.SCRIPT_FILES:
            (self.root / name).write_bytes((check.HERE.parent / name.removeprefix("Assets/")).read_bytes())
        bridge = self.root / check.SCRIPT_BRIDGE
        bridge.parent.mkdir(exist_ok=True)
        bridge.write_bytes((check.HERE.parents[2] / "crates/studio-templates/bundle" / check.SCRIPT_BRIDGE).read_bytes())
        check.prepare(self.root)
        self.expected_request.update(filter=check.SCRIPT_FILTER, editorEpoch="original")

    def test_probe_requires_rotation_and_rendering_masks_and_refuses_the_earlier_count(self):
        check.prepare(self.root)
        tests = (self.root / check.PROBE[1]).read_text()
        self.assertEqual(len(re.findall(r"\[(?:Test|TestCase)\b", tests)), check.COUNTS["passed"])
        self.assertIn("UnitRotationNeedsTheExactFieldPageAndSignedValueAndUndoesOnce", tests)
        self.assertIn('[TestCase("facing", "Quaternion")]', tests)
        self.assertIn("RenderingMaskReviewCannotCrossAnEqualScriptFieldAndUndoesOnce", tests)
        self.assertIn("FlagGroupIsAReviewedCombinationOfNamedBitsAndUndoesOnce", tests)
        self.assertIn("PlainScriptItemRetainsItsRouteAndUndoesExactlyOnce", tests)
        self.assertIn("PrefabArrayEditStaysOnOneInstanceAndPreservesSourceBytes", tests)
        self.result["passed"] = 29
        with self.assertRaises(RuntimeError):
            check.run(self.root, 37)
        self.assertEqual(self.requests.count("run_tests"), 1)
        self.assertFalse((self.root / check.RECORD / "result.json").exists())

    def test_changed_rendering_layer_writer_prevents_even_a_probe_dispatch(self):
        check.prepare(self.root)
        (self.root / check.COMMANDS / "EditorInspectorLayers.cs").write_bytes(b"changed")
        with self.assertRaises(RuntimeError):
            check.run(self.root, 37)
        self.assertFalse(self.requests)

    def test_single_exact_scripts_request_and_shared_ticket(self):
        self.matching_scripts()
        self.result["passed"] = 33
        result = check.run(self.root, 37, scripts=True)
        self.assertEqual(result["passed"], 33)
        self.assertEqual(self.requests, ["ping", "editor_objects", "run_tests", "ping", "editor_objects"])
        self.assertTrue(result["assetsUnchanged"] and result["hierarchyUnchanged"])
        issued = json.loads((self.root / check.RECORD / "issued.json").read_text())
        self.assertEqual(issued["request"], self.expected_request)
        groups = [re.compile(part) for part in issued["request"]["filter"].split(";")]
        self.assertEqual(len(groups), 3)
        tests = (self.root / "Assets/Tests/PreviewInspectorReadTests.cs").read_text()
        hits = [name for name in re.findall(r"public void (\w+)\(", tests)
                if any(g.search("PreviewInspectorReadTests." + name) for g in groups)]
        self.assertEqual(hits, ["ScriptFilterUsesLiveTypesAndPreservesExactSlotsAcrossMissingAndHiddenTwins",
                                "InstalledSearchFindsClassAndAssemblyWithoutAcceptingAnAlternateAddIdentity"])
        for name in ("MagsInspectorProbeTests.Hidden(1)", "MagsInspectorProbeTests.Visible"):
            self.assertTrue(groups[0].search(name))
        for name in ("X.MagsInspectorProbeTests.Method", "MagsInspectorProbeTestsExtra.Method",
                     "PreviewInspectorReadTests." + hits[0] + "Invalid"):
            self.assertFalse(any(g.search(name) for g in groups))
        for scripts in [True, False]:
            with self.assertRaises(RuntimeError):
                check.run(self.root, 37, scripts=scripts)
        self.assertEqual(self.requests.count("run_tests"), 1)

    def test_scripts_require_current_sources_and_reject_old_count(self):
        self.matching_scripts()
        for name in (*check.SCRIPT_FILES, check.SCRIPT_BRIDGE):
            path = self.root / name
            original = path.read_bytes()
            path.write_bytes(original + b" ")
            with self.assertRaises(RuntimeError):
                check.run(self.root, 37, scripts=True)
            path.write_bytes(original)
        self.assertEqual(self.requests, [])
        with self.assertRaises(RuntimeError):
            check.run(self.root, 37, scripts=True)
        self.assertEqual(self.requests.count("run_tests"), 1)
        self.assertFalse((self.root / check.RECORD / "result.json").exists())

    def test_one_filtered_submission_preserves_assets_and_rejects_replay(self):
        check.prepare(self.root)
        result = check.run(self.root, 37)
        self.assertEqual(self.requests, ["ping", "editor_objects", "run_tests", "ping", "editor_objects"])
        self.assertTrue(result["assetsUnchanged"] and result["hierarchyUnchanged"])
        self.assertEqual(result["passed"], 31)
        self.assertNotIn(str(self.root), json.dumps(result))
        with self.assertRaises(RuntimeError):
            check.run(self.root, 37)
        self.assertEqual(self.requests.count("run_tests"), 1)
        for name, body in self.files.items():
            self.assertEqual(body, (self.root / name).read_bytes())

    def test_preflight_stops_before_partial_install_with_an_existing_file_or_link(self):
        path = self.root / check.PROBE[1]
        path.write_text("work")
        with self.assertRaises(RuntimeError):
            check.prepare(self.root)
        self.assertEqual(path.read_text(), "work")
        self.assertFalse((self.root / check.PROBE[0]).exists())
        self.assertFalse((self.root / check.MARKER).exists())
        path.unlink()
        path.symlink_to(self.root / "missing")
        with self.assertRaises(RuntimeError):
            check.prepare(self.root)
        self.assertTrue(path.is_symlink())

    def test_wrong_editor_and_changed_source_cannot_dispatch(self):
        check.prepare(self.root)
        with self.assertRaises(RuntimeError):
            check.run(self.root, 38)
        (self.root / check.PROBE[0]).write_text("other probe")
        with self.assertRaises(RuntimeError):
            check.run(self.root, 37)
        self.assertFalse(self.requests)

    def test_unverified_drawer_nested_and_catalog_code_blocks_all_dispatch(self):
        check.prepare(self.root)
        for name in ("EditorInspectorDrawers.cs", "EditorInspectorNested.cs", "InspectorCatalog.cs"):
            with self.subTest(name=name):
                relative = check.COMMANDS + name
                path = self.root / relative
                original = self.files[relative]
                path.write_bytes(b"stale implementation")
                with self.assertRaises(RuntimeError):
                    check.run(self.root, 37)
                path.unlink()
                with self.assertRaises(RuntimeError):
                    check.run(self.root, 37)
                # A linked copy with byte-identical content is still inadmissible.
                path.symlink_to(check.HERE.parents[2] / "crates/studio-templates/bundle" / relative)
                with self.assertRaises(RuntimeError):
                    check.run(self.root, 37)
                path.unlink()
                path.write_bytes(original)
        self.assertEqual(self.requests, [])
        self.assertFalse((self.root / check.RECORD).exists())

    def test_drawer_drift_during_tests_cannot_issue_success_or_trigger_a_retry(self):
        check.prepare(self.root)
        self.result.update(drawerChanged=True)
        with self.assertRaises(RuntimeError):
            check.run(self.root, 37)
        # Returning to the original source cannot re-arm an issued run.
        relative = check.COMMANDS + "EditorInspectorDrawers.cs"
        (self.root / relative).write_bytes(self.files[relative])
        with self.assertRaises(RuntimeError):
            check.run(self.root, 37)
        self.assertFalse((self.root / check.RECORD / "result.json").exists())
        self.assertEqual(self.requests.count("run_tests"), 1)

    def test_missing_acknowledgement_is_not_retried(self):
        self.result = None
        check.prepare(self.root)
        with self.assertRaises(TimeoutError):
            check.run(self.root, 37)
        with self.assertRaises(RuntimeError):
            check.run(self.root, 37)
        self.assertEqual(self.requests.count("run_tests"), 1)
        self.assertFalse((self.root / check.RECORD / "result.json").exists())

    def test_failure_details_are_not_copied_into_an_evidence_receipt(self):
        self.result.update(passed=15, failed=1, failures=[{"stack": "sensitive stack"}])
        check.prepare(self.root)
        with self.assertRaises(RuntimeError):
            check.run(self.root, 37)
        self.assertNotIn("sensitive", (self.root / check.RECORD / "tests.json").read_text())
        self.assertFalse((self.root / check.RECORD / "result.json").exists())

    def test_pre_enum_fixture_count_cannot_pass(self):
        self.result.update(passed=11)
        check.prepare(self.root)
        with self.assertRaises(RuntimeError):
            check.run(self.root, 37)
        self.assertEqual(self.requests.count("run_tests"), 1)
        self.assertFalse((self.root / check.RECORD / "result.json").exists())

    def test_skipped_or_incomplete_runs_cannot_pass(self):
        self.result.update(skipped=1)
        check.prepare(self.root)
        with self.assertRaises(RuntimeError):
            check.run(self.root, 37)
        self.assertFalse((self.root / check.RECORD / "result.json").exists())

    def test_asset_drift_prevents_success(self):
        self.result.update(drift=True)
        check.prepare(self.root)
        with self.assertRaises(RuntimeError):
            check.run(self.root, 37)
        self.assertFalse((self.root / check.RECORD / "result.json").exists())

    def test_clean_preflight_and_acknowledged_dirty_then_clean_only_repeat_reads(self):
        check.prepare(self.root)
        self.transient = [{"dirty": True}, {"dirty": True}]
        result = check.run(self.root, 37)
        self.assertEqual(result["finalSnapshotAttempts"], 3)
        self.assertEqual(self.requests, ["ping", "editor_objects", "run_tests"] + ["ping", "editor_objects"] * 3)
        self.assertEqual(self.pause.call_count, 3)

    def test_dirty_preflight_is_never_treated_as_teardown(self):
        check.prepare(self.root)
        self.before = {"dirty": True}
        with self.assertRaises(RuntimeError):
            check.run(self.root, 37)
        self.assertEqual(self.requests, ["ping", "editor_objects"])
        self.pause.assert_not_called()
        self.assertFalse((self.root / check.RECORD).exists())

    def test_persistently_dirty_scene_is_bounded_and_run_remains_spent(self):
        check.prepare(self.root)
        self.changed = {"dirty": True}
        for _ in range(2):
            with self.assertRaises(RuntimeError):
                check.run(self.root, 37)
        self.assertEqual(self.requests, ["ping", "editor_objects", "run_tests"] + ["ping", "editor_objects"] * 4)
        self.assertFalse((self.root / check.RECORD / "result.json").exists())

    def test_even_one_dirty_read_with_different_identity_aborts_immediately(self):
        check.prepare(self.root)
        self.transient = [{"dirty": True}, {"dirty": True, "selection": {"id": "other"}}]
        with self.assertRaises(RuntimeError):
            check.run(self.root, 37)
        self.assertEqual(self.requests, ["ping", "editor_objects", "run_tests"] + ["ping", "editor_objects"] * 2)

    def test_changed_scene_epoch_or_rows_are_never_polled_past(self):
        check.prepare(self.root)
        _, snapshot = check.session(self.root, 37)
        before = snapshot()
        self.requests.append("run_tests")
        for change in [dict(rows=list(reversed(before["rows"]))), dict(epoch="replacement"),
                       dict(activeScene="Assets/Other.unity"), dict(selectionGroup={"count": 2}),
                       dict(dirty=1), dict(playing=True), dict(limited=True)]:
            with self.subTest(change=change), self.assertRaises(RuntimeError):
                self.transient = [dict({"dirty": True}, **change)]
                snapshot(before, time.monotonic() + 8)

    def test_changed_selection_prevents_success(self):
        self.changed = dict(selection={"id": "other"})
        check.prepare(self.root)
        with self.assertRaises(RuntimeError):
            check.run(self.root, 37)
        self.assertFalse((self.root / check.RECORD / "result.json").exists())


if __name__ == "__main__":
    unittest.main()
