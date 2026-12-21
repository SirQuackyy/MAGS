"""Offline verifier checks only. No Editor, project or desktop is opened."""
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from inspector_enum import EPOCH, KEY, SOURCE, run_peer
from inspector_flags import AFTER, BEFORE, FlagPeer, GroupPeer, expected, grant, grouped_grant, grouped_steps, verify


class PeerCase(unittest.TestCase):
    peer_type = FlagPeer
    steps = staticmethod(expected)
    table = staticmethod(grant)

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.peer = self.peer_type(Path(tmp.name))
        self.serial = 0
        self.trace = ["MAGS_ENUM " + json.dumps(row) for row in self.steps()]
        self.ref = dict(action="inspect", id=SOURCE, key=KEY, page=0, propertyPage=0, editorEpoch=EPOCH)
        self.edit = dict(**self.ref, revision=2, op="set", path="audience", kind="ScriptFlags",
                         value=-(1 << 31) + 41, flagEdit=self.table(2), signature="2" * 64)
        self.ask({}, 0, "ping")
        self.ask(dict(action="snapshot", editorEpoch=EPOCH), 0)

    def ask(self, args, count, command="editor_objects"):
        self.serial += 1
        req = dict(id=str(self.serial), role="studio", protocol=1, timeoutMs=6000, command=command, args=args)
        return self.peer.request(req, "\n".join(self.trace[:count]))


class FlagReplay(PeerCase):
    def review(self):
        panel = self.ask(dict(**self.ref, revision=1, op="read"), 2)["inspector"]
        row, old = panel["detail"]["properties"]
        self.assertEqual(row["flagEdit"]["slots"][5], "Remote")
        self.assertEqual(row["value"], "-2147483639 · 0x80000009")
        self.assertNotIn("flagEdit", old)
        with self.assertRaises(ValueError):
            self.ask(self.edit, 7)
        self.ask(dict(action="status", editorEpoch=EPOCH, componentOverview=True), 10)
        with self.assertRaises(ValueError):
            self.ask(self.edit, 11)
        panel = self.ask(dict(**self.ref, revision=2, op="read"), 13)["inspector"]
        self.assertEqual(panel["detail"]["properties"][0]["flagEdit"]["slots"][5], "Guest")
        self.assertFalse(self.peer.sets)

    def test_preserve_unknown_bit_and_signed_high_bit_on_only_reviewed_edit(self):
        self.review()
        applied = self.ask(self.edit, 16)
        row = applied["inspector"]["detail"]["properties"][0]
        self.assertEqual(row["value"], "-2147483607 · 0x80000029")
        self.assertEqual(BEFORE ^ row["flagEdit"]["bits"], 32)
        self.assertEqual(self.peer.sets, [AFTER])
        receipt = 'MAGS_RECEIPT "inspect" ok=true ms=2'
        ordered = self.trace.copy()
        for i in (16, 13, 2):
            ordered.insert(i, receipt)
        ordered.append("MAGS_ENUM_DONE")
        self.assertEqual(verify(self.peer, "\n".join(ordered)), expected())
        for trace in [ordered[:-1], ordered + [receipt], [x.replace("Guest", "Remote") for x in ordered],
                      [x.replace(str(AFTER), str(AFTER ^ 8)) for x in ordered]]:
            with self.assertRaises(ValueError):
                verify(self.peer, "\n".join(trace))
        with self.assertRaises(ValueError):
            self.ask(self.edit, 16)

    def test_old_name_wrong_type_and_hidden_bit_loss_are_refused(self):
        self.review()
        for key, value in [("flagEdit", grant(1)), ("flagEdit", {**grant(2), "type": "Other.Access"}),
                           ("flagEdit", {**grant(2), "bits": BEFORE ^ 8}), ("flagEdit", None),
                           ("value", AFTER ^ 8), ("value", 41), ("value", True), ("revision", 1),
                           ("path", "legacyFlags"), ("kind", "LayerMask"), ("kind", "enum"),
                           ("editorEpoch", "other"), ("propertyPage", 1), ("signature", "1" * 64)]:
            with self.assertRaises(ValueError, msg=key):
                self.ask({**self.edit, key: value}, 16)
        with self.assertRaises(ValueError):
            self.ask(self.edit, 15)
        self.assertFalse(self.peer.sets)

    def test_changed_marker_and_mixed_modes_never_issue_a_request(self):
        self.peer.marker.write_text("changed")
        with self.assertRaises(ValueError):
            self.ask(dict(**self.ref, revision=1, op="read"), 2)
        with patch("inspector_enum.subprocess.Popen") as spawn:
            with self.assertRaises(ValueError):
                run_peer(self.peer.root, Path(__file__), 0, FlagPeer, verify, attached=False, layers=True, flags=True)
            spawn.assert_not_called()


