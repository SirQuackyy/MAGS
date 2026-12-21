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


def trace(*, distance=False):
    events = []
    hits = timing.DISTANCE_HITS if distance else timing.HITS
    for name in timing.DISTANCE_STEPS if distance else timing.STEPS:
        row = timing.expected(name, name in ("close", "discard"), distance=distance)
        row["path"]["hit"] = [117., 54.] if name in hits else None
        events.append(row)
    return events


class RetimeTests(unittest.TestCase):
    def test_second_edit_uses_applied_draft_and_rejects_a_single_bit_of_drift(self):
        rows = trace()
        timing.verify(rows)
        by_name = {row["before"]: row for row in rows}
        self.assertEqual(by_name["cancel"]["path"]["keys"][1]["t"], 0.7563217499999999)
        self.assertEqual(by_name["race"]["timing"]["cursor"], 0.7696017187499999)
        by_name["cancel"]["path"]["keys"][1]["t"] = 0.75632175
        with self.assertRaises(ValueError):
            timing.verify(rows)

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

    def test_by_distance_requires_its_own_mode(self):
        for flag in ("duplicate", "whole_path", "retime"):
            with self.subTest(flag=flag), self.assertRaises(ValueError):
                exact.run(SimpleNamespace(by_distance=True, **{flag: True}))
        with self.assertRaises(ValueError):
            timing.verify_distance(trace())
        with self.assertRaises(ValueError):
            timing.verify(trace(distance=True))

    def test_by_distance_measurements_hold_both_endpoints_and_use_projected_not_authored_time(self):
        rows = trace(distance=True)
        timing.verify_distance(rows)
        data = {r["before"]: r for r in rows}
        self.assertEqual(len(rows), 33)
        self.assertEqual([k["t"] for k in data["revert"]["path"]["projected"]], [0., 0.8, 2.4])
        self.assertEqual(data["mark"]["keys"], data["balance"]["keys"])
        self.assertFalse(data["mark"]["applyEnabled"])
        view = data["preview"]
        self.assertEqual(view["timing"]["cursor"], 0.7003333333333333)
        self.assertEqual([k["t"] for k in view["path"]["projected"]], [0., 0.3, 0.7, 1.501, 2.4])
        self.assertEqual(view["distance"]["speed"], "Projected 12.974–12.990 local u/s  ·  Draft only")
        self.assertEqual(view["path"]["keys"], data["undo"]["keys"])
        self.assertEqual(view["path"]["projected"], data["undo"]["planKeys"])
        self.assertEqual(view["keys"], data["redo"]["keys"])
        self.assertFalse(data["alter"]["applyEnabled"])
        self.assertEqual(data["edit-race"]["keys"], data["undo"]["keys"])
        self.assertEqual(data["finish"]["planKeys"], data["open"]["planKeys"])

    def test_by_distance_refuses_inaccurate_speed_toggle_clock_and_cancel_or_wrong_focus(self):
        for step, field, bad in [
            ("balance", ("path", "hit"), None),
            ("revert", ("distance", "active"), False),
            ("invalid", ("distance", "active"), True),
            ("compose-click", ("marked",), False),
            ("pace", ("focus",), 0),
            ("block", ("applyEnabled",), True),
            ("preview", ("distance", "speed"), "Projected 12.980 local u/s  ·  Draft only"),
            ("preview", ("path", "keys", 1, "t"), 0.7),
            ("apply", ("path", "projected", 2, "t"), 0.7003333333333333),
            ("undo", ("keys", 2, "offset", 0), 9.0),
            ("redo", ("undo",), 1),
            ("alter", ("applyEnabled",), True),
            ("cancel", ("distance", "active"), False),
            ("edit-race", ("keys", 1, "t"), 0.7),
            ("race", ("distance", "speed"), None),
            ("close", ("stale",), False),
        ]:
            with self.subTest(step=step, field=field), self.assertRaises(ValueError):
                rows = trace(distance=True)
                changed = rows[timing.DISTANCE_STEPS.index(step)]
                for key in field[:-1]:
                    changed = changed[key]
                changed[field[-1]] = bad
                timing.verify_distance(rows)

    def test_simulated_disconnected_run_replaces_only_the_marker_text_and_never_saves(self):
        self._simulate(distance=False)

    def test_distance_replay_requires_own_marker_and_preserves_replaced_source(self):
        self._simulate(distance=True)

    def _simulate(self, distance):
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp).resolve() / "run"
            source = Path(__file__).parent / "storyboard/pier-lights.toml"
            args = SimpleNamespace(output=out, approach=source, beacon=source, retime=not distance, by_distance=distance)
            root = out / "Project"
            script = root / exact.SCRIPT
            rows = iter(trace(distance=distance))

            def prepare(_):
                script.parent.mkdir(parents=True)
                script.write_bytes(source.read_bytes())
                (root / ".mags-disposable").touch()
                return "fixture", out, root, script, {}

            def start(argv, *, env, cwd, stdout, stderr):
                self.assertEqual(argv, ["fixture"])
                self.assertEqual(env, dict(MAGS_STORY_TRIM="1", MAGS_CAMERA_KEYS="1",
                                           MAGS_CAMERA_EXACT="distance" if distance else "retime", MAGS_CHECK_DRAW="1"))
                self.assertEqual((root / ".mags-camera-distance").is_file(), distance)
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
                             (33 if distance else 27, 3, 0))
            if distance:
                self.assertTrue(report["byDistance"])
                self.assertEqual(report["projectedKeys"], 5)
                self.assertIn("12.974–12.990", report["projectedSpeed"])
                self.assertNotIn("keyRate", report)
            self.assertTrue(report["rejectedCollision"])
            self.assertTrue(report["externalEditPreserved"] and report["rejectedUnchangedApply"])


if __name__ == "__main__":
    unittest.main()
