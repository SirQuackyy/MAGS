"""Exercise only the Save As fixture state machine. No application is launched."""
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import socket
import struct
import sys
import unittest
from unittest.mock import patch
import uuid

from chooser_camera import Camera, OPEN, PAYLOAD, PREFIX, SPLIT

from save_as import CASES, CHOOSER_SECONDS, COPY, EPOCH, POST_RECEIPT_SECONDS, SOURCE
from save_as import Peer, check_write_origin, verify


def request(ident, action, revision=7, timeout=None, **extra):
    write = action in ("save", "saveAs")
    args = dict(action=action, editorEpoch=EPOCH)
    if write:
        args.update(id="source-1" if revision == 7 else "copy-1",
                    expectedEpoch=EPOCH, revision=revision)
    args.update(extra)
    return dict(id=ident, protocol=1, command="editor_objects", args=args,
                timeoutMs=timeout if timeout is not None else (120000 if write else 2000))


def trace(case):
    identity = case == "identity"
    untitled = case == "untitled"
    keys = ("focus ctrl-1 ctrl-shift-s cmd-shift-s busy ctrl-shift-s held prompt "
            "ctrl-shift-s cmd-shift-s finish").split()
    if untitled:
        keys[2:4] = ["ctrl-s", "cmd-s"]
    lines = []
    for i, key in enumerate(keys[:3] if identity else keys):
        row = dict(i=i, step=key, panel="Scene", root=i < 8, field=i >= 8,
                   scene=COPY if i >= 5 else ("" if untitled else SOURCE),
                   id="copy-1" if i >= 5 else "source-1", revision=8 if i >= 5 else 7,
                   dirty=i < 5, busy=i == 4, cancelled=i == 3, stale=i >= 6)
        lines.append("MAGS_SAVE_AS " + json.dumps(row))
        if i in (2, 4, 5):
            action = "save" if untitled and i != 5 else "saveAs"
            elapsed = 6755 if i == 4 or i == 2 and case != "default" else 10
            lines.append(f'MAGS_RECEIPT "{action}" ok={"true" if i == 4 else "false"} ms={elapsed}')
    if identity:
        lines.append("MAGS_SAVE_LOST " + json.dumps(dict(
            connected=False, busy=False, cancelled=True, changed=True, revision=7, dirty=True)))
    return "\n".join(lines)


def replay(case):
    peer = Peer("fixture", case)
    peer.respond(dict(protocol=1, id="hello", command="ping"))
    peer.respond(request("initial", "snapshot"))
    source = trace(case)
    for i in range(1 if case == "identity" else 3):
        action = "save" if case == "untitled" and i < 2 else "saveAs"
        before = (3, 4, 6)[i]
        check_write_origin(peer, source.split(f'MAGS_SAVE_AS {{"i": {before},')[0])
        ident = f"write-{i}"
        reply, delay = peer.respond(request(ident, action, 8 if i == 2 else 7))
        if i == 0:
            if reply.get("error") != "Save cancelled" or reply["ok"]:
                raise AssertionError("Missing cancellation")
        elif i == 1:
            if reply["result"]["activeScene"] != COPY:
                raise AssertionError("Missing success")
        if delay:
            resume = peer.receipt_published(ident, 100 + delay)
            peer.heartbeat_published(resume)
            status, _ = peer.respond(request(f"check-{i}", "status"))
            if (status["result"]["epoch"] != EPOCH) != (case == "identity"):
                raise AssertionError("Wrong status epoch")
        if i == 1:
            peer.respond(request("refresh", "snapshot"))
    return peer, source


