"""Offline counterpart of the native active-scene navigation and inclusion rehearsal."""
import json
from pathlib import Path
import tempfile
import unittest

from inclusion import CHECK, CHANGE, InclusionPeer, acknowledge, captured_trace

READ = dict(target="macos", editorEpoch="profiles")
ON = dict(**READ, op="setEnabled", stamp="c"*64, slot=5, guid=f"{6:032x}", enabled=True)
OFF = dict(ON, stamp="d"*64, enabled=False)


def lines(peer, count=None):
    result = []
    observed = {2: (True, 1, None), 8: (False, 0, 2), 9: (True, 1, 2), 12: (False, 0, None)}
    for i, step in enumerate(peer.steps[:count]):
        if i in observed:
            all_slots, page, position = observed[i]
            result.append("MAGS_ORDER_LOCATION " + json.dumps(dict(
                allSlots=all_slots, page=page, index=position, slot=5, summary=i == 12, step=i)))
        result.append(f"MAGS_ORDER {i} {step}")
    if count is None:
        result.append("MAGS_INCLUSION verified=true")
    return result


class LocateTests(unittest.TestCase):
    def setUp(self):
        self.peer = InclusionPeer(False, locate=True)
        self.original = self.peer.respond(CHECK, READ, [])

    def test_active_scene_and_basename_decoy_switch_pages_and_restore(self):
        peer = self.peer
        rows = self.original["sceneInventory"]["slots"]
        self.assertEqual(rows[5]["path"], "Assets/North Pier.unity")
        self.assertEqual(rows[2]["path"], "Assets/Other/North Pier.unity")
        self.assertFalse(rows[5]["enabled"])
        changed = peer.respond(CHANGE, ON, lines(peer, 6))
        self.assertEqual(changed["scenes"][2]["path"], rows[5]["path"])
        self.assertEqual(changed["sceneInventory"]["slots"][2], rows[2])
        self.assertEqual(changed, peer.respond(CHECK, READ, []))
        self.assertEqual(peer.respond(CHANGE, OFF, lines(peer, 11)), self.original)
        self.assertEqual(peer.respond(CHECK, READ, []), self.original)
        proof = peer.verify(lines(peer))
        self.assertEqual((proof["checkedInputs"], proof["physicalSlot"], proof["temporaryBuildIndex"]), (13, 5, 2))
        self.assertTrue(proof["restored"])
        with self.assertRaises(ValueError):
            peer.respond(CHANGE, ON, lines(peer))

    def test_no_unmeasured_or_wrong_slot_change(self):
        p = self.peer
        for args in [dict(ON, slot=2, guid=f"{3:032x}"), dict(ON, guid=f"{3:032x}"), dict(ON, enabled=1)]:
            with self.assertRaises(ValueError):
                p.respond(CHANGE, args, lines(p, 6))
        trace = lines(p, 6)
        for malformed in (lines(p, 5), trace[:2] + trace[3:], trace[:3] + trace[2:],
                          trace[:2] + [trace[2].replace('"page": 1', '"page": true')] + trace[3:],
                          trace[:2] + [trace[2].replace('"slot": 5', '"slot": 2, "slot": 5')] + trace[3:],
                          [trace[2]] + trace[:2] + trace[3:]):
            with self.assertRaises(ValueError):
                p.respond(CHANGE, ON, malformed)
        self.assertEqual(p.operations, [CHECK])

    def test_exact_enabled_index_required_before_exclusion(self):
        p = self.peer
        p.respond(CHANGE, ON, lines(p, 6))
        p.respond(CHECK, READ, [])
        for old, new in [('"index": 2', '"index": 5'), ('"page": 0', '"page": 1'),
                         ('"allSlots": false', '"allSlots": true')]:
            with self.assertRaises(ValueError):
                p.respond(CHANGE, OFF, [line.replace(old, new) for line in lines(p, 11)])
        self.assertTrue(p.enabled)
        self.assertEqual(p.operations, [CHECK, CHANGE, CHECK])

    def test_capture_receipt_bound_to_earlier_cancellation(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp).resolve()/"Scene order"
            (root/"Library").mkdir(parents=True)
            (root.parent/"order.png").write_bytes(
                b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR" + (480).to_bytes(4, "big")*2 + b"x"*12 + b"IEND" + b"x"*4)
            token = "a"*32
            trace = lines(self.peer, 4)
            with self.assertRaises(ValueError):
                acknowledge(root, 456, token, "inclusion", self.peer, trace)
            receipt = acknowledge(root, 456, token, "locate-active", self.peer, trace)
            self.assertEqual((root/"Library/order-review.ack").read_text(), f"456:3:locate-active:{token}")
            rest = lines(self.peer)[len(trace):]
            captured_trace(trace + ["MAGS_ORDER_CAPTURED 3 order-cancel"] + rest, token, receipt, self.peer)
            with self.assertRaises(ValueError):
                captured_trace(trace + ["MAGS_ORDER_CAPTURED 4 order-cancel"] + rest, token, receipt, self.peer)


if __name__ == "__main__":
    unittest.main()
