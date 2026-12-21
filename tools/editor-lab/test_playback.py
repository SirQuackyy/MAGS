"""Offline safety and evidence checks for the standalone PlayMode comparison."""
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from storyboard.playback import check as playback


def observed(ticket, take):
    trigger = take != "Control"
    row = dict(ticket=ticket, take=take, links=int(trigger), deliveries=1, frames=76,
                deliveredFrame=32, transitionFrame=33 if trigger else -1, marker=.5,
                previousFrame=31, previousTime=.487, crossingFrame=32, crossingTime=.503,
                deliveredTime=.503, deliveredDelta=.016, maximumTime=1.24, lampHeight=1.5 if trigger else .25,
                otherHeight=.25, dimmed=trigger, otherIdle=True)
    if take == "Blended":
        row.update(transitionFrame=49, blendStartFrame=33, intermediateFrames=14,
                   blendStartTime=.52, settledTime=.77, firstIntermediateHeight=.29,
                   lastIntermediateHeight=1.42)
    return row


def observed_voices(ticket):
    return dict(ticket=ticket, take=playback.VOICES, rate=48000, silentBefore=14,
                bellAlone=4, bothVoices=17, silentAfter=11, bellStart=2.517, bellEnd=3.517,
                replyStart=2.917, replyEnd=3.667, bellPeak=.043, replyPeak=.045, quietPeak=0.)


