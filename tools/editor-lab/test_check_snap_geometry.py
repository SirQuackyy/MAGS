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


def plan_log(size="1280 720"):
    """Synthetic full frame trace with known pixels, clocks, and receipt order."""
    ordinary = log().splitlines()
    lines = [ordinary[0], "MAGS_CAMERA stream=0 connected", f"MAGS_RESOLUTION 0 {size}", *ordinary[1:4]]

    def painted(seq):
        capture = 1000 + seq * 33
        lines.extend([f"MAGS_PIXELS 0 {seq} 0 87654", f"MAGS_RX scene {seq} {capture} {capture+8} 43 0",
                      f"MAGS_FRAME {seq} 12 {capture+12}"])

    for index in range(4):
        painted(6+index)
        lines.extend(ordinary[4+index*2:6+index*2])
    for source, kind, x, y, target, issue in [
        (10, "targetVertex", 0.196039, 0.731181, [-2.15, -0.04, -3.56], "offAxis"),
        (12, "surface", 0.5495986482474646, 0.6258030918702095, [1.203125, -0.04, 0.516375], ""),
    ]:
        for seq in (source, source+1):
            painted(seq)
            lines.append('MAGS_RECEIPT "snapQuery" ok=true ms=25')
        candidate = {"sourceSequence": source, "axis": 1, "global": False, "issue": issue}
        if not issue:
            candidate.update(value=-2.24, position=[0, -2.24, 0])
        item = dict(kind=kind, sourceSequence=source, sequence=source+1, sourceX=0.552646, sourceY=0.395582,
                    x=x, y=y, source=[1.203125, 2.2, 0.516375], target=target, candidate=candidate)
        lines.append("MAGS_GEOMETRY_PLAN " + json.dumps(item))
    return "\n".join([*lines, *ordinary[-3:]])


