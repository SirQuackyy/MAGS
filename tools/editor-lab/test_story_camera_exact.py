"""Pure fixtures for typed camera values. No native apps or game projects."""
from copy import deepcopy
from io import StringIO
import json
from pathlib import Path
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import story_camera_exact as exact
import story_camera_duplicate as duplicate


SCRIPT = (Path(__file__).parent / "storyboard/pier-lights.toml").read_bytes()
STALE = "Script changed on disk. Cancel to reload before editing."
ERROR = "Keep at least 1 ms between adjacent keys."


def fixture(early_stale=False):
    steps = ("open seek insert exact mark ime-enter invalid reject time field-undo field-redo focus-x "
             "x focus-y y focus-z z field-save preview apply undo redo edit-again replace cancel "
             "edit-race change race stale-apply close discard finish").split()
    trace = []
    for i, step in enumerate(steps):
        closed = i in (0, 31)
        custom = 3 <= i <= 30
        edited = custom and (i == 20 or i >= 22)
        cursor = 1.375 if edited else 1.2 if i >= 2 else 0
        keys = [dict(t=0, offset=[0, 2.5, 10]), dict(t=2.4, offset=[0, 2.5, 10])]
        if custom:
            keys.insert(1, dict(t=cursor, offset=[-3.125, 4.25, 8.75] if edited else [0, 2.5, 10]))
        fields = focus = None
        if 4 <= i <= 19:
            focus = 0 if i < 12 else 1 if i < 14 else 2 if i < 16 else 3
            t = {4: "1.2", 5: "1", 6: "1", 7: "2.4", 8: "2.4", 10: "2.4"}.get(i, "1.375")
            fields = [t, "-3.125" if i >= 13 else "0", "4.25" if i >= 15 else "2.5",
                      "8.75" if i >= 17 else "10"]
        elif i in (23, 24, 26, 27, 28, 29):
            focus = 0
            t = "0.875" if i == 24 else "1.625" if i >= 27 else "1.375"
            fields = [t, "-3.125", "4.25", "8.75"]
        stale = i in (29, 30) or (i == 28 and early_stale)
        undo = 2 if edited else 1 if custom else 0
        trace.append(dict(before=step, scene=True, busy=False, palette=False, active=not closed,
                          stale=None if closed else stale, dirty=None if closed else custom,
                          custom=None if closed else custom, undo=None if closed else undo,
                          redo=None if closed else int(i == 21), selected=None if closed else int(custom),
                          cursor=None if closed else cursor, duration=None if closed else 2.4,
                          keys=None if closed else deepcopy(keys), planKeys=keys, focus=focus, fields=fields,
                          marked=i in (5, 6), notice=STALE if stale else None, windowActive=True,
                          applyEnabled=None if fields is None else not stale and i not in (5, 6, 7, 8, 10),
                          error=STALE if stale and fields else ERROR if i in (7, 8, 10) else None))
    return trace


