"""Offline regression checks. No subprocess, Unity project or service."""
import copy
import json
import unittest

from check_group_selection import QUERY, SCENE, twins, verify_reads, verify_trace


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


if __name__ == "__main__":
    unittest.main()