class Playback(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.root = Path(work.name).resolve() / "Lab"
        self.evidence = self.root / playback.EVIDENCE
        self.calls = []
        self.heartbeat = self.root / "Library/AgentBridge/heartbeat.json"
        self.heartbeat.parent.mkdir(parents=True)
        self.heartbeat.write_text(json.dumps(dict(pid=51, isPlaying=False, projectPath=str(self.root))))
        self.files = {
            ".mags-disposable": b"", playback.STAMP: playback.PLAN_DIGEST.encode(),
            "Assets/Editor/PierLab.cs": b"fixture",
            playback.SCENE: b"scene", playback.SCENE + ".meta": b"scene metadata",
            playback.TIMELINE: b"timeline", playback.TIMELINE + ".meta": b"timeline metadata",
            "Design/cutscenes/MagsPierCues.toml": b"script",
            "Assets/MagsPierCues/Bell.wav": b"bell", "Assets/MagsPierCues/Reply.wav": b"reply",
            playback.BRIDGE: (playback.HERE.parents[3] / "crates/studio-templates/bundle"
                              / playback.BRIDGE).read_bytes(),
        }
        for name, data in self.files.items():
            path = self.root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(data)
        silence = patch("builtins.print")
        silence.start()
        self.addCleanup(silence.stop)

    def fake_call(self, root, name, args, timeout):
        self.assertEqual(self.root, root)
        self.calls.append(name)
        if name == "ping":
            return dict(pid=51, epoch="epoch", isPlaying=False, unityVersion="6000.5.10f1",
                        projectPath=str(root), commands=["cutscene_build", "editor_objects", "run_tests"])
        if name == "editor_objects":
            self.assertEqual(args, dict(action="snapshot", editorEpoch="epoch"))
            names = ["Player", "Pier Lantern", "Pier Lantern", "Cutscene_MagsPierCues"]
            return dict(activeScene=playback.SCENE, dirty=False, rows=[dict(name=n) for n in names])
        self.assertEqual(name, "run_tests")
        self.assertEqual(args, dict(mode="PlayMode", assemblies=["Pier.Timeline.Playback.Tests"]))
        ticket = (self.evidence / "issued").read_text()
        for stamp in ["started", "ready", "cleaned"]:
            (self.evidence / stamp).write_text(ticket)
        for case in playback.CASES:
            (self.evidence / (case + ".json")).write_text(json.dumps(observed(ticket, case)))
        (self.evidence / (playback.VOICES + ".json")).write_text(json.dumps(observed_voices(ticket)))
        return dict(mode="PlayMode", passed=len(playback.CASES) + 1, failed=0, skipped=0, inconclusive=0)

    def test_fixture_sources_and_original_assets_survive_one_submission(self):
        playback.prepare(self.root)
        with patch.object(playback, "call", self.fake_call):
            playback.run(self.root, 51)
            with self.assertRaisesRegex(RuntimeError, "already issued"):
                playback.run(self.root, 51)
        self.assertEqual(self.calls, ["ping", "editor_objects", "run_tests", "ping", "editor_objects"])
        report = json.loads((self.evidence / "result.json").read_text())
        self.assertTrue(report["scratchAssetsRemoved"])
        self.assertEqual([case["dimmed"] for case in report["cases"]], [True, False, True])
        for name, data in self.files.items():
            self.assertEqual((self.root / name).read_bytes(), data)

    def test_voice_receipt_requires_silence_exact_times_and_both_tones(self):
        row = observed_voices("run")
        playback.verify_voices(row, "run")
        for name, value in (("ticket", "different"), ("bothVoices", 0), ("bellAlone", True),
                            ("replyStart", 2.817), ("bellPeak", float("nan")),
                            ("replyPeak", 0.0), ("quietPeak", .01), ("silentAfter", 0)):
            with self.subTest(name=name):
                with self.assertRaises(RuntimeError):
                    playback.verify_voices(dict(row, **{name: value}), "run")

    def test_blended_case_does_not_accept_a_state_jump(self):
        row = observed("id", "Blended")
        playback.verify_case(row, "id", "Blended")
        for overrides in ({"intermediateFrames": 0}, {"settledTime": .54},
                          {"firstIntermediateHeight": 1.4}, {"blendStartTime": .48}):
            with self.subTest(overrides=overrides):
                with self.assertRaisesRegex(RuntimeError, "intermediate blend poses"):
                    playback.verify_case(dict(row, **overrides), "id", "Blended")

    def test_wait_for_exit_only_after_acknowledged_cases(self):
        playback.prepare(self.root)
        idle = self.heartbeat.read_text()
        playing = json.dumps(dict(json.loads(idle), isPlaying=True))

        def running(root, name, args, timeout):
            result = self.fake_call(root, name, args, timeout)
            if name == "run_tests":
                self.heartbeat.write_text(playing)
            return result

        self.heartbeat.write_text(playing)
        with patch.object(playback, "call", running), patch.object(
            playback.time, "sleep", side_effect=lambda _: self.heartbeat.write_text(idle)
        ) as slept:
            with self.assertRaisesRegex(RuntimeError, "Wrong Editor"):
                playback.run(self.root, 51)
            self.assertEqual([], self.calls)
            self.heartbeat.write_text(idle)
            playback.run(self.root, 51)
            slept.assert_called_once_with(.25)
        self.assertEqual(1, self.calls.count("run_tests"))

    def test_wait_for_editmode_scene_restore_without_replaying(self):
        playback.prepare(self.root)

        def restoring(root, name, args, timeout):
            result = self.fake_call(root, name, args, timeout)
            if name == "editor_objects" and self.calls.count(name) == 2:
                return dict(activeScene="", dirty=False, rows=[])
            return result

        with patch.object(playback, "call", restoring), patch.object(playback.time, "sleep") as slept:
            playback.run(self.root, 51)
            slept.assert_called_once_with(.5)
        self.assertEqual(1, self.calls.count("run_tests"))
        self.assertEqual(3, self.calls.count("editor_objects"))

    def test_reconcile_checks_live_identity_and_never_reissues(self):
        playback.prepare(self.root)

        def replaced(root, name, args, timeout):
            result = self.fake_call(root, name, args, timeout)
            if name == "run_tests":
                marker = json.loads(self.heartbeat.read_text())
                self.heartbeat.write_text(json.dumps(dict(marker, pid=79)))
            return result

        idle = self.heartbeat.read_text()
        with patch.object(playback, "call", replaced):
            with self.assertRaisesRegex(RuntimeError, "Wrong Editor"):
                playback.run(self.root, 51)
            with self.assertRaisesRegex(RuntimeError, "Wrong Editor"):
                playback.run(self.root, 51, reconcile=True)
            self.heartbeat.write_text(idle)
            playback.run(self.root, 51, reconcile=True)
            with self.assertRaisesRegex(RuntimeError, "already reconciled"):
                playback.run(self.root, 51, reconcile=True)
        self.assertEqual(1, self.calls.count("run_tests"))
        self.assertTrue((self.evidence / "result.json").is_file())

    def test_no_dispatch_after_terminal_uncertainty(self):
        playback.prepare(self.root)

        def lost(root, name, args, timeout):
            result = self.fake_call(root, name, args, timeout)
            if name == "run_tests":
                raise TimeoutError("lost acknowledgement")
            return result

        with patch.object(playback, "call", lost):
            with self.assertRaises(TimeoutError):
                playback.run(self.root, 51)
            with self.assertRaisesRegex(RuntimeError, "already issued"):
                playback.run(self.root, 51)
            with self.assertRaisesRegex(RuntimeError, "Missing acknowledged"):
                playback.run(self.root, 51, reconcile=True)
        self.assertEqual(self.calls.count("run_tests"), 1)
        self.assertFalse((self.evidence / "result.json").exists())

    def test_wrong_editor_pid_or_modified_fixture_never_dispatches(self):
        playback.prepare(self.root)
        with patch.object(playback, "call", self.fake_call):
            with self.assertRaisesRegex(RuntimeError, "Wrong Editor"):
                playback.run(self.root, 52)
            (self.root / playback.SCENE).write_bytes(b"drift")
            with self.assertRaisesRegex(RuntimeError, "Original scene"):
                playback.run(self.root, 51)
        self.assertEqual(self.calls, [])
        self.assertFalse((self.evidence / "issued").exists())

    def test_closed_clone_without_unity_cache_can_be_prepared(self):
        self.heartbeat.unlink()
        self.heartbeat.parent.rmdir()
        self.heartbeat.parent.parent.rmdir()
        playback.prepare(self.root)
        self.assertTrue((self.evidence / "prepared.json").is_file())
        self.assertFalse(self.heartbeat.exists())

    def test_no_installation_in_open_linked_or_reused_lab(self):
        lock = self.root / "Temp/UnityLockfile"
        lock.parent.mkdir()
        lock.touch()
        with self.assertRaisesRegex(RuntimeError, "Close the lab"):
            playback.prepare(self.root)
        lock.unlink()
        destination = self.root / playback.DEST
        destination.symlink_to(self.root.parent, target_is_directory=True)
        with self.assertRaisesRegex(RuntimeError, "Linked"):
            playback.prepare(self.root)
        destination.unlink()
        playback.prepare(self.root)
        with self.assertRaisesRegex(RuntimeError, "fresh clone"):
            playback.prepare(self.root)

    def test_real_delivery_count_time_link_and_state_are_all_required(self):
        for take in ("Triggered", "Control"):
            playback.verify_case(observed("id", take), "id", take)
            changes = [
                ("ticket", "another"), ("links", int(take == "Control")), ("deliveries", 2),
                ("deliveries", 0), ("frames", True), ("marker", .6), ("maximumTime", .499),
                ("deliveredTime", .3), ("deliveredTime", float("nan")), ("otherIdle", False),
                ("otherHeight", 1.5), ("dimmed", take == "Control"), ("lampHeight", .75),
                ("transitionFrame", 1),
            ]
            for key, bad in changes:
                row = observed("id", take)
                row[key] = bad
                with self.subTest(take=take, key=key), self.assertRaises(RuntimeError):
                    playback.verify_case(row, "id", take)

    def test_first_crossing_requires_adjacent_samples_and_one_bounded_game_frame(self):
        for take in ("Triggered", "Control"):
            good = observed("id", take)
            # A pre-evaluation poll and the signal itself may share a Unity frame.
            playback.verify_case(dict(good, previousFrame=32), "id", take)
            playback.verify_case(dict(good, crossingTime=.5, deliveredTime=.5), "id", take)
            for change in [
                dict(marker=.49995), dict(previousFrame=30), dict(previousFrame=33), dict(previousFrame=True),
                dict(previousTime=.5), dict(previousTime=float("nan")), dict(previousTime=.44),
                dict(crossingFrame=31), dict(crossingTime=.499, deliveredTime=.499),
                dict(deliveredFrame=33), dict(deliveredTime=.504),
                dict(deliveredDelta=0), dict(deliveredDelta=.101), dict(deliveredDelta=float("inf")),
                dict(deliveredTime=.601, crossingTime=.601, deliveredDelta=.114),
                dict(maximumTime=.501),
            ]:
                with self.subTest(take=take, change=change), self.assertRaises(RuntimeError):
                    playback.verify_case(dict(good, **change), "id", take)
            del good["previousTime"]
            with self.assertRaisesRegex(RuntimeError, "previousTime"):
                playback.verify_case(good, "id", take)
        linked = observed("id", "Triggered")
        playback.verify_case(dict(linked, transitionFrame=35), "id", "Triggered")
        with self.assertRaisesRegex(RuntimeError, "state transition"):
            playback.verify_case(dict(linked, transitionFrame=36), "id", "Triggered")

    def test_late_receipt_cannot_pass_despite_clean_runner_and_correct_final_pose(self):
        playback.prepare(self.root)

        def delayed(root, name, args, timeout):
            result = self.fake_call(root, name, args, timeout)
            if name == "run_tests":
                path = self.evidence / "Triggered.json"
                row = json.loads(path.read_text())
                row.update(deliveredFrame=33, deliveredTime=.519, transitionFrame=35)
                path.write_text(json.dumps(row))
            return result

        with patch.object(playback, "call", delayed), self.assertRaisesRegex(RuntimeError, "first marker crossing"):
            playback.run(self.root, 51)
        self.assertFalse((self.evidence / "result.json").exists())
        self.assertEqual(self.calls.count("run_tests"), 1)

    def test_missing_control_and_leftovers_cannot_be_verified(self):
        playback.prepare(self.root)

        def leftover(root, name, args, timeout):
            result = self.fake_call(root, name, args, timeout)
            if name == "run_tests":
                ticket = (self.evidence / "issued").read_text()
                (root / ("Assets/MagsPlayback_" + ticket)).mkdir()
            return result

        with patch.object(playback, "call", leftover), self.assertRaisesRegex(RuntimeError, "Scratch assets"):
            playback.run(self.root, 51)
        self.assertFalse((self.evidence / "result.json").exists())

    def test_missing_case_fails_even_when_runner_count_passes(self):
        playback.prepare(self.root)

        def missing(root, name, args, timeout):
            result = self.fake_call(root, name, args, timeout)
            if name == "run_tests":
                (self.evidence / "Control.json").unlink()
            return result

        with patch.object(playback, "call", missing), self.assertRaises(FileNotFoundError):
            playback.run(self.root, 51)
        self.assertFalse((self.evidence / "result.json").exists())


if __name__ == "__main__":
    unittest.main()
