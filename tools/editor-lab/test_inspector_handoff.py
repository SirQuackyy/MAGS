"""Offline checks of the synthetic Inspector peer and the native trace verifier."""
import json
from pathlib import Path
import tempfile
import unittest

from inspector_enum import EPOCH, KEY, SOURCE, run_peer
from inspector_handoff import HandoffPeer, LOCATION, SECRET, SIGNAL, expected, receipt, verify


class HandoffReplay(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.peer = HandoffPeer(Path(tmp.name))
        self.lines = []
        for row in expected():
            step = row["step"]
            self.lines.append(SIGNAL + " " + json.dumps(row))
            if step == "open":
                self.lines.append('MAGS_RECEIPT "inspect" ok=true ms=40')
            if step.startswith(("copy", "unity")):
                self.lines.append(SIGNAL + "_RESULT " + json.dumps(receipt(step)))
        self.lines.append(SIGNAL + "_DONE")
        self.before = "\n".join(self.lines[:2])
        self.request({}, "ping")
        self.state = self.request(dict(action="snapshot", editorEpoch=EPOCH))
        self.args = dict(action="inspect", op="read", id=SOURCE, editorEpoch=EPOCH, key=KEY, page=0,
                         propertyPage=0, revision=1)

    def request(self, args, command="editor_objects"):
        return self.peer.request(dict(protocol=1, id=str(len(self.peer.seen)), command=command,
                                      role="studio", timeoutMs=6000, args=args), self.before)

    def test_only_second_same_type_twin_can_be_inspected_once(self):
        first, second = self.state["inspector"]["components"]
        self.assertEqual(first["type"], second["type"])
        self.assertEqual(first["name"], second["name"])
        for patch in ({"key": first["key"]}, {"revision": 2}, {"op": "set"}, {"op": "add"},
                      {"action": "select"}, {"action": "undo"}, {"propertyPage": 1}):
            with self.assertRaises(ValueError):
                self.request({**self.args, **patch})
        field = self.request(self.args)["inspector"]["detail"]["properties"][0]
        self.assertFalse(field["editable"])
        self.assertEqual(field["value"], SECRET)
        with self.assertRaises(ValueError):
            self.request(self.args)

    def test_late_controls_wrong_slot_unverified_side_effect_and_extra_read_are_rejected(self):
        self.request(self.args)
        log = "\n".join(self.lines)
        rows = verify(self.peer, log)
        self.assertEqual([row["receipt"]["location"] for row in rows if row.get("receipt", {}).get("location")],
                         [LOCATION])
        for wrong in (log.replace('"accepted": false', '"accepted": true', 1),
                      log.replace('"slot": 2', '"slot": 1'), log.replace('"slot": 2', '"slot": true'),
                      log.replace("enum-fixture.route", "enum-fixture.other"), log.replace("trajectory", "other"),
                      log.replace("Revision 1", "Revision 2"), log.replace('"painted": 2', '"painted": 1'),
                      log.replace("Read-only field", "Read-only field " + SECRET),
                      log.replace("Signal", "/private/tmp/project/Signal"),
                      log + "\n" + SECRET, log.replace("ok=true", "ok=false"),
                      log.replace("MAGS_HANDOFF_RESULT", "MAGS_HANDOFF_INVALID"),
                      log + "\n" + self.lines[2], log + "\nMAGS_ENUM_FAILED late"):
            with self.assertRaises(ValueError):
                verify(self.peer, wrong)

    def test_all_eight_click_receipts_are_ordered_and_mandatory(self):
        self.request(self.args)
        for i, line in enumerate(self.lines):
            if line.startswith(SIGNAL + "_RESULT "):
                with self.assertRaises(ValueError):
                    verify(self.peer, "\n".join(self.lines[:i] + self.lines[i+1:]))
                wrong = self.lines.copy()
                wrong[i], wrong[i-1] = wrong[i-1], wrong[i]
                with self.assertRaises(ValueError):
                    verify(self.peer, "\n".join(wrong))

    def test_marker_replacement_incompatible_modes_and_unreviewed_request_are_rejected(self):
        self.before = ""
        with self.assertRaises(ValueError):
            self.request(self.args)
        self.peer.marker.write_text("expired")
        with self.assertRaises(ValueError):
            self.request(dict(action="status", editorEpoch=EPOCH, componentOverview=True))
        with self.assertRaises(ValueError):
            run_peer(None, None, 0, HandoffPeer, verify, attached=False, handoff=True, rendering=True)


if __name__ == "__main__":
    unittest.main()
