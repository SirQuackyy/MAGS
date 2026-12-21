"""Synthetic input and readback traces only. No Unity or app processes."""
import argparse
import copy
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import check_toggle as check


def fixture(capture=False):
    item = dict(name="Bell", scene=check.SCENE, id="GlobalObjectId_test", prefab=False)
    before = dict(activeScene=check.SCENE, playing=False, dirty=False, limited=False,
                  revision=10, treeRevision=3, componentInspector=1, epoch="abc", rows=[item])
    base = dict(step="original", revision=11, tree=3, source=item["id"], signature="a"*64,
                key="abc.2", page=0, trigger=True, enabled=True, slots=["abc.1", "abc.2"], dirty=False)
    edited = dict(base, step="disabled", revision=12, enabled=False, dirty=True, signature="b"*64)
    restored = dict(base, step="restored", revision=13)

    def step(tag, page):
        return "MAGS_COMPONENT_STEP " + json.dumps(dict(step=tag, propertyPage=page, revision=11,
                                                        catalogPage=None, field=False, confirm=False))

    def receipt(op):
        return f'MAGS_RECEIPT "{op}" ok=true ms=10'

    def state(row):
        return "MAGS_TOGGLE_STATE " + json.dumps(row)

    lines = [receipt("select"), step("ctrl-3", None), "MAGS_COMPONENT_CLICK component-read-box",
             receipt("inspect"), step("component-read-box", 0),
             'MAGS_PREFAB_PAINT {"tag":"component-toggle","w":35,"h":23}', state(base)]
    if capture:
        lines.append("MAGS_TOGGLE_CAPTURE before")
    lines += ["MAGS_COMPONENT_CLICK component-toggle", receipt("inspect"), state(edited),
              "MAGS_TOGGLE_INPUT ctrl-z", receipt("undo"), receipt("snapshot"), state(restored), "MAGS_TOGGLE_DONE"]
    snapshot = dict(before, revision=13, selection=dict(item, dirty=False))
    detail = dict(key=base["key"], page=0, pages=1, properties=[dict(path="m_IsTrigger", kind="bool", value=True)])
    rows = [dict(type="UnityEngine.Transform", key="abc.1"),
            dict(type="UnityEngine.BoxCollider", key="abc.2", enabled=True, toggleable=True, hidden=False,
                 missing=False, prefabOrigin="", override=False)]
    field = copy.deepcopy(dict(snapshot, inspector=dict(count=2, page=0, pages=1, signature=base["signature"],
                                                       components=rows, detail=detail)))
    return before, "\n".join(lines), restored, snapshot, field


class Toggle(unittest.TestCase):
    def test_exact_replay_with_or_without_capture(self):
        for capture in (True, False):
            before, text, restored, snapshot, field = fixture(capture)
            self.assertEqual(check.verify_trace(text, before, capture), (restored, [10]*5))
            check.verify_final(before, restored, snapshot, field)

    def test_unconfirmed_extra_or_reordered_input_and_stale_state(self):
        before, text, *_ = fixture()
        for a, b in [
            ("MAGS_TOGGLE_DONE", ""), ("ok=true", "ok=false"), ('"snapshot"', '"undo"'),
            ("MAGS_TOGGLE_INPUT ctrl-z", "MAGS_TOGGLE_INPUT ctrl-y"),
            ("MAGS_COMPONENT_CLICK component-toggle", "MAGS_COMPONENT_CLICK component-toggle\n"*2),
            ('"w":35', '"w":0'), ("abc.2", "def.2"), ("abc.1", "abc.2"),
            ('"trigger": true', '"trigger": false'), ('"enabled": false', '"enabled": true'),
            ('"revision": 12', '"revision": 11'), ("b"*64, "a"*64), ('"dirty": true', '"dirty": false'),
        ]:
            with self.subTest(change=b), self.assertRaises(ValueError):
                check.verify_trace(text.replace(a, b), before)

    def test_cache_refresh_requires_matching_full_hierarchy_twice(self):
        before, _, restored, snapshot, field = fixture()
        field["treeRevision"] += 1
        advanced = dict(snapshot, treeRevision=4)
        check.verify_final(before, restored, snapshot, field, [advanced, advanced])
        for reads in [[], [advanced], [snapshot, advanced], [advanced, dict(advanced, rows=[])],
                      [advanced, dict(advanced, epoch="other")], [advanced, dict(advanced, selection=None)]]:
            with self.assertRaises(ValueError):
                check.verify_final(before, restored, snapshot, field, reads)
        field["treeRevision"] += 1
        with self.assertRaises(ValueError):
            check.verify_pair(before, restored, snapshot, field)

    def test_changed_scene_slots_or_unrestored_trigger_fail(self):
        before, _, restored, snapshot, field = fixture()
        for change in [dict(epoch="other"), dict(dirty=True), dict(revision=14),
                       dict(selection=dict(field["selection"], id="other")),
                       dict(inspector=dict(field["inspector"], signature="f"*64)),
                       dict(inspector=dict(field["inspector"], components=field["inspector"]["components"][::-1]))]:
            with self.assertRaises(ValueError):
                check.verify_pair(before, restored, snapshot, dict(field, **change))
        field["inspector"]["detail"]["properties"][0]["value"] = False
        with self.assertRaises(ValueError):
            check.verify_pair(before, restored, snapshot, field)
        with self.assertRaises(ValueError):
            check.bell(dict(before, rows=before["rows"]*2))

    def test_reject_unarmed_and_wrong_pid_before_mailbox_or_launch(self):
        with tempfile.TemporaryDirectory() as tmp:
            parent = Path(tmp).resolve()
            root = parent / "Lab"
            (root / "Library/AgentBridge").mkdir(parents=True)
            (root / "Library/AgentBridge/heartbeat.json").write_text(json.dumps(dict(pid=22, projectPath=str(root))))
            args = argparse.Namespace(lab=root, pid=21, binary=Path(__file__), out=parent/"result",
                                      write=False, capture_helper=None)
            with patch.object(check, "preflight", return_value=root/check.TICKET), \
                    patch.object(check, "call") as call, patch.object(check, "launch") as launch:
                for args.write in (False, True):
                    with self.assertRaises(ValueError):
                        check.run(args)
                call.assert_not_called()
                launch.assert_not_called()
                self.assertFalse((root/check.TICKET).exists())

    def test_marked_or_uncertain_issuance_blocks_retry(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve() / "Lab"
            for name in (".mags-disposable", check.SCENE, "Assets/Editor/PierLab.cs", "Assets/Lantern.prefab",
                         "Library/AgentBridge/heartbeat.json"):
                path = root / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text('new GameObject("Bell").AddComponent<BoxCollider>(); gate.isTrigger = true;')
            for name in ("EditorInspector.cs", "EditorInspectorEdit.cs", "EditorObjects.cs"):
                rel = Path("Packages/com.studio.agentbridge/Editor/Commands") / name
                (root / rel).parent.mkdir(parents=True, exist_ok=True)
                (root / rel).write_bytes((check.HERE.parents[1] / "crates/studio-templates/bundle" / rel).read_bytes())
            marker = root/check.TICKET
            for path in (marker, marker.with_suffix(".issued")):
                path.touch()
                with self.assertRaisesRegex(ValueError, "already armed"):
                    check.preflight(root, Path(__file__))
                path.unlink()


if __name__ == "__main__":
    unittest.main()
