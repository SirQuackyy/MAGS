"""Offline verifier checks only. No Editor, project or desktop is opened."""
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from inspector_enum import EPOCH, KEY, SOURCE, run_peer
from inspector_flags import AFTER, BEFORE, FlagPeer, expected, grant, verify


class FlagReplay(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.peer = FlagPeer(Path(tmp.name))
        self.serial = 0
        self.trace = ["MAGS_ENUM " + json.dumps(row) for row in expected()]
        self.ref = dict(action="inspect", id=SOURCE, key=KEY, page=0, propertyPage=0, editorEpoch=EPOCH)
        self.edit = dict(**self.ref, revision=2, op="set", path="audience", kind="ScriptFlags",
                         value=-(1 << 31) + 41, flagEdit=grant(2), signature="2" * 64)
        self.ask({}, 0, "ping")
        self.ask(dict(action="snapshot", editorEpoch=EPOCH), 0)

    def ask(self, args, count, command="editor_objects"):
        self.serial += 1
        req = dict(id=str(self.serial), role="studio", protocol=1, timeoutMs=6000, command=command, args=args)
        return self.peer.request(req, "\n".join(self.trace[:count]))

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


if __name__ == "__main__":
    unittest.main()
