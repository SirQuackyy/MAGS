"""Rejection cases for the evidence reader. These tests never start GPUI."""
import json
import struct
import unittest

from linked_model import CURRENT, STAGE, STEPS, expected_impact, inputs, sha, verify


def trace(files):
    doc = sha(files[STAGE + "Lantern.glb"])
    a, b = [sha(files[folder + "Lantern.bin"]) for folder in (CURRENT, STAGE)]
    lines = expected_impact(files)
    for i, step in enumerate(STEPS):
        page, kind = ("Home", "none") if i in (0,6) else ("Review", "mesh")
        for _ in range(2 if i in (4,5) else 1):
            if kind == "mesh":
                lines.append(f"MAGS_LINKED {step} {a} {b}")
                lines.append(f"MAGS_VARIANT_OWNER {step} mesh {doc} {doc}")
            else:
                lines.append(f"MAGS_VARIANT_OWNER {step} home")
        current = "true" if i == 4 else "false"
        lines.append(f"MAGS_SIZE before={step} x={1 if i==4 else 2} y=3 z=4")
        lines.append(f"MAGS_VARIANT before={step} pair=true current={current} kind={kind} "
                     f"value={int(i>=2)} setting={int(i>=3)} offline=true")
        lines.append(f"MAGS_OUTPUT before={step} tab={page} review=Some(1) ready=true")
    return "\n".join(lines)


class LinkedModel(unittest.TestCase):
    def test_fixture_changes_only_one_reviewed_buffer(self):
        files = inputs()
        self.assertEqual(len(files), 4)
        doc = files[STAGE + "Lantern.glb"]
        self.assertEqual(doc, files[CURRENT + "Lantern.glb"])
        self.assertEqual(struct.unpack_from("<I", doc, 8)[0], len(doc))
        manifest = json.loads(doc[20:])
        for folder in (STAGE, CURRENT):
            data = files[folder + manifest["buffers"][0]["uri"]]
            self.assertEqual(len(data), manifest["buffers"][0]["byteLength"])
        self.assertNotEqual(files[CURRENT + "Lantern.bin"], files[STAGE + "Lantern.bin"])

    def test_only_verified_geometry_and_restored_camera_are_accepted(self):
        files = inputs()
        log = trace(files)
        self.assertEqual(verify(log, files)["measuredWidths"], [2.,1.,2.])
        for source, bad in [("x=1 ", "x=2 "), ("x=1 ", "x=nan "), ("current=true", "current=false"),
                            ("MAGS_LINKED orbit", "MAGS_LINKED zoom"), ("setting=1", "setting=0"),
                            ("before=finish tab=Home", "before=finish tab=Review"),
                            ("offline=true", "offline=false"), ("Linked by both", "Linked by one"),
                            ("Triangles ·", "Vertices ·"), ("Triangle limit 3000", "Triangle limit 4000"),
                            (sha(files[CURRENT+"Lantern.bin"]), "e"*64)]:
            with self.subTest(source=source), self.assertRaises(ValueError):
                verify(log.replace(source, bad), files)
        for suffix in ["MAGS_AUDIO_BLUR", "MAGS_VARIANT_GUARD", "MAGS_RECEIPT", "can_decide=true", log]:
            with self.assertRaises(ValueError):
                verify(log+"\n"+suffix, files)


if __name__ == "__main__":
    unittest.main()