class PlanReceipts(unittest.TestCase):
    def test_two_pairs_require_new_paints_and_preserve_ordinary_evidence(self):
        for resolution in ("1280 720", "960 540"):
            result = check(plan_log(resolution), plan=True)
            self.assertEqual(result["queriesMs"], [25] * 8)
            self.assertEqual(result["resolution"], list(map(int, resolution.split())))
            self.assertEqual(result["points"], check(log())["points"])
            self.assertEqual([p["candidate"]["issue"] for p in result["plans"]], ["offAxis", ""])
            self.assertEqual(result["plans"][1]["candidate"]["position"], [0, -2.24, 0])
            self.assertEqual(result["commits"], 0)
            self.assertTrue(result["cancelled"])

    def test_no_implicit_plan_or_grep_only_pass(self):
        with self.assertRaises(ValueError):
            check(plan_log())
        with self.assertRaises(ValueError):
            check(log(), plan=True)
        partial = "\n".join(s for s in plan_log().splitlines() if not s.startswith(
            ("MAGS_CAMERA", "MAGS_RESOLUTION", "MAGS_PIXELS", "MAGS_RX", "MAGS_FRAME")))
        with self.assertRaises(ValueError):
            check(partial, plan=True)

    def test_plan_rejects_wrong_or_missing_correspondence(self):
        for index, key, value in [
            (0, "source", [1.203126, 2.2, 0.516375]), (0, "target", [-2.15, -0.04, -3.56001]),
            (0, "sourceSequence", 9), (0, "sequence", 10), (1, "sourceSequence", 11),
            (1, "sequence", 12.0), (1, "sequence", 99), (1, "sourceX", 0.55), (0, "sourceY", None),
            (0, "kind", "surface"), (1, "kind", "targetVertex"), (1, "source", [0, 0, 0]),
            (1, "target", [1.203125, -0.04, 0.51639]), (1, "x", 0.549599), (1, "y", 0.625803),
            (1, "target", [1.203125, float("nan"), 0.516375]), (0, "extra", "unverified"),
            (0, "candidate.value", None), (0, "candidate.position", [0, -2.24, 0]),
            (0, "candidate.issue", "miss"), (1, "candidate.issue", "offAxis"),
            (1, "candidate.sourceSequence", 10), (0, "candidate.sourceSequence", 10.0),
            (1, "candidate.axis", 0), (1, "candidate.axis", True), (1, "candidate.global", 0),
            (1, "candidate.global", True), (1, "candidate.value", "-2.24"),
            (1, "candidate.value", -2.23999), (1, "candidate.position", [1e-7, -2.24, 0]),
            (1, "candidate.position", [False, -2.24, 0]), (1, "candidate.position", [0, -2.24]),
        ]:
            lines = plan_log().splitlines()
            prefix = "MAGS_GEOMETRY_PLAN "
            n = [i for i, line in enumerate(lines) if line.startswith(prefix)][index]
            item = json.loads(lines[n][len(prefix):])
            dest = item["candidate"] if key.startswith("candidate.") else item
            dest[key.split(".")[-1]] = value
            lines[n] = prefix + json.dumps(item)
            with self.subTest(index=index, key=key, value=value), self.assertRaises(ValueError):
                check("\n".join(lines), plan=True)

    def test_rejects_mixed_stale_mutated_and_unpainted_runs(self):
        for old, new in [
            ("MAGS_PIXELS 0 12 0 87654", "MAGS_PIXELS 0 12 0 456"),
            ("MAGS_PIXELS 0 10 0", "MAGS_PIXELS 1 10 0"),
            ("MAGS_PIXELS 0 13 0", "MAGS_PIXELS 0 13 1"),
            ("MAGS_RX scene 11", "MAGS_RX game 11"),
            ("MAGS_FRAME 10 12 1342", ""), ("MAGS_FRAME 6 12 1210", ""),
            ("MAGS_FRAME 13 12 1441", "MAGS_FRAME 13 251 1680"),
            ("MAGS_FRAME 13 12", "MAGS_FRAME 13 11"),
            ("MAGS_CAMERA stream=0 connected", "MAGS_CAMERA stream=0 connected\nMAGS_CAMERA stream=1 connected"),
            ("MAGS_RESOLUTION 0 1280 720", "MAGS_RESOLUTION 0 800 450"),
            ('"axis": 1', '"axis": 0, "axis": 1'), ('"sequence": 7', '"sequence": 6'),
            ("MAGS_SNAP_SESSION verified", "MAGS_SNAP_SESSION failed"),
            ('"snapQuery" ok=true', '"snapQuery" ok=false'), ('"cancel"', '"commit"'),
            ('"snapshot"', '"undo"'), ("MAGS_GEOMETRY_END clean", "MAGS_GEOMETRY_END dirty"),
            ("MAGS_GEOMETRY_END clean", '  MAGS_RECEIPT "save" ok=true ms=100\nMAGS_GEOMETRY_END clean'),
        ]:
            changed = plan_log().replace(old, new, 1)
            self.assertNotEqual(changed, plan_log())
            with self.subTest(old=old), self.assertRaises(ValueError):
                check(changed, plan=True)

    def test_duplicate_receipts_failed_focus_and_late_mutations_are_not_noise(self):
        for marker in ['MAGS_RECEIPT "snapQuery" ok=true ms=2', 'MAGS_RECEIPT "commit" ok=true ms=0',
                       'MAGS_RECEIPT "cancel" ok=true ms=2', 'MAGS_PROPOSAL', 'MAGS_SNAP_FAILED',
                       'MAGS_INPUT_TIMEOUT', 'MAGS_GEOMETRY_END clean', 'MAGS_VIEW 0 14 20 25',
                       'MAGS_CAMERA stream=0 interruption=left', 'MAGS_OTHER_RUN', 'thread panicked at replay']:
            with self.subTest(marker=marker), self.assertRaises(ValueError):
                check(plan_log() + "\n" + marker, plan=True)

    def test_paint_after_receipt_does_not_authorize_the_logged_query(self):
        lines = plan_log().splitlines()
        i = lines.index("MAGS_FRAME 12 12 1408")
        lines[i], lines[i+1] = lines[i+1], lines[i]
        with self.assertRaises(ValueError):
            check("\n".join(lines), plan=True)
