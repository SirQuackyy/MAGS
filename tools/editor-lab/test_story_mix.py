"""Fixture-only tests. No GPUI process, speakers or Unity project required."""
import unittest

from story_mix import verify_focus


def receipt(step, seconds, *, playing=False, focused=True, event=None):
    return dict(before=step, seconds=seconds, frame=int(seconds * 30), running=playing,
                scene=True, audio=True, silent=True, editing=False, job=False, palette=False,
                error=None, sample=None, monitor=.5 if playing else None, windowActive=True,
                editorFocused=focused, interruption=event)


def event(after, reason="focus-lost"):
    return dict(after=after, reason=reason, playing=True)


class StoryMixFocus(unittest.TestCase):
    def test_report_every_interrupted_interval_even_after_reactivation(self):
        trace = [receipt("bar-play", 3.054),
                 receipt("scrub", 3.107, event=event("bar-play", "window-deactivated")),
                 receipt("continue", 2.517), receipt("palette", 2.95, event=event("continue"))]
        with self.assertRaisesRegex(ValueError, "bar-play → scrub at 3.107000s.*window-deactivated"
                                               ".*continue → palette.*focus-lost"):
            verify_focus(trace, False)
        trace[1].update(running=True)
        with self.assertRaisesRegex(ValueError, "window-deactivated"):
            verify_focus(trace[:2], False)

    def test_do_not_attribute_a_stall_to_unobserved_focus_loss(self):
        trace = [receipt("bar-play", 3.054), receipt("scrub", 3.107)]
        with self.assertRaisesRegex(ValueError, "bar-play → scrub.*without a recorded focus event"):
            verify_focus(trace, False)
        trace[1].update(running=True, windowActive=False)
        with self.assertRaisesRegex(ValueError, "continued without active editor focus"):
            verify_focus(trace, False)
        del trace[1]["windowActive"]
        with self.assertRaisesRegex(ValueError, "Missing mix focus receipts"):
            verify_focus(trace, False)

    def test_palette_allows_only_its_own_intentional_blur(self):
        trace = [receipt("palette", 3.2, playing=True),
                 receipt("dismiss", 3.21, focused=False, event=event("palette"))]
        self.assertEqual(verify_focus(trace, False), trace)
        for bad in (event("palette", "window-deactivated"), event("bar-play")):
            trace[1]["interruption"] = bad
            with self.assertRaisesRegex(ValueError, "palette → dismiss"):
                verify_focus(trace, False)

    def test_focus_cycle_must_hold_until_explicit_resume(self):
        original = [receipt("setup", 0.) for _ in range(11)] + [receipt("scrub", 3.6, playing=True)]
        cycle = [receipt("focus-play", 2.517), receipt("focus-blur", 3.15, playing=True),
                 receipt("focus-return", 3.16, focused=False, event=event("focus-blur")),
                 receipt("focus-resume", 3.16), receipt("focus-reset", 3.81, playing=True)]
        self.assertEqual(verify_focus(original + cycle, True), original)
        with self.assertRaisesRegex(ValueError, "Missing same-window"):
            verify_focus(original, True)
        for i, changes in ((2, {"interruption": None}), (2, {"editorFocused": True}),
                           (3, {"running": True}), (3, {"seconds": 3.161}),
                           (4, {"seconds": 3.16, "frame": 94}), (4, {"monitor": 0.})):
            altered = [r.copy() for r in cycle]
            altered[i].update(changes)
            with self.subTest(i=i, changes=changes), self.assertRaises(ValueError):
                verify_focus(original + altered, True)
