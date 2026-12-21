import io
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from PIL import Image

from storyboard.compare_contact import compare, pixels


def frame(alpha=255):
    buf = io.BytesIO()
    im = Image.new("RGBA", (1304, 376), (32, 48, 64, 255))
    im.putpixel((870, 122), (32, 48, 64, alpha))
    im.save(buf, "PNG")
    return buf.getvalue()


class ContactComparison(unittest.TestCase):
    def test_alpha_only_change_is_a_mismatch(self):
        result = pixels(frame(), frame(254))
        self.assertEqual(result["changedPixels"], 1)
        self.assertEqual(result["bounds"], (870, 122, 871, 123))
        self.assertFalse(result["exactPng"])

    def test_same_session_rebuild_and_mislabelled_samples_are_rejected(self):
        with TemporaryDirectory() as tmp:
            a, b = [Path(tmp) / name for name in ("a", "b")]
            scene = "Assets/North Pier.unity"
            common = dict(scene=scene, root="Director", timeline="Assets/Pier.playable",
                          planVerified=True, planSha256="f"*64)
            def write(d, key, **value):
                (d / (key+".json")).write_text(json.dumps(value))
            for d in (a, b):
                d.mkdir()
                write(d, "snapshot", rows=[1], dirty=False, activeScene=scene, epoch="same")
                write(d, "identity", **{common["timeline"]: "1"*64})
                write(d, "result-5", **common, width=640, height=360,
                      frames=[dict(camera="Rig", shot=name, t=t) for name, t in
                              [("approach", 1.2), ("beacon", 3.9)]])
                (d / "contact.png").write_bytes(frame())
            write(a, "result-4", **common, saved=True, shots=2)
            with self.assertRaisesRegex(ValueError, "session"):
                compare(a, b)
            write(b, "snapshot", rows=[1], dirty=False, activeScene=scene, epoch="reopened")
            self.assertTrue(compare(a, b)["exactPng"])
            write(b, "request-4")
            with self.assertRaisesRegex(ValueError, "build"):
                compare(a, b)
            (b / "request-4.json").unlink()
            write(b, "result-5", **common, width=640, height=360, frames=[])
            with self.assertRaisesRegex(ValueError, "camera samples"):
                compare(a, b)
