"""No application launches. Generated pixels exercise source and replay validation."""
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from PIL import Image

import lighting_comparison as lab


class Comparison(unittest.TestCase):
    def setUp(self):
        d = TemporaryDirectory()
        self.addCleanup(d.cleanup)
        self.folder = Path(d.name).resolve() / "matched"
        self.folder.mkdir()
        frames = []
        for name, shade in zip(lab.SIDES, (55, 150, 55, 95)):
            image = Image.new("RGB", (960, 540), (shade, shade, shade))
            image.paste((140, 180, 160), (100, 10, 350, 450))
            path = self.folder / (name + ".png")
            image.save(path)
            frames.append(path.read_bytes())
        fixed = lab.exposure_evidence(*frames)
        fixed.update(selectedCamera=True, projection="b"*64, fixedBefore=lab.sha(frames[2]),
                     fixedAfter=lab.sha(frames[3]))
        self.proof = dict(scene=lab.NORTH, appliedSaved=True, cleanAfterUpdate=True, staleFrameRefused=True,
                          duplicateFrameRefused=True, dirtyRestoreRejected=True, restoredExactly=True,
                          restoreSaved=False, appliedDirty=False, matchedExposure=fixed,
                          beforeFrame=lab.sha(frames[0]), afterFrame=lab.sha(frames[1]), comparisonCamera="a"*64)
        self.receipt = self.folder / "verified.json"
        self.receipt.write_text(json.dumps(self.proof))

    def test_isolated_four_frames_rehash_and_refuse_existing_output(self):
        out = self.folder.parent / "ui"
        root, pin, manifest, pairs = lab.prepare(self.folder, out)
        self.assertEqual(lab.sha((root / ".mags-comparison").read_bytes()), pin)
        self.assertEqual(len(list(root.rglob("*.png"))), 4)
        self.assertNotEqual(pairs[True]["right"], pairs[False]["right"])
        self.assertEqual(pairs[True]["left"], pairs[False]["left"])
        self.assertAlmostEqual(pairs[True]["pct"], (960*540 - 250*440)*100/(960*540))
        self.assertEqual(manifest, lab.source(self.folder)[0])
        self.assertFalse((root/"Assets").exists())
        with self.assertRaises(RuntimeError):
            lab.prepare(self.folder, out)
        original = lab.snapshot(root)
        (root / "Library/AgentBridge/inbox").mkdir()
        self.assertNotEqual(original, lab.snapshot(root))

    def test_incomplete_or_mismatched_proof_and_changed_pixels_fail(self):
        for key, value in (("comparisonCamera", "other"), ("appliedDirty", True), ("restoreSaved", True),
                           ("matchedExposure", None), ("afterFrame", self.proof["beforeFrame"]),
                           ("matchedExposure", dict(self.proof["matchedExposure"], baselineWithinEight=.8))):
            self.receipt.write_text(json.dumps(dict(self.proof, **{key: value})))
            with self.subTest(key=key), self.assertRaises(RuntimeError):
                lab.source(self.folder)
        self.receipt.write_text(json.dumps(self.proof))
        changed = self.folder / "fixed-after.png"
        changed.write_bytes((self.folder / "after.png").read_bytes())
        with self.assertRaises(RuntimeError):
            lab.source(self.folder)
        changed.unlink()
        changed.symlink_to(self.folder / "before.png")
        with self.assertRaises(RuntimeError):
            lab.source(self.folder)

    def test_exact_receipts_reject_wrong_pair_heat_role_lost_drag_missing_preview_or_moved_controls(self):
        pairs = lab.source(self.folder)[2]
        samples = []
        for step, slot, fixed, heat, split in lab.STEPS:
            samples.append(dict(step=step, slot=slot, fixed=fixed, heat=heat, split=split,
                                mask=[50, 25, 850, 550], picture=[100, 100, 740, 460],
                                dragging=False, offline=True, heatmap=("c" if fixed else "d")*64, **pairs[fixed],
                                **{"from": [420, 280], "to": [298.4 if step == "drag" else 420, 280]}))
        def log(index=0, **edits):
            states = samples.copy()
            states[index] = dict(states[index], **edits)
            lines = ["MAGS_PRESET_OBSERVE " + json.dumps(row) for row in states]
            lines.insert(2, "MAGS_PRESET_PREVIEW 408")
            return "\n".join([*lines, "MAGS_PRESET_DONE"])
        self.assertEqual(lab.verify(log(), 408, pairs)["observations"], 8)
        for index, field, bad in [(1, "fixed", False), (0, "to", [420,280]), (2, "split", .5),
                                  (3,"heat",False), (4,"heatmap","d"*64), (4,"dragging",True),
                                  (5,"pct",0), (6,"offline",False), (7,"left",pairs[False]["right"]),
                                  (2,"from",[1234,280]), (1,"picture",[100,100,740,600])]:
            with self.subTest(field=field), self.assertRaises(RuntimeError):
                lab.verify(log(index, **{field:bad}), 408, pairs)
        for trace in (log().replace("PREVIEW 408","PREVIEW 492"),log().replace("MAGS_PRESET_DONE",""),
                      log()+"\nMAGS_PRESET_DONE",log()+"\nMAGS_QA_FORBIDDEN"):
            with self.assertRaises(RuntimeError):
                lab.verify(trace, 408, pairs)


if __name__ == "__main__":
    unittest.main()
