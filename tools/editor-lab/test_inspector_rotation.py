"""Exercise the signed-rotation replay and evidence checks without a window or Unity."""
import json
from pathlib import Path
import tempfile
import unittest

from inspector_rotation import AFTER, FIRST, REFRESHED, SIGNAL, RotationPeer, expected, verify
from inspector_enum import EPOCH, KEY, SOURCE, run_peer


class RotationReplay(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.peer = RotationPeer(Path(tmp.name))
        self.lines = [SIGNAL + " " + json.dumps(row) for row in expected()]
        self.send({}, 0, "ping")
        self.send(dict(action="snapshot", editorEpoch=EPOCH), 0)
        self.ref = dict(action="inspect", id=SOURCE, key=KEY, page=0, propertyPage=0, editorEpoch=EPOCH)
        self.edit = dict(**self.ref, revision=2, op="set", signature="2"*64, kind="Quaternion",
                         path="facing", previousRotation=REFRESHED, value=AFTER)
        self.status = dict(action="status", editorEpoch=EPOCH, componentOverview=True)

    def send(self, args, end, command="editor_objects", **overrides):
        request = dict(protocol=1, id=str(len(self.peer.seen)), command=command,
                       role="studio", timeoutMs=6000, args=args)
        return self.peer.request(dict(request, **overrides), "\n".join(self.lines[:end]))

    def review(self):
        state = self.send(dict(**self.ref, op="read", revision=1), 2)
        one, two = state["inspector"]["detail"]["properties"]
        self.assertEqual(one["label"], two["label"])
        self.assertEqual(two["displayValues"], FIRST)
        self.assertEqual(self.send(self.status, 7)["revision"], 1)
        self.assertEqual(self.send(self.status, 8)["revision"], 2)
        with self.assertRaises(ValueError):
            self.send(dict(self.edit, revision=1, previousRotation=FIRST, signature="1"*64), 9)
        fresh = self.send(dict(**self.ref, op="read", revision=2), 11)
        self.assertEqual(fresh["inspector"]["detail"]["properties"][1]["displayValues"], REFRESHED)

    def test_sign_replacement_requires_reopen_and_exact_typed_edit(self):
        self.review()
        for patch in (dict(kind="vector4"), dict(path="bias"), dict(previousRotation=FIRST),
                      dict(signature="1"*64), dict(revision=1), dict(value=[0., 0., 0., 0.]),
                      dict(value=[0., -1., 0., 0.]), dict(propertyPage=1), dict(action="select"), dict(op="remove")):
            with self.subTest(patch=patch), self.assertRaises(ValueError):
                self.send(dict(self.edit, **patch), 15)
        for wrong in (dict(role="qa"), dict(protocol=True), dict(id="0")):
            with self.assertRaises(ValueError):
                self.send(self.edit, 15, **wrong)
        self.assertFalse(self.peer.sets)
        result = self.send(self.edit, 15)
        first, second = result["inspector"]["detail"]["properties"]
        self.assertEqual((first["value"], second["displayValues"]), (FIRST, AFTER))
        self.assertTrue(result["componentEdited"])
        with self.assertRaises(ValueError):
            self.send(self.edit, 15)

    def test_preview_and_focused_field_required_at_replacement(self):
        self.send(dict(**self.ref, op="read", revision=1), 2)
        initial = self.lines[6]
        for wrong in (initial.replace("0.5, -0.5", "0.5, 0.5"), initial.replace('"field"', '"pane"')):
            self.lines[6] = wrong
            with self.assertRaises(ValueError):
                self.send(self.status, 8)
            self.assertEqual(self.peer.revision, 1)

    def test_verifier_rejects_wrong_paint_sign_receipts_and_false_confirmations(self):
        self.review()
        self.send(self.edit, 15)
        lines = []
        for i, line in enumerate(self.lines):
            lines.append(line)
            if i in (1, 10, 14):
                lines.append('MAGS_RECEIPT "inspect" ok=true ms=41')
        log = "\n".join(lines + [SIGNAL + "_DONE"])
        self.assertEqual(verify(self.peer, log), expected())
        for wrong in (log.replace('"draft": [0.0, 1.0', '"draft": [1.0, 0.0'),
                      log.replace('"stale": true', '"stale": false'), log.replace("-1.0", "1.0"),
                      log.replace("Cancel and reopen", "Submit"), log.replace("ok=true", "ok=false"),
                      log.replace("MAGS_ROTATION_DONE", "MAGS_ENUM_FAILED"), log+"\n"+lines[2]):
            with self.assertRaises(ValueError):
                verify(self.peer, wrong)

    def test_no_shared_markers_or_ambiguous_modes(self):
        with self.assertRaises(ValueError):
            run_peer(None, None, 0, RotationPeer, verify, attached=False, rotation=True, color=True)
        (self.peer.root / ".mags-color-fixture").write_text(self.peer.nonce)
        with self.assertRaises(ValueError):
            self.send(self.status, 0)


if __name__ == "__main__":
    unittest.main()
