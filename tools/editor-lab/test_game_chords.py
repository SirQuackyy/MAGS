"""Synthetic tests of the split trace verifier, never an attached PlayMode result."""
import unittest

from check_game_chords import check, verify_chords
from test_playtest_frames import sample as frame_sample


def sample():
    names = ("ctrl-w ctrl-a ctrl-s ctrl-d cmd-w cmd-a cmd-s cmd-d alt-w alt-a alt-s alt-d "
             "ctrl-shift-s cmd-shift-s held-w held-shift-d").split()
    probes = [f"MAGS_CAPTURE_CHORD {name} game=159 down=192 up=192 events=3/3 consumed=true/true"
              for name in names]
    return frame_sample().replace("MAGS_EVENT_SOURCE ", "\n".join(probes) + "\nMAGS_EVENT_SOURCE ")


class VerifyGameChords(unittest.TestCase):
    def test_requires_complete_split(self):
        self.assertEqual(verify_chords(sample())["swallowedChords"], 16)
        with self.assertRaises(ValueError):
            check(sample())

    def test_rejects_transient_motion_and_lost_keyup(self):
        for old, new in [("down=192", "down=196"), ("up=192", "up=193"), ("3/3", "4/4"),
                         ("true/true", "false/true"), ("true/true", "true/false")]:
            with self.subTest(old=old, new=new), self.assertRaises(ValueError):
                verify_chords(sample().replace(old, new, 1))

    def test_scope_and_order(self):
        for old, new in [("game=159", "game=160"), ("capture=true", "capture=false"),
                         ("cmd-d", "ctrl-d"), ("held-w", "w"), ('"event": 4', '"event": 5'),
                         ("MAGS_CAPTURE_CHORD", "MAGS_RECEIPT \"save\" ok=true ms=5\nMAGS_CAPTURE_CHORD"),
                         ("MAGS_CAPTURE_CHORD", "MAGS_CONTROL_ROUTE Save\nMAGS_CAPTURE_CHORD")]:
            with self.subTest(old=old, new=new), self.assertRaises(ValueError):
                verify_chords(sample().replace(old, new, 1))

    def test_duplicate_late_and_missing(self):
        lines = sample().splitlines()
        row = next(s for s in lines if s.startswith("MAGS_CAPTURE_CHORD"))
        lines.remove(row)
        for trace in [lines, lines + [row], [row] + lines, sample().splitlines() + [row]]:
            with self.assertRaises(ValueError):
                verify_chords("\n".join(trace))


if __name__ == "__main__":
    unittest.main()
