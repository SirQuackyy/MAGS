"""Offline receipt validation only. No native launch or Editor connection."""
import json
import unittest
from check_fly import check_guards


def trace(changes=None):
    steps = ("rmb w shift-on shift-off repeat-w escape mouse-up rmb repeat-w key-up w "
             "prompt text-shift-on text-shift-off text-mouse-up text-rmb repeat-w key-up w "
             "mouse-up key-up finish").split()
    axes = [None, 0, 1, 65, 1, 1, None, None, 0, 0, 0, 1,
            None, None, None, None, 0, 0, 0, 1, None, None]
    lines = []
    ack = 0
    for i, (step, mask) in enumerate(zip(steps, axes)):
        if mask:
            ack += 1
        row = dict(step=step, axes=mask, ack=ack, seq=i + 1, stream=1, tool=2, text=12 <= i <= 15)
        row.update((changes or {}).get(i, {}))
        lines.append("MAGS_FLY_GUARD " + json.dumps(row))
        if step == "w":
            lines.append("MAGS_FLY w true 1 false")
        elif i in (9, 17):
            lines.append("MAGS_FLY w false 0 false")
    return "\n".join(lines + ["MAGS_FLY_GUARD_DONE"])


class FlyGuards(unittest.TestCase):
    def test_complete_stationary_shift_and_reacquisition(self):
        check_guards(trace())

    def test_reject_latched_shift_repeat_or_focus_leak(self):
        for index, change in [(3, dict(axes=1)), (4, dict(axes=65)), (9, dict(axes=1)),
                              (12, dict(text=False)), (13, dict(axes=65)), (17, dict(axes=1)),
                              (18, dict(axes=True)), (21, dict(axes=0))]:
            with self.subTest(index=index), self.assertRaises(ValueError):
                check_guards(trace({index: change}))

    def test_reject_stale_stream_missed_acks_motion_after_release_and_tool_drift(self):
        for changes in [{8: dict(stream=2)}, {7: dict(seq=7)}, {12: dict(tool=3)},
                        {3: dict(ack=1)}, {i: dict(ack=5) for i in (8, 9, 10)}]:
            with self.subTest(changes=changes), self.assertRaises(ValueError):
                check_guards(trace(changes))

    def test_reject_partial_or_unsafe_events(self):
        for bad in [trace().replace("MAGS_FLY_GUARD_DONE", ""), trace() + "\nMAGS_RECEIPT select",
                    trace() + "\nMAGS_FLY_FAILED owner", trace() + "\nMAGS_FLY w true 1 false"]:
            with self.assertRaises(ValueError):
                check_guards(bad)
