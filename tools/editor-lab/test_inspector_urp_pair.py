"""In-memory protocol and fixture contracts. No desktop, Editor or network."""
import copy
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from inspector_urp_pair import (CAPTURE, EPOCH, ERROR, EXTRA, KINDS, PRIMARY, SOURCE, STATUS, PairPeer,
                                Refused, add, expected, offer, page, query, run, run_peer, verify)


class PairedComponents(unittest.TestCase):
    def start(self, kind="Camera"):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.peer = PairPeer(Path(folder.name), kind)
        self.kind = kind
        self.rows = expected(kind)
        self.n = 0
        self.ask({}, 0, "ping")
        self.first = self.ask(dict(action="snapshot", editorEpoch=EPOCH), 0)

    def ask(self, args, count, command="editor_objects", **changes):
        self.n += 1
        req = dict(id=str(self.n), protocol=1, role="studio", command=command, timeoutMs=6000, args=args)
        req.update(changes)
        return self.peer.request(req, "\n".join("MAGS_ENUM " + json.dumps(r) for r in self.rows[:count]))

    def changed(self):
        before = self.ask(query(self.kind), 3)["catalog"]
        active = self.ask(STATUS, 8)
        self.assertEqual(before["items"][0]["urpPair"], offer(self.kind, "a"))
        self.assertEqual(active["revision"], self.first["revision"])
        self.assertEqual(active["selection"], self.first["selection"])
        self.assertEqual(active["inspector"], self.first["inspector"])
        self.assertEqual(active["fixturePipeline"], "b")
        self.assertFalse(active["fixtureDenied"])
        self.assertFalse(self.peer.sets)
        return before

    def fresh(self):
        before = self.changed()
        with self.assertRaisesRegex(Refused, ERROR):
            self.ask(add(self.kind, "a"), 9)
        unchanged = self.ask(STATUS, 9)
        self.assertTrue(unchanged["fixtureDenied"])
        self.assertEqual(unchanged["inspector"]["count"], 7)
        self.assertFalse(unchanged["dirty"])
        self.assertFalse(self.peer.sets)
        for attempt in ("a", "b"):
            with self.assertRaises(ValueError):
                self.ask(add(self.kind, attempt), 9)
        after = self.ask(query(self.kind), 12)["catalog"]
        self.assertNotEqual(before, after)
        before["items"][0]["urpPair"]["pipeline"] = "b"*32
        self.assertEqual(before, after)

    def completed(self):
        self.fresh()
        reply = self.ask(add(self.kind, "b"), 14)
        self.assertEqual(reply["selection"]["id"], SOURCE)
        self.assertTrue(reply["selection"]["dirty"])
        self.assertEqual(reply["inspector"]["detail"]["key"], PRIMARY)
        self.assertEqual(reply["inspector"]["focusSlot"], 8)
        self.assertEqual(reply["inspector"]["added"]["companion"]["key"], EXTRA)
        self.assertEqual(self.ask(page(1), 16)["inspector"]["components"][0]["key"], EXTRA)
        self.assertEqual(self.ask(page(0), 18)["inspector"]["components"][7]["key"], PRIMARY)
        messages = []
        for i, row in enumerate(self.rows):
            if row["step"] in CAPTURE:
                messages.append("MAGS_URP_CAPTURE " + row["step"])
            messages.append("MAGS_ENUM " + json.dumps(row))
            if i in (2, 8, 11, 13, 15, 17):
                messages.append('MAGS_RECEIPT "inspect" ok=' + ("false" if i == 8 else "true") + " ms=12")
        messages.append("MAGS_ENUM_DONE")
        return messages

    def test_reviewed_camera_and_light_advance_both_pages_after_only_one_success(self):
        for kind in KINDS:
            self.start(kind)
            trace = self.completed()
            self.assertEqual(verify(self.peer, "\n".join(trace)), expected(kind))
            for repeated in (page(0), page(1), add(kind, "b"), query(kind)):
                with self.assertRaises(ValueError):
                    self.ask(repeated, 19)
            self.assertEqual(len(self.peer.sets), 1)

    def test_cancel_blocked_enter_and_pipeline_swap_do_not_authorize_a_new_hash(self):
        self.start()
        self.ask(query(self.kind), 3)
        for count in (3, 4, 5, 6, 7):
            with self.assertRaises(ValueError):
                self.ask(add(self.kind, "a"), count)
        self.ask(STATUS, 8)
        with self.assertRaises(ValueError):
            self.ask(add(self.kind, "b"), 9)
        self.assertFalse(self.peer.denied)
        self.assertFalse(self.peer.sets)

    def test_pipeline_switch_requires_evidence_of_the_original_unchanged_review(self):
        self.start()
        self.ask(query(self.kind), 3)
        for row, key, value in ((5, "focus", "pane"), (6, "confirm", False), (4, "review", None),
                                (7, "dirty", 0), (7, "owner", "other")):
            orig = self.rows[row][key]
            self.rows[row][key] = value
            with self.assertRaises(ValueError):
                self.ask(STATUS, 8)
            self.rows[row][key] = orig
        self.assertEqual(self.peer.pipeline, "a")

    def test_stale_or_substituted_name_owner_companion_and_revision_stay_denied(self):
        self.start("Light")
        self.fresh()
        valid = add(self.kind, "b")
        for key, value in (("label", "Camera"), ("revision", True), ("id", "other"), ("treeRevision", 2),
                           ("sceneSet", "0"*32), ("type", "Other"), ("signature", "4"*64),
                           ("op", "add"), ("editorEpoch", "different"), ("query", "Light2"),
                           ("urpPair", offer(self.kind, "a")), ("value", 7)):
            with self.subTest(key=key), self.assertRaises(ValueError):
                self.ask(dict(valid, **{key: value}), 14)
        for key, value in (("ownerName", "Twin"), ("extra", offer("Camera", "b")["extra"]),
                           ("count", 8), ("pipelineName", "Other"), ("scene", "Assets/Other.unity")):
            changed = copy.deepcopy(valid)
            changed["urpPair"][key] = value
            with self.subTest(key=key), self.assertRaises(ValueError):
                self.ask(changed, 14)
        with self.assertRaises(ValueError):
            self.ask(valid, 13)
        self.assertFalse(self.peer.sets)

    def test_reject_skipped_or_repeated_readback_and_wrong_page(self):
        self.start()
        self.fresh()
        self.ask(add(self.kind, "b"), 14)
        for wrong in (page(0), dict(page(1), revision=2), dict(page(1), id="twin"), add(self.kind, "b")):
            with self.assertRaises(ValueError):
                self.ask(wrong, 16)
        self.ask(page(1), 16)
        with self.assertRaises(ValueError):
            self.ask(page(1), 18)
        self.assertEqual(len(self.peer.sets), 1)

    def test_no_receipt_reordering_or_silent_false_success(self):
        self.start()
        trace = self.completed()
        negative = next(i for i, s in enumerate(trace) if "ok=false" in s)
        for altered in (trace[:-1], trace + [trace[negative]],
                        [s.replace("ok=false", "ok=true") for s in trace],
                        [s.replace('"slot": 9', '"slot": 8') for s in trace],
                        [s.replace('"refused": true', '"refused": 1') for s in trace],
                        [s.replace('"key": "' + EXTRA, '"key": "other') for s in trace],
                        trace[:negative] + [trace[negative+1], trace[negative]] + trace[negative+2:],
                        [s.replace("ms=12", "ms=-1") for s in trace],
                        [*trace[:-1], "MAGS_ENUM_FAILED test", trace[-1]]):
            with self.assertRaises(ValueError):
                verify(self.peer, "\n".join(altered))

    def test_capture_contract_is_opt_in_and_exactly_ordered(self):
        self.start()
        trace = self.completed()
        with patch("inspector_urp_pair.run_peer") as dispatch:
            run(None, None, self.kind, 2500)
        evaluate = dispatch.call_args.args[4]
        self.assertEqual(evaluate(self.peer, "\n".join(trace)), expected(self.kind))
        with self.assertRaises(ValueError):
            evaluate(self.peer, "\n".join(s for s in trace if s != "MAGS_URP_CAPTURE denied"))
        with self.assertRaises(ValueError):
            evaluate(self.peer, "\n".join([*trace, "MAGS_URP_CAPTURE denied"]))

    def test_changed_marker_duplicate_request_wrong_role_and_combined_modes_rejected(self):
        self.start()
        for changes in (dict(id="1"), dict(role="asset"), dict(protocol=True), dict(timeoutMs=3000)):
            with self.assertRaises(ValueError):
                self.ask(query(self.kind), 3, **changes)
        self.peer.marker.write_text(self.peer.nonce + ":Light")
        with self.assertRaises(ValueError):
            self.ask(query(self.kind), 3)
        with patch("inspector_enum.subprocess.Popen") as spawn:
            for args in (dict(urp_pair="Camera", ui_child=True), dict(urp_pair="Other"),
                         dict(urp_pair="Light", prefab_mask=True)):
                with self.assertRaises(ValueError):
                    run_peer(None, None, 0, PairPeer, verify, attached=False, **args)
            spawn.assert_not_called()


if __name__ == "__main__":
    unittest.main()
