"""Offline negative and lifecycle checks. Never starts GPUI, Unity or audio."""
from copy import deepcopy
from io import StringIO
import json
from pathlib import Path
import struct
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import tool_sound as sound


def rows():
    states = []
    for i, name in enumerate(("palette query locate prepare coin render next pin wave prev "
                              "again edit invalidated rebuild finish compare review source restored").split()):
        control = {3: "form-open", 4: "fx-coin", 5: "form-view", 6: "fx-next", 7: "fx-pin",
                   9: "fx-prev", 10: "fx-next", 11: "fx-laser", 13: "form-view", 15: "fx-master", 17: "fx-raw"}.get(i, "")
        form = None
        if i >= 4:
            preset = "" if i == 4 else "coin" if i < 12 else "laser"
            form = dict(preset=preset, seed="" if i < 8 else "426496268", preview=None)
            if 6 <= i <= 11 or i >= 14:
                index = int(i in (7, 8, 9, 11))
                mastered = i in (16, 17)
                frames, wave, digest = sound.MASTER if mastered else sound.REFERENCE[preset, index]
                form["preview"] = dict(preset=preset, index=index, frames=frames, wave=wave, variations=4,
                    master=True, mastered=mastered, seed=426496268, pinned=i >= 8, rate=44100, channels=1,
                    peak=sound.MASTER_PEAK if mastered else -2.9999998, player=False,
                    paint=dict(sha256=digest, columns=480, bounds=[865., 168., 340., 56.]))
        states.append(dict(step=name, tab="Lighting" if i < 3 else "SurfaceAudio",
            detail="sfx_generate" if i >= 3 else None, still=True, active=True, requestEmpty=True,
            palette=i in {1, 2}, control=control, hit=[980., 245.] if control else None, form=form))
    return states


def events(states):
    result = ["MAGS_SOUND " + json.dumps(row) for row in states]
    result.insert(9, "MAGS_SOUND_WAVE")
    result.append("MAGS_SOUND_DONE")
    return result


def trace(states):
    return "\n".join(events(states))