class SaveAs(unittest.TestCase):
    def test_all_cases_and_default_compatibility(self):
        for case in (c for c in CASES if c != "camera"):
            with self.subTest(case=case):
                peer, log = replay(case)
                self.assertEqual(len(verify(peer, log)), 3 if case == "identity" else 11)
                self.assertEqual(len(peer.recoveries), {"default": 0, "identity": 1}.get(case, 2))

    def test_delayed_receipt_and_heartbeat_are_independent(self):
        peer = Peer("fixture", "delayed")
        _, delay = peer.respond(request("save", "saveAs"))
        self.assertGreater(delay, 6)
        self.assertEqual(delay, CHOOSER_SECONDS)
        with self.assertRaises(ValueError):
            peer.heartbeat_published(100)
        resume = peer.receipt_published("save", 100)
        self.assertGreater(resume, 104)
        self.assertEqual(resume, 100 + POST_RECEIPT_SECONDS)
        with self.assertRaises(ValueError):
            peer.heartbeat_published(104.99)
        with self.assertRaises(ValueError):
            peer.respond(request("early", "status"))
        peer.heartbeat_published(resume)
        for action, timeout in [("snapshot", 2000), ("saveAs", 120000), ("status", 6000)]:
            with self.assertRaises(ValueError):
                peer.respond(request(f"bad-{action}", action, timeout=timeout))
        peer.respond(request("bounded", "status"))
        self.assertEqual(peer.recoveries[0]["heartbeatAfterMs"], 5250)

    def test_reject_replayed_or_untrusted_save(self):
        peer = Peer("fixture", "untitled")
        for bad in [request("a", "saveAs"), request("b", "save", timeout=6000),
                    request("c", "save", revision=8), request("d", "save", expectedEpoch="wrong"),
                    request("e", "save", editorEpoch="wrong"), request("f", "save", path="injected")]:
            with self.assertRaises(ValueError):
                peer.respond(bad)
        log = trace("untitled").split('MAGS_SAVE_AS {"i": 3,')[0]
        check_write_origin(peer, log)
        peer.respond(request("new", "save"))
        with self.assertRaises(ValueError):
            check_write_origin(peer, log)
        with self.assertRaises(ValueError):
            peer.respond(request("new", "save"))
        self.assertEqual(len(peer.saves), 1)

    def test_wrong_epoch_cannot_be_followed_by_another_request(self):
        peer, log = replay("identity")
        for action in ("status", "snapshot", "saveAs"):
            with self.assertRaises(ValueError):
                peer.respond(request("unexpected-" + action, action))
        for field in ("connected", "busy", "cancelled", "changed", "revision", "dirty"):
            lines = log.splitlines()
            result = json.loads(lines[-1].removeprefix("MAGS_SAVE_LOST "))
            result[field] = not result[field]
            lines[-1] = "MAGS_SAVE_LOST " + json.dumps(result)
            with self.assertRaises(ValueError):
                verify(peer, "\n".join(lines))

    def test_wrong_receipts_focus_and_stale_results_fail(self):
        peer, log = replay("delayed")
        for bad in [log.replace("ms=6755", "ms=10", 1),
                    log.replace('"cancelled": true', '"cancelled": false'),
                    log.replace('"stale": true', '"stale": false'),
                    log.replace('"field": true', '"field": false', 1),
                    log.replace('"busy": true', '"busy": false'),
                    log.replace(COPY, SOURCE, 1),
                    log + '\nMAGS_RECEIPT "saveAs" ok=false ms=6600',
                    log + "\nMAGS_INPUT_TIMEOUT 5"]:
            with self.assertRaises(ValueError):
                verify(peer, bad)
        peer.recoveries.pop()
        with self.assertRaises(ValueError):
            verify(peer, log)


def camera_trace(camera):
    lines = ["MAGS_CAMERA stream=0 connected", "MAGS_RESOLUTION 0 960 540"]
    for seq, (stamp, fingerprint) in camera.frames.items():
        if seq == camera.partial:
            continue
        lines.extend([f"MAGS_PIXELS 0 {seq} 0 {fingerprint}",
                      f"MAGS_RX scene {seq} {stamp} {stamp + 10} 400 0",
                      f"MAGS_FRAME {seq} 25 {stamp + 25}"])
    for i, (step, seq) in enumerate(zip(
            ["focus", "ctrl-1", "ctrl-shift-s", "busy", "resumed", "finish"],
            [2, 2, 3, 3, 5, 6], strict=True)):
        row = dict(i=i, step=step, panel="Scene", root=True, field=False,
                   scene=SOURCE, id="source-1", revision=7, dirty=True, busy=i == 3,
                   cancelled=i >= 4, stale=False, camera=dict(stream=0, sequence=seq,
                   capture=camera.frames[seq][0], held=i == 3, navigable=i != 3))
        lines.append("MAGS_SAVE_AS " + json.dumps(row))
        if i == 3:
            lines.append('MAGS_RECEIPT "saveAs" ok=false ms=6755')
    return "\n".join(lines)


