"""Offline regression checks. No subprocess, Unity project or service."""
import copy
import json
from pathlib import Path
import tempfile
import unittest

from check_group_selection import QUERY, SCENE, check_shutdown, completed_trace, twins, verify_reads, verify_trace


def fixture():
    rows = [dict(id=f"GlobalObjectId_{i}", name=name, depth=int(i >= 2), prefab=i >= 2, scene=SCENE)
            for i, name in enumerate(["Main Camera", "Pier", QUERY, QUERY])]
    before = dict(rows=rows, limited=False, dirty=False, epoch="studio", activeScene=SCENE, playing=False,
                  treeRevision=23, revision=8, groupSelection=1)
    first, second, parent = twins(before)

    def member(identity, sign):
        return dict(id=identity, name=QUERY, parent=parent, scene=SCENE, dirty=False, prefab=True,
                    overrides=False, position=[1.4 * sign, 1.6, .9 * sign], rotation=[0, 0, 0],
                    scale=[.7, 1, .45], light=3.0)

    anchor = member(second, -1)
    group = dict(count=2, primary=second, members=[dict(anchor, activeSelf=True), dict(member(first, 1), activeSelf=True)])
    trace = ['MAGS_RECEIPT "select" ok=true ms=9']

    def state(step, revision, multiple=False):
        trace.append("MAGS_GROUP_STATE " + json.dumps(dict(
            step=step, query={"anchor": None, "find": ""}.get(step, QUERY), revision=revision, dirty=False,
            tree=23, selection=None if multiple else anchor, group=group if multiple else None,
            position=["Mixed", "1.6", "Mixed"] if multiple else None, light="3" if multiple else None,
            summary=multiple, single=not multiple, paintRevision=revision)))

    state("anchor", 9)
    trace.append("MAGS_GROUP_CLICK search-tree shift=false ctrl=false cmd=false")
    state("find", 9)
    trace.append("MAGS_GROUP_TEXT filter")
    state("filtered", 9)
    trace.extend(["MAGS_GROUP_CLICK tree-first shift=true ctrl=false cmd=false",
                  'MAGS_RECEIPT "selectGroup" ok=true ms=3', "MAGS_GROUP_PREVIEW 1800"])
    state("range", 10, True)
    trace.extend(["MAGS_GROUP_CLICK tree-first shift=false ctrl=true cmd=false",
                  'MAGS_RECEIPT "selectGroup" ok=true ms=4'])
    state("removed", 11)
    trace.extend(["MAGS_GROUP_CLICK tree-first shift=false ctrl=false cmd=true",
                  'MAGS_RECEIPT "selectGroup" ok=true ms=5'])
    state("added", 12, True)
    trace.extend(["MAGS_GROUP_CLICK inspector-second shift=false ctrl=false cmd=false",
                  'MAGS_RECEIPT "select" ok=true ms=6'])
    state("restored", 13)
    trace.append("MAGS_GROUP_DRAIN " + json.dumps(dict(workerClosed=True, updatesEmpty=True, waitMs=22,
                                                      revision=13, tree=23)))
    trace.append("MAGS_GROUP_DONE")
    compare = dict(before, revision=10, selection=None, selectionGroup=group)
    compare.pop("rows")
    after = dict(before, revision=13, selection=anchor, selectionGroup=None)
    return before, compare, after, "\n".join(trace)


