"""Exact read allowlist, stale-revision failures and observed UI fields. No real IPC or launches."""
import copy
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import lighting_bake_attached as native
import lighting_bake_scene as study
import lighting_bake_close as close
from test_lighting_bake import request
from test_lighting_bake_scene import fixture, hierarchy, proposal, EPOCH, PID

DESKTOP = 7654321


def trace(receipts):
    rows = []
    for step, slot, mode, quality, i in native.STEPS:
        ready = i is not None
        value = dict(step=step, slot=slot, mode=mode, quality=quality, x=66, y=90, mask=[30, 20, 530, 420],
                     notice="none", ready=ready, confirm=ready, dismiss=ready, relay=True, offline=False,
                     confirmationDisabled=True, reviewButton=True, review=receipts[i] if ready else None)
        rows.append("MAGS_BAKE_OBSERVE " + json.dumps(value))
    rows.insert(2, f"MAGS_BAKE_PREVIEW {DESKTOP}")
    return "\n".join(rows + ["MAGS_BAKE_DONE"])


def read(index):
    value = request(1)
    value["args"].update(editorEpoch=EPOCH, plan=native.PLANS[index])
    return value


class LiveReview(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        parent = Path(tmp.name).resolve()
        self.lab = parent / "Lab"
        (self.lab / "Library").mkdir(parents=True)
        self.relay = native.Relay(self.lab, PID)
        self.ready = fixture()
        self.files = {study.SCENE: self.ready["sceneHash"], study.SCENE + ".meta": self.ready["metaHash"]}
        self.owner = study.revision(EPOCH, study.scene_state(hierarchy(), EPOCH), self.ready, self.files)
        self.baseline = (dict(nonce=self.ready["nonce"], expires=study.now() + 1_000_000),
                         self.owner, self.ready, self.files)
        self.responses = [proposal(self.ready, p, i + 1) for i, p in enumerate(native.PLANS)]
        (self.lab / study.FINAL).write_text(json.dumps(dict(self.ready, observations=10)))
        t = patch.object(close, "unchanged", return_value=self.baseline)
        self.current = t.start()
        self.addCleanup(t.stop)
        self.relay.bind(parent / "Staging", "3" * 32, "4" * 64)

    def test_only_exact_review_reaches_the_editor(self):
        with patch.object(study, "call", side_effect=self.responses) as send:
            for i in (0, 1):
                self.assertNotEqual(self.relay.reply(request())["result"]["projectPath"], str(self.lab))
                reply = self.relay.reply(read(i))
                self.assertEqual(reply["result"], self.responses[i])
                send.assert_called_with(self.lab, study.COMMAND,
                                        dict(op="review", editorEpoch=EPOCH, plan=native.PLANS[i]), timeout=14)
            self.assertEqual(send.call_count, 2)
            self.relay.complete()
            with self.assertRaises(RuntimeError):
                self.relay.reply(request())
        def observed(_):
            self.assertEqual((self.lab / study.NATIVE_READ).read_text(), self.ready["nonce"])
            (self.lab / study.NATIVE_FINAL).write_text(json.dumps(dict(self.ready, observations=22)))
        with patch.object(native.time, "sleep", side_effect=observed):
            proof = self.relay.verify(trace(self.responses), DESKTOP)
        self.assertEqual(proof["reviewReads"], 2)
        self.assertFalse(proof["verifiedBakeOutput"])
        self.assertTrue(close.optional_native(self.lab, self.owner, self.ready, self.files))

    def test_rejects_writes_wrong_profile_and_wrong_epoch_before_any_read(self):
        self.relay.reply(request())
        with patch.object(study, "call", side_effect=AssertionError("unsafe publication")):
            for key, value in [("op", "start"), ("plan", native.PLANS[1]), ("editorEpoch", "old"),
                               ("save", False), ("review", self.responses[0])]:
                attempt = read(0)
                attempt["args"][key] = value
                with self.subTest(key=key), self.assertRaises(RuntimeError):
                    self.relay.reply(attempt)
            for command in ("lighting_bake", "scene_graph", "editor_objects", "lighting_bake_status", "ping"):
                with self.subTest(command=command), self.assertRaises(RuntimeError):
                    self.relay.reply(dict(read(0), command=command))

    def test_stale_owner_before_dispatch_refuses_the_review(self):
        self.relay.reply(request())
        for field in ["revision", "epoch", "scope", "snapshot", "assets", "pid"]:
            stale = copy.deepcopy(self.baseline)
            stale[1][field] = None
            self.current.return_value = stale
            with self.subTest(field=field), patch.object(study, "call") as send, self.assertRaises(RuntimeError):
                self.relay.reply(read(0))
            send.assert_not_called()

    def test_late_revision_change_never_passes_the_result_or_reissues(self):
        self.relay.reply(request())
        stale = copy.deepcopy(self.baseline)
        stale[1]["revision"] += 1
        self.current.side_effect = [self.baseline, stale]
        with patch.object(study, "call", return_value=self.responses[0]) as send:
            with self.assertRaises(RuntimeError):
                self.relay.reply(read(0))
            with self.assertRaises(RuntimeError):
                self.relay.reply(read(0))
            self.assertEqual(send.call_count, 1)
        self.assertFalse((self.lab / study.NATIVE_PROOF).exists())

    def test_unconfirmed_or_missing_acknowledgement_cannot_repeat(self):
        self.relay.reply(request())
        with patch.object(study, "call", side_effect=TimeoutError) as send:
            with self.assertRaises(TimeoutError):
                self.relay.reply(read(0))
            with self.assertRaises(RuntimeError):
                self.relay.reply(read(0))
            self.assertEqual(send.call_count, 1)

    def test_rejects_any_stale_receipt_wrong_ownership_and_enabled_confirmation(self):
        text = trace(self.responses)
        native.verify_log(text, DESKTOP, self.responses)
        for bad in [text.replace('"offline": false', '"offline": true'),
                    text.replace('"confirmationDisabled": true', '"confirmationDisabled": false'),
                    text.replace('"relay": true', '"relay": false'), text.replace(f"PREVIEW {DESKTOP}", "PREVIEW 832"),
                    text.replace('"y": 90', '"y": 991'), text.replace('"ready": true', '"ready": false'),
                    text.replace(self.ready["guid"], "f" * 32), text.replace('"live-review"', '"again"')]:
            with self.assertRaises(RuntimeError):
                native.verify_log(bad, DESKTOP, self.responses)


if __name__ == "__main__":
    unittest.main()
