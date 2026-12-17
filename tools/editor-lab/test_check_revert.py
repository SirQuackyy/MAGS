"""Synthetic receipts and mocked capture only. No native, Editor or mailbox use."""
import json
from pathlib import Path
import struct
import tempfile
import unittest
from unittest.mock import Mock, patch

from check_revert import SCENE, capture_frame, preflight_lantern, verify_final, verify_trace
from test_check_prefab import attached, fixture


def trace(capture=False):
    before, (_, light), _ = fixture()
    lines = ['MAGS_RECEIPT "select" ok=true ms=2']

    def add(name, data):
        lines.append(name + " " + json.dumps(data))

    def step(name, page, field=False):
        if page is not None:
            lines.append("MAGS_COMPONENT_CLICK " + name)
            if not field:
                lines.append('MAGS_RECEIPT "inspect" ok=true ms=5')
        add("MAGS_COMPONENT_STEP", dict(step=name, revision=8, field=field, confirm=False,
                                        propertyPage=page, catalogPage=None))

    def state(name, revision, override):
        review = None
        if name in ("review", "review-again"):
            review = dict(op="revert", key=light["key"], path="m_Intensity", page=0, propertyPage=1,
                          slot=2, source="Lantern.prefab", type="UnityEngine.Light", kind="float",
                          label="Light", signature="a"*64, proof="b"*64, before="3.75", after="3.0")
        add("MAGS_REVERT_STATE", dict(step=name, source=light["source"], key=light["key"], page=1,
            revision=revision, tree=20, dirty=name != "original", override=override, review=review,
            value=3.75 if override else 3, signature="a"*64 if override else light["signature"]))

    step("ctrl-3", None)
    step("component-read-light", 0)
    step("property-next", 1)
    state("original", 8, False)
    step("property-intensity", 1, True)
    lines.extend(["MAGS_REVERT_INPUT enter", 'MAGS_RECEIPT "inspect" ok=true ms=12'])
    state("edited", 11, True)
    for name in ("review", "review-again"):
        lines.append("MAGS_COMPONENT_CLICK property-revert-intensity")
        add("MAGS_PREFAB_PAINT", dict(tag="component-confirm", w=54, h=23))
        state(name, 11, True)
        if name == "review":
            if capture:
                lines.append("MAGS_REVERT_CAPTURE review")
            lines.append("MAGS_COMPONENT_CLICK component-cancel")
            state("cancelled", 11, True)
    lines.extend(["MAGS_COMPONENT_CLICK component-confirm", 'MAGS_RECEIPT "inspect" ok=true ms=20'])
    state("reverted", 14, False)
    add("MAGS_PREFAB_PAINT", dict(tag="property-intensity", w=38, h=23))
    if capture:
        lines.append("MAGS_REVERT_CAPTURE reverted")
    for name, rev in (("undo-revert", 16), ("restored", 19)):
        lines.extend(["MAGS_REVERT_INPUT ctrl-z", 'MAGS_RECEIPT "undo" ok=true ms=13',
                      'MAGS_RECEIPT "snapshot" ok=true ms=8'])
        state(name, rev, name == "undo-revert")
    lines.append("MAGS_REVERT_DONE")
    return before, light, "\n".join(lines)


