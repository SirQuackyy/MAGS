"""No live Editor. Exercise a single publication, ambiguous outcomes and file checks."""
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import lighting_bake_output as output
import lighting_bake_scene as study
from test_lighting_bake_scene import EPOCH, PID, SCOPE, fixture, proposal


class Output(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve() / "Lab"
        self.ready = fixture()
        self.review = proposal(self.ready, output.PLAN, 3)
        self.reply = dict(review=self.review, data="Assets/Bake Study/LightingData.asset",
                          setupSaved=True, completed=True, dirty=False, lightmaps=1, seconds=9.2)

    def test_opt_in_is_exclusive_and_code_bound(self):
        output.prepare(self.root)
        self.assertFalse((self.root / "Library").exists())
        lease = study.read(self.root, study.FLAG)
        with self.assertRaises(FileNotFoundError):
            output.pinned(self.root, lease)
        (self.root / "Library").mkdir()
        (self.root / output.ARMED).write_text((self.root / output.FLAG).read_text())
        output.pinned(self.root, lease)
        (self.root / output.SOURCE).write_text("changed")
        with self.assertRaises(RuntimeError):
            output.pinned(self.root, lease)
        with self.assertRaises(RuntimeError):
            output.prepare(self.root)

    def test_verify_embedded_proposal_and_completion(self):
        output.validate_result(self.review, self.reply)
        for change in [dict(completed=False), dict(setupSaved=False), dict(lightmaps=False),
                       dict(lightmaps=0), dict(dirty=1), dict(seconds=-1), dict(seconds=float("nan")),
                       dict(review=dict(self.review, ticket="0"*32))]:
            with self.assertRaises(RuntimeError):
                output.validate_result(self.review, dict(self.reply, **change))

    def test_bound_local_output_only(self):
        (self.root / output.OUTPUT).mkdir(parents=True)
        for path in [self.reply["data"], self.review["settings"]]:
            for suffix in ["", ".meta"]:
                (self.root / (path + suffix)).write_bytes(b"fixture")
        (self.root / (output.OUTPUT + ".meta")).write_bytes(b"fixture")
        hashes = output.output_files(self.root, self.review, self.reply)
        self.assertEqual(len(hashes), 5)
        for data in ["Assets/Bake Study/../a.asset", "Assets/Bake Study/a/b.asset",
                     "Assets/Bake Study-copy/LightingData.asset", "/tmp/LightingData.asset"]:
            with self.assertRaises(RuntimeError):
                output.output_files(self.root, self.review, dict(self.reply, data=data))
        (self.root / output.OUTPUT / "alias").symlink_to(self.root / self.reply["data"])
        with self.assertRaises(RuntimeError):
            output.output_files(self.root, self.review, self.reply)

    def test_read_only_or_already_spent_cannot_start(self):
        (self.root / "Library").mkdir(parents=True)
        for marker in [study.NATIVE, study.NATIVE_FINAL, study.CLOSE, output.SPENT,
                       output.BEFORE, output.RESULT, output.SEALED]:
            (self.root / marker).touch()
            with patch.object(study, "call") as send, self.assertRaises(RuntimeError):
                output.start_once(self.root, PID)
            send.assert_not_called()
            (self.root / marker).unlink()

    def test_stale_or_lost_ack_never_repeats(self):
        lease = dict(nonce=self.ready["nonce"], expires=study.now()+1800000)
        proof = dict(epoch=EPOCH, scope=SCOPE)
        before = (lease, proof, self.ready, {})
        (self.root / "Library").mkdir(parents=True)
        with patch.object(output, "pinned"), patch.object(study, "identity", return_value=lease), \
                patch.object(study, "assets", return_value={}), \
                patch.object(output.close, "unchanged") as pre, patch.object(study, "call") as send:
            pre.side_effect = [before, (lease, dict(proof, revision=9), self.ready, {})]
            send.return_value = self.review
            with self.assertRaises(RuntimeError):
                output.start_once(self.root, PID)
            self.assertEqual(send.call_count, 1)
            self.assertFalse((self.root/output.SPENT).exists())
            pre.side_effect = [before, before]
            send.side_effect = [self.review, TimeoutError("lost")]
            with self.assertRaises(TimeoutError):
                output.start_once(self.root, PID)
            with self.assertRaises(RuntimeError):
                output.start_once(self.root, PID)
            self.assertEqual([x.args[2]["op"] for x in send.call_args_list], ["review", "review", "start"])
            self.assertEqual(send.call_args.args[2]["review"], self.review)
            self.assertTrue((self.root/output.SPENT).is_file())
            self.assertFalse((self.root/output.FINISH).exists())
