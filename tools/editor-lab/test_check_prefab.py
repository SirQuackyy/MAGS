"""Offline transcript tests. No processes, project access, or mailbox calls."""
import json
import unittest

from check_prefab import SCENE, check_trace, lantern, verify_component, verify_selection


def fixture(capture=False):
    rows = [dict(id=f"GlobalObjectId_{i}", name=name, depth=int(i > 1), prefab=i > 1, scene=SCENE)
            for i, name in enumerate(["Main Camera", "Pier", "Pier Lantern", "Pier Lantern"])]
    before = dict(rows=rows, epoch="fixture", dirty=False, limited=False, revision=7, treeRevision=20)
    source = dict(source=rows[3]["id"], tree=20, revision=8)
    cards = [
        dict(**source, key="fixture.transform", signature="e" * 64, type="UnityEngine.Transform",
             path="m_LocalPosition", value=[-1.4, 1.6, -0.9], origin="default", page=0, editable=False),
        dict(**source, key="fixture.light", signature="f" * 64, type="UnityEngine.Light",
             path="m_Intensity", value=3.0, origin="inherited", page=1, editable=True),
    ]
    trace = ['MAGS_RECEIPT "select" ok=true ms=2']

    def step(name, page):
        if page is not None:
            trace.extend(["MAGS_COMPONENT_CLICK " + name, 'MAGS_RECEIPT "inspect" ok=true ms=7'])
        trace.append("MAGS_COMPONENT_STEP " + json.dumps(dict(
            step=name, revision=8, field=False, confirm=False, propertyPage=page, catalogPage=None)))

    def report(card, tags):
        for tag in tags:
            trace.append("MAGS_PREFAB_PAINT " + json.dumps(dict(tag=tag, w=83, h=18)))
        if capture:
            trace.append("MAGS_PREFAB_CAPTURE " + card["path"])
        trace.append("MAGS_PREFAB_CARD " + json.dumps(card))

    step("ctrl-3", None)
    step("component-transform", 0)
    report(cards[0], ["prefab-transform-card", "prefab-position-disabled", "prefab-position-origin"])
    step("component-read-light", 0)
    step("property-next", 1)
    report(cards[1], ["prefab-light-card", "prefab-light-remove", "prefab-intensity-origin", "property-intensity"])
    trace.append("MAGS_PREFAB_DONE " + json.dumps(dict(**source, dirty=False, write=False)))
    return before, cards, trace


def attached(before, card):
    inherited = card["editable"]
    item = dict(key=card["key"], type=card["type"], removable=False, override=False,
                toggleable=inherited, toggleReason="", prefabOrigin="source",
                removeReason="Remove inherited prefab components in Unity.")
    field = dict(path=card["path"], prefabOrigin=card["origin"], value=card["value"],
                 override=not inherited, editable=inherited, defaultOverride=not inherited,
                 kind="float" if inherited else "vector3", reason="" if inherited else "Use the Transform controls.")
    detail = dict(key=card["key"], page=card["page"], properties=[field])
    inspector = dict(components=[item], detail=detail, page=0, signature=card["signature"])
    selected = dict(before["rows"][3], parent=before["rows"][1]["id"], dirty=False, position=[-1.4, 1.6, -0.9])
    return dict(before, revision=8, selection=selected, inspector=inspector)


class PrefabTraceTests(unittest.TestCase):
    def test_exact_second_saved_twin_and_both_live_pages_required(self):
        for capture in (False, True):
            before, cards, lines = fixture(capture)
            self.assertEqual(check_trace("\n".join(lines), before, capture), (cards, [2, 7, 7, 7]))
            for card in cards:
                state = attached(before, card)
                verify_selection(before, state, cards)
                verify_component(state, card)

    def test_rejects_missing_clipped_or_reordered_labels_and_any_mutating_command(self):
        before, cards, lines = fixture()
        log = "\n".join(lines)
        for invalid in [
            "\n".join(lines[:-1]),
            log.replace(lines[5] + "\n", ""),
            log.replace(lines[5], lines[5] + "\n" + lines[5]),
            log.replace("prefab-position-disabled", "prefab-light-remove"),
            log.replace('"h": 18', '"h": 0'),
            log.replace('"w": 83', '"w": NaN'),
            log.replace('"origin": "default"', '"origin": "override"'),
            log.replace('"value": 3.0', '"value": 9.0'),
            log.replace('"editable": true', '"editable": false'),
            log.replace("GlobalObjectId_3", "GlobalObjectId_2"),
            log.replace("fixture.light", "foreign.light"),
            log.replace(cards[1]["signature"], cards[0]["signature"]),
            log.replace("ok=true", "ok=false", 1),
            log + '\nMAGS_RECEIPT "undo" ok=true ms=7',
            log + "\nMAGS_COMPONENT_CLICK property-intensity",
            log + "\nMAGS_COMPONENT_FAILED stale",
        ]:
            with self.subTest(end=invalid[-60:]), self.assertRaises(ValueError):
                check_trace(invalid, before)

    def test_rejects_wrong_live_target_even_with_the_same_name(self):
        before, cards, _ = fixture()
        state = attached(before, cards[0])
        rows = before["rows"]
        for bad in [dict(before, limited=True), dict(before, rows=rows[:-1]),
                    dict(before, rows=rows + [rows[1]])]:
            with self.assertRaises(ValueError):
                lantern(bad)
        for key, value in [("id", rows[2]["id"]), ("parent", rows[0]["id"]), ("prefab", False),
                           ("position", [1.4, 1.6, 0.9]), ("dirty", True)]:
            with self.assertRaises(ValueError):
                verify_selection(before, dict(state, selection={**state["selection"], key: value}), cards)

    def test_requires_the_corresponding_bridge_flags_and_field_restrictions(self):
        before, cards, _ = fixture()
        for index, slot, key, value in [
            (0, "field", "defaultOverride", False), (0, "field", "reason", ""),
            (0, "field", "editable", True), (1, "field", "override", True),
            (1, "field", "prefabOrigin", "instance"), (1, "component", "removable", True),
            (1, "component", "removeReason", ""), (1, "component", "toggleable", False),
            (1, "component", "prefabOrigin", "addedComponent"),
        ]:
            state = attached(before, cards[index])
            view = state["inspector"]
            target = view["detail"]["properties"][0] if slot == "field" else view["components"][0]
            target[key] = value
            with self.subTest(key=key), self.assertRaises(ValueError):
                verify_component(state, cards[index])


if __name__ == "__main__":
    unittest.main()
