"""Local-only verifier tests. No project, process or Unity connection is needed."""
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import attached_inclusion as lab
import prepare_inclusion as prepare

# Recorded North100 fixture identities. Only the enabled-order stamp was returned
# by that earlier bridge. Inclusion stamps below are independent test vectors.
EPOCH = "2502dbb23eca47788c5bcb2646bc507e"
GUIDS = ["b22afe56fe4e24e77b2f0ea0dac1bf46", "47fdf94144acd49c3b2c6dc0f59ba6d6",
         "a453de72e40634b7dbb13d29c9819f6e"]
OFF = "215cf09b78be50f0e28438957f9a92d435aefea5d534052455bb15608b3d07f0"
ON = "4f1aae45a1a6af9ea03de65501dfb6b80735e695ad8af5cf90b4b82a72c44874"
IDENTITY = dict(target="macos", editorEpoch=EPOCH)
ENABLE = dict(IDENTITY, op="setEnabled", slot=1, enabled=True, guid=GUIDS[1], stamp=OFF)
RESTORE = dict(ENABLE, enabled=False, stamp=ON)
EXPECTED = [ENABLE, dict(RESTORE, stamp=OFF), dict(RESTORE, guid=GUIDS[2]), RESTORE]


class Peer:
    def __init__(self):
        self.records, self.requests = {}, []
        self.enabled = False
        self.checks = self.statuses = 0

    def rpc(self, cmd, args):
        if cmd == lab.STATUS:
            assert args == dict(editorEpoch=EPOCH, action="status")
            self.statuses += 1
            return dict(epoch=EPOCH, playing=False, dirty=False, activeScene=lab.PATHS[0],
                        sceneDocuments=1, sceneSet="a"*32)
        if cmd == lab.CHECK:
            assert args == IDENTITY
            self.checks += 1
        else:
            assert cmd == lab.CHANGE
            assert self.checks == 1 + len(self.requests)
            lab.exact_json(args, EXPECTED[len(self.requests)], "Wrong or unexpected action")
            self.requests.append(dict(args))
            if args["stamp"] != (ON if self.enabled else OFF) or args["guid"] != GUIDS[1]:
                raise RuntimeError(lab.REFUSAL)
            self.enabled = args["enabled"]
        return lab.profile(EPOCH, GUIDS, self.enabled)

    def guard(self):
        return "1"*64 if self.enabled else "0"*64

    def store(self, name, value):
        assert name not in self.records
        self.records[name] = value

    def run(self, rpc=None, guard=None):
        return lab.exercise(EPOCH, GUIDS, rpc or self.rpc, guard or self.guard, self.store)


