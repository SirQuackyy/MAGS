"""Synthetic wire-v3 camera for save_as.py --case camera on macOS.

The camera connects only to the disposable child desktop's Unix socket. It
sends real, bounded BGRA packets with two distinct colors. No Unity process,
project assets, TCP listener or system input is involved.
"""
import os
from pathlib import Path
import re
import select
import socket
import stat
import struct
import sys
import time

from review_inputs import need

WIDTH, HEIGHT = 960, 540
PAYLOAD = WIDTH * HEIGHT * 4
PREFIX = 140  # Six header words, Scene source, motion ack, 76 bytes of axes.
SPLIT = PREFIX + PAYLOAD // 2
OPEN = dict(cameraNavigation=1, selectionAxes=1, previewSize="960x540")
HANDSHAKE = dict(width=WIDTH, height=HEIGHT, mode="camera", format="BGRA8", wire=3,
                 cameraNavigation=1, transformPreview=1, selectionAxes=1, idleThrottle=True, input=False)


def utc_ms():
    return time.time_ns() // 1_000_000


def packet(sequence, captured, resumed):
    header = struct.pack("<8Q", sequence, captured, 0, WIDTH, HEIGHT, PAYLOAD, 0, 0) + bytes(76)
    color = (158, 158, 24) if resumed else (204, 74, 35)
    bgra = bytes((*color, 255))
    # Match the disposable desktop's pre-conversion BGRA fingerprint.
    word = int.from_bytes(bgra, "little")
    fingerprint = 0
    for _ in range(PAYLOAD // 1028):
        fingerprint = (fingerprint * 31 ^ word) & ((1 << 64) - 1)
    return header + bgra * (WIDTH * HEIGHT), fingerprint


class Camera:
    def __init__(self):
        self.pid = None
        self.sock = None
        self.owner = None
        self.released = False
        self.frames = {}
        self.partial = None
        self.started = None
        self.tail = None
        self.resumed = None
        self.held_ms = 0
        self.controls = 0
        self.next_frame = 0
        self.polls = [0, 0]

    def open(self, args, epoch):
        owner = args.get("owner")
        need(self.sock is None and self.owner is None and self.pid and sys.platform == "darwin",
             "Unexpected camera open or reconnect")
        need(isinstance(owner, str) and re.fullmatch("[0-9a-f]{32}", owner)
             and args == dict(OPEN, owner=owner, editorEpoch=epoch), "Wrong socket owner, capability or epoch")
        directory = Path("/tmp") / f"mags-{owner}"
        endpoint = directory / "frames"
        folder, node = directory.lstat(), endpoint.lstat()
        need(stat.S_ISDIR(folder.st_mode) and stat.S_IMODE(folder.st_mode) == 0o700
             and stat.S_ISSOCK(node.st_mode) and folder.st_uid == node.st_uid == os.getuid(),
             "Not a private preview endpoint")
        self.sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.sock.settimeout(2)
        self.sock.connect(str(endpoint))
        # Darwin sys/un.h SOL_LOCAL / LOCAL_PEERPID. Never send the token to
        # another MAGS session, even if a fixture request was substituted.
        need(self.sock.getsockopt(0, 0x002) == self.pid, "Camera is not the launched desktop")
        self.sock.sendall(owner.encode("ascii"))
        self.owner = owner
        self.next_frame = time.monotonic() + .1
        return HANDSHAKE.copy()

    def close(self):
        if self.sock is not None:
            self.sock.close()
            self.sock = None

    def release(self, args, epoch):
        need(self.owner and not self.released and args == dict(owner=self.owner, editorEpoch=epoch),
             "Wrong camera close owner, epoch or duplicate release")
        self.close()
        self.released = True
        return dict(closed=True)

    def frame(self):
        seq = len(self.frames) + 1
        stamp = utc_ms()
        wire, fingerprint = packet(seq, stamp, self.resumed is not None)
        self.frames[seq] = (stamp, fingerprint)
        return wire

    def pause(self):
        need(self.sock is not None and len(self.frames) >= 2 and self.partial is None,
             "Save before authenticated frames or replayed save")
        wire = self.frame()
        self.partial = len(self.frames)
        self.sock.sendall(wire[:SPLIT])
        self.tail = wire[SPLIT:]
        self.started = time.monotonic()

    def status(self, recovery):
        if recovery:
            need(self.partial and self.resumed is None, "Unexpected camera recovery")
            self.resumed = time.monotonic()
        else:
            need(not self.partial or self.resumed is not None, "Poll during chooser hold")
            self.polls[int(self.resumed is not None)] += 1

    def tick(self):
        if self.sock is None:
            return
        now = time.monotonic()
        if select.select([self.sock], [], [], 0)[0]:
            data = self.sock.recv(4096)
            if not data:
                raise ConnectionError("Camera disconnected")
            need(set(data) <= {0, 32}, "Stale camera input")
            if self.tail and self.resumed is None and now - self.started >= .25:
                need(not any(data), "Controls were not neutral during Save As")
                self.controls += len(data)
        if self.tail:
            if self.resumed is None or now < self.resumed + .15:
                return
            self.held_ms = round((now - self.started) * 1000)
            self.sock.sendall(self.tail)
            self.tail = None
        if now >= self.next_frame:
            self.sock.sendall(self.frame())
            self.next_frame = now + .125

    def verify(self, rows, trace):
        need(self.partial and not self.tail and self.held_ms >= 12000 and self.controls > 20,
             "Missing mid-payload pause or neutral control evidence")
        need(min(self.polls) >= 1, "Missing ordinary status before or after the hold")
        need(re.findall(r"^MAGS_CAMERA (.*)$", trace, re.M) == ["stream=0 connected"],
             "Camera disconnected or opened more than once")
        need(re.findall(r"^MAGS_RESOLUTION (.*)$", trace, re.M) == ["0 960 540"],
             "Unexpected camera resolution")
        rx = [(int(n), int(stamp)) for n, stamp in re.findall(
            r"^MAGS_RX scene (\d+) (\d+) \d+ \d+ \d+$", trace, re.M)]
        pixels = [(int(n), int(value)) for n, value in re.findall(
            r"^MAGS_PIXELS 0 (\d+) 0 (\d+)$", trace, re.M)]
        sequences = [n for n, _ in rx]
        need(sequences == sorted(set(sequences)) and self.partial not in sequences
             and len([n for n in sequences if n < self.partial]) >= 2
             and len([n for n in sequences if n > self.partial]) >= 2,
             "Missing stream continuity or a stale partial frame was delivered")
        need(all(n in self.frames and self.frames[n][0] == stamp for n, stamp in rx)
             and pixels == [(n, self.frames[n][1]) for n in sequences],
             "Delivered bytes or capture timestamps differ from the synthetic camera")
        paints = {int(n) for n, age in re.findall(r"^MAGS_FRAME (\d+) (\d+) \d+$", trace, re.M)
                  if int(age) < 500}
        need(paints <= set(sequences) and any(n < self.partial for n in paints)
             and any(n > self.partial for n in paints), "Missing fresh GPUI Scene paint")
        for i, row in enumerate(rows):
            camera = row["camera"]
            seq = camera["sequence"]
            need(camera["stream"] == 0 and (seq < self.partial if i < 4 else seq > self.partial)
                 and seq in sequences and self.frames[seq][0] == camera["capture"]
                 and camera["held"] == (i == 3) and camera["navigable"] == (i != 3),
                 "Wrong owner, stale frame, or input enabled while paused")
        need(rows[-1]["camera"]["sequence"] > rows[-2]["camera"]["sequence"],
             "Scene did not keep advancing after cancellation")
        return dict(wire=3, stream=0, closedAfterFinish=self.released,
                    framesReceived=len(sequences), freshPaints=sorted(paints),
                    skippedSequence=self.partial, splitOffset=SPLIT, holdMs=self.held_ms,
                    neutralControls=self.controls, pollsBefore=self.polls[0], pollsAfter=self.polls[1])
