"""Offline evidence verifier fixtures only. No Editor, processes or project access."""
import json
import unittest

from check_nested import IRON, OAK, SCENE, board, check_trace, verify_after, verify_component


def fixture(paged=True):
    rows = [dict(name="Planks" if i == 0 else "Board", id=f"GlobalObjectId_{i}",
                 scene=SCENE, depth=int(i > 0), prefab=False) for i in range(25)]
    before = dict(rows=rows, epoch="fixture", revision=3, treeRevision=7, dirty=False, limited=False)
    size = 25 if paged else 1
    source = dict(source=rows[1]["id"], key="fixture.mesh", signature="a" * 64,
                  revision=4, tree=7, page=1, index=3, size=size)
    commands = ['MAGS_RECEIPT "select" ok=true ms=1']
    inspect = 'MAGS_RECEIPT "inspect" ok=true ms=3'

    def step(name, page, *, field=False, click=True, receipt=True):
        if click:
            commands.append("MAGS_COMPONENT_CLICK " + name)
        if receipt:
            commands.append(inspect)
        commands.append("MAGS_COMPONENT_STEP " + json.dumps(dict(
            step=name, revision=4, propertyPage=page, catalogPage=None, field=field, confirm=False)))

    def window(name, page):
        commands.append("MAGS_NESTED_PAGE " + json.dumps(dict(
            step=name, page=page, count=1 if not paged or page == 2 else 12,
            last=IRON if page == 2 else OAK, editable=False, signature=source["signature"])))

    step("ctrl-3", None, click=False, receipt=False)
    step("component-read-renderer", 0)
    step("property-next", 1)
    commands.append("MAGS_NESTED_SOURCE " + json.dumps(source))
    step("property-browse-materials", 0)
    window("browse", 0)
    if paged:
        for action, page in [("property-next", 1), ("property-prev", 0), ("property-last", 2), ("property-first", 0)]:
            step(action, page)
            window(action, page)
        step("property-jump", 0, field=True, receipt=False)
        step("index-refused", 0, field=True, click=False, receipt=False)
        step("index-accepted", 2, click=False)
        window("index-accepted", 2)
    step("property-back", 1)
    commands.append("MAGS_NESTED_DONE " + json.dumps(dict(
        source=source["source"], revision=4, tree=7, page=1, signature=source["signature"],
        size=size, dirty=False, write=False)))
    return before, source, commands


class NestedTraceTests(unittest.TestCase):
    def test_accepts_only_the_actual_fixture_and_complete_click_sequence(self):
        for paged in [False, True]:
            before, source, lines = fixture(paged)
            log = "\n".join(lines)
            self.assertEqual(check_trace(log, before, paged), (source, [1] + [3] * (9 if paged else 4)))
            with self.assertRaises(ValueError):
                check_trace(log, before, not paged)
            with self.assertRaises(ValueError):
                check_trace(log, before, paged, True)
            with_hold = log.replace("MAGS_COMPONENT_CLICK property-back",
                                    "MAGS_NESTED_CAPTURE\nMAGS_COMPONENT_CLICK property-back")
            self.assertEqual(check_trace(with_hold, before, paged, True)[0], source)

    def test_unverified_or_mutating_input_is_rejected(self):
        before, source, lines = fixture()
        log = "\n".join(lines)
        for invalid in [
            "\n".join(lines[:-1]),
            log.replace("ok=true", "ok=false", 1),
            log.replace(lines[3], lines[3] + "\n" + lines[3], 1),
            log.replace("index-accepted", "index-refused"),
            log.replace("property-first", "property-prev"),
            log.replace("property-back", "component-fold"),
            log.replace("fixture.mesh", "other.mesh"),
            log.replace("GlobalObjectId_1", "GlobalObjectId_2"),
            log.replace(json.dumps(IRON), json.dumps(OAK)),
            log.replace('"revision": 4', '"revision": 8', 1),
            log.replace('"editable": false', '"editable": 0'),
            log.replace('"write": false', '"write": true'),
            log.replace('"tree": 7', '"tree": 9'),
            log.replace(source["signature"], "b" * 64, 1),
            log + '\nMAGS_RECEIPT "undo" ok=true ms=5',
            log + "\nMAGS_COMPONENT_FAILED stale",
        ]:
            with self.subTest(invalid=invalid[-60:]), self.assertRaises(ValueError):
                check_trace(invalid, before, True)

    def test_rejects_duplicate_boards_and_wrong_live_selection(self):
        before, source, _ = fixture()
        rows = before["rows"]
        after = dict(before, selection=dict(rows[1], dirty=False), revision=4)
        verify_after(before, after, source)
        for bad in [dict(before, limited=True), dict(before, dirty=True), dict(before, rows=rows[:-1]),
                    dict(before, rows=rows[:2] + [rows[1]] + rows[3:]),
                    dict(before, rows=[rows[0], dict(rows[1], depth=2)] + rows[2:])]:
            with self.assertRaises(ValueError):
                board(bad)
        for bad in [dict(after, selection=dict(rows[2], dirty=False)), dict(after, epoch="reloaded"),
                    dict(after, treeRevision=8), dict(after, revision=5),
                    dict(after, rows=rows[:1] + rows[1:][::-1])]:
            with self.assertRaises(ValueError):
                verify_after(before, bad, source)

    def test_independent_attached_readback_must_match_the_final_material_and_parent(self):
        before, source, _ = fixture()
        route = dict(signature=source["signature"], index=3, trail=[], sourcePage=1)
        parent = dict(path="m_Materials", kind="array", editable=False, browseChildren=True, elementCount=25)
        item = dict(path="m_Materials.Array.data[24]", value=IRON, editable=False, referenceStatus="asset")
        detail = dict(key=source["key"], page=1, properties=[{}, {}, {}, parent])
        view = dict(detail=detail, signature=source["signature"],
                    components=[dict(type="UnityEngine.MeshRenderer", key=source["key"])])
        state = dict(before, revision=4, selection=dict(before["rows"][1], dirty=False), inspector=view)
        verify_component(state, source, None)
        detail.update(page=2, properties=[item], nested=route.copy(), elementCount=25, parentPath="m_Materials")
        verify_component(state, source, route)
        for key, value in [("path", "m_Materials.Array.data[0]"), ("value", OAK),
                           ("editable", True), ("targetId", "scene")]:
            detail["properties"] = [{**item, key: value}]
            with self.assertRaises(ValueError):
                verify_component(state, source, route)
        detail["properties"] = [item]
        detail["nested"]["sourcePage"] = 0
        with self.assertRaises(ValueError):
            verify_component(state, source, route)


if __name__ == "__main__":
    unittest.main()
