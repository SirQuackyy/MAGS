import json
import unittest

from check_snap_geometry import check, SAMPLES


def log():
    def receipt(op):
        return f'MAGS_RECEIPT "{op}" ok=true ms=25'
    lines = ["MAGS_SNAP_SESSION verified", receipt("select"), receipt("begin"), "MAGS_GEOMETRY_START 5"]
    for seq, (kind, x, y, point) in enumerate(SAMPLES, 6):
        lines += [receipt("snapQuery"), "MAGS_GEOMETRY_QUERY " + json.dumps(dict(
            kind=kind, x=x, y=y, sequence=seq, point=point, hit=point is not None, issue="" if point else "miss",
            triangle=0 if point else None, vertex=None if kind == "surface" else 1))]
    return "\n".join([*lines, receipt("cancel"), receipt("snapshot"), "MAGS_GEOMETRY_END clean"])


class GeometryReceipts(unittest.TestCase):
    def test_projection_fixture(self):
        self.assertEqual(check(log())["queriesMs"], [25] * 4)

    def test_reject_stale_invented_or_mutating_observations(self):
        for old, new in [('1.203125', '2.296875'), ('0.15,', '0.14,'), ('"sequence": 7', '"sequence": 6'),
                         ('-3.56', 'NaN'), ('"miss"', '"ambiguous"'), ('"vertex": 1', '"vertex": false'),
                         ('"cancel"', '"commit"'), ('"snapshot"', '"undo"'), ('MAGS_GEOMETRY_END clean', ''),
                         ('"select"', '"select" ok=true ms=1\nMAGS_RECEIPT "select"')]:
            changed = log().replace(old, new, 1)
            self.assertNotEqual(changed, log())
            with self.subTest(old=old), self.assertRaises(ValueError):
                check(changed)