def duplicate_fixture():
    actions = ("open nudge seek duplicate preview collision reject time apply undo redo again cancel "
               "seek-again copy-race race stale-apply close discard finish").split()
    trace = []
    for i, step in enumerate(actions):
        closed = i in (0, 19)
        changed = 2 <= i <= 18
        copied = i == 9 or 11 <= i <= 18
        first = [.1, 2.5, 10] if changed else [0, 2.5, 10]
        keys = [dict(t=0, offset=first), dict(t=2.4, offset=[0, 2.5, 10])]
        if copied:
            keys.insert(1, dict(t=.875, offset=[.1, 2.5, 10]))
        fields = focus = enabled = preview = selected = error = None
        if i in (4, 5, 6, 7, 8, 12, 15, 16, 17):
            t = {6: "0", 7: "0", 8: "0.875", 12: "0.9"}.get(i, "1.2")
            fields = [t, "0.1", "2.5", "10"]
            focus = 0
            enabled = i not in (6, 7, 17)
            if enabled:
                preview = deepcopy(keys)
                selected = 1 if i < 12 else 2
                preview.insert(selected, dict(t=float(t), offset=[.1, 2.5, 10]))
            else:
                error = STALE if i == 17 else ERROR
        cursor = 0 if i <= 2 else .875 if i in (9, 11, 12, 13) else 1.2
        hit = [120., 45.] if i in (0, 1, 2, 3, 6, 8, 11, 12, 13, 14, 16, 17) else None
        copy = dict(duplicate=True if fields else None, keys=preview, projected=deepcopy(preview),
                    selected=selected, hit=hit)
        trace.append(dict(before=step, scene=True, busy=False, palette=False, active=not closed,
                          stale=None if closed else i >= 17, dirty=None if closed else changed,
                          custom=None if closed else changed, undo=None if closed else int(changed)+int(copied),
                          redo=None if closed else int(i == 10), selected=None if closed else int(copied),
                          cursor=None if closed else cursor, duration=None if closed else 2.4,
                          keys=None if closed else deepcopy(keys), planKeys=keys, focus=focus, fields=fields,
                          marked=False, notice=STALE if i in (17, 18) else None, windowActive=True,
                          applyEnabled=enabled, error=error, copy=copy))
    return trace


