"""Synthetic verifier tests only. Never start the desktop or open the clipboard."""
import json
from pathlib import Path
import tempfile
import unittest

import pinned_rgba as pin


def synthetic(lab):
    hashes = pin.manifest(lab)
    left = ["A  ·  3, 3  ·  #145BBB  ·  A 0", "B  ·  6, 6  ·  #4C71B0  ·  A 96"]
    right = ["B  ·  24, 9  ·  #828668  ·  A 156", "A  ·  12, 4  ·  #2F6297  ·  A 105"]
    last = ["B  ·  24, 9  ·  #B18769  ·  A 161", right[1]]
    lines = []
    source = 0
    pair = copied = None
    pan = [0, 0]
    for step in pin.STEPS:
        if step == "guard":
            lines.append("MAGS_PIN_GUARDS " + json.dumps(dict.fromkeys(pin.GUARDS, True)))
        row = dict(before=step, file=source, sha=hashes[source], dimensions=pin.SIZES[source],
                   reference=step not in ("pin-a", "finish"), wipe=source > 0 and step != "finish",
                   split=.5, zoom=1, pan=pan, drag=False, colors=pair, copied=copied)
        lines.append("MAGS_PIN_RGBA " + json.dumps(row, ensure_ascii=False))
        if step.startswith("copy-"):
            copied = int(step == "copy-b")
            lines.append("MAGS_PIN_SINK " + {"copy-a": "#145BBB00", "copy-b": "#4C71B060",
                                            "copy-c": "#B18769A1"}[step])
        if step == "pan":
            pan = [18, -11]
        if step.startswith("next-"):
            source += 1
            pan, pair, copied = [0, 0], None, None
        if step in ("shift-left", "repin", "shift-right", "capture-c", "unpin", "clear-a"):
            pair = {"shift-left": left, "repin": left, "shift-right": right, "capture-c": last}.get(step)
            copied = None
    return "\n".join(lines)


class PinnedColorTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.lab = Path(tmp.name) / "pins"
        pin.create(self.lab)
        self.log = synthetic(self.lab)

    def test_complete_offline_trace(self):
        self.assertEqual(pin.check(self.lab, self.log)["observations"], 15)
        with self.assertRaises(FileExistsError):
            pin.create(self.lab)

    def test_missing_wrong_and_late_results_fail(self):
        for source, replacement in [
            ("MAGS_PIN_SINK #145BBB00", "MAGS_PIN_SINK #145BBBFF"),
            ('"clearIgnored": true', '"clearIgnored": false'), ('"pan": [18, -11]', '"pan": [0, 0]'),
            ('"copied": 0', '"copied": 1'), ("#B18769", "#828668"),
            ('"file": 2', '"file": 1'), ('"finish"', '"old"'),
            ("MAGS_PIN_SINK #B18769A1", ""), ('"drag": false', '"drag": true'),
        ]:
            with self.subTest(source=source), self.assertRaises(ValueError):
                pin.check(self.lab, self.log.replace(source, replacement, 1))
        for extra in ("MAGS_PIN_BLOCKED isolation", "MAGS_PIN_SINK #B18769A1", "MAGS_INPUT_TIMEOUT"):
            with self.subTest(extra=extra), self.assertRaises(ValueError):
                pin.check(self.lab, self.log + "\n" + extra)

    def test_replacing_the_b_side_requires_new_bytes_with_the_same_wipe_label(self):
        hashes = pin.manifest(self.lab)
        expected = "B  ·  24, 9  ·  #B18769  ·  A 161"
        self.assertEqual(self.log.count(expected), 3)
        for old, wrong in [
            (expected, "C" + expected[1:]),
            (expected, "B  ·  24, 9  ·  #828668  ·  A 156"),
            (hashes[2], hashes[1]),
            ("MAGS_PIN_SINK #B18769A1", "MAGS_PIN_SINK #8286689C"),
            *((f'"{key}": true', f'"{key}": false') for key in pin.GUARDS),
        ]:
            with self.subTest(original=old, wrong=wrong), self.assertRaises(ValueError):
                pin.check(self.lab, self.log.replace(old, wrong, 1))

    def test_crisp_paint_counts_require_a_real_toggle_and_clipped_paired_layers(self):
        parts = []
        for line in self.log.splitlines():
            if line.startswith("MAGS_PIN_RGBA "):
                step = json.loads(line[14:])["before"]
                guards = parts.pop() if step == "guard" else None
                for name in (["pixels", step] if step == "shift-left" else [step]):
                    count = [63, 256]
                    if name in ("pin-a", "next-b", "pixels"):
                        count = [0, 0]
                    elif name in ("shift-right", "unpin", "repin", "next-c"):
                        count = [63, 272]
                    elif name == "finish":
                        count = [0, 512]
                    event = dict(before=name, enabled=any(count), painted=count, area=[695., 559.])
                    parts.append("MAGS_PIN_TEXELS " + json.dumps(event))
                if guards:
                    parts.append(guards)
            parts.append(line)
        log = "\n".join(parts)
        self.assertEqual(pin.check(self.lab, log, pixels=True)["pixelPaintChecks"], 16)
        for old, new in [("[63, 256]", "[64, 256]"), ("[63, 272]", "[63, 256]"),
                         ("[0, 512]", "[63, 512]"), ("695.0", "315.0"),
                         ('"enabled": true', '"enabled": false'), ('"pixels"', '"off"')]:
            with self.subTest(before=old), self.assertRaises(ValueError):
                pin.check(self.lab, log.replace(old, new, 1), pixels=True)
        with self.assertRaises(ValueError):
            pin.check(self.lab, self.log, pixels=True)
        with self.assertRaises(ValueError):
            pin.check(self.lab, log)

    def test_fixture_replacement_never_passes(self):
        (self.lab / "Assets" / pin.NAMES[0]).write_bytes(pin.png(1))
        with self.assertRaisesRegex(ValueError, "changed"):
            pin.check(self.lab, self.log)
