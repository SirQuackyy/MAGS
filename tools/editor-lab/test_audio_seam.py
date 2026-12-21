"""Offline receipt and byte checks. No desktop, device or Editor launch."""
import copy
import json
from pathlib import Path
import re
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch
from io import StringIO

import audio_seam as seam


def rows(data):
    hit = [120., 230., 76., 24.]
    events = [dict(step="sound", sha=seam.sha(data[seam.PARENT]), hit=hit, active=True)]
    generation = 1
    for step, current, short, matched, action in seam.STEPS:
        if step in ("old", "restored"):
            generation += 1
        source = data[seam.OLD if current else seam.SOUND]
        samples = seam.pcm(source, short)
        gain = -28. if matched and not current else 0.
        sample = dict(generation=generation, seam=short, matched=matched, paired=True, looped=False,
                      channels=1, rate=24000, duration=2 if current else 3, samples=len(samples),
                      pcm_sha=seam.signal_hash(samples, gain), columns=480,
                      wave_sha=seam.waveform_hash(samples), wave=[36., 120., 400., 120.],
                      button=hit, boundary=short, player=False, monitor=False, error=False,
                      applied_db=gain, lufs=-36. if current else -8., target=-36.)
        events.append(dict(step=step, action=action, active=True, decision=False, sample=sample,
                           current=current, sha=seam.sha(source),
                           hit=hit if action in ("seam", "original", "match") else None))
    return events


def trace(events):
    lines = ["MAGS_AUDIO_SEAM " + json.dumps(row) for row in events]
    lines.insert(3, "MAGS_AUDIO_SEAM_CAPTURE preview")
    return "\n".join(lines + ["MAGS_AUDIO_SEAM_DONE", ""])


class Seam(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.data = seam.files()
        cls.events = rows(cls.data)

    def test_actual_driver_pins_and_execution_order_are_explicit(self):
        rust = (Path(__file__).resolve().parents[2] / "crates/gamedev-studio/src/app/editor"
                / "outputs/audio_levels/seam.rs").read_text()
        for rel in (seam.PARENT, seam.OLD, seam.SOUND):
            self.assertIn('"' + seam.sha(self.data[rel]) + '"', rust)
        events = re.findall(r'\("([\w-]+)", (?:Some\("([\w-]+)"\)|None)\)', rust)
        self.assertEqual([(s, a or None) for s, a in events],
                         [("sound", "sound")] + [(s, a) for s, _, _, _, a in seam.STEPS])

    def test_actual_tail_head_byte_order_is_distinct_from_whole_file(self):
        for path in (seam.OLD, seam.SOUND):
            body = seam.pcm(self.data[path], False)
            excerpt = seam.pcm(self.data[path], True)
            self.assertEqual(len(excerpt), 24000)
            self.assertEqual(excerpt[:12000], body[-12000:])
            self.assertEqual(excerpt[12000:], body[:12000])
            self.assertLess(excerpt[11999], 0)
            self.assertGreater(excerpt[12000], 0)
            self.assertNotEqual(seam.waveform_hash(body), seam.waveform_hash(excerpt))
            self.assertNotEqual(seam.signal_hash(excerpt, 0.), seam.signal_hash(excerpt[::-1], 0.))
        report = seam.verify(trace(self.events), self.data)
        self.assertEqual(report["outputsOpened"], 0)
        self.assertEqual(report["observations"], 11)

    def test_loss_or_fabricated_capture_or_asset_change_cannot_pass(self):
        log = trace(self.events)
        for invalid in (log.replace("MAGS_AUDIO_SEAM_CAPTURE preview", ""),
                        log.replace("MAGS_AUDIO_SEAM_DONE", "MAGS_AUDIO_SEAM_ABORT lost-window"),
                        log + "MAGS_AUDIO_SEAM_DONE\n", trace(self.events[:-1])):
            with self.assertRaises(ValueError):
                seam.verify(invalid, self.data)
        with self.assertRaises(ValueError):
            seam.verify(log, {**self.data, seam.OLD: self.data[seam.SOUND]})

    def test_wrong_owner_inaccurate_waveform_or_audio_output_must_fail(self):
        # Validate a forensically short failure before recomputing signals.
        for index, key, value in [
            (1, "player", True), (1, "monitor", True), (1, "looped", True),
            (1, "rate", 48000), (1, "samples", 24000), (1, "columns", 240),
            (2, "boundary", False), (2, "button", [0, 0, 1, 1]),
            (2, "wave_sha", "0" * 64), (2, "pcm_sha", self.events[1]["sample"]["pcm_sha"]),
            (4, "matched", False), (5, "generation", 1), (5, "seam", True),
        ]:
            events = copy.deepcopy(self.events)
            events[index]["sample"][key] = value
            with self.subTest(key=key), self.assertRaises(ValueError):
                seam.verify(trace(events), self.data)
        for key, value in [("active", False), ("decision", True), ("current", True),
                           ("sha", seam.sha(self.data[seam.OLD])), ("hit", [0, 0, 44, 42])]:
            events = copy.deepcopy(self.events)
            events[1][key] = value
            with self.subTest(key=key), self.assertRaises(ValueError):
                seam.verify(trace(events), self.data)

    def test_private_run_requires_new_directory_and_never_dispatches_the_real_app(self):
        with tempfile.TemporaryDirectory() as td:
            args = SimpleNamespace(out=Path(td).resolve() / "out", binary=Path(sys.executable))
            captured = []
            def mock(binary, *, cwd, env, stdout, stderr):
                self.assertEqual(binary, [args.binary.resolve()])
                self.assertEqual(cwd, args.out)
                for name in ("MAGS_CHECK_AUDIO_SEAM", "MAGS_CHECK_AUDIO_LEVELS", "MAGS_DISABLE_STREAM"):
                    self.assertEqual(env[name], "1")
                seam.unchanged(args.out / "Project", self.data)
                print(trace(self.events), file=stdout, flush=True)
                polls = iter([None, 0, 0])
                return SimpleNamespace(pid=123, poll=lambda: next(polls), returncode=0)
            with patch.object(seam.subprocess, "Popen", mock), patch.object(seam.time, "sleep"), \
                    patch("sys.stdout", new_callable=StringIO):
                seam.run(args, lambda pid, stage: captured.append((pid, stage)))
                self.assertEqual(captured, [(123, "preview")])
                with self.assertRaises(FileExistsError):
                    seam.run(args)
            saved = args.out / "Project" / seam.OLD
            data = saved.read_bytes()
            saved.write_bytes(data[:-1] + bytes([data[-1] ^ 1]))
            with self.assertRaises(ValueError):
                seam.unchanged(args.out / "Project", self.data)


if __name__ == "__main__":
    unittest.main()
