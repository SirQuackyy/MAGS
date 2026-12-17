"""Fixture-only tests. No GPUI process, speakers or Unity project required."""
import json
import unittest

from story_mix import verify_focus, verify_startup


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


def startup_trace(start=100, losses=0):
    return [dict(ms=start + i * 100, ready=True, windowActive=True, editorFocused=True,
                 activate=False, focus=False, losses=losses, samples=i + 1, stableMs=i * 100)
            for i in range(6)]


def startup_log(trace):
    return "".join(f"MAGS_MIX_START {json.dumps(r)}\n" for r in trace)


class MixStartup(unittest.TestCase):
    def test_wait_for_a_painted_active_timeline_with_or_without_activation(self):
        ready = startup_trace()
        for opt_in in (True, False):
            self.assertEqual(verify_startup(startup_log(ready), opt_in), ready[-1])
        pending = dict(ready[0], windowActive=False, editorFocused=False,
                       activate=True, focus=True, samples=0, ready=False)
        probes = [pending, dict(ready[1], ready=False, samples=0, stableMs=0)] + startup_trace(300)
        self.assertEqual(verify_startup(startup_log(probes), True)["ms"], 800)
        with self.assertRaisesRegex(ValueError, "Unexpected activation"):
            verify_startup(startup_log(probes), False)

    def test_transient_blur_and_stalls_reset_startup_even_between_active_snapshots(self):
        for recovery in (startup_trace(400, losses=1), startup_trace(750)):
            valid = startup_trace()[:3] + recovery
            self.assertEqual(verify_startup(startup_log(valid), True), valid[-1])
            with self.assertRaisesRegex(ValueError, "stabilized"):
                verify_startup(startup_log(valid[:-1]), True)
            forged = startup_trace()
            for i in range(3, 6):
                forged[i].update(losses=recovery[0]["losses"], ms=recovery[i - 3]["ms"])
            with self.assertRaisesRegex(ValueError, "False mix stability"):
                verify_startup(startup_log(forged), True)

    def test_bounded_gate_rejects_late_activation_and_fabricated_focus(self):
        for i, change in [(2, {"activate": True}), (2, {"focus": True}), (1, {"ms": 100}),
                          (1, {"ms": 8001}), (2, {"editorFocused": False}), (2, {"ready": False}),
                          (4, {"windowActive": False}), (4, {"losses": -1}),
                          (5, {"stableMs": 499}), (5, {"samples": True})]:
            trace = startup_trace()
            trace[i].update(change)
            with self.subTest(change=change), self.assertRaises(ValueError):
                verify_startup(startup_log(trace), True)
        good = startup_log(startup_trace())
        for real in ("", "MAGS_VOICE {}\n" + good, good + good, good + "MAGS_MIX_BLOCKED startup\n"):
            with self.assertRaises(ValueError):
                verify_startup(real, True)

    def test_inactive_or_wrong_focus_at_nonplaying_input_must_still_fail(self):
        for change in ({"windowActive": False}, {"editorFocused": False}):
            with self.subTest(change=change), self.assertRaisesRegex(ValueError, "before open"):
                verify_focus([receipt("voice", 0), dict(receipt("open", 2.517), **change)], False)
