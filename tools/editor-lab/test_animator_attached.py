"""Offline coverage of the attached picker launcher. All process calls are mocked."""
import io
import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
import time
import unittest
from unittest.mock import MagicMock, patch

import animator_attached as driver
import animator_input
from storyboard.actor_fixture import check as fixture


def trace(blends=False):
    rows = ["untrusted stderr /secret/token"]
    for clicks, step, stage, cues in animator_input.STEPS:
        if step == "filled":
            clicks = ["target", "time", "lookup", "choice"]
            if blends:
                clicks[3:3] = ["blends", "blends"]
                expanded = True
        for target in clicks:
            rows.append("MAGS_ANIMATOR_CLICK " + json.dumps(
                dict(id="cs-trigger-" + target, x=25, y=26, viewport=[0, 0, 50, 50])))
            if target == "blends":
                rows.append("MAGS_ANIMATOR_BLEND " + json.dumps(
                    dict(expanded=expanded, painted=expanded, slot=1, ordered=True,
                         offset="0.125", source="DestinationThenSource")))
                expanded = False
            if target in ("lookup", "choice"):
                rows.append("MAGS_ANIMATOR_PICKER " + target)
        rows.append("MAGS_ANIMATOR_STATE " + json.dumps(
            dict(step=step, stage=stage, cues=cues, dirty=bool(cues), shot="gate",
                 diskCurrent=True, busy=False, built=False)))
    return "\n".join(rows + ["MAGS_ANIMATOR_DONE", ""])


class PickerTrace(unittest.TestCase):
    def test_ordered_stream_and_original_replay_are_independent(self):
        log = io.StringIO()
        def replay():
            for line in trace().splitlines():
                if "cs-trigger-choice" in line:
                    self.assertTrue(log.getvalue().endswith("MAGS_ANIMATOR_PICKER lookup\n"))
                if '"step": "filled"' in line:
                    self.assertTrue(log.getvalue().endswith("MAGS_ANIMATOR_PICKER choice\n"))
                yield line
        result = driver.verify(replay(), log)
        self.assertEqual(result, dict(clicks=11, observations=12, shot="gate", picker=["lookup", "choice"]))
        self.assertNotIn("secret", log.getvalue())
        self.assertEqual(animator_input.STEPS[2][0], ["target", "name", "time"])

    def test_blend_replay_requires_ordered_clicks_exact_offset_and_both_paints(self):
        result = driver.verify(io.StringIO(trace(True)), io.StringIO(), True)
        self.assertEqual(result["clicks"], 13)
        self.assertEqual([r["expanded"] for r in result["blends"]], [True, False])
        with self.assertRaises(driver.Refusal):
            driver.verify(io.StringIO(trace(True)), io.StringIO())
        with self.assertRaises(driver.Refusal):
            driver.verify(io.StringIO(trace()), io.StringIO(), True)
        for before, after in [
            ("cs-trigger-blends", "cs-trigger-choice"),
            ('"offset": "0.125"', '"offset": 0.125'),
            ("DestinationThenSource", "SourceThenDestination"),
            ('"ordered": true', '"ordered": 1'),
            ('"slot": 1', '"slot": 2'),
            ('"painted": true', '"painted": false'),
            ('"painted": false', '"painted": true'),
            ('"expanded": false', '"expanded": true'),
            ('"ordered": true', '"ordered": true, "ordered": true'),
            ('"slot": 1', '"slot": 1, "path": "/secret/token"'),
        ]:
            with self.subTest(before=before, after=after):
                changed = trace(True).replace(before, after, 1)
                log = io.StringIO()
                with self.assertRaises(driver.Refusal):
                    driver.verify(io.StringIO(changed), log, True)
                self.assertNotIn("secret", log.getvalue())

    def test_refuses_missing_wrong_extra_or_untrusted_receipts(self):
        for find, replacement in [
            ("MAGS_ANIMATOR_PICKER lookup", ""), ("MAGS_ANIMATOR_PICKER choice", "MAGS_ANIMATOR_PICKER lookup"),
            ("cs-trigger-lookup", "cs-trigger-name"), ("cs-trigger-choice", "cs-trigger-time"),
            ('"x": 25', '"x": 4'), ('"y": 26', '"y": true'), ('"x": 25', '"x": NaN'),
            ('"x": 25', '"x": -1, "x": 25'), ('"x": 25', '"x": 25, "path": "/secret/token"'),
            ('"step": "undo"', '"step": "redo"'), ('"busy": false', '"busy": true'),
            ('"built": false', '"built": 0'), ('"diskCurrent": true', '"diskCurrent": false'),
            ('"stage": "stale"', '"stage": "form"'),
            ("MAGS_ANIMATOR_DONE", ""), ("MAGS_ANIMATOR_DONE", "MAGS_ANIMATOR_DONE\nMAGS_ANIMATOR_DONE"),
            ("MAGS_ANIMATOR_DONE", "MAGS_ANIMATOR_BLOCKED save\nMAGS_ANIMATOR_DONE"),
            ("MAGS_ANIMATOR_DONE", "MAGS_ANIMATOR_DONE\nMAGS_OTHER /secret/token"),
        ]:
            with self.subTest(find=find, replacement=replacement):
                changed = trace().replace(find, replacement, 1)
                log = io.StringIO()
                with self.assertRaises(driver.Refusal):
                    driver.verify(io.StringIO(changed), log)
                self.assertNotIn("secret", log.getvalue())


