"""Offline checks for the Review transport. Never open an audio device."""
import unittest

from check_audio_keys import check


def fixture():
    steps = "open first-left first-right sound play-key pause-key hold resume-key swap-left swap-right return outside finish".split()
    rows = []
    for i, step in enumerate(steps):
        home = i in (0, 11, 12)
        state = {5: 1, 6: 2, 7: 2, 8: 1}.get(i, 0)
        clock = {5: 1.4, 6: 1.42, 7: 1.42, 8: 2.9, 9: 2.9, 10: 2.9}.get(i, 0)
        kind = "none" if home else "mesh" if i < 4 else "audio"
        current = i in (2, 9)
        rows.extend([f"MAGS_AUDIO_OWNER step={step} active=true focused=true",
                     f"MAGS_PLAYHEAD before={step} position={clock}",
                     f"MAGS_VARIANT before={step} pair=true current={str(current).lower()} "
                     f"kind={kind} value={5 if current else 10} setting={state} offline=true",
                     f"MAGS_OUTPUT before={step} tab={'Home' if home else 'Review'}"])
        if i in (4, 5, 7):
            rows.append(f"MAGS_AUDIO_ACTION step={step} consumed=true kind=audio state={2 if i == 5 else 1}")
    return "\n".join(rows)


class ReviewKeys(unittest.TestCase):
    def test_complete(self):
        self.assertEqual(check(fixture())["resume-key"], 1.42)

    def test_blur_before_pause_explains_playback_stop(self):
        trace = fixture().replace("MAGS_AUDIO_OWNER step=pause-key", "MAGS_AUDIO_BLUR\nMAGS_AUDIO_OWNER step=pause-key")
        with self.assertRaisesRegex(ValueError, "lost focus after play-key"):
            check(trace)

    def test_wrong_owner_late_action_or_ignored_space(self):
        for old, new in [("focused=true", "focused=false"), ("active=true", "active=false"),
                         ("consumed=true", "consumed=false"), ("state=1", "state=0"),
                         ("MAGS_AUDIO_ACTION", "MAGS_AUDIO_ACTION duplicate\nMAGS_AUDIO_ACTION"),
                         ("MAGS_AUDIO_ACTION", "MAGS_AUDIO_GUARD step=play-key reason=wrong-focus\nMAGS_AUDIO_ACTION"),
                         ("MAGS_AUDIO_ACTION", "MAGS_AUDIO unavailable\nMAGS_AUDIO_ACTION")]:
            with self.subTest(old=old, new=new), self.assertRaises(ValueError):
                check(fixture().replace(old, new, 1))

    def test_initial_play_success_does_not_allow_decoder_drift(self):
        for old, new in [("position=1.4\n", "position=0\n"), ("position=1.42", "position=0.9"),
                         ("position=2.9", "position=1.42"), ("setting=1", "setting=0")]:
            with self.subTest(old=old, new=new), self.assertRaises(ValueError):
                check(fixture().replace(old, new, 1))

    def test_switch_retains_or_clamps_the_stopped_cue(self):
        sample = fixture()
        for before, after in [
            ("before=swap-right position=2.9", "before=swap-right position=0"),
            ("before=return position=2.9", "before=return position=3.2"),
            ("before=swap-right position=2.9", "before=swap-right position=5.1"),
        ]:
            with self.subTest(before=before), self.assertRaises(ValueError):
                check(sample.replace(before, after))
        clipped = sample.replace("before=swap-left position=2.9", "before=swap-left position=6.3")
        clipped = clipped.replace("before=swap-right position=2.9", "before=swap-right position=5.0")
        clipped = clipped.replace("before=return position=2.9", "before=return position=5.0")
        self.assertEqual(check(clipped)["return"], 5.0)

    def test_old_trace_cannot_prove_focus(self):
        with self.assertRaises(ValueError):
            check("\n".join(row for row in fixture().splitlines() if not row.startswith('MAGS_AUDIO_')))


if __name__ == "__main__":
    unittest.main()
