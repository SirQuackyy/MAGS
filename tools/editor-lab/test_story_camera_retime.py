"""Offline checks for the opt-in Retime replay. No GUI, audio or Unity launch."""
from io import StringIO
import json
from pathlib import Path
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import story_camera_exact as exact
import story_camera_path as path
import story_camera_retime as timing


def trace():
    events = []
    for name in timing.STEPS:
        row = timing.expected(name, name in ("close", "discard"))
        row["path"]["hit"] = [117., 54.] if name in timing.HITS else None
        events.append(row)
    return events


class RetimeTests(unittest.TestCase):
    def test_precise_preview_two_boundary_holds_undo_redo_and_cancel(self):
        events = trace()
        timing.verify(events)
        states = {event["before"]: event for event in events}
        view = states["preview"]
        self.assertEqual([k["t"] for k in view["path"]["keys"]], [0.3, 0.8625615, 1.5])
        self.assertEqual([k["t"] for k in view["path"]["projected"]], [0., 0.3, 0.863, 1.5, 2.4])
        self.assertEqual(view["timing"]["cursor"], 0.8625615)
        self.assertEqual(view["timing"]["scriptKeys"], states["open"]["planKeys"])
        self.assertEqual(view["keys"], states["redo"]["keys"])
        self.assertEqual(view["path"]["keys"], states["undo"]["keys"])
        self.assertEqual(view["path"]["projected"], states["undo"]["planKeys"])
        self.assertEqual(states["edit-race"]["keys"], states["undo"]["keys"])
        self.assertEqual(states["finish"]["planKeys"], states["open"]["planKeys"])

    def test_incomplete_disabled_unfocused_stale_or_duplicate_apply_cannot_pass(self):
        with self.assertRaises(ValueError):
            timing.verify(trace()[:-1])
        for step, key, wrong in [
            ("unchanged", "applyEnabled", True), ("ime-enter", "marked", False),
            ("invalid", "focus", None), ("reject", "error", None), ("block", "applyEnabled", True),
            ("end", "focus", 0), ("preview", "dirty", True), ("apply", "windowActive", False),
            ("undo", "undo", 2), ("redo", "redo", 0), ("cancel", "busy", True),
            ("edit-race", "undo", 2), ("race", "selected", 0), ("close", "stale", False),
            ("discard", "notice", None), ("finish", "active", True),
        ]:
            with self.subTest(step=step, key=key), self.assertRaises(ValueError):
                rows = trace()
                rows[timing.STEPS.index(step)][key] = wrong
                timing.verify(rows)

    def test_wrong_selection_rounding_pose_timing_or_phantom_hit_fails(self):
        for step, group, field, value in [
            ("retime", "path", "slot", 0), ("retime", "path", "hit", [1., 0.]),
            ("mark", "timing", "open", False), ("close", "path", "keys", []),
            ("preview", "timing", "cursor", 0.863), ("apply", "timing", "selected", 2),
            ("apply", "path", "mode", "auto"), ("undo", "timing", "scriptKeys", None),
            ("race", "path", "projected", None), ("stale-apply", "path", "hit", [float("nan"), 2.]),
        ]:
            with self.subTest(step=step, field=field), self.assertRaises(ValueError):
                rows = trace()
                rows[timing.STEPS.index(step)][group][field] = value
                timing.verify(rows)
        for key in ("keys", "projected"):
            for axis in ("time", "value"):
                with self.subTest(key=key, axis=axis), self.assertRaises(ValueError):
                    rows = trace()
                    item = rows[timing.STEPS.index("preview")]["path"][key][1]
                    if axis == "time":
                        item["t"] += 1e-8
                    else:
                        item["offset"][1] += 1e-8
                    timing.verify(rows)

    def test_conflicting_modes_never_prepare_or_launch(self):
        for flag in ("duplicate", "whole_path"):
            with self.subTest(flag=flag), self.assertRaises(ValueError):
                exact.run(SimpleNamespace(retime=True, **{flag: True}))

    def test_simulated_disconnected_run_replaces_only_the_marker_text_and_never_saves(self):
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp).resolve() / "run"
            source = Path(__file__).parent / "storyboard/pier-lights.toml"
            args = SimpleNamespace(output=out, approach=source, beacon=source, retime=True)
            root = out / "Project"
            script = root / exact.SCRIPT
            rows = iter(trace())

            def prepare(_):
                script.parent.mkdir(parents=True)
                script.write_bytes(source.read_bytes())
                (root / ".mags-disposable").touch()
                return "fixture", out, root, script, {}

            def start(argv, *, env, cwd, stdout, stderr):
                self.assertEqual(argv, ["fixture"])
                self.assertEqual(env, dict(MAGS_STORY_TRIM="1", MAGS_CAMERA_KEYS="1",
                                           MAGS_CAMERA_EXACT="retime", MAGS_CHECK_DRAW="1"))
                self.assertTrue((root / ".mags-camera-path").is_file())
                self.assertTrue((root / ".mags-camera-retime").is_file())
                body = script.read_bytes()
                self.assertIn(path.SEED.encode(), body)
                before = script.stat()

                def poll():
                    row = next(rows, None)
                    if row is None:
                        return 0
                    if row["before"] == "stale-apply":
                        self.assertEqual(script.read_bytes(), body.replace(exact.ORIGINAL, exact.EXTERNAL))
                        self.assertEqual(script.stat().st_mtime_ns, before.st_mtime_ns)
                        self.assertNotEqual(script.stat().st_ino, before.st_ino)
                    print("MAGS_EXACT", json.dumps(row), file=stdout, flush=True)
                    return None

                return SimpleNamespace(pid=123, poll=poll, returncode=0, terminate=lambda: None,
                                       wait=lambda timeout: None)

            with patch.object(exact, "prepare", prepare), patch.object(exact.subprocess, "Popen", start), \
                    patch.object(exact.time, "sleep"), patch("sys.stdout", new_callable=StringIO):
                exact.run(args)
            report = json.loads((out / "result.json").read_text())
            self.assertEqual((report["observations"], report["retimedKeys"], report["observedSaves"]),
                             (27, 3, 0))
            self.assertTrue(report["rejectedCollision"])
            self.assertTrue(report["externalEditPreserved"] and report["rejectedUnchangedApply"])


if __name__ == "__main__":
    unittest.main()
