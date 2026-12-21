"""Offline transcript checks. No window, service or Unity Editor is opened."""
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
from types import SimpleNamespace

from model_uv import HASH, run, verify


def trace(change=None):
    lines = []
    steps = ["orbit", "uv0", "flag", "unflag", "uv1", "return", "finish"]
    for i, step in enumerate(steps):
        if i in (2, 3, 5, 6):
            lines.append("MAGS_UV_CAPTURE " + {2: "uv0", 3: "flagged", 5: "uv1", 6: "model"}[i])
        mode = "model" if i in (0, 1, 6) else "uv1" if i == 5 else "uv0"
        hits = dict(model=[100, 40, 50, 24], uv0=[160, 40, 50, 24], uv1=[220, 40, 50, 24])
        if mode == "model":
            hits["canvas"] = [100, 80, 512, 400]
        if mode == "uv0":
            hits["flagged"] = [280, 40, 70, 24]
        sample = dict(mode=mode, flagged=i == 3, orbit=[54, 26, 1] if i else [30, 20, 1],
                      hits=hits, mapped=224, faces=224, partial=False, skipped=False,
                      collapsed=3 if mode == "uv0" else 0, tiled=4 if mode == "uv0" else 0)
        row = dict(before=step, sha=HASH, window=[1280, 820], sameLoad=True, sample=sample)
        if change:
            change(i, row)
        lines.append("MAGS_UV " + json.dumps(row))
    return "\n".join(lines + ["MAGS_UV_DONE"])


class ModelUV(unittest.TestCase):
    def test_full_roundtrip(self):
        self.assertEqual(len(verify(trace())), 7)

    def test_drift_and_incomplete_uvs(self):
        for i, key, bad in [(1, "orbit", [30, 20, 1]), (6, "orbit", [54, 25, 1]),
                            (2, "mode", "uv1"), (3, "flagged", False), (4, "flagged", True),
                            (5, "mapped", 0), (5, "faces", 225), (5, "skipped", True), (2, "partial", True),
                            (3, "collapsed", 0), (4, "tiled", 3), (5, "tiled", 1)]:
            with self.subTest(step=i, key=key), self.assertRaises(ValueError):
                verify(trace(lambda j, r: j == i and r["sample"].update({key: bad})))

    def test_wrong_model_or_missing_frame(self):
        for bad in [trace().replace(HASH, "x", 1), trace().replace("MAGS_UV_CAPTURE uv0", ""),
                    trace().replace('"sameLoad": true', '"sameLoad": false', 1), trace() + "\nMAGS_UV_BLOCKED",
                    trace().replace("MAGS_UV_DONE", ""), trace().replace("orbit", "flag", 1)]:
            with self.assertRaises(ValueError):
                verify(bad)

    def test_hits_must_be_separate_and_clickable(self):
        for i, tag, rect in [(3, "flagged", None), (5, "flagged", [300, 50, 40, 24]),
                             (0, "canvas", [-22, 10, 100, 90]), (2, "uv1", [160, 40, 50, 24])]:
            with self.subTest(step=i, tag=tag), self.assertRaises(ValueError):
                verify(trace(lambda j, r: j == i and r["sample"]["hits"].update({tag: rect})))

    def test_rejects_changed_model_before_launch(self):
        with tempfile.TemporaryDirectory() as folder, patch("model_uv.subprocess.Popen") as launch:
            root = Path(folder).resolve()
            source = root / "wrong.glb"
            source.write_bytes(bytes(26320))
            with self.assertRaises(ValueError):
                run(SimpleNamespace(out=root / "new", model=source, binary=Path(__file__), capture=Path(__file__)))
            launch.assert_not_called()
            self.assertFalse((root / "new").exists())
