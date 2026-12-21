"""Offline verifier tests. These samples are synthetic, not live evidence."""
import json
import unittest
from check_snap_guards import check


def sample():
    def reply(action):
        return f'MAGS_RECEIPT "{action}" ok=true ms=20'

    trace = ["MAGS_SNAP_SESSION verified", reply("select")]
    for i, step in enumerate(("v", "shift-v", "ctrl-shift", "cmd-shift")):
        state = dict(step=step, stream=0, revision=7, tree=5, projection=18, sha=["a"*64, "b"*64])
        trace.extend([
            "MAGS_SNAP_START " + json.dumps(dict(state, seq=10+i*5)), reply("begin"),
            f"MAGS_SNAP_TOKEN {step}",
            "MAGS_SNAP_BLOCK " + json.dumps(dict(step=step, zeroDelta=True, beforeRelease=True, focused=True)),
            reply("cancel"), reply("snapshot"),
            "MAGS_SNAP_READ " + json.dumps(dict(state, seq=11+i*5, dirty=False, held=False, samePose=True)),
        ])
    trace.append("MAGS_SNAP_DONE guard-only")
    return trace


class AttachedGuardVerifier(unittest.TestCase):
    def test_valid_claim_is_guard_only(self):
        result = check("\n".join(sample()))
        self.assertIs(result["geometryVerified"], False)
        self.assertEqual(result["cancellationsBeforeRelease"], 4)
        self.assertEqual(result["commits"], 0)

    def test_every_traced_step_required_once(self):
        lines = sample()
        for index, line in enumerate(lines):
            for item in [[], [line, line]]:
                with self.subTest(index=index, count=len(item)), self.assertRaises(ValueError):
                    check("\n".join(lines[:index] + item + lines[index+1:]))

    def test_wrong_order_late_cancellation_and_unsafe_traffic(self):
        lines = sample()
        for extra in ['MAGS_RECEIPT "commit" ok=true ms=5', 'MAGS_RECEIPT "undo" ok=false ms=4',
                      'MAGS_PROPOSAL 1 0 1234', "MAGS_SNAP_FAILED changed", "MAGS_INPUT_TIMEOUT 3"]:
            with self.subTest(extra=extra), self.assertRaises(ValueError):
                check("\n".join(lines + [extra]))
        lines[5], lines[6] = lines[6], lines[5]
        with self.assertRaises(ValueError):
            check("\n".join(lines))

    def test_changed_identity_displacement_or_disconnected_camera(self):
        text = "\n".join(sample())
        for old, new in [('ok=true', 'ok=false'), ('"stream": 0', '"stream": 9'), ('"seq": 11', '"seq": 9'),
                         ('"tree": 5', '"tree": 9'), ('"held": false', '"held": true'),
                         ('"dirty": false', '"dirty": true'), ('"samePose": true', '"samePose": false'),
                         ('"focused": true', '"focused": false'), ('"zeroDelta": true', '"zeroDelta": false'),
                         ('"beforeRelease": true', '"beforeRelease": false'), ('"revision": 7', '"revision": 8'),
                         ('"projection": 18', '"projection": 19'), ('a'*64, 'd'*64), ('b'*64, 'e'*64),
                         ('"step": "v"', '"step": "ctrl-shift"')]:
            with self.subTest(old=old), self.assertRaises(ValueError):
                check(text.replace(old, new, 1))


if __name__ == "__main__":
    unittest.main()
