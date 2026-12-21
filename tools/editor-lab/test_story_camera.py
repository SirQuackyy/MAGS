"""Pure receipt and script tests. These never launch MAGS or contact Unity."""
from io import StringIO
import json
from pathlib import Path
import tempfile
import unittest
from types import SimpleNamespace
from unittest.mock import patch

import story_camera as camera


SCRIPT = (Path(__file__).parent / "storyboard/pier-lights.toml").read_bytes()
LINE = (b'camera_keys = [{ t = 0.0, offset = [0.0, 2.5, 10.0] }, '
        b'{ t = 1.2333333333333334, offset = [0.1, 2.4, 10.1] }, '
        b'{ t = 2.4, offset = [0.0, 2.5, 10.0] }]\n')
SAVED = SCRIPT.replace(b'id = "approach"', LINE + b'id = "approach"')


def fixture():
    steps = "open seek insert x-plus y-minus z-plus retime undo redo last middle remove undo-remove preview save reopen reset discard finish".split()
    selected = [None, 0, 0, 1, 1, 1, 1, 1, 1, 1, 2, 1, 1, 1, 1, None, 0, 0, None]
    t = 37 / 30
    cursor = [None, 0, 1.2, 1.2, 1.2, 1.2, 1.2, t, 1.2, t, 2.4, t, 2.4, t, t, None, 0, 0, None]
    undo = [None, 0, 0, 1, 2, 3, 4, 5, 4, 5, 5, 5, 6, 5, 5, None, 0, 1, None]
    trace = []
    for i, step in enumerate(steps):
        active = step not in ("open", "reopen", "finish")
        plan = [dict(t=0, offset=[0, 2.5, 10]), dict(t=2.4, offset=[0, 2.5, 10])]
        if i >= 3 and step not in ("undo-remove", "discard"):
            xyz = [.1 if i >= 4 else 0, 2.4 if i >= 5 else 2.5, 10.1 if i >= 6 else 10]
            plan.insert(1, dict(t=t if i >= 7 and step != "redo" else 1.2, offset=xyz))
        keys = json.loads(json.dumps(plan)) if active else None
        for key in plan:
            key["t"] = round(key["t"], 3)
        trace.append(dict(before=step, scene=True, busy=False, active=active,
                          stale=False if active else None, selected=selected[i], cursor=cursor[i],
                          duration=2.4 if active else None, undo=undo[i], palette=False,
                          redo=int(step in ("redo", "preview", "save")) if active else None,
                          dirty=(3 <= i <= 14 or step == "discard") if active else None,
                          custom=(3 <= i <= 14 or step == "reset") if active else None,
                          notice="Saved to script · Unity unchanged" if step == "reopen" else None,
                          keys=keys, planKeys=plan))
    return trace


