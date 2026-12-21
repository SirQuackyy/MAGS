"""Offline guard tests for the opt-in Timeline lab. No Editor is started."""
import io
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import roundtrip as rt


class RoundtripGuards(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name).resolve()
        (self.root / ".mags-disposable").touch()
        (self.root / "Assets").mkdir()
        (self.root / rt.SCENE).touch()
        (self.root / "Packages").mkdir()
        (self.root / "Packages/manifest.json").write_text(
            json.dumps({"dependencies": {"com.unity.timeline": "1.8.13"}}))
        self.plan = self.root / "request.json"
        self.plan.write_text("{}")

    def test_an_empty_or_relabelled_close_frame_cannot_pass(self):
        from PIL import Image

        def png(image):
            buf = io.BytesIO()
            image.save(buf, format="PNG")
            return buf.getvalue()

        frame = Image.new("RGB", (640, 360), (107, 163, 214))
        frame.paste((64, 160, 244), (0, 193, 640, 360))
        with self.assertRaisesRegex(RuntimeError, "central subject"):
            rt.check_framing(png(frame), "beacon")
        frame.paste((122, 116, 102), (303, 180, 337, 245))
        self.assertGreater(rt.check_framing(png(frame), "approach"), .20)
        with self.assertRaisesRegex(RuntimeError, "central subject"):
            rt.check_framing(png(frame), "beacon")
        frame.paste((120, 112, 105), (262, 132, 378, 245))
        self.assertGreater(rt.check_framing(png(frame), "beacon"), .32)
        with self.assertRaisesRegex(RuntimeError, "contrast"):
            rt.check_framing(png(Image.new("RGB", (640, 360), (100, 100, 100))), "beacon")

    def test_preparation_refuses_linked_and_existing_inputs(self):
        with self.assertRaisesRegex(RuntimeError, "exact fixture"):
            rt.validate(self.root, self.plan)
        outside = self.root / "other"
        outside.mkdir()
        media = self.root / rt.MEDIA
        media.symlink_to(outside, target_is_directory=True)
        with self.assertRaisesRegex(RuntimeError, "Linked"):
            rt.prepare(self.root)
        self.assertEqual(list(outside.iterdir()), [])
        media.unlink()
        rt.prepare(self.root)
        rt.verify_sources(self.root)
        with self.assertRaisesRegex(RuntimeError, "fresh clone"):
            rt.prepare(self.root)
        (media / "Bell.wav").write_bytes(b"changed")
        with self.assertRaisesRegex(RuntimeError, "Changed fixture"):
            rt.verify_sources(self.root)

    def test_uncertain_build_is_not_replayed(self):
        rt.prepare(self.root)
        builds = []

        def send(name, args):
            if name == "cutscene_build":
                builds.append(args)
                raise TimeoutError("lost acknowledgement")
            self.assertEqual(name, "editor_objects")
            return dict(activeScene=rt.SCENE, dirty=False, rows=[
                {"name": "Player"}, {"name": "Pier Lantern"}, {"name": "Pier Lantern"}])

        with patch.object(rt, "session", return_value=(send, "pinned")):
            with self.assertRaises(TimeoutError):
                rt.exercise(self.root, {"plan": {}}, 123, True)
            with self.assertRaises(FileExistsError):
                rt.exercise(self.root, {"plan": {}}, 123, True)
            with self.assertRaisesRegex(RuntimeError, "director identity"):
                rt.exercise(self.root, {"plan": {}}, 123, False)
        self.assertEqual(len(builds), 1)

    def test_dirty_or_unexpected_scene_does_not_dispatch_a_build(self):
        rt.prepare(self.root)
        for scene, dirty in [(rt.SCENE, True), ("Assets/Other.unity", False)]:
            def send(name, args):
                self.assertEqual(name, "editor_objects")
                return dict(activeScene=scene, dirty=dirty, rows=[])
            with patch.object(rt, "session", return_value=(send, "pinned")):
                with self.assertRaisesRegex(RuntimeError, "clean North Pier"):
                    rt.exercise(self.root, {"plan": {}}, 123, True)
        self.assertFalse((self.root / rt.STAMP).exists())


if __name__ == "__main__":
    unittest.main()