class PickerLauncher(unittest.TestCase):
    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.base = Path(temp.name).resolve()
        self.lab, self.out = self.base / "Lab", self.base / "out"
        self.pid = 4567
        self.binary = self.base / "fake"
        self.binary.write_bytes(b"\xcf\xfa\xed\xfe MAGS_ANIMATOR_ATTACHED MAGS_ANIMATOR_PICKER "
                                b"MAGS_ANIMATOR_DONE MAGS_ANIMATOR_BLOCKED .mags-animator-test")
        self.binary.chmod(0o700)
        for name in fixture.INPUTS:
            path = self.lab / name
            path.parent.mkdir(parents=True, exist_ok=True)
            if name in fixture.PACKAGE:
                path.write_bytes((fixture.BUNDLE / name).read_bytes())
            elif name == ".mags-timeline-issued":
                path.write_text(fixture.PLAN)
            else:
                path.touch()
        ticket = fixture.prepare(self.lab)
        record = self.lab / fixture.RECORD
        (record / "issued").write_text(ticket)
        (self.lab / fixture.FOLDER).mkdir()
        for name in (fixture.FOLDER, fixture.SCENE, fixture.CONTROLLER):
            (self.lab / (name + ".meta")).touch()
        for name in (fixture.SCENE, fixture.CONTROLLER):
            (self.lab / name).write_bytes(b"opaque placeholder")
        (record / "ready.json").write_text(json.dumps(dict(
            ticket=ticket, pid=self.pid, scene=fixture.SCENE, target=fixture.TARGET,
            controller=fixture.CONTROLLER, clean=True, sceneHash=fixture.digest(self.lab / fixture.SCENE),
            controllerHash=fixture.digest(self.lab / fixture.CONTROLLER))))
        self.heartbeat = self.lab / "Library/AgentBridge/heartbeat.json"
        self.heartbeat.parent.mkdir(parents=True)
        self.heartbeat.write_text(json.dumps(dict(
            protocol=1, pid=self.pid, unityVersion="6000.5.10f1", projectPath=str(self.lab),
            utcMs=time.time_ns() // 1_000_000, isPlaying=False, isCompiling=False,
            isUpdating=False, busyJobId=None)))
        self.marker = self.lab / driver.MARK
        self.script = self.lab / driver.FILE
        self.start = self.enterContext(patch.object(driver.subprocess, "Popen", side_effect=self.fake))
        self.enterContext(patch.object(driver.sys, "platform", "darwin"))
        self.text = trace()
        self.change = lambda: None

    def fake(self, *args, **kwargs):
        db = self.lab / ".gamedev-studio/studio.db"
        db.parent.mkdir(exist_ok=True)
        db.touch()
        self.change()
        child = MagicMock()
        child.__enter__.return_value = child
        child.stdout = io.StringIO(self.text)
        child.wait.return_value = child.poll.return_value = 0
        return child

    def replay(self, out=None):
        return driver.run(self.lab, self.pid, self.binary, out or self.out, 3)

    def test_isolated_launch_and_unmodified_replay(self):
        with patch.dict(os.environ, {"SECRET": "sensitive", "MAGS_ANIMATOR_RETENTION": "1"}):
            first = self.replay()
        self.assertFalse(first["replay"])
        self.assertTrue(first["diskUnchanged"])
        self.assertEqual((first["target"], first["trigger"], first["time"]), ("Pier/Beacon", "LightUp", 0.625))
        self.assertEqual(self.script.read_bytes(), animator_input.SCRIPT)
        self.assertEqual(self.marker.read_bytes(), b"")
        call = self.start.call_args
        self.assertEqual(call.args[0], [self.binary])
        self.assertEqual(call.kwargs["cwd"], self.out)
        env = call.kwargs["env"]
        self.assertEqual((env["HOME"], env["XDG_CONFIG_HOME"], env["XDG_DATA_HOME"]),
                         (str(self.out), str(self.out / "prefs"), str(self.out / "data")))
        self.assertEqual(env["MAGS_EDITOR_LAB"], str(self.lab))
        self.assertEqual(env["MAGS_ANIMATOR_ATTACHED"], str(self.pid))
        self.assertEqual(env["MAGS_ANIMATOR_PREVIEW_SECONDS"], "3")
        self.assertEqual(env["GIT_ALLOW_PROTOCOL"], "")
        self.assertNotIn("SECRET", env)
        self.assertNotIn("MAGS_ANIMATOR_RETENTION", env)
        for name in ("input.log", "verified.json"):
            text = (self.out / name).read_text()
            self.assertNotIn("secret", text)
            self.assertNotIn(str(self.lab), text)
        before = driver.snapshot(self.lab)
        second = self.replay(self.base / "other")
        self.assertTrue(second["replay"])
        self.assertEqual(driver.snapshot(self.lab), before)
        self.assertEqual(first["assetsSha256"], second["assetsSha256"])
        self.assertEqual(first["designSha256"], second["designSha256"])
        with self.assertRaises(driver.Refusal):
            self.replay()
        self.assertEqual(self.start.call_count, 2)

    def test_blend_replay_requires_saved_variant_and_matching_native_binary(self):
        with self.assertRaises(driver.Refusal):
            driver.run(self.lab, self.pid, self.binary, self.out, blends=True)
        self.binary.write_bytes(self.binary.read_bytes() + b" MAGS_ANIMATOR_BLENDS cs-trigger-expanded")
        with self.assertRaises(driver.Refusal):
            driver.run(self.lab, self.pid, self.binary, self.out, blends=True)
        for name in ["prepared.json", "ready.json"]:
            path = self.lab / fixture.RECORD / name
            path.write_text(json.dumps({**json.loads(path.read_text()), "blends": True}))
        with self.assertRaises(driver.Refusal):
            self.replay()
        self.assertFalse(self.script.exists() or self.marker.exists() or self.out.exists())
        self.start.assert_not_called()
        self.text = trace(True)
        result = driver.run(self.lab, self.pid, self.binary, self.out, blends=True)
        self.assertEqual(result["clicks"], 13)
        self.assertEqual(self.start.call_args.kwargs["env"]["MAGS_ANIMATOR_BLENDS"], "1")
        self.assertEqual(result["blends"][0]["source"], "DestinationThenSource")

    def test_gate_before_any_fixture_writes(self):
        initial = json.loads(self.heartbeat.read_text())
        for key, wrong in [("pid", self.pid + 1), ("projectPath", str(self.base)), ("isPlaying", True),
                           ("isUpdating", True), ("busyJobId", "busy"), ("utcMs", 1)]:
            self.heartbeat.write_text(json.dumps({**initial, key: wrong}))
            with self.assertRaises(driver.Refusal):
                self.replay()
        self.heartbeat.write_text(json.dumps(initial))
        with self.assertRaises(driver.Refusal):
            self.replay(self.lab / "evidence")
        (self.lab / fixture.SCENE).write_bytes(b"different")
        with self.assertRaises(driver.Refusal):
            self.replay()
        self.assertFalse(self.script.exists() or self.marker.exists())
        self.start.assert_not_called()

    def test_rejects_partial_fixtures_links_and_untrusted_bytes(self):
        self.script.write_bytes(b"preserve")
        with self.assertRaises(driver.Refusal):
            self.replay(self.base / "partial")
        self.assertFalse(self.marker.exists())
        self.marker.touch()
        with self.assertRaises(driver.Refusal):
            self.replay(self.base / "wrong")
        self.assertEqual(self.script.read_bytes(), b"preserve")
        self.script.unlink()
        other = self.base / "file"
        other.write_bytes(animator_input.SCRIPT)
        self.script.symlink_to(other)
        with self.assertRaises(driver.Refusal):
            self.replay(self.base / "link")
        self.script.unlink()
        os.link(other, self.script)
        with self.assertRaises(driver.Refusal):
            self.replay(self.base / "hardlink")
        self.start.assert_not_called()

    def test_source_mutation_and_identity_drift_fail_closed(self):
        for i, change in enumerate([
            lambda: self.script.write_bytes(animator_input.SCRIPT),
            lambda: (self.lab / "Assets/extra.meta").touch(),
            lambda: (self.lab / "Design/preview.mov").touch(),
            lambda: self.heartbeat.write_text("{}"),
        ]):
            out = self.base / str(i)
            self.change = change
            with self.assertRaises(driver.Refusal):
                self.replay(out)
            self.assertFalse((out / "verified.json").exists())
            self.assertIn("MAGS_ANIMATOR_FAILED", (out / "input.log").read_text())
        self.assertEqual(self.start.call_count, 4)

    def test_picker_error_keeps_only_the_known_category(self):
        self.text = trace().replace("MAGS_ANIMATOR_PICKER lookup",
                                    "MAGS_ANIMATOR_FAILED controller check failed: /secret/token")
        with self.assertRaises(driver.Refusal):
            self.replay()
        text = (self.out / "input.log").read_text()
        self.assertNotIn("secret", text)
        self.assertIn("Driver stopped before lookup (controller check failed)", text)
        self.assertNotIn("MAGS_ANIMATOR_PICKER", text)
        self.assertFalse((self.out / "verified.json").exists())

    def test_failure_log_is_sanitized_and_never_retried(self):
        self.text = "MAGS_ANIMATOR_FAILED /secret/token " + str(self.lab) + "\n"
        with self.assertRaises(driver.Refusal):
            self.replay()
        self.assertEqual(self.start.call_count, 1)
        self.assertFalse((self.out / "verified.json").exists())
        self.assertEqual((self.out / "input.log").read_text(),
                         "MAGS_ANIMATOR_FAILED Driver stopped before start\n")


if __name__ == "__main__":
    unittest.main()
