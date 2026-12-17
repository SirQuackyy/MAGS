"""No subprocess, native app or Unity invocations. Simulate one complete controlled trace."""
from contextlib import ExitStack
from copy import deepcopy
import json
from pathlib import Path
import tempfile
from unittest import TestCase
from unittest.mock import patch
import uuid

import attached_inclusion as checker
import inclusion_audit as audit
import operate_inclusion as op
from prepare_inclusion import sha
from test_attached_inclusion import EPOCH, GUIDS, Peer


class Child:
    pid = 7301
    returncode = None
    mode = "idle"

    def __init__(self, root):
        self.root = root
        self.observed = 0

    def poll(self):
        close = self.root/"Library"/op.STOP
        if self.mode == "idle" and close.is_file():
            raise AssertionError("Unexpected close in an unarmed test case")
        if self.mode != "idle" and close.is_file():
            self.observed += 1
            if self.mode == "refused":
                close.with_suffix(".refused").touch(exist_ok=True)
            elif self.mode == "stall":
                return None
            else:
                close.rename(close.with_suffix(".verified"))
                if self.mode == "forged":
                    close.with_suffix(".verified").write_bytes(b"wrong receipt")
                (self.root/"Library/AgentBridge/heartbeat.json").unlink()
                self.returncode = 2 if self.mode == "bad-exit" else 0
        return self.returncode


