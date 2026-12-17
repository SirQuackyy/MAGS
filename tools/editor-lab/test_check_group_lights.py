"""Offline checks only. No Editor, native desktop or service is launched."""
import copy
import json
from pathlib import Path
import tempfile
from types import SimpleNamespace
import unittest

from check_group_lights import GUARD, HERE, LightEdit, click, verify_edit
from test_check_group_selection import fixture


def edit_fixture():
    before, _, _, log = fixture()
    lines = log.splitlines()
    added = None
    for i, line in enumerate(lines):
        if line.startswith("MAGS_GROUP_DRAIN "):
            receipt = json.loads(line.split(" ", 1)[1])
            lines[i] = "MAGS_GROUP_DRAIN " + json.dumps(dict(receipt, revision=15))
        if not line.startswith("MAGS_GROUP_STATE "):
            continue
        s = json.loads(line.split(" ", 1)[1])
        s["review"] = False
        if s["group"]:
            for m in s["group"]["members"]:
                m.update(lightEnabled=True, lightKey="light-" + m["id"], lightStamp="original")
        if s["step"] == "added":
            added = s
        if s["step"] == "restored":
            s["revision"] = s["paintRevision"] = 15
        lines[i] = "MAGS_GROUP_STATE " + json.dumps(s)

    actions = []
    receipt = 'MAGS_RECEIPT "editGroupLights" ok=true ms=5'

    def observation(step, revision, reviewing=False):
        s = copy.deepcopy(added)
        s.update(step=step, review=reviewing, revision=revision, paintRevision=revision, dirty=step == "disabled")
        if step in ("disabled", "undone"):
            for m in s["group"]["members"]:
                m.update(lightEnabled=not s["dirty"], dirty=s["dirty"], overrides=s["dirty"], lightStamp=step)
        actions.append("MAGS_GROUP_STATE " + json.dumps(s))
        return s

    actions.extend([click("group-lights-off"), receipt])
    observation("review", 12, True)
    actions.extend([click("group-lights-cancel"), receipt])
    observation("cancelled", 12)
    actions.extend([click("group-lights-off"), receipt, "MAGS_GROUP_LIGHT_PREVIEW 1800"])
    observation("review-again", 12, True)
    actions.extend([click("group-lights-apply"), receipt])
    observation("disabled", 13)
    actions.extend(["MAGS_GROUP_LIGHT_KEY ctrl-z", 'MAGS_RECEIPT "undo" ok=true ms=50',
                    'MAGS_RECEIPT "snapshot" ok=true ms=4', "MAGS_GROUP_LIGHT_RESTORED 1800"])
    final = observation("undone", 14)
    restored = dict(before, revision=14, selection=None, selectionGroup=final["group"])
    index = lines.index(click("inspector-second"))
    return before, restored, "\n".join(lines[:index] + actions + lines[index:])


class GroupLightsTests(unittest.TestCase):
    def test_verifies_the_exact_review_cancel_confirm_undo_path(self):
        before, restored, log = edit_fixture()
        _, details = verify_edit(log, before, restored, 1800)
        self.assertEqual(details["clicks"], 9)
        self.assertEqual(details["undos"], 1)
        self.assertEqual(details["lightReceiptsMs"], [5, 5, 5, 5, 50, 4])

    def test_native_refusal_is_reported_even_before_undo_and_hides_unknown_details(self):
        before, _, log = edit_fixture()
        log = log.split(click("group-lights-apply"))[0]
        with self.assertRaisesRegex(ValueError, r"at apply .refresh-pending."):
            verify_edit(log + "MAGS_GROUP_REFUSED stage=apply cause=refresh-pending", before, None, 1800)
        for private in ["secret", "ticket extra detail", "/private/path", "selection-event token=private"]:
            with self.assertRaises(ValueError) as failed:
                verify_edit(log + "MAGS_GROUP_REFUSED stage=review cause=" + private, before, None, 1800)
            self.assertEqual(str(failed.exception), "Group command refused. No retry.")

    def test_any_extra_or_missing_step_or_unsolicited_edit_is_rejected(self):
        before, restored, log = edit_fixture()
        lines = log.splitlines()
        for i, line in enumerate(lines):
            for replacement in ([], [line, line]):
                with self.subTest(index=i, repeats=len(replacement)), self.assertRaises(ValueError):
                    verify_edit("\n".join(lines[:i] + replacement + lines[i + 1:]), before, restored, 1800)
        for invalid in [log.replace('"review": true', '"review": false', 1),
                        log.replace('"lightEnabled": false', '"lightEnabled": true', 1),
                        log.replace('"dirty": true', '"dirty": false', 1),
                        log.replace('"revision": 13', '"revision": 12', 1),
                        log.replace("ok=true", "ok=false", 1),
                        log + '\nMAGS_RECEIPT "save" ok=true ms=6']:
            with self.assertRaises(ValueError):
                verify_edit(invalid, before, restored, 1800)

    def test_stale_independent_read_or_replacement_lamp_is_rejected(self):
        before, restored, log = edit_fixture()
        shifted = copy.deepcopy(restored)
        shifted["selectionGroup"]["members"][1]["lightKey"] = "replacement"
        for invalid in [None, shifted, dict(restored, revision=13), dict(restored, epoch="different"),
                        dict(restored, dirty=True), dict(restored, inspector={"components": []})]:
            with self.assertRaises(ValueError):
                verify_edit(log, before, invalid, 1800)

    def test_requires_a_new_marker_even_after_an_unacknowledged_run(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            package = Path("Packages/com.studio.agentbridge/Editor")
            for filename in ("EditorInspectorEdit.cs", "EditorSelectionLights.cs"):
                rel = package / "Commands" / filename
                (root / rel).parent.mkdir(parents=True, exist_ok=True)
                (root / rel).write_bytes((HERE.parents[1] / "crates/studio-templates/bundle" / rel).read_bytes())
            (root / package / "Core").mkdir()
            (root / package / "Core/Bridge.cs").write_text(GUARD)
            (root / "Library").mkdir()
            before, _, _ = edit_fixture()
            before["editGroupLights"] = 1
            env = {}
            args = SimpleNamespace(write=True, pid=12)
            edit = LightEdit()
            with self.assertRaises(ValueError):
                edit.arm(root, before, SimpleNamespace(write=False), env)
            edit.arm(root, before, args, env)
            marker = root / "Library/MagsGroupLights.json"
            source = marker.read_bytes()
            self.assertEqual(json.loads(source)["ticket"], env["MAGS_GROUP_WRITE"])
            with self.assertRaises(ValueError):
                edit.arm(root, before, args, env)
            self.assertEqual(marker.read_bytes(), source)


if __name__ == "__main__":
    unittest.main()
