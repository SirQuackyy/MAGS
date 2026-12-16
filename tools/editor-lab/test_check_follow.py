"""Exercise evidence rejection independently from the live desktop run."""
import json
import unittest
from check_follow import check


def sample():
    lines = ['MAGS_RECEIPT "select" ok=true ms=1']
    for i, step in enumerate("ctrl-1 follow held ctrl-3 inspector ctrl-1 prompt composer pane unlock menu f ctrl-k query enter reset again other finish".split()):
        lines.append("MAGS_FOLLOW " + json.dumps(dict(
            step=step, locked=2 <= i <= 9 or i in (11, 15, 17), stream=0, seq=i+1,
            composer=i in (7, 8), query=i in (13, 14), pane=i not in (7, 8, 13, 14),
            revision=8 if i < 18 else 9, ack=0 if i < 16 else 150,
            panel="Scene" if i not in (4, 5) else "Inspector", dirty=False, twin=int(i == 18))))
        if i in (1, 9, 10, 11, 14, 16):
            lines.append('MAGS_RECEIPT "frame" ok=true ms=2')
        if i == 17:
            lines.append('MAGS_RECEIPT "select" ok=true ms=2')
    return lines


class FollowEvidence(unittest.TestCase):
    def test_dispatched_once(self):
        events = sample()
        self.assertEqual(check("\n".join(events))["frameRequests"], 6)
        for i, event in enumerate(events):
            for replacement in ([], [event, event]):
                with self.subTest(i=i), self.assertRaises(ValueError):
                    check("\n".join(events[:i] + replacement + events[i + 1:]))

    def test_stale_wrong_context_and_unconfirmed_inputs(self):
        text = "\n".join(sample())
        for before, after in [
            ('"composer": true', '"composer": false'), ('"locked": true', '"locked": false'),
            ('"panel": "Inspector"', '"panel": "Scene"'), ('"ack": 150', '"ack": 0'),
            ('"stream": 0', '"stream": 1'), ('"revision": 9', '"revision": 8'),
            ('"dirty": false', '"dirty": true'), ('"twin": 1', '"twin": 0'),
            ('"seq": 2,', '"seq": 1,'), ('"frame" ok=true', '"frame" ok=false'),
        ]:
            with self.subTest(before=before), self.assertRaises(ValueError):
                check(text.replace(before, after, 1))
