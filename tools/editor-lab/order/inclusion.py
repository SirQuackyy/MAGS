"""Strict, offline scene-inclusion peer for the opt-in Build Profiles replay."""

import json

LOCATE_PATHS = ("Assets/Start.unity", "Assets/Off.unity", "Assets/Other/North Pier.unity",
                "Assets/Storage.unity", "Assets/Other.unity", "Assets/North Pier.unity", "Assets/Harbour.unity")
PATHS = ("Assets/North Pier.unity", "Assets/MagsDisabled.unity", "Assets/Harbour.unity")
CHECK, CHANGE = "build_preflight", "build_scene_order"


def require(ok, message):
    if not ok:
        raise ValueError(message)


class InclusionPeer:
    def __init__(self, stale, locate=False):
        require(not (stale and locate), "Conflicting inclusion fixtures")
        self.locate = locate
        self.case = "locate-active" if locate else "inclusion-stale" if stale else "inclusion"
        self.slot = 5 if locate else 1
        self.stale = stale
        self.enabled = False
        self.operations = []
        if locate:
            self.steps = ("check-player build-show-active order-active-slot order-cancel order-active-slot "
                          "order-apply build-summary build-show-active build-all-scenes order-active-slot "
                          "order-apply build-summary finish").split()
            return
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
                            slot=self.slot, enabled=not self.enabled, guid=f"{self.slot+1:032x}")
            require(type(args.get("slot")) is int and type(args.get("enabled")) is bool,
                    "Noncanonical slot or inclusion bit")
            count = [i + 1 for i, step in enumerate(self.steps) if step == "order-apply"][int(self.enabled)]
            self.check_trace(lines, count)
        require(args == expected, "Wrong target, action, slot, GUID or inclusion stamp")
        if command == CHANGE:
            self.enabled = not self.enabled
        self.operations.append(command)
        always = {0, 2, 6} if self.locate else {0, 2}
        rows = [dict(slot=i, path=path, found=True, dirty=False, guid=f"{i+1:032x}",
                     enabled=i in always or (i == self.slot and self.enabled))
                for i, path in enumerate(LOCATE_PATHS if self.locate else PATHS)]
        # The authoritative read observes replacement metadata at another slot.
        # Enabled scene paths, build indices and checked count remain identical.
        contradictory = self.stale and received == 2
        if contradictory:
            rows[2]["guid"] = f"{5:032x}"
        active = [r for r in rows if r["enabled"]]
        stamp = "e" if contradictory else "d" if self.enabled else "c"
        return dict(schema=1, target="macos", epoch="profiles", module=True, host=True, disabled=len(rows)-len(active),
                    orderStamp=("b" if self.enabled else "a") * 64,
                    sceneInventory=dict(schema=1, stamp=stamp * 64, blocked=None, slots=rows),
                    scenes=[dict(index=i, path=r["path"], found=True, dirty=False) for i, r in enumerate(active)])

    def check_trace(self, lines, count):
        trace = [line for line in lines if line.startswith("MAGS_ORDER ")]
        require(not any(line.startswith("MAGS_ORDER_FAILED") for line in lines)
                and trace == [f"MAGS_ORDER {i} {step}" for i, step in enumerate(self.steps[:count])],
                "Missing review, out-of-order click or unconfirmed input")

        focus = [line for line in lines if line.startswith("MAGS_ORDER_LOCATION")]
        expected = [dict(step=i, allSlots=all_slots, page=page, slot=5, index=index, summary=i == 12)
                    for i, all_slots, page, index in ((2, True, 1, None), (8, False, 0, 2),
                                                     (9, True, 1, 2), (12, False, 0, None))
                    if self.locate and i < count]
        require(len(focus) == len(expected), "Missing or duplicate active scene observation")
        for marker, wanted in zip(focus, expected):
            def unique(pairs):
                require(len(pairs) == len(dict(pairs)), "Duplicate location evidence")
                return dict(pairs)
            step = wanted["step"]
            require(marker.startswith("MAGS_ORDER_LOCATION ") and
                    json.dumps(json.loads(marker.removeprefix("MAGS_ORDER_LOCATION "), object_pairs_hook=unique),
                               sort_keys=True) == json.dumps(wanted, sort_keys=True) and
                    lines.index(trace[step-1]) < lines.index(marker) < lines.index(trace[step]),
                    "Wrong active slot, list, build index or timing")

    def verify(self, lines):
        self.check_trace(lines, len(self.steps))
        outcomes = [s for s in lines if s.startswith("MAGS_INCLUSION ")]
        require(outcomes == ["MAGS_INCLUSION verified=" + ("false" if self.stale else "true")],
                "Missing exact readback outcome")
        expected = [CHECK, CHANGE, CHECK] if self.stale else [CHECK, CHANGE, CHECK, CHANGE, CHECK]
        require(self.operations == expected and self.enabled == self.stale,
                "Unexpected writes, retries or rollback")
        report = dict(issued=self.operations, restored=not self.stale, source="native GPUI with synthetic scene inventory",
                      unconfirmed=self.stale, changes=expected.count(CHANGE), checkedInputs=len(self.steps), automaticRetries=0)
        if self.locate:
            report.update(physicalSlot=5, temporaryBuildIndex=2, exactActivePath=LOCATE_PATHS[5],
                          physicalPage=1, enabledPage=0)
        return report


def acknowledge(root, pid, token, case, peer, lines):
    """Publish exactly one receipt after the reviewed, PID-scoped PNG has completed."""
    import hashlib
    import os
    import re
    import struct

    require(type(pid) is int and pid > 1 and re.fullmatch("[0-9a-f]{32}", token)
            and case == peer.case
            and peer.operations == [CHECK] and not peer.enabled,
            "Capture outside the reviewed inclusion state")
    cancel = peer.steps.index("order-cancel")
    peer.check_trace(lines, cancel + 1)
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
        stream.write(f"{pid}:{cancel}:{case}:{token}")
    try:
        os.link(tmp, ack)
    finally:
        tmp.unlink()
    return hashlib.sha256(data).hexdigest()


def captured_trace(lines, token, confirmed, peer=None):
    acks = [i for i, line in enumerate(lines) if line.startswith("MAGS_ORDER_CAPTURED")]
    if token is None:
        require(not acks and confirmed is None, "Unsolicited review receipt")
        return
    cancel = peer.steps.index("order-cancel") if peer else 4
    next_step = peer.steps[cancel+1] if peer else "order-second-slot"
    require(confirmed and len(acks) == 1 and lines[acks[0]] == f"MAGS_ORDER_CAPTURED {cancel} order-cancel"
            and lines.index(f"MAGS_ORDER {cancel} order-cancel") < acks[0] < lines.index(f"MAGS_ORDER {cancel+1} {next_step}")
            and all(token not in line for line in lines), "Missing, stale or repeated review capture")