class AttachedInclusionTests(unittest.TestCase):
    def test_historical_order_and_expected_inclusion(self):
        original = lab.profile(EPOCH, GUIDS, False)
        self.assertEqual(original["orderStamp"], "ff521f3aa6f4ccd33b24ed86807e1181dd2f8df0e5e1a1e420cffb19da79c7bf")
        self.assertEqual(original["sceneInventory"]["stamp"], OFF)
        self.assertEqual(lab.profile(EPOCH, GUIDS, True)["sceneInventory"]["stamp"], ON)
        p = Peer()
        self.assertTrue(p.run()["verified"])
        self.assertEqual(p.requests, EXPECTED)
        self.assertEqual(p.checks, 5)
        self.assertEqual(p.records["initial-readback"], p.records["restore-readback"])
        self.assertEqual(p.records["include-readback"], p.records["stale-readback"])
        self.assertEqual(p.records["include-readback"], p.records["wrong-guid-readback"])
        self.assertEqual(p.records["include-receipt"]["scenes"][1]["path"], lab.PATHS[1])
        self.assertEqual(p.records["restore-receipt"]["scenes"][1]["path"], lab.PATHS[2])

    def test_invalid_initial_profile_never_mutates(self):
        for change in (
            lambda v: v.pop("sceneInventory"),
            lambda v: v.update(module=False),
            lambda v: v.update(target="ios"),
            lambda v: v.update(epoch="d"*32),
            lambda v: v.update(disabled=True),
            lambda v: v["scenes"].reverse(),
            lambda v: v["sceneInventory"].update(blocked="dirty"),
            lambda v: v["sceneInventory"].update(stamp=ON),
            lambda v: v["sceneInventory"]["slots"][1].update(slot=True),
            lambda v: v["sceneInventory"]["slots"][1].update(found=False),
            lambda v: v["sceneInventory"]["slots"][2].update(guid=GUIDS[0]),
        ):
            p = Peer()

            def rpc(command, args):
                response = p.rpc(command, args)
                if command == lab.CHECK:
                    change(response)
                return response

            with self.subTest(change=change), self.assertRaises(ValueError):
                p.run(rpc)
            self.assertFalse(p.requests)

    def test_stale_selection_or_scope_must_not_dispatch(self):
        for state in [dict(activeScene=lab.PATHS[2]), dict(playing=True), dict(dirty=True),
                      dict(sceneDocuments=True), dict(sceneSet=""), dict(sceneSet="b"*32),
                      dict(epoch="a"*32)]:
            p = Peer()

            def rpc(cmd, args):
                response = p.rpc(cmd, args)
                if cmd == lab.STATUS and p.statuses == 2:
                    response.update(state)
                return response

            with self.subTest(state=state), self.assertRaises(ValueError):
                p.run(rpc)
            self.assertFalse(p.requests)

    def test_lost_acknowledgement_or_changed_recheck_stops_without_repeating_or_restoring(self):
        for issue in ("receipt", "lost", "recheck", "source"):
            p = Peer()

            def rpc(cmd, args):
                response = p.rpc(cmd, args)
                if cmd == lab.CHANGE and issue == "lost":
                    raise TimeoutError("Unknown outcome")
                if ((cmd == lab.CHANGE and issue == "receipt") or
                        (cmd == lab.CHECK and p.enabled and issue == "recheck")):
                    response["sceneInventory"]["slots"][2]["guid"] = "e"*32
                return response

            def guard():
                if p.enabled and issue == "source":
                    raise ValueError("Scene source drift")
                return p.guard()

            with self.subTest(issue=issue), self.assertRaises((TimeoutError, ValueError)):
                p.run(rpc, guard)
            self.assertEqual(p.requests, [ENABLE])
            self.assertTrue(p.enabled)
            self.assertEqual(p.records["include-intent"], ENABLE)

    def test_no_false_positive_on_generic_error_or_unexpected_success(self):
        for count in (2, 3):
            for accepted in (False, True):
                p = Peer()

                def rpc(cmd, args):
                    try:
                        return p.rpc(cmd, args)
                    except RuntimeError:
                        if len(p.requests) == count:
                            if accepted:
                                return lab.profile(EPOCH, GUIDS, True)
                            raise RuntimeError("Editor session changed")
                        raise

                with self.subTest(count=count, accepted=accepted), self.assertRaises((RuntimeError, ValueError)):
                    p.run(rpc)
                self.assertEqual(p.requests, EXPECTED[:count])

    def test_changed_bytes_after_verified_restore_still_fail(self):
        p = Peer()
        with self.assertRaisesRegex(ValueError, "not restored"):
            p.run(guard=lambda: "2"*64 if len(p.requests) == 4 else p.guard())
        self.assertEqual(p.requests, EXPECTED)

    def test_stale_heartbeat_wrong_pid_or_noncanonical_types_are_rejected(self):
        root = Path("/local/Lab")
        h = dict(pid=50, protocol=1, projectPath=str(root), isCompiling=False, isPlaying=False,
                 isUpdating=False, busyJobId=None, unityVersion=lab.VERSION, utcMs=10_000)
        lab.heartbeat(h, root, 50, 10_010)
        for delta in [dict(pid=51), dict(protocol=True), dict(projectPath="/other/Lab"),
                      dict(unityVersion="6000.5.9f1"), dict(isPlaying=True), dict(busyJobId="busy"),
                      dict(isCompiling=True), dict(isUpdating=True), dict(utcMs=5_010), dict(utcMs=11_011)]:
            with self.subTest(delta=delta), self.assertRaises(ValueError):
                lab.heartbeat(dict(h, **delta), root, 50, 10_010)

    def test_private_issuer_refuses_existing_destination_and_replaced_ticket(self):
        with tempfile.TemporaryDirectory() as td:
            base = Path(td).resolve()
            source = base/"pass97/flight99/Lab"
            source.mkdir(parents=True)
            out = base/"pass100/fresh"
            out.parent.mkdir()
            payload = {".mags-disposable": b"", ".mags-snap-geometry": b"static-north-pier-v1"}
            with patch.object(prepare, "source_files", return_value=payload):
                with self.assertRaises(ValueError):
                    prepare.prepare(source, base/"outside")
                result = prepare.prepare(source, out)
                with self.assertRaises(ValueError):
                    prepare.prepare(source, out)
            root = out/"Lab"
            issued = json.loads((root/prepare.ISSUED).read_bytes())
            self.assertEqual(issued, prepare.ticket(root, result["bridge"]))
            other = base/"pass100/other/Lab"
            other.mkdir(parents=True)
            self.assertNotEqual(issued, prepare.ticket(other, result["bridge"]))
            linked = root/"link"
            linked.symlink_to(root/prepare.ISSUED)
            with self.assertRaises(ValueError):
                prepare.read(linked)

    def test_unissued_or_linked_source_fails_before_connecting(self):
        with tempfile.TemporaryDirectory() as td:
            root = Path(td).resolve()/"pass100/not-issued/Lab"
            root.mkdir(parents=True)
            with self.assertRaises((ValueError, FileNotFoundError)):
                lab.run_inclusion(root, 50, lambda *args: self.fail("Unexpected invocation"))
            linked = root.parent/"alias"
            linked.symlink_to(root, target_is_directory=True)
            with self.assertRaises(ValueError):
                prepare.source_files(linked)


if __name__ == "__main__":
    unittest.main()