class CameraSaveAs(unittest.TestCase):
    @unittest.skipUnless(sys.platform == "darwin", "Darwin LOCAL_PEERPID")
    def test_token_sent_only_to_private_fixture_process(self):
        owner = uuid.uuid4().hex
        args = dict(OPEN, owner=owner, editorEpoch=EPOCH)
        folder = Path("/tmp") / f"mags-{owner}"
        folder.mkdir(mode=0o700)
        self.addCleanup(folder.rmdir)
        node = folder / "frames"
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as listener:
            listener.bind(str(node))
            self.addCleanup(node.unlink)
            listener.listen(1)
            listener.settimeout(2)
            for pid in [os.getpid() + 1, os.getpid()]:
                camera = Camera()
                camera.pid = pid
                with self.assertRaises(ValueError):
                    camera.open(dict(args, owner="../other"), EPOCH)
                with self.assertRaises(ValueError):
                    camera.open(dict(args, editorEpoch="other"), EPOCH)
                try:
                    if pid == os.getpid():
                        self.assertEqual(camera.open(args, EPOCH)["wire"], 3)
                        with self.assertRaises(ValueError):
                            camera.open(args, EPOCH)
                    else:
                        with self.assertRaises(ValueError):
                            camera.open(args, EPOCH)
                finally:
                    camera.close()
                with listener.accept()[0] as client:
                    client.settimeout(2)
                    self.assertEqual(client.recv(32), owner.encode() if pid == os.getpid() else b"")

    @patch("chooser_camera.time")
    def test_binary_pause_resume_and_fail_closed_evidence(self, clock):
        peer = Peer("fixture", "camera")
        camera = peer.camera
        hello, _ = peer.respond(dict(protocol=1, id="hello", command="ping"))
        self.assertIn("viewport_open", hello["result"]["commands"])
        peer.respond(request("initial", "snapshot"))
        peer.respond(request("poll", "status", timeout=6000))
        fixture, client = socket.socketpair()
        fixture.settimeout(2)
        client.settimeout(2)
        camera.sock = fixture
        camera.owner = uuid.uuid4().hex
        size = PREFIX + PAYLOAD

        def tick(at):
            clock.monotonic.return_value = at
            clock.time_ns.return_value = round(at * 1e9)
            camera.tick()

        def read(count):
            data = bytearray()
            while len(data) < count:
                chunk = client.recv(min(131072, count - len(data)))
                self.assertTrue(chunk)
                data.extend(chunk)
            return data

        with fixture, client, ThreadPoolExecutor(max_workers=1) as pool:
            for seq in range(1, 4):
                data = pool.submit(read, size)
                tick(10 + seq)
                wire = data.result(3)
                self.assertEqual(struct.unpack_from("<8Q", wire),
                                 (seq, 1000 * (10 + seq), 0, 960, 540, PAYLOAD, 0, 0))
                self.assertEqual(wire[64:PREFIX], bytes(76))
            prefix = pool.submit(read, SPLIT)
            response, delay = peer.respond(request("write", "saveAs"))
            self.assertEqual((response["error"], delay), ("Save cancelled", CHOOSER_SECONDS))
            prefix = prefix.result(3)
            self.assertEqual(struct.unpack_from("<Q", prefix)[0], 4)
            client.sendall(bytes(50))
            tick(14)
            self.assertIsNotNone(camera.tail)
            for bad in [request("repeat", "saveAs"), request("early", "status"),
                        dict(protocol=1, id="close", command="viewport_close", args={})]:
                with self.assertRaises(ValueError):
                    peer.respond(bad)
            fresh = peer.receipt_published("write", 13 + delay)
            peer.heartbeat_published(fresh)
            tick(fresh)
            self.assertIsNotNone(camera.tail)
            peer.respond(request("recovery", "status"))
            data = pool.submit(read, size - SPLIT + size)
            tick(fresh + .2)
            pair = prefix + data.result(3)
            self.assertEqual(pair[PREFIX:size], wire[PREFIX:])
            self.assertEqual(struct.unpack_from("<Q", pair, size)[0], 5)
            self.assertNotEqual(pair[size + PREFIX:], wire[PREFIX:])
            data = pool.submit(read, size)
            tick(fresh + .7)
            self.assertEqual(struct.unpack_from("<Q", data.result(3))[0], 6)
            peer.respond(request("continued", "status", timeout=6000))
            with self.assertRaises(ValueError):
                peer.respond(request("replay", "saveAs"))
        log = camera_trace(camera)
        self.assertEqual(len(verify(peer, log)), 6)
        self.assertEqual(peer.camera_evidence["skippedSequence"], 4)
        self.assertEqual(peer.camera_evidence["holdMs"], 12200)
        for bad in [log + "\nMAGS_CAMERA stream=1 connected",
                    log + "\nMAGS_RX scene 4 10000 12000 400 0",
                    log.replace("MAGS_PIXELS 0 5 0 ", "MAGS_PIXELS 0 5 0 9"),
                    log.replace("MAGS_FRAME", "REMOVED"),
                    log.replace('"navigable": false', '"navigable": true'),
                    log.replace('"cancelled": true', '"cancelled": false'),
                    log + '\nMAGS_RECEIPT "saveAs" ok=false ms=6755']:
            with self.assertRaises(ValueError):
                verify(peer, bad)
        camera.polls[1] = 0
        with self.assertRaises(ValueError):
            verify(peer, log)
        camera.polls[1] = 1
        close = dict(protocol=1, command="viewport_close", timeoutMs=6000,
                     args=dict(owner=camera.owner, editorEpoch=EPOCH))
        for i, (bad, prior) in enumerate([
                (close, log.rsplit("MAGS_SAVE_AS ", 1)[0]),
                (close, log.replace("MAGS_FRAME", "REMOVED")),
                (dict(close, args=dict(close["args"], owner="someone-else")), log),
                (dict(close, args=dict(close["args"], editorEpoch="changed")), log),
                (dict(close, timeoutMs=2000), log),
        ]):
            with self.assertRaises(ValueError):
                peer.respond(dict(bad, id=f"denied-{i}"), trace=prior)
            self.assertFalse(camera.released)
        camera.close()  # EOF may be observed before the mailbox release.
        reply, delay = peer.respond(dict(close, id="shutdown"), trace=log)
        self.assertEqual((reply["result"], delay), ({"closed": True}, 0))
        self.assertEqual(len(verify(peer, log)), 6)
        self.assertTrue(peer.camera_evidence["closedAfterFinish"])
        for late in (dict(close, id="again"), request("late-write", "saveAs")):
            with self.assertRaises(ValueError):
                peer.respond(late, trace=log)


if __name__ == "__main__":
    unittest.main()