class GroupReplay(PeerCase):
    peer_type = GroupPeer
    steps = staticmethod(grouped_steps)
    table = staticmethod(grouped_grant)

    def review(self):
        old = self.ask(dict(**self.ref, revision=1, op="read"), 2)["inspector"]
        first = old["detail"]["properties"][0]["flagEdit"]
        self.assertEqual(first["groups"], [{"name": "Team", "bits": 33}])
        self.assertEqual(first["bits"], BEFORE)
        self.assertEqual(self.steps()[5]["text"], "31")
        self.ask(dict(action="status", editorEpoch=EPOCH, componentOverview=True), 10)
        with self.assertRaises(ValueError):
            self.ask(self.edit, 11)
        new = self.ask(dict(**self.ref, revision=2, op="read"), 13)["inspector"]
        second = new["detail"]["properties"][0]["flagEdit"]
        self.assertEqual(old["signature"], new["signature"])
        self.assertEqual(second, dict(first, groups=[dict(name="Visitors", bits=33)]))
        self.assertFalse(self.peer.sets)

    def test_mixed_group_clear_cancel_and_exact_fresh_edit(self):
        self.review()
        result = self.ask(self.edit, 16)
        mapping = result["inspector"]["detail"]["properties"][0]["flagEdit"]
        self.assertEqual(mapping, grouped_grant(3))
        self.assertEqual(mapping["bits"] ^ BEFORE, 32)
        ordered = self.trace.copy()
        for i in (16, 13, 2):
            ordered.insert(i, 'MAGS_RECEIPT "inspect" ok=true ms=2')
        ordered.append("MAGS_ENUM_DONE")
        self.assertEqual(verify(self.peer, "\n".join(ordered)), grouped_steps())
        with self.assertRaises(ValueError):
            self.ask(self.edit, 16)
        for index, key, value in [(5, "text", "0, 31"), (14, "options", {"name": "Team", "bits": 33}),
                                  (11, "refused", False), (16, "value", AFTER ^ 8)]:
            rows = self.trace.copy()
            rows[index] = "MAGS_ENUM " + json.dumps(dict(self.steps()[index], **{key: value}))
            for i in (16, 13, 2):
                rows.insert(i, 'MAGS_RECEIPT "inspect" ok=true ms=2')
            with self.assertRaises(ValueError):
                verify(self.peer, "\n".join(rows + ["MAGS_ENUM_DONE"]))

    def test_unchanged_slots_never_authorize_an_old_or_altered_combination(self):
        self.review()
        for table in (grouped_grant(1), grant(2), dict(grouped_grant(2), zero="Nothing"),
                      dict(grouped_grant(2), groups=[dict(name="Visitors", bits=41)])):
            with self.assertRaises(ValueError):
                self.ask(dict(self.edit, flagEdit=table), 16)
        self.peer.group_marker.write_text("changed")
        with self.assertRaises(ValueError):
            self.ask(self.edit, 16)
        self.assertFalse(self.peer.sets)


if __name__ == "__main__":
    unittest.main()