class SilentEffect(unittest.TestCase):
    def test_signal_and_seed_survive_revisiting_an_earlier_take(self):
        r = sound.verify(trace(rows()))
        seed = 0xcbf29ce484222325
        for byte in b"coin":
            seed = ((seed ^ byte) * 0x100000001b3) & (2**64 - 1)
        self.assertEqual(seed & (2**32 - 1), sound.SEED)
        self.assertEqual(sum(bool(v["hit"]) for v in r), 11)
        self.assertEqual(r[7]["form"]["preview"]["paint"], r[8]["form"]["preview"]["paint"])
        self.assertNotEqual(r[6]["form"]["preview"]["paint"], r[7]["form"]["preview"]["paint"])
        self.assertIsNone(r[12]["form"]["preview"])
        self.assertEqual(r[-1]["form"]["preview"]["frames"], 5546)
        self.assertEqual(r[-1]["form"]["preview"], r[14]["form"]["preview"])
        self.assertNotEqual(r[16]["form"]["preview"]["paint"], r[14]["form"]["preview"]["paint"])

    def test_missing_reordered_extra_and_wrong_device_receipts_do_not_pass(self):
        data = events(rows())
        for i in range(len(data)):
            with self.assertRaises(ValueError):
                sound.verify("\n".join(data[:i] + data[i+1:]))
        for marker in ("MAGS_RECEIPT x", "MAGS_SOUND_ABORT unexpected Play", "MAGS_SEND accepted",
                       "MAGS_SOUND_WAVE", "MAGS_SOUND_DONE", "panicked at"):
            with self.assertRaises(ValueError):
                sound.verify(trace(rows()) + "\n" + marker)
        for i, key, bad in ((2, "active", False), (6, "requestEmpty", False), (7, "control", "fx-play"),
                            (8, "still", False), (10, "hit", None), (6, "hit", [True, 42]),
                            (11, "detail", "music_generate"), (12, "form", rows()[11]["form"])):
            changed = rows()
            changed[i][key] = bad
            with self.subTest(step=i, key=key), self.assertRaises(ValueError):
                sound.verify(trace(changed))
        with self.assertRaises(ValueError):
            sound.verify(trace(rows()).replace('"still": true', '"still": true, "still": true', 1))

    def test_stale_take_clipping_pin_precision_and_wrong_waveform_are_rejected(self):
        for i, key, bad in ((6, "index", 1), (7, "pinned", True), (8, "pinned", False),
                            (8, "seed", 426496267), (8, "player", True), (8, "peak", float("nan")),
                            (9, "paint", None), (10, "frames", 3022), (11, "master", False),
                            (14, "wave", "Square"), (14, "channels", 2), (16, "mastered", False),
                            (16, "peak", -3.), (17, "paint", rows()[14]["form"]["preview"]["paint"]),
                            (18, "mastered", True)):
            changed = rows()
            changed[i]["form"]["preview"][key] = bad
            with self.subTest(step=i, key=key), self.assertRaises(ValueError):
                sound.verify(trace(changed))
        for key, bad in (("columns", 479), ("bounds", [890., 170., 240., 4.]),
                         ("sha256", sound.REFERENCE["coin", 0][-1])):
            changed = rows()
            changed[8]["form"]["preview"]["paint"][key] = bad
            with self.assertRaises(ValueError):
                sound.verify(trace(changed))
        for i in (12, 13):
            changed = rows()
            changed[i]["form"]["preview"] = deepcopy(changed[11]["form"]["preview"])
            with self.assertRaises(ValueError):
                sound.verify(trace(changed))

    def test_simulated_lifecycle_rejects_writes_and_reuse(self):
        for mutation in (None, "asset", "audio", "inbox", "seed", "symlink", "marker"):
            with self.subTest(mutation=mutation), tempfile.TemporaryDirectory() as tmp:
                d = Path(tmp).resolve()
                scene = d / "scene.png"
                scene.write_bytes(b"\x89PNG\r\n\x1a\n" + b"12345678" + struct.pack(">II", 800, 450))
                args = SimpleNamespace(capture=scene, binary=scene, out=d/"proof", hold_ms=2500)
                marker = []
                data = iter(events(rows()))

                def start(argv, *, env, cwd, stdout, stderr):
                    root = cwd / "Project"
                    self.assertEqual(argv, [scene])
                    self.assertEqual(env["MAGS_PIN_PHASE"], "sound")
                    self.assertEqual(env["MAGS_DISABLE_STREAM"], "1")
                    self.assertEqual(env["GIT_ALLOW_PROTOCOL"], "")
                    self.assertTrue((root / ".mags-sound-lab").is_file())
                    prefs = root / "Library/Preferences/gamedev-studio"
                    prefs.mkdir(parents=True)
                    (prefs / "editor-tools.json").write_text('{"favorites":[],"recent":["sfx_generate"]}')
                    if mutation == "asset":
                        (root/"Assets/file.txt").write_bytes(b"changed")
                    if mutation == "audio":
                        (prefs/"render.wav").write_bytes(b"RIFF")
                    if mutation == "inbox":
                        (root/"Library/AgentBridge/inbox").mkdir()
                    if mutation == "seed":
                        (prefs/"config.toml").write_text("seed=426496268")
                    if mutation == "symlink":
                        (root/"Assets/ref").symlink_to("missing")
                    if mutation == "marker":
                        (root/".mags-sound-lab").write_bytes(b"changed")

                    def poll():
                        line = next(data, None)
                        if line is None:
                            return 0
                        print(line, file=stdout, flush=True)
                        return None

                    return SimpleNamespace(pid=1200, returncode=0, poll=poll, terminate=lambda: None,
                                           wait=lambda timeout: None)

                with patch.object(sound, "binary_pin", return_value="test"), \
                        patch.object(sound.sys, "platform", "darwin"), patch.object(sound.subprocess, "Popen", start), \
                        patch.object(sound.time, "sleep"), patch("sys.stdout", new_callable=StringIO):
                    if mutation:
                        with self.assertRaises(ValueError):
                            sound.run(args)
                        self.assertFalse((args.out/"verified.json").exists())
                    else:
                        sound.run(args, marker.append)
                        self.assertEqual(marker, [1200])
                        self.assertTrue((args.out/"verified.json").is_file())
                        with self.assertRaises(ValueError):
                            sound.run(args)


if __name__ == "__main__":
    unittest.main()
