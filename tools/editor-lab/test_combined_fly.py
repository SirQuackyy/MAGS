import json
import unittest
from check_combined_fly import AXES, STEPS, verify


def fixture():
    rows = []
    for i, (step, axes) in enumerate(zip(STEPS, AXES)):
        ack = 100 * min(i,20)
        rows.append(f"MAGS_PIXELS 0 {i} {ack} {i}")
        rows.append("MAGS_FLY_GUARD " + json.dumps(dict(step=step,ack=ack,axes=axes,stream=0,tool=2,seq=i,text=False)))
        if step.startswith("look-"):
            d = "0.1" if step == "look-ne" else "-0.1"
            rows.append(f"MAGS_FLY_PACKET 0 {ack+1} Look {axes} {d} {d}")
    return "\n".join(rows+["MAGS_FLY_GUARD_DONE"])


class CombinedFlight(unittest.TestCase):
    def test_expected_combined_packets(self):
        self.assertEqual(verify(fixture())["masks"], [1,9,8,12,4,6,2,3,1])

    def test_translation_direction_ack_and_pixels(self):
        for a,b in [("201 Look 1", "201 Look 0"),("201 Look 1","301 Look 1"),
                    ("201 Look 1 0.1","201 Look 1 -0.1"),("0 3 300 3","0 3 300 2"),
                    ("MAGS_FLY_PACKET 0 201","REMOVED"), ("0 3 300 3","0 3 301 3"),
                    ("MAGS_FLY_GUARD_DONE","MAGS_FLY_FAILED")]:
            with self.subTest(change=b), self.assertRaises(ValueError):
                verify(fixture().replace(a,b,1))
