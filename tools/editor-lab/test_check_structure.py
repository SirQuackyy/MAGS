"""Fixture traces only. No native process, Editor or real project."""
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import check_structure as check
from test_check_toggle import fixture as bell_fixture


def trace(capture=True):
    before, _, _, _, _ = bell_fixture()
    source = before["rows"][0]["id"]
    out = []
    revision = 11

    def emit(kind, obj):
        out.append(kind + " " + json.dumps(obj))

    def receipt(op):
        out.append(f'MAGS_RECEIPT "{op}" ok=true ms=25')

    def step(label, prop=None, catalog=None, field=False, confirm=False):
        emit("MAGS_COMPONENT_STEP", dict(step=label, revision=revision, propertyPage=prop,
                                        catalogPage=catalog, field=field, confirm=confirm))

    def state(name, letter, dirty, keys, detail=None, focus=None):
        emit("MAGS_STRUCTURE_STATE", dict(step=name, revision=revision, tree=3, source=source,
             signature=letter*64, dirty=dirty, keys=keys, detail=detail, focus=focus))

    def click(name):
        out.append("MAGS_COMPONENT_CLICK component-" + name)

    pair = ["abc.1", "abc.2"]
    trio = pair + ["abc.3"]
    receipt("select")
    step("ctrl-3")
    click("read-box")
    receipt("inspect")
    step("component-read-box", 0)
    state("original", "a", False, pair, "abc.2")
    click("fold")
    receipt("inspect")
    step("component-fold")
    state("membership", "b", False, pair)
    click("search")
    step("component-search", field=True)
    receipt("inspect")
    step("search", catalog=0)
    for op in ("add", "remove"):
        tag, prop, catalog = ("add-rigidbody", None, 0) if op == "add" else ("remove", 0, None)
        for cancel in (True, False):
            click(tag)
            step("component-" + tag, prop, catalog, confirm=True)
            emit("MAGS_PREFAB_PAINT", dict(tag="component-confirm", w=36.5, h=23))
            if cancel:
                click("cancel")
                step("component-cancel", prop, catalog)
        if capture:
            out.append("MAGS_STRUCTURE_CAPTURE " + op)
        click("confirm")
        receipt("inspect")
        revision += 2
        if op == "add":
            state("added", "c", True, trio, "abc.3", 3)
        else:
            state("removed", "b", True, pair)
    for op in ("undo-remove", "undo-add"):
        out.append("MAGS_STRUCTURE_INPUT ctrl-z " + op)
        receipt("undo")
        receipt("snapshot")
        revision += 3
        if op == "undo-remove":
            state("undo-remove", "c", True, trio, "abc.3")
        else:
            state("restored", "a", False, pair, "abc.2")
    out.append("MAGS_STRUCTURE_DONE")
    return before, "\n".join(out)


class Structure(unittest.TestCase):
    def test_complete_review_and_two_undo_receipts(self):
        for capture in (True, False):
            before, text = trace(capture)
            restored, times = check.verify_trace(text, before, capture)
            self.assertEqual(restored, dict(revision=21, tree=3, key="abc.2", slots=["abc.1", "abc.2"],
                                             signature="a"*64))
            self.assertEqual(times, [25]*10)

    def test_missing_cancellation_extra_write_lost_reply_and_unverified_state(self):
        before, text = trace()
        for a, b in [
            ("MAGS_COMPONENT_CLICK component-cancel\n", ""),
            ('MAGS_RECEIPT "inspect" ok=true ms=25', 'MAGS_RECEIPT "inspect" ok=true ms=25\n'*2),
            ('"undo" ok=true', '"undo" ok=false'), ('"snapshot"', '"undo"'), ("ctrl-z", "ctrl-y"),
            ("MAGS_STRUCTURE_CAPTURE add", "MAGS_STRUCTURE_CAPTURE remove"),
            ("MAGS_STRUCTURE_DONE", ""), ('"tree": 3', '"tree": 5'),
            ('"dirty": true', '"dirty": false'), ('"abc.3"', '"abc.2"'), ('"abc.1"', '"wrong.1"'),
            ('"focus": 3', '"focus": 2'), ('"revision": 21', '"revision": 18'),
            ('"w": 36.5', '"w": 0'), ('"detail": "abc.3"', '"detail": "abc.1"'),
        ]:
            self.assertIn(a, text)
            with self.subTest(replacement=b), self.assertRaises(ValueError):
                check.verify_trace(text.replace(a, b), before, True)
        for old in "abc":
            with self.assertRaises(ValueError):
                check.verify_trace(text.replace(old*64, "d"*64, 1), before, True)

    def test_refuse_reentry_in_each_dispatch_phase(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(check, "toggle_preflight"):
            root = Path(tmp)
            (root/"Library").mkdir()
            for suffix in ["json", *(f"{phase}.issued" for phase in check.PHASES)]:
                item = root / ("Library/MagsInspectorStructure." + suffix)
                item.touch()
                with self.assertRaisesRegex(ValueError, "Already armed"):
                    check.preflight(root, None)
                item.unlink()


if __name__ == "__main__":
    unittest.main()