class RevertTests(unittest.TestCase):
    def test_old_urp_fixture_is_detected_before_arming_or_selecting(self):
        light = b"%YAML 1.1\r\n--- !u!108 &42\r\nLight:\r\n"
        with self.assertRaisesRegex(ValueError, "Unprepared URP Light"):
            preflight_lantern(light)
        preflight_lantern(light + b"--- !u!114 &43\r\nMonoBehaviour:\r\n")
        preflight_lantern(b"opaque binary, checked by Unity")

    def test_preserves_review_and_unwinds_exactly_two_actions(self):
        for capture in (False, True):
            before, _, log = trace(capture)
            rows, times = verify_trace(log, before, capture)
            self.assertEqual([2, 5, 5, 12, 20, 13, 8, 13, 8], times)
            self.assertEqual(len(rows), 8)
            self.assertEqual(rows[0]["signature"], rows[-1]["signature"])
            self.assertEqual(rows[1]["signature"], rows[-2]["signature"])

    def test_rejects_missing_click_changed_comparison_lost_ack_and_wrong_undo(self):
        before, _, log = trace()
        for bad in [
            log.replace("MAGS_COMPONENT_CLICK component-cancel\n", ""),
            log.replace("MAGS_REVERT_INPUT ctrl-z", "MAGS_REVERT_INPUT ctrl-y", 1),
            log.replace('"after": "3.0"', '"after": "3.5"'),
            log.replace('"f' + 'f'*63 + '"', '"c' + 'c'*63 + '"', 1),
            log.replace('"override": true', '"override": false', 1),
            log.replace("b"*64, "d"*64, 1),
            log.replace("GlobalObjectId_3", "GlobalObjectId_2"),
            log.replace('"revision": 14', '"revision": 11'),
            log.replace('"tree": 20', '"tree": 21', 1),
            log.replace('"undo" ok=true', '"undo" ok=false'),
            log.replace('MAGS_RECEIPT "snapshot" ok=true ms=8\n', '', 1),
            log.replace('"snapshot" ok=true', '"snapshot" ok=false', 1),
            log.replace('"undo" ok=true', '"snapshot" ok=true', 1),
            log + '\nMAGS_RECEIPT "snapshot" ok=true ms=8',
            log.replace('"w": 54', '"w": 2'),
            log + '\nMAGS_RECEIPT "save" ok=true ms=1',
            log + "\nMAGS_REVERT_DONE",
        ]:
            with self.subTest(change=bad[-160:]), self.assertRaises(ValueError):
                verify_trace(bad, before)

    def test_requires_restored_unity_signature_and_same_saved_twin(self):
        before, light, log = trace()
        last = verify_trace(log, before)[0][-1]
        actual = dict(attached(before, light), activeScene=SCENE, playing=False, revision=19, dirty=True)
        actual["selection"]["dirty"] = True
        verify_final(before, last, actual, actual)
        for field, changed in (("dirty", False), ("id", before["rows"][2]["id"]), ("position", [1, 0, 0])):
            other = dict(actual, selection={**actual["selection"], field: changed})
            with self.assertRaises(ValueError):
                verify_final(before, last, actual, other)
        actual["inspector"]["signature"] = "a" * 64
        with self.assertRaises(ValueError):
            verify_final(before, last, actual, actual)

    def test_only_one_deferred_counter_advance_with_two_identical_complete_snapshots(self):
        before, light, log = trace()
        last = verify_trace(log, before)[0][-1]
        state = dict(attached(before, light), activeScene=SCENE, playing=False, revision=19,
                     dirty=True, sceneSet="after-dirty-round-trip")
        state["selection"]["dirty"] = True
        initial = {k: v for k, v in state.items() if k != "inspector"}
        field = {k: v for k, v in state.items() if k not in ("rows", "limited")}
        stable = dict(initial, treeRevision=21)
        later = dict(field, treeRevision=21)
        pair = [dict(stable), dict(stable)]
        verify_final(before, last, initial, field)
        verify_final(before, last, initial, later, pair)
        verify_final(before, last, stable, later, pair)
        for snapshot, read, repeats in [
            (initial, field, pair), (initial, later, []), (initial, later, pair[:1]),
            (stable, field, pair), (initial, dict(field, treeRevision=22), pair),
            (dict(initial, treeRevision=19), later, pair),
            (initial, dict(later, sceneSet="other"), pair),
            (initial, dict(later, selection=dict(later["selection"], position=[-8, 0, 1])), pair),
            (initial, later, [initial, stable]), (initial, later, [stable, dict(stable, treeRevision=22)]),
        ]:
            with self.assertRaises(ValueError):
                verify_final(before, last, snapshot, read, repeats)
        for k, change in [
            ("rows", stable["rows"][:-1]), ("rows", stable["rows"][:2] + stable["rows"][:1:-1]),
            ("limited", True), ("limited", 0), ("epoch", "other"), ("revision", 20),
            ("selection", dict(stable["selection"], id=before["rows"][2]["id"])),
            ("dirty", False), ("sceneSet", "other"), ("activeScene", "Assets/Other.unity"),
        ]:
            with self.subTest(field=k), self.assertRaises(ValueError):
                verify_final(before, last, initial, later, [stable, dict(stable, **{k: change})])

    def test_capture_uses_explicit_child_pid_and_never_overwrites(self):
        def fake(argv, **kwargs):
            self.assertEqual(argv[1], "9123")
            self.assertNotIn("SECRET", kwargs["env"])
            argv[2].write_bytes(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR" + struct.pack(">II", 1200, 800))
        env = dict(PATH="/bin", HOME=".", LANG="C", SECRET="never", MAGS_COMPONENT_HOLD_MS="3000")
        child = Mock(pid=9123)
        child.poll.return_value = None
        with tempfile.TemporaryDirectory() as folder, patch("check_revert.subprocess.run", side_effect=fake) as process:
            out = Path(folder)
            capture_frame("helper", child, out, "review", env)
            for label in ("../bad", "review"):
                with self.assertRaises(ValueError):
                    capture_frame("helper", child, out, label, env)
            child.poll.return_value = 1
            with self.assertRaises(ValueError):
                capture_frame("helper", child, out, "reverted", env)
            self.assertEqual(process.call_count, 1)


if __name__ == "__main__":
    unittest.main()
