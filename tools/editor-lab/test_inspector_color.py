"""Offline tests of the isolated color replay's input, stale-state and receipt contract."""
import json
from pathlib import Path
import tempfile
import unittest

from inspector_color import AFTER, ColorPeer, FIRST, REFRESHED, SIGNAL, expected, verify
from inspector_enum import EPOCH, KEY, SOURCE, run_peer


class ColorReplay(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.peer = ColorPeer(Path(tmp.name))
        self.lines = [SIGNAL + " " + json.dumps(row) for row in expected()]
        self.request({}, 0, "ping")
        self.request(dict(action="snapshot", editorEpoch=EPOCH), 0)
        self.ref = dict(action="inspect", id=SOURCE, key=KEY, page=0, propertyPage=0, editorEpoch=EPOCH)
        self.set = dict(**self.ref, revision=2, op="set", signature="2"*64, kind="color",
                        path="m_Color", previousColor=REFRESHED, value=AFTER)
        self.status = dict(action="status", editorEpoch=EPOCH, componentOverview=True)

    def request(self, args, end, command="editor_objects"):
        return self.peer.request(dict(protocol=1, id=str(len(self.peer.seen)), command=command,
                                      role="studio", timeoutMs=6000, args=args), "\n".join(self.lines[:end]))

    def read(self):
        initial = self.request(dict(**self.ref, op="read", revision=1), 2)
        self.assertEqual(initial["inspector"]["detail"]["properties"][1]["value"], FIRST)
        self.assertEqual(self.request(self.status, 7)["revision"], 1)
        self.assertEqual(self.request(self.status, 8)["revision"], 2)
        stale = dict(self.set, revision=1, previousColor=FIRST, signature="1"*64)
        with self.assertRaises(ValueError):
            self.request(stale, 9)
        fresh = self.request(dict(**self.ref, op="read", revision=2), 11)
        self.assertEqual(fresh["inspector"]["detail"]["properties"][1]["value"], REFRESHED)

    def test_one_field_only_and_six_digits_keep_the_latest_alpha(self):
        self.read()
        for patch in (dict(kind="vector4"), dict(path="bias"), dict(previousColor=FIRST),
                      dict(signature="1"*64), dict(revision=1), dict(value=[0., 1., 1., 1.]),
                      dict(value=[0., 1., 1., .75]), dict(action="select"), dict(op="remove")):
            with self.assertRaises(ValueError):
                self.request({**self.set, **patch}, 15)
        self.assertFalse(self.peer.sets)
        response = self.request(self.set, 15)
        first, second = response["inspector"]["detail"]["properties"]
        self.assertEqual((first["value"], second["value"]), (FIRST, AFTER))
        self.assertTrue(response["componentEdited"])
        with self.assertRaises(ValueError):
            self.request(self.set, 15)

    def test_missing_alpha_or_wrong_focus_cannot_start_the_race(self):
        self.request(dict(**self.ref, op="read", revision=1), 2)
        original = self.lines[6]
        for wrong in (original.replace("FF804000", "FF8040FF"), original.replace('"field"', '"pane"')):
            self.lines[6] = wrong
            with self.assertRaises(ValueError):
                self.request(self.status, 8)
            self.assertEqual(self.peer.revision, 1)

    def test_evidence_requires_every_paint_guard_and_receipt(self):
        self.read()
        self.request(self.set, 15)
        lines = []
        for i, item in enumerate(self.lines):
            lines.append(item)
            if i in (1, 10, 14):
                lines.append('MAGS_RECEIPT "inspect" ok=true ms=51')
        log = "\n".join(lines + [SIGNAL + "_DONE"])
        self.assertEqual(verify(self.peer, log), expected())
        for wrong in (log.replace('"draft": "00FFFF60"', '"draft": "00FFFFFF"'),
                      log.replace('"stale": true', '"stale": false'), log.replace("FF804000", "FF8040FF"),
                      log.replace('"clipped": true', '"clipped": false'), log.replace("ok=true", "ok=false"),
                      log.replace("Cancel and reopen", "Submit"), log.replace('"revision": 2', '"revision": true'),
                      log.replace("MAGS_COLOR_DONE", "MAGS_ENUM_FAILED late"), log+"\n"+lines[2]):
            with self.assertRaises(ValueError):
                verify(self.peer, wrong)

    def test_no_shared_markers_or_ambiguous_replay_modes(self):
        self.peer.marker.write_text("retired")
        with self.assertRaises(ValueError):
            self.request(self.status, 0)
        with self.assertRaises(ValueError):
            run_peer(None, None, 0, ColorPeer, verify, attached=False, color=True, handoff=True)


if __name__ == "__main__":
    unittest.main()
