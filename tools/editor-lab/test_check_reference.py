"""Offline verifier fixtures only. No lab files, processes or mailbox requests."""
import json
import unittest
from check_reference import SCENE, check_trace, identities, verify_after


def fixture():
    ids = ["GlobalObjectId_" + s for s in ("camera", "first", "second")]
    rows = [dict(id=identity, scene=SCENE, name=("Main Camera" if i == 0 else "Pier Lantern"),
                 prefab=i > 0, depth=int(i > 0)) for i, identity in enumerate(ids)]
    state = dict(epoch="test", treeRevision=8, dirty=False, limited=False, rows=rows)
    source = dict(source=ids[0], target=ids[2], revision=9, tree=8, key="test.camera-data",
                  signature="e" * 64, page=0, path="m_VolumeTrigger",
                  value="Pier Lantern (Transform)", editable=False)
    target = dict(target=ids[2], revision=10, tree=8, dirty=False, targetStamp="fresh", hierarchy=True)
    tree = dict(step="reference", active=2, rows=[0, 1, 2], search=False)

    def step(name):
        return "MAGS_COMPONENT_STEP " + json.dumps(dict(
            step=name, revision=9, field=False, confirm=False, catalogPage=None,
            propertyPage=None if name == "ctrl-3" else 0))

    transcript = [
        'MAGS_RECEIPT "select" ok=true ms=5', step("ctrl-3"),
        "MAGS_COMPONENT_CLICK component-read-camera-data", 'MAGS_RECEIPT "inspect" ok=true ms=12',
        step("component-read-camera-data"), "MAGS_REFERENCE_SOURCE " + json.dumps(source),
        "MAGS_COMPONENT_CLICK property-find", 'MAGS_RECEIPT "select" ok=true ms=8',
        "MAGS_SCENE_GROUP " + json.dumps(tree), "MAGS_REFERENCE_DONE " + json.dumps(target),
    ]
    return state, transcript, target


class ReferenceTraceTests(unittest.TestCase):
    def test_one_confirmed_find_and_selected_second_twin(self):
        before, transcript, done = fixture()
        self.assertEqual(check_trace("\n".join(transcript), before), (done, [5, 12, 8]))
        after = dict(before, revision=10, selection=dict(before["rows"][2], dirty=False, position=[-1.4]))
        verify_after(before, after, done)
        for field, value in [("id", before["rows"][1]["id"]), ("scene", "B"), ("position", [1.4]),
                             ("dirty", True), ("prefab", False)]:
            with self.subTest(field=field), self.assertRaises(ValueError):
                verify_after(before, dict(after, selection={**after["selection"], field: value}), done)

    def test_incomplete_reordered_replayed_or_mistargeted_traces_fail_closed(self):
        before, lines, _ = fixture()
        good = "\n".join(lines)
        for trace in [
            "\n".join(lines[:-1]),
            good.replace(lines[7], lines[7] + "\n" + lines[7]),
            good.replace(lines[6], lines[6] + "\n" + lines[6]),
            good.replace(lines[6] + "\n" + lines[7], lines[7] + "\n" + lines[6]),
            good.replace("ok=true", "ok=false"),
            good + '\nMAGS_RECEIPT "undo" ok=true ms=1',
            good + "\nMAGS_COMPONENT_FAILED lost authority",
            good.replace("GlobalObjectId_second", "GlobalObjectId_first"),
            good.replace('"active": 2', '"active": 1'),
            good.replace('"rows": [0, 1, 2]', '"rows": [0, 1]'),
            good.replace('"search": false', '"search": true'),
            good.replace('"editable": false', '"editable": true'),
            good.replace('"dirty": false', '"dirty": true'),
            good.replace('"revision": 10', '"revision": 9'),
            good.replace('"tree": 8', '"tree": 9'),
            good.replace("m_VolumeTrigger", "m_Script"),
            good.replace("test.camera-data", "foreign.camera-data"),
        ]:
            with self.subTest(trace=trace), self.assertRaises(ValueError):
                check_trace(trace, before)

    def test_incomplete_or_ambiguous_hierarchies_are_refused(self):
        before, _, _ = fixture()
        rows = before["rows"]
        for snapshot in [dict(before, limited=True), dict(before, dirty=True),
                         dict(before, rows=rows[:2]), dict(before, rows=rows + [rows[1]]),
                         dict(before, rows=[rows[0], rows[1], dict(rows[2], id="temp")])]:
            with self.subTest(snapshot=snapshot), self.assertRaises(ValueError):
                identities(snapshot)


if __name__ == "__main__":
    unittest.main()