class CameraTests(unittest.TestCase):
    def test_complete_path(self):
        camera.verify(fixture())
        camera.verify_saved(SCRIPT, SAVED)

    def test_incomplete_reordered_duplicate(self):
        rows = fixture()
        for bad in (rows[:-1], rows[:7] + rows[8:9] + rows[7:8] + rows[9:], rows[:15] + rows[14:]):
            with self.assertRaises(ValueError):
                camera.verify(bad)

    def test_draft_history_focus_and_single_notice(self):
        for step, field, wrong in (
            ("open", "keys", []), ("insert", "cursor", 1.1), ("x-plus", "dirty", False),
            ("retime", "stale", True), ("undo", "palette", True), ("redo", "redo", 0),
            ("last", "selected", True), ("middle", "selected", 1), ("undo-remove", "undo", 5),
            ("preview", "scene", False), ("save", "busy", True), ("reopen", "notice", None),
            ("reset", "dirty", True), ("discard", "custom", True), ("finish", "notice", "Saved to script"),
        ):
            with self.subTest(step=step, field=field), self.assertRaises(ValueError):
                rows = fixture()
                next(row for row in rows if row["before"] == step)[field] = wrong
                camera.verify(rows)

    def test_axis_time_and_plan_are_independently_checked(self):
        for step, source, field, bad in (
            ("y-minus", "keys", "offset", [-.1, 2.5, 10]),
            ("z-plus", "planKeys", "offset", [.1, 2.6, 10]),
            ("retime", "keys", "offset", [.1, 2.4, 9.9]),
            ("undo", "keys", "t", 1.233), ("undo", "planKeys", "t", 37 / 30),
            ("redo", "keys", "t", 37 / 30), ("last", "planKeys", "t", 1.2),
            ("preview", "keys", "t", float("nan")), ("save", "keys", "offset", [.1, 2.4]),
            ("reset", "planKeys", "offset", [True, 2.4, 10.1]), ("finish", "planKeys", "t", 2.4),
        ):
            with self.subTest(step=step, source=source), self.assertRaises(ValueError):
                rows = fixture()
                next(row for row in rows if row["before"] == step)[source][1][field] = bad
                camera.verify(rows)

    def test_save_must_be_the_exact_shot_and_only_change(self):
        for bad in (SCRIPT, SAVED + b"# unrelated\n", SAVED.replace(b"5.0", b"5.1"),
                    SAVED.replace(b"1.2333333333333334", b"1.233"), SAVED.replace(b"10.1", b"10.0"),
                    SCRIPT.replace(b'id = "beacon"', LINE + b'id = "beacon"'),
                    SCRIPT.replace(b'duration = 2.4', LINE + b'duration = 2.4')):
            with self.assertRaises(ValueError):
                camera.verify_saved(SCRIPT, bad)

    def test_no_early_late_or_identical_rewrites(self):
        old, new = (1, SCRIPT), (2, SAVED)
        check = camera.SaveCheck(old)
        check.observe("preview", old)
        check.observe("save", old)
        check.observe("save", new)
        check.observe("reopen", new)
        check.observe("finish", new)
        for step, rev in [("undo", new), ("preview", (2, SCRIPT)), ("save", new), ("reopen", old)]:
            with self.subTest(step=step), self.assertRaises(ValueError):
                camera.SaveCheck(old).observe(step, rev)
        late = camera.SaveCheck(old)
        late.observe("preview", old)
        with self.assertRaisesRegex(ValueError, "save window"):
            late.observe("reopen", new)
        for rev in [(3, SAVED), old]:
            with self.assertRaises(ValueError):
                check.observe("discard", rev)

    def test_log_still_growing_vs_truncated(self):
        with tempfile.TemporaryDirectory() as folder:
            log = Path(folder) / "input.log"
            log.write_bytes(b'other line\nMAGS_CAMERA {"before":"open"}\nMAGS_CAMERA {"before":')
            self.assertEqual(camera.rows(log), [{"before": "open"}])
            with self.assertRaises(ValueError):
                camera.rows(log, final=True)

    def test_rejects_existing_output_before_setup(self):
        with tempfile.TemporaryDirectory() as folder, self.assertRaisesRegex(ValueError, "fresh"):
            camera.run(SimpleNamespace(output=Path(folder)))

    def simulate(self, extra_write=None):
        with tempfile.TemporaryDirectory() as folder:
            work = Path(folder)
            a, b, out = work / "a.png", work / "b.png", work / "new"
            a.write_bytes(b"first input")
            b.write_bytes(b"second input")
            args = SimpleNamespace(approach=a, beacon=b, output=out)
            root = out / "Project"
            script = root / "pier-lights.toml"
            steps = iter(fixture())

            def prepare(_):
                root.mkdir(parents=True)
                script.write_bytes(SCRIPT)
                return "fake", out, root, script, {}

            def launch(command, *, env, cwd, stdout, stderr):
                self.assertEqual(command, ["fake"])
                self.assertEqual(env, dict(MAGS_STORY_TRIM="1", MAGS_CAMERA_KEYS="1", MAGS_CHECK_DRAW="1"))
                self.assertTrue(all((root / marker).is_file()
                                    for marker in (".mags-trim-test", ".mags-camera-test")))

                def poll():
                    row = next(steps, None)
                    if row is None:
                        return 0
                    print("MAGS_CAMERA", json.dumps(row), file=stdout, flush=True)
                    if row["before"] == "save":
                        script.write_bytes(SAVED)
                    if row["before"] == "discard" and extra_write:
                        extra_write(root, a)
                    return None

                return SimpleNamespace(pid=42, poll=poll, returncode=0)

            with patch.object(camera, "prepare", prepare), patch.object(camera.subprocess, "Popen", launch), \
                    patch.object(camera.time, "sleep"), patch("sys.stdout", new_callable=StringIO) as output:
                camera.run(args)
                self.assertIn("19 GPUI", output.getvalue())
            return json.loads((out / "result.json").read_text())

    def test_simulated_run_and_unrelated_write_detection(self):
        self.assertEqual(self.simulate()["observedSaves"], 1)
        with self.assertRaisesRegex(ValueError, "disconnected project"):
            self.simulate(lambda root, _: (root / "extra-file").touch())
        with self.assertRaisesRegex(ValueError, "Original fixture"):
            self.simulate(lambda _, a: a.write_bytes(b"changed"))


if __name__ == "__main__":
    unittest.main()