class ExactInput(unittest.TestCase):
    def test_valid_and_early_observed_external_change(self):
        exact.verify(fixture())
        exact.verify(fixture(early_stale=True))

    def test_out_of_order_missing_or_duplicate(self):
        rows = fixture()
        for trace in (rows[1:], rows[:10] + rows[9:], rows[:3] + rows[4:5] + rows[3:4] + rows[5:]):
            with self.assertRaises(ValueError):
                exact.verify(trace)

    def test_ime_focus_collision_and_text_undo_stay_in_form(self):
        for step, key, bad in (
            ("mark", "focus", False), ("ime-enter", "marked", False), ("invalid", "marked", False),
            ("reject", "error", None), ("time", "undo", 2), ("field-undo", "focus", None),
            ("invalid", "fields", [" ", "0", "2.5", "10"]), ("time", "focus", None),
            ("ime-enter", "applyEnabled", True), ("reject", "applyEnabled", True),
            ("field-redo", "applyEnabled", True), ("apply", "applyEnabled", False),
            ("field-redo", "fields", ["1.375", "0", "2.5", "10"]), ("field-redo", "redo", 1),
            ("focus-x", "error", ERROR), ("x", "focus", 0), ("y", "focus", 1), ("z", "focus", 2),
            ("field-save", "focus", None), ("preview", "notice", "Saved to script"),
            ("apply", "selected", 2),
        ):
            with self.subTest(step=step, field=key), self.assertRaises(ValueError):
                trace = fixture()
                next(row for row in trace if row["before"] == step)[key] = bad
                exact.verify(trace)

    def test_one_undo_for_all_four_numbers_and_no_precision_loss(self):
        for i, source, prop, value in (
            (8, "keys", "t", 2.4), (17, "planKeys", "offset", [-3.125, 4.25, 8.75]),
            (20, "keys", "t", 1.3750001), (20, "planKeys", "offset", [-3.125, 4.25, 8.7500001]),
            (21, "keys", "offset", [0, 4.25, 10]), (22, "planKeys", "t", 1.2),
            (25, "keys", "t", .875), (29, "planKeys", "t", 1.625),
        ):
            with self.subTest(i=i, source=source), self.assertRaises(ValueError):
                trace = fixture()
                trace[i][source][1][prop] = value
                exact.verify(trace)

    def test_selection_stale_and_cancel_contract(self):
        for step, key, bad in (
            ("undo", "undo", 5), ("redo", "redo", 0), ("edit-again", "focus", 0),
            ("cancel", "undo", 3), ("edit-race", "fields", ["0.875", "-3.125", "4.25", "8.75"]),
            ("race", "palette", True), ("stale-apply", "busy", True), ("close", "stale", False),
            ("close", "error", None), ("close", "fields", None), ("close", "applyEnabled", True),
            ("discard", "notice", None),
            ("discard", "active", False), ("finish", "dirty", False), ("finish", "scene", False),
        ):
            with self.subTest(step=step, field=key), self.assertRaises(ValueError):
                trace = fixture()
                next(row for row in trace if row["before"] == step)[key] = bad
                exact.verify(trace)

    def test_replacement_needs_markers_unlinked_path_and_unchanged_source(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder).resolve()
            script = root / exact.SCRIPT
            script.parent.mkdir(parents=True)
            script.write_bytes(SCRIPT)
            old = exact.revision(script)
            with self.assertRaisesRegex(ValueError, "marked"):
                exact.replace_external(root, script, old)
            for marker in exact.MARKERS:
                (root / marker).touch()
            (root / "ProjectSettings").mkdir()
            with self.assertRaisesRegex(ValueError, "marked"):
                exact.replace_external(root, script, old)
            (root / "ProjectSettings").rmdir()
            script.write_bytes(SCRIPT + b"# another writer\n")
            with self.assertRaisesRegex(ValueError, "changed"):
                exact.replace_external(root, script, old)
            other = script.with_suffix(".other")
            script.rename(other)
            script.symlink_to(other)
            with self.assertRaisesRegex(ValueError, "unlinked"):
                exact.replace_external(root, script, old)
            self.assertEqual(other.read_bytes(), SCRIPT + b"# another writer\n")

    def test_truncated_or_reused_artifacts_do_not_pass(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            with self.assertRaisesRegex(ValueError, "fresh"):
                exact.run(SimpleNamespace(output=root))
            log = root / "input.log"
            log.write_bytes(b'MAGS_CAMERA {}\nMAGS_EXACT {"before":"open"}\nMAGS_EXACT {"before":')
            self.assertEqual(exact.rows(log), [{"before": "open"}])
            with self.assertRaises(ValueError):
                exact.rows(log, final=True)

    def test_abort_identifies_the_step_and_original_focus_failure(self):
        with tempfile.TemporaryDirectory() as folder:
            log = Path(folder) / "input.log"
            log.write_text('MAGS_EXACT_ABORT {"before":"time","reason":"expected field 0, focused None"}\n')
            with self.assertRaisesRegex(ValueError, "time.*expected field 0, focused None"):
                exact.rows(log)
        with self.assertRaisesRegex(ValueError, "expected field-undo, observed end"):
            exact.verify(fixture()[:9])

    def simulate(self, mutate=None, *, copy=False):
        with tempfile.TemporaryDirectory() as folder:
            work = Path(folder).resolve()
            a, b, out = work / "first.png", work / "second.png", work / "new"
            a.write_bytes(b"first")
            b.write_bytes(b"second")
            args = SimpleNamespace(approach=a, beacon=b, output=out, duplicate=copy)
            root = out / "Project"
            script = root / exact.SCRIPT
            steps = iter(duplicate_fixture() if copy else fixture())
            seen = []

            def prepare(_):
                script.parent.mkdir(parents=True)
                (root / ".mags-disposable").touch()
                script.write_bytes(SCRIPT)
                return "fake", out, root, script, {}

            def launch(command, *, env, cwd, stdout, stderr):
                self.assertEqual(command, ["fake"])
                expected = dict(MAGS_STORY_TRIM="1", MAGS_CAMERA_KEYS="1", MAGS_CHECK_DRAW="1", MAGS_CAMERA_EXACT="1")
                if copy:
                    expected["MAGS_CAMERA_DUPLICATE"] = "1"
                self.assertEqual(env, expected)
                self.assertEqual((root / ".mags-camera-duplicate").is_file(), copy)
                self.assertTrue(all((root / marker).is_file() for marker in exact.MARKERS))
                old = script.stat()

                def poll():
                    row = next(steps, None)
                    if row is None:
                        return 0
                    if row["before"] == "stale-apply":
                        self.assertNotEqual(old.st_ino, script.stat().st_ino)
                        self.assertEqual(old.st_mtime_ns, script.stat().st_mtime_ns)
                        self.assertEqual(script.read_bytes(), SCRIPT.replace(b"unlit", b"quiet"))
                    if mutate:
                        mutate(row["before"], script)
                    print("MAGS_EXACT", json.dumps(row), file=stdout, flush=True)
                    return None

                return SimpleNamespace(pid=123, poll=poll, returncode=0, terminate=lambda: None,
                                       wait=lambda timeout: None)

            with patch.object(exact, "prepare", prepare), patch.object(exact.subprocess, "Popen", launch), \
                    patch.object(exact.time, "sleep"), patch("sys.stdout", new_callable=StringIO):
                exact.run(args, lambda pid, count: seen.append((pid, count)))
            self.assertEqual(seen, [(123, i) for i in range(1, 21 if copy else 33)])
            return json.loads((out / "result.json").read_text())

    def test_pose_duplicate_driver_and_unchanged_source(self):
        report = self.simulate(copy=True)
        self.assertEqual(report["observations"], 20)
        self.assertEqual(report["observedSaves"], 0)
        self.assertEqual(report["duplicatedKeys"], 1)
        self.assertNotIn("imeHeld", report)
        self.assertTrue(report["externalEditPreserved"] and report["previewMatched"])
        with self.assertRaisesRegex(ValueError, "wrote the source"):
            self.simulate(lambda step, script: script.write_bytes(SCRIPT) if step == "close" else None, copy=True)

    def test_duplicate_preview_must_show_actual_copied_pose_and_preserve_source(self):
        for step, block, key, value in (
            (3, "copy", "hit", None), (4, "copy", "duplicate", False),
            (4, "copy", "keys", None), (4, "copy", "selected", 0), (6, None, "applyEnabled", True),
            (7, None, "focus", None), (8, "copy", "projected", None), (9, None, "undo", 3),
            (10, None, "redo", 0), (11, None, "selected", 0), (12, None, "fields", None),
            (15, None, "notice", STALE), (17, None, "stale", False), (17, "copy", "keys", []),
            (18, None, "active", False), (19, None, "keys", []),
        ):
            with self.subTest(step=step, key=key), self.assertRaises(ValueError):
                trace = duplicate_fixture()
                target = trace[step] if block is None else trace[step][block]
                target[key] = value
                duplicate.verify(trace)
        for step, keys, index in ((4, "keys", 1), (8, "projected", 0), (9, "keys", 1),
                                  (10, "keys", 0), (11, "planKeys", 0), (14, "keys", 1)):
            with self.subTest(step=step, key=keys), self.assertRaises(ValueError):
                trace = duplicate_fixture()
                target = trace[step]["copy"] if step in (4, 8) else trace[step]
                target[keys][index]["offset"][0] = .05
                duplicate.verify(trace)
        with self.assertRaises(ValueError):
            duplicate.verify(duplicate_fixture()[:-1])

    def test_simulated_no_save_exact_replay(self):
        report = self.simulate()
        self.assertEqual(report["observations"], 32)
        self.assertEqual(report["observedSaves"], 0)
        self.assertTrue(report["externalEditPreserved"])

    def test_simulated_field_save_stale_apply_and_unrelated_writes_rejected(self):
        for when in ("field-save", "stale-apply", "discard"):
            with self.subTest(when=when), self.assertRaisesRegex(ValueError, "wrote the source"):
                self.simulate(lambda step, script: script.write_bytes(SCRIPT) if step == when else None)
        with self.assertRaisesRegex(ValueError, "disconnected project"):
            self.simulate(lambda step, script: script.with_suffix(".sync").touch() if step == "close" else None)


if __name__ == "__main__":
    unittest.main()
