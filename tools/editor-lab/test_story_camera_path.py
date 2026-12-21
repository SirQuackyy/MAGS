"""Offline verifier tests. None of these launches the desktop or an Editor."""
from pathlib import Path
from io import StringIO
import json
from types import SimpleNamespace
import tempfile
import tomllib
import unittest
from unittest.mock import patch

import story_camera_exact as exact

import story_camera_path as path
from story_camera_exact import SCRIPT, MARKERS


def trace():
    events = []
    for name in path.STEPS:
        row = path.expected(name, name in ("close", "discard"))
        row["path"]["hit"] = [30., 42.] if name in path.HITS else None
        events.append(row)
    return events


class PathTests(unittest.TestCase):
    def test_synthetic_trace_distinguishes_each_clock_and_one_key_vs_whole(self):
        events = trace()
        path.verify(events)
        states = {event["before"]: event for event in events}
        self.assertEqual([[k["offset"] for k in states[name]["path"]["keys"]]
                          for name in ("local", "preview")],
                         [[[1, 2, 3], [-2, 9, 18], [10, 11, 12]],
                          [[-5, 6, 15], [-2, 9, 18], [4, 15, 24]]])
        self.assertEqual(states["undo"]["planKeys"][1]["t"], 1.125)
        self.assertEqual(states["undo"]["keys"][1]["t"], 1.125123)
        self.assertEqual(states["preview"]["path"]["projected"], states["undo"]["planKeys"])
        self.assertEqual(states["preview"]["keys"], states["redo"]["keys"])
        self.assertEqual(states["undo"]["keys"], states["edit-race"]["keys"])
        self.assertEqual(states["finish"]["planKeys"], states["open"]["planKeys"])

    def test_single_key_after_redo_keeps_translated_neighbors_through_cancel_and_reopen(self):
        states = {row["before"]: row for row in trace()}
        self.assertEqual(states["local"]["path"]["keys"][0]["offset"], [1., 2., 3.])
        for step in ("all-again", "race-all"):
            row = states[step]
            self.assertIs(row["path"]["all"], False)
            self.assertEqual(row["path"]["keys"], row["keys"])
            self.assertIsNone(row["path"]["projected"])
            for index, original in [(0, [1., 2., 3.]), (2, [10., 11., 12.])]:
                with self.subTest(step=step, index=index), self.assertRaises(ValueError):
                    events = trace()
                    events[path.STEPS.index(step)]["path"]["keys"][index]["offset"] = original
                    path.verify(events)

    def test_truncated_or_changed_input_and_history_are_rejected(self):
        with self.assertRaises(ValueError):
            path.verify(trace()[:-1])
        for step, key, wrong in [
            ("scope", "focus", None), ("invalid", "marked", False),
            ("reject", "applyEnabled", True), ("restore", "error", path.LIMIT),
            ("block", "applyEnabled", True), ("x", "error", None), ("y", "focus", 3),
            ("preview", "windowActive", False), ("apply", "dirty", True),
            ("undo", "undo", 3), ("redo", "redo", 0), ("cancel", "busy", True),
            ("race", "selected", 0), ("close", "stale", False), ("discard", "notice", None),
            ("finish", "active", True),
        ]:
            with self.subTest(step=step, key=key), self.assertRaises(ValueError):
                rows = trace()
                rows[path.STEPS.index(step)][key] = wrong
                path.verify(rows)

    def test_wrong_hit_key_translation_or_projection_is_rejected(self):
        for step, key, wrong in [("scope", "slot", 0), ("scope", "hit", [1., 0.]),
                                 ("mark", "all", False), ("invalid", "all", False),
                                 ("local", "all", True), ("preview", "mode", "auto"),
                                 ("resume", "projected", None), ("close", "keys", []),
                                 ("stale-apply", "hit", [float("nan"), 2.])]:
            with self.subTest(step=step, key=key), self.assertRaises(ValueError):
                rows = trace()
                rows[path.STEPS.index(step)]["path"][key] = wrong
                path.verify(rows)
        for step, key in [("apply", "projected"), ("preview", "keys"), ("local", "keys"),
                          ("undo", "keys"), ("redo", "planKeys"), ("finish", "planKeys")]:
            with self.subTest(step=step, key=key), self.assertRaises(ValueError):
                rows = trace()
                row = rows[path.STEPS.index(step)]
                if step in ("apply", "preview", "local"):
                    row = row["path"]
                row[key][2]["offset"][2] += 1e-7
                path.verify(rows)

    def test_simulated_disconnected_run_replaces_only_the_marker_text_and_never_saves(self):
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp).resolve() / "run"
            source = Path(__file__).parent / "storyboard/pier-lights.toml"
            args = SimpleNamespace(output=out, approach=source, beacon=source, whole_path=True)
            root = out / "Project"
            script = root / SCRIPT
            rows = iter(trace())

            def prepare(_):
                script.parent.mkdir(parents=True)
                script.write_bytes(source.read_bytes())
                (root / ".mags-disposable").touch()
                return "fixture", out, root, script, {}

            def start(argv, *, env, cwd, stdout, stderr):
                self.assertEqual(argv, ["fixture"])
                self.assertEqual(env, dict(MAGS_STORY_TRIM="1", MAGS_CAMERA_KEYS="1",
                                           MAGS_CAMERA_EXACT="path", MAGS_CHECK_DRAW="1"))
                self.assertTrue((root / ".mags-camera-path").is_file())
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
            self.assertEqual((report["observations"], report["wholePathKeys"], report["observedSaves"]),
                             (38, 3, 0))
            self.assertNotIn("rejectedCollision", report)
            self.assertTrue(report["externalEditPreserved"] and report["rejectedNeighborOverflow"])

    def test_seed_requires_new_marked_project_without_links_or_settings(self):
        original = (Path(__file__).parent / "storyboard/pier-lights.toml").read_bytes()
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder).resolve() / "Project"
            script = root / SCRIPT
            script.parent.mkdir(parents=True)
            script.write_bytes(original)
            with self.assertRaises(ValueError):
                path.seed(root, script)
            for name in MARKERS:
                (root / name).touch()
            settings = root / "ProjectSettings"
            settings.symlink_to(root / "missing")
            with self.assertRaises(ValueError):
                path.seed(root, script)
            settings.unlink()
            self.assertEqual(script.read_bytes(), original)
            path.seed(root, script)
            seeded = script.read_bytes()
            self.assertEqual(tomllib.loads(seeded.decode())["shot"][0]["camera_keys"],
                             path.keys([4., 5., 6.]))
            with self.assertRaises(ValueError):
                path.seed(root, script)
            self.assertEqual(script.read_bytes(), seeded)


if __name__ == "__main__":
    unittest.main()