class GroupReplayTests(unittest.TestCase):
    def test_native_and_independent_readback_agree(self):
        before, compare, after, log = fixture()
        steps, times = verify_trace(log, before, 1800)
        self.assertEqual(times, [9, 3, 4, 5, 6])
        self.assertEqual(len(steps), 7)
        verify_reads(before, steps, compare, after)

    def test_worker_exit_belongs_to_the_last_selection_and_precedes_done(self):
        before, _, _, log = fixture()
        marker = log.splitlines()[-2]
        data = check_shutdown(log)
        self.assertEqual(data["waitMs"], 22)
        for bad in (dict(updatesEmpty=False), dict(workerClosed=False), dict(workerClosed=1),
                    dict(revision=12), dict(tree=24), dict(tree=True), dict(waitMs=8001),
                    dict(waitMs=True), dict(waitMs=-1), dict(waitMs=.2), dict(extra=1)):
            line = "MAGS_GROUP_DRAIN " + json.dumps(dict(data, **bad))
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                verify_trace(log.replace(marker, line), before, 1800)
        for invalid in (log.replace(marker, ""), log + "\n" + marker,
                        log.replace(marker, marker.replace("{", '{"tree": 23, ')),
                        log.replace(marker + "\nMAGS_GROUP_DONE", "MAGS_GROUP_DONE\n" + marker),
                        log.replace(marker, "MAGS_GROUP_FAILED uncertain\n" + marker)):
            with self.assertRaises(ValueError):
                check_shutdown(invalid)

    def test_unclaimed_overview_is_preserved_and_blocks_the_next_read(self):
        _, _, _, log = fixture()
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder).resolve()
            trace = root / "input.log"
            trace.write_text(log)
            mail = root / "Library/AgentBridge"
            for name in ("inbox", "outbox"):
                (mail / name).mkdir(parents=True)
            self.assertEqual(completed_trace(root, root), log)
            for name in ("inbox", "outbox"):
                late = mail / name / "late-overview.json"
                late.write_bytes(b"original")
                with self.assertRaises(ValueError):
                    completed_trace(root, root)
                self.assertEqual(late.read_bytes(), b"original")
                late.unlink()

    def test_opt_in_paint_requires_exact_light_keys_and_stored_values(self):
        before, compare, after, log = fixture()
        with self.assertRaises(ValueError):
            verify_trace(log, before, 1800, True)
        color = [1, .6, .2, 1]
        for i, m in enumerate(compare["selectionGroup"]["members"]):
            key = "light-" + str(i)
            m.update(lightKey=key, lightStamp="snapshot",
                     lightInfo=dict(key=key, type="Point", version=1, range=10, rgba=color))
        def update(line):
            if not line.startswith("MAGS_GROUP_STATE "):
                return line
            state = json.loads(line.split(" ", 1)[1])
            if state["group"]:
                state["group"] = compare["selectionGroup"]
                state["lightComparison"] = dict(kind="Point", range="10", color=color, painted=True)
            return "MAGS_GROUP_STATE " + json.dumps(state)
        log = "\n".join(map(update, log.splitlines()))
        steps, _ = verify_trace(log, before, 1800, True)
        verify_reads(before, steps, compare, after)
        for old, new in [('"painted": true', '"painted": false'), ('"range": 10', '"range": 2'),
                         ('"key": "light-1"', '"key": "light-0"'), ('0.6, 0.2', '0.6001, 0.2')]:
            with self.subTest(old=old), self.assertRaises(ValueError):
                verify_trace(log.replace(old, new), before, 1800, True)

    def test_any_missing_duplicated_or_mutating_event_is_rejected(self):
        before, _, _, log = fixture()
        items = log.splitlines()
        for i, line in enumerate(items):
            for replacement in ([], [line, line]):
                with self.subTest(i=i, repeats=len(replacement)), self.assertRaises(ValueError):
                    verify_trace("\n".join(items[:i] + replacement + items[i + 1:]), before, 1800)
        for bad in [log.replace("ok=true", "ok=false", 1),
                    log.replace("ctrl=true", "ctrl=false"),
                    log.replace("inspector-second", "inspector-first"),
                    log + '\nMAGS_RECEIPT "undo" ok=true ms=5',
                    log + "\nMAGS_GROUP_FAILED stale"]:
            with self.assertRaises(ValueError):
                verify_trace(bad, before, 1800)

    def test_same_name_wrong_id_or_unpainted_mixed_fields_are_rejected(self):
        before, _, _, log = fixture()
        for old, new in [
            ("GlobalObjectId_2", "GlobalObjectId_3"),
            ('"revision": 10', '"revision": 9'),
            ('"dirty": false', '"dirty": true'),
            ('"primary": "GlobalObjectId_3"', '"primary": "GlobalObjectId_2"'),
            ('"summary": true', '"summary": false'),
            ('"summary": false', '"summary": true'),
            ('"paintRevision": 11', '"paintRevision": 10'),
            ('"single": true', '"single": false'),
            ('"Mixed"', '"1.4"'),
            ('"light": "3"', '"light": "Mixed"'),
            ('"query": "Pier Lantern"', '"query": "Pier"'),
            ('"selection": null', '"selection": {}'),
            ('"position": [-1.4', '"position": [1.4'),
            ('"activeSelf": true', '"activeSelf": false'),
        ]:
            with self.subTest(value=old), self.assertRaises(ValueError):
                verify_trace(log.replace(old, new, 1), before, 1800)

    def test_status_exposes_no_edit_target_and_final_snapshot_preserves_order(self):
        before, compare, after, log = fixture()
        steps, _ = verify_trace(log, before, 1800)
        for key, value in [("epoch", "foreign"), ("treeRevision", 24), ("dirty", True),
                           ("selection", after["selection"]), ("inspector", {"components": []}),
                           ("inspectorStamp", "stale"), ("revision", 12), ("groupSelection", 0)]:
            with self.subTest(key=key), self.assertRaises(ValueError):
                verify_reads(before, steps, dict(compare, **{key: value}), after)
        changed = copy.deepcopy(compare)
        changed["selectionGroup"]["members"].reverse()
        with self.assertRaises(ValueError):
            verify_reads(before, steps, changed, after)
        for key, value in [("rows", after["rows"][::-1]), ("limited", True), ("selectionGroup", {}),
                           ("revision", 14), ("selection", compare["selectionGroup"]["members"][1])]:
            with self.subTest(key=key), self.assertRaises(ValueError):
                verify_reads(before, steps, compare, dict(after, **{key: value}))