class ManagedTests(TestCase):
    def setUp(self):
        stack = self.enterContext(ExitStack())
        self.out = Path(stack.enter_context(tempfile.TemporaryDirectory())).resolve()
        self.root = self.out/"Lab"
        self.mb = self.root/"Library/AgentBridge"
        for name in ("inbox", "outbox", "jobs", "requests", "eval", "shots"):
            (self.mb/name).mkdir(parents=True)
        (self.out/"wire").mkdir()
        self.pid = Child.pid
        self.child = Child(self.root)
        self.peer = Peer()
        self.nonce, self.bridge = "c"*32, audit.digest({})
        (self.root/op.MARK).write_text(self.nonce)
        self.files = {"fixtureOnly": sha(b"offline")}
        (self.root/"Library/MagsOrderReady").write_text(str(self.pid))
        self.heartbeat = dict(pid=self.pid, projectPath=str(self.root), unityVersion=checker.VERSION,
                              isPlaying=False, protocol=1, isUpdating=False, isCompiling=False,
                              busyJobId=None, utcMs=10_000)
        op.save(self.mb/"heartbeat.json", self.heartbeat)
        self.session = op.Session(self.root, self.child, self.bridge, {}, self.nonce)
        self.changed = None

        for module in (op, checker, audit):
            stack.enter_context(patch.object(module, "scene_inventory", return_value=(GUIDS, self.files)))
        for module in (op, checker):
            stack.enter_context(patch.object(module, "executable"))
            stack.enter_context(patch.object(module, "issued"))
        stack.enter_context(patch.object(op, "project"))
        stack.enter_context(patch.object(op, "call", side_effect=self.send))
        stack.enter_context(patch.object(checker, "package", return_value={}))
        stack.enter_context(patch.object(op.time, "time_ns", return_value=10_010_000_000))
        stack.enter_context(patch.object(checker.subprocess, "run"))
        stack.enter_context(patch.object(op.time, "sleep"))
        # Keep real JSON, receipt and private filesystem reads. No Unity asset files are created.
        for module in (checker, audit):
            original = module.read
            stack.enter_context(patch.object(module, "read", side_effect=lambda p, original=original:
                                self.peer.guard().encode() if p == self.root/op.SETTINGS else original(p)))
        self.tick = 1000

    def send(self, root, cmd, args):
        self.assertEqual(root, self.root)
        self.tick += 2
        event = dict(pid=self.pid, command=cmd, id=str(uuid.uuid4()), dispatch=self.tick,
                     received=self.tick+1, ok=True)
        try:
            if cmd == "ping":
                return dict(self.heartbeat, epoch=EPOCH, commands=[op.CHECK, op.CHANGE, op.STATUS])
            if cmd == "console":
                return dict(entries=[])
            if cmd == op.STATUS and args["action"] == "snapshot":
                return dict(epoch=EPOCH, sceneSet="a"*32, sceneDocuments=1, activeScene=checker.PATHS[0],
                            dirty=False, playing=False, rows=[{}]*47, limited=False)
            if cmd == op.CHECK and self.peer.checks in (0, 5) and len(self.session.events) in (3, 26):
                return checker.profile(EPOCH, GUIDS, False)
            value = self.peer.rpc(cmd, args)
            if cmd == op.CHANGE and self.changed == "lost":
                raise TimeoutError("unknown outcome")
            return value
        except RuntimeError:
            event["ok"] = False
            raise
        finally:
            print(json.dumps(event))

    def run_proof(self):
        with patch.object(audit, "HIERARCHY", audit.digest([{}]*47)):
            return self.session.verify()

    def test_end_to_end_and_matching_close(self):
        report = self.run_proof()
        self.assertEqual(report["requests"], 29)
        self.assertEqual(report["writes"], 2)
        self.assertEqual(report["refused"], 2)
        self.assertTrue(report["intermediateDiskChangeObserved"])
        self.child.mode = "verified"
        self.session.close(report)
        self.assertEqual(self.child.observed, 1)
        with self.assertRaises(ValueError):
            self.session.close(report)
        self.assertEqual(self.child.observed, 1)

    def test_ambiguous_mutation_does_not_emit_close_or_final_record(self):
        self.changed = "lost"
        with self.assertRaises(TimeoutError):
            self.run_proof()
        self.assertEqual(len(self.peer.requests), 1)
        self.assertFalse((self.out/"inclusion-proof/passed.json").exists())
        self.assertFalse((self.root/"Library"/op.STOP).exists())

    def test_refused_close_must_not_be_reissued(self):
        report = self.run_proof()
        self.child.mode = "refused"
        with self.assertRaisesRegex(ValueError, "refused"):
            self.session.close(report)
        self.assertEqual(self.child.observed, 1)
        self.assertFalse((self.out/"closed.exit").exists())

    def test_timeout_does_not_signal_or_retry(self):
        report = self.run_proof()
        self.child.mode = "stall"
        with patch.object(op.time, "monotonic", side_effect=[0, 481]), self.assertRaises(TimeoutError):
            self.session.close(report)
        self.assertEqual(self.child.observed, 1)
        self.assertTrue((self.root/"Library"/op.STOP).exists())

    def test_exit_zero_without_matching_close_receipt_rejected(self):
        report = self.run_proof()
        self.child.mode = "forged"
        with self.assertRaisesRegex(ValueError, "shutdown"):
            self.session.close(report)

    def test_receipt_tamper_prevents_close(self):
        report = self.run_proof()
        path = self.out/"inclusion-proof/restore-intent.json"
        request = op.load(path)
        path.write_text(json.dumps(dict(request, guid=GUIDS[0])))
        with self.assertRaisesRegex(ValueError, "intent"):
            self.session.close(report)
        self.assertFalse((self.root/"Library"/op.STOP).exists())

    def test_foreign_pid_or_unclaimed_request_stops_before_write(self):
        for folder in ("inbox", "jobs", "outbox", "requests"):
            entry = self.mb/folder/"pending"
            entry.touch()
            with self.assertRaisesRegex(ValueError, "Pending"):
                self.session.current()
            self.assertTrue(entry.exists())
            entry.unlink()
        (self.mb/"heartbeat.json").write_text(json.dumps(dict(self.heartbeat, pid=self.pid+1)))
        with self.assertRaisesRegex(ValueError, "Wrong attached"):
            self.session.current()
        self.assertFalse(self.peer.requests)

    def test_wire_rejects_omitted_reordered_duplicate_foreign_or_extra_requests(self):
        self.run_proof()
        events = self.session.events
        for wrong in (events[1:], events+[events[-1]], list(reversed(events))):
            with self.assertRaises(ValueError):
                audit.verify_wire(wrong, self.pid, EPOCH)
        for patch_value in (dict(id=events[0]["id"]), dict(pid=self.pid+1), dict(command="build_player"),
                            dict(observedJob=1), dict(ok=False), dict(requestSha256="0"*64)):
            trace = deepcopy(events)
            trace[1].update(patch_value)
            with self.assertRaises(ValueError):
                audit.verify_wire(trace, self.pid, EPOCH)

    def test_single_issuance_and_outside_roots(self):
        source = self.out/"pass97/flight99/Lab"
        out = self.out/"pass100/north-inclusion-test"
        out.parent.mkdir()
        token = op.destination(source, out)
        with self.assertRaises(ValueError):
            op.destination(source, self.out/"north-inclusion-other")
        with self.assertRaises(ValueError):
            op.destination(source, out.parent/"old-assets")
        op.store(token, b"reserved")
        with self.assertRaises(ValueError):
            op.destination(source, out)
        with self.assertRaises(FileExistsError):
            op.store(token, b"reissued")

    def test_console_and_hierarchy_cannot_be_silently_blessed(self):
        with self.assertRaises(ValueError):
            audit.snapshot(dict(epoch=EPOCH, sceneSet="a"*32, sceneDocuments=1, dirty=False,
                                limited=False, playing=False, rows=[{}]*47, activeScene=checker.PATHS[0]), EPOCH)
        summary = audit.console([dict(level="warning", message="private text"),
                                 dict(level="exception", message="secret text")])
        self.assertEqual(len(summary["otherWarnings"]), 1)
        self.assertEqual(len(summary["errors"]), 1)
        self.assertNotIn("text", json.dumps(summary))

    def test_startup_requires_twenty_seconds_of_contiguous_same_owner_heartbeats(self):
        times = [10_000+i*1000 for i in range(33)]
        beats = [dict(self.heartbeat, utcMs=stamp, isUpdating=(i == 11)) for i, stamp in enumerate(times)]
        with patch.object(op, "load", side_effect=beats), patch.object(op.time, "time_ns",
                  side_effect=[n*1_000_000 for n in times]):
            stamps = op.idle(self.root, self.child, self.nonce)
        self.assertEqual(stamps, times[12:])
        with patch.object(op, "load", return_value=dict(self.heartbeat, pid=104)):
            with self.assertRaisesRegex(ValueError, "Wrong attached"):
                op.idle(self.root, self.child, self.nonce)

    def test_rejects_mutating_object_and_scene_order_commands_before_dispatch(self):
        self.session.epoch = EPOCH
        for cmd, args in [(op.STATUS, dict(editorEpoch=EPOCH, action="select")),
                          (op.CHANGE, dict(editorEpoch=EPOCH, target="macos", op="reorder")),
                          ("build_player", dict(editorEpoch=EPOCH, target="macos"))]:
            with self.assertRaises(ValueError):
                self.session.send(self.root, cmd, args)
        self.assertFalse(self.session.events)

    def test_nonzero_exit_is_no_proof_even_with_the_matching_receipt(self):
        report = self.run_proof()
        self.child.mode = "bad-exit"
        with self.assertRaisesRegex(ValueError, "shutdown"):
            self.session.close(report)
        self.assertFalse((self.out/"closed.exit").exists())
