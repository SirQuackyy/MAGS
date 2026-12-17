"""Strict, offline scene-inclusion peer for the opt-in Build Profiles replay."""

PATHS = ("Assets/North Pier.unity", "Assets/MagsDisabled.unity", "Assets/Harbour.unity")
CHECK, CHANGE = "build_preflight", "build_scene_order"


def require(ok, message):
    if not ok:
        raise ValueError(message)


class InclusionPeer:
    def __init__(self, stale):
        self.stale = stale
        self.enabled = False
        self.operations = []
        self.steps = "check-player build-scenes build-all-scenes order-second-slot order-cancel order-second-slot order-apply".split()
        if not stale:
            self.steps.extend(["order-second-slot", "order-apply", "build-enabled-only"])
        self.steps.append("finish")

    def respond(self, command, args, lines):
        received = len(self.operations)
        stream = [CHECK, CHANGE, CHECK] if self.stale else [CHECK, CHANGE, CHECK, CHANGE, CHECK]
        require(received < len(stream) and command == stream[received], "Missing recheck, duplicate write or unexpected command")
        expected = dict(editorEpoch="profiles", target="macos")
        if command == CHANGE:
            expected.update(op="setEnabled", stamp=("d" if self.enabled else "c") * 64,
                            slot=1, enabled=not self.enabled, guid=f"{2:032x}")
            require(type(args.get("slot")) is int and type(args.get("enabled")) is bool,
                    "Noncanonical slot or inclusion bit")
            count = 7 if received == 1 else 9
            self.check_trace(lines, count)
        require(args == expected, "Wrong target, action, slot, GUID or inclusion stamp")
        if command == CHANGE:
            self.enabled = not self.enabled
        self.operations.append(command)
        rows = [dict(slot=i, path=path, found=True, dirty=False, guid=f"{i+1:032x}", enabled=i != 1 or self.enabled)
                for i, path in enumerate(PATHS)]
        # The authoritative read observes replacement metadata at another slot.
        # Enabled scene paths, build indices and checked count remain identical.
        contradictory = self.stale and received == 2
        if contradictory:
            rows[2]["guid"] = f"{5:032x}"
        active = [r for r in rows if r["enabled"]]
        stamp = "e" if contradictory else "d" if self.enabled else "c"
        return dict(schema=1, target="macos", epoch="profiles", module=True, host=True, disabled=3-len(active),
                    orderStamp=("b" if self.enabled else "a") * 64,
                    sceneInventory=dict(schema=1, stamp=stamp * 64, blocked=None, slots=rows),
                    scenes=[dict(index=i, path=r["path"], found=True, dirty=False) for i, r in enumerate(active)])

    def check_trace(self, lines, count):
        trace = [line for line in lines if line.startswith("MAGS_ORDER ")]
        require(not any(line.startswith("MAGS_ORDER_FAILED") for line in lines)
                and trace == [f"MAGS_ORDER {i} {step}" for i, step in enumerate(self.steps[:count])],
                "Missing review, out-of-order click or unconfirmed input")

    def verify(self, lines):
        self.check_trace(lines, len(self.steps))
        outcomes = [s for s in lines if s.startswith("MAGS_INCLUSION ")]
        require(outcomes == ["MAGS_INCLUSION verified=" + ("false" if self.stale else "true")],
                "Missing exact readback outcome")
        expected = [CHECK, CHANGE, CHECK] if self.stale else [CHECK, CHANGE, CHECK, CHANGE, CHECK]
        require(self.operations == expected and self.enabled == self.stale,
                "Unexpected writes, retries or rollback")
        return dict(issued=self.operations, restored=not self.stale, source="native GPUI with synthetic scene inventory",
                    unconfirmed=self.stale, changes=expected.count(CHANGE), checkedInputs=len(self.steps), automaticRetries=0)


def acknowledge(root, pid, token, case, peer, lines):
    """Publish exactly one receipt after the reviewed, PID-scoped PNG has completed."""
    import hashlib
    import os
    import re
    import struct

    require(type(pid) is int and pid > 1 and re.fullmatch("[0-9a-f]{32}", token)
            and case == ("inclusion-stale" if peer.stale else "inclusion")
            and peer.operations == [CHECK] and not peer.enabled,
            "Capture outside the reviewed inclusion state")
    peer.check_trace(lines, 5)
    image = root.parent / "order.png"
    require(image.is_file() and image.resolve(strict=True) == image and 32 < image.stat().st_size <= 32 << 20,
            "Missing, linked or oversized capture")
    data = image.read_bytes()
    require(data.startswith(b"\x89PNG\r\n\x1a\n") and data[12:16] == b"IHDR"
            and min(struct.unpack(">II", data[16:24])) >= 300 and data[-8:-4] == b"IEND",
            "Incomplete or incorrect capture")
    ack = root / "Library/order-review.ack"
    require(ack.parent.resolve(strict=True) == ack.parent, "Linked fixture directory")
    tmp = ack.with_suffix(".tmp")
    with tmp.open("x") as stream:
        stream.write(f"{pid}:4:{case}:{token}")
    try:
        os.link(tmp, ack)
    finally:
        tmp.unlink()
    return hashlib.sha256(data).hexdigest()


def captured_trace(lines, token, confirmed):
    acks = [i for i, line in enumerate(lines) if line.startswith("MAGS_ORDER_CAPTURED")]
    if token is None:
        require(not acks and confirmed is None, "Unsolicited review receipt")
        return
    require(confirmed and len(acks) == 1 and lines[acks[0]] == "MAGS_ORDER_CAPTURED 4 order-cancel"
            and lines.index("MAGS_ORDER 4 order-cancel") < acks[0] < lines.index("MAGS_ORDER 5 order-second-slot")
            and all(token not in line for line in lines), "Missing, stale or repeated review capture")