class AnchorTests(unittest.TestCase):
    def setUp(self):
        from check_group_selection import check_anchor_failure
        self.check = check_anchor_failure
        self.before, _, _, self.log = fixture()
        self.paint = dict(initialRevision=8, elapsedMs=10037, busy=3, inactive=8, draws=4,
                          missingTitle=2, missingSearch=1, lostFocus=1)
        self.proof = dict(workerClosed=True, updatesEmpty=True, waitMs=4, revision=9, tree=23,
                          gestures=0, mutations=0, readOnly=True, anchorPaint=self.paint)

    def failure(self, **overrides):
        return '\n'.join(['MAGS_RECEIPT "select" ok=true ms=174',
                           "MAGS_GROUP_ANCHOR_DRAIN " + json.dumps(dict(self.proof, **overrides)),
                           "MAGS_GROUP_FAILED no active fresh paint at anchor"])

    def test_only_single_acknowledged_selection_allows_failure_inspection(self):
        log = self.failure()
        self.assertEqual(self.check(log, self.before), self.proof)
        with self.assertRaises(ValueError):
            check_shutdown(log)
        with self.assertRaises(ValueError):
            verify_trace(log, self.before, 1800)
        for bad in (self.log, log.replace("true ms", "false ms"), log.replace('"select"', '"selectGroup"'),
                    log + "\nMAGS_GROUP_DONE", log + "\nMAGS_INPUT_TIMEOUT", log + "\n" + log.splitlines()[0],
                    log.replace('{"workerClosed"', '{"waitMs": 4, "workerClosed"'),
                    log.replace('MAGS_GROUP_ANCHOR_DRAIN', 'MAGS_GROUP_CLICK search-tree\nMAGS_GROUP_ANCHOR_DRAIN')):
            with self.assertRaises(ValueError):
                self.check(bad, self.before)

    def test_wrong_revision_tree_owner_or_write_path_stops_without_recovery(self):
        for change in (dict(gestures=1), dict(mutations=1), dict(mutations=False), dict(readOnly=1),
                       dict(readOnly=False), dict(workerClosed=False), dict(updatesEmpty=False), dict(waitMs=8001),
                       dict(waitMs=False), dict(revision=10), dict(revision=8), dict(tree=22), dict(extra=1)):
            with self.subTest(change=change), self.assertRaises(ValueError):
                self.check(self.failure(**change), self.before)
        for change in (dict(playing=True), dict(dirty=True), dict(revision=7), dict(treeRevision=22)):
            with self.subTest(change=change), self.assertRaises(ValueError):
                self.check(self.failure(), dict(self.before, **change))

    def test_no_paint_and_all_missing_bounds_are_distinct_from_a_success(self):
        inactive = dict(self.paint, draws=0, missingTitle=0, missingSearch=0, lostFocus=0)
        self.assertEqual(self.check(self.failure(anchorPaint=inactive), self.before)["anchorPaint"], inactive)
        for change in (dict(initialRevision=7), dict(draws=5), dict(elapsedMs=9999), dict(missingTitle=-1),
                       dict(busy=True), dict(lostFocus=0), dict(extra=1)):
            with self.subTest(change=change), self.assertRaises(ValueError):
                self.check(self.failure(anchorPaint=dict(self.paint, **change)), self.before)

    def test_anchor_success_needs_one_extra_draw_bound_to_original_revision(self):
        def with_paint(paint):
            return self.log.replace('"step": "anchor"', '"step": "anchor", "anchorPaint": ' + json.dumps(paint))
        fresh = dict(self.paint, draws=5, elapsedMs=130)
        self.assertEqual(verify_trace(with_paint(fresh), self.before, 1800)[0][0]["anchorPaint"], fresh)
        for invalid in (self.paint, dict(fresh, initialRevision=9), dict(fresh, lostFocus=True)):
            with self.assertRaises(ValueError):
                verify_trace(with_paint(invalid), self.before, 1800)

    def test_failure_receipt_requires_clean_child_exit_and_never_queries_unity(self):
        import io
        from unittest.mock import MagicMock, patch
        from check_group_selection import launch
        for exit_code, pending, marker in [(0, False, True), (1, False, False), (0, True, False)]:
            with self.subTest(exit_code=exit_code, pending=pending), tempfile.TemporaryDirectory() as directory:
                root = Path(directory).resolve()
                for name in ("inbox", "outbox"):
                    (root / "Library/AgentBridge" / name).mkdir(parents=True)
                if pending:
                    (root / "Library/AgentBridge/outbox/delayed.json").write_text("still pending")
                (root / "before.json").write_text(json.dumps(self.before))
                process = MagicMock()
                process.pid = 55
                process.stdout = io.StringIO(self.failure() + "\n")
                process.wait.return_value = process.poll.return_value = exit_code
                with patch("check_group_selection.subprocess.Popen") as popen:
                    popen.return_value.__enter__.return_value = process
                    with self.assertRaises(ValueError):
                        launch("fixture", root, root, {}, lambda *a, **k: self.fail("Unexpected Unity read"))
                popen.assert_called_once()
                self.assertEqual((root / "anchor-failed.json").exists(), marker)
                if marker:
                    self.assertEqual(json.loads((root / "anchor-failed.json").read_text()),
                                     dict(childExit=0, desktopPid=55, proof=self.proof))


if __name__ == "__main__":
    unittest.main()
