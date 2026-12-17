"""Drive the real Inspector layer picker in GPUI against a synthetic protocol-1 peer.

    python3 -Bu tools/editor-lab/inspector_layers.py NEW_OUT --binary DEBUG_STUDIO --hold-ms 1600

No project or Unity executable is accepted. A single write changes only an in-memory row.
"""
import argparse
import json
from pathlib import Path
import re

from inspector_enum import (EPOCH, KEY, Peer, SOURCE, STEPS as ENUM, ReplayInterrupted,
                            events, guard_stop, run_peer, same)
from review_inputs import need

BEFORE = -2147483647
AFTER = -2147483615
STEPS = ENUM.copy()
STEPS[3:6] = ["toggle-on", "toggle-off", "toggle-again"]
STEPS[8] = "race-toggle"
STEPS[14] = "fresh-toggle"


def names(revision):
    result = [""] * 32
    result[0] = "Default"
    result[5] = "UI" if revision == 1 else "Overlay"
    return result


def expected():
    rows = []
    for i, step in enumerate(STEPS):
        rev = 1 if i < 10 else 2 if i < 16 else 3
        expanded = 2 <= i <= 9 or 13 <= i <= 16
        raw = "0, 31" if i in (3, 5, 8, 14) else "0, 5, 31" if i in (4, 6, 9, 10, 11, 15) else None
        rows.append(dict(i=i, step=step, revision=rev, dirty=i == 16, text=raw,
                         stale=i in (10, 11), refused=i == 11, expanded=expanded,
                         click=i in (1, 2, 3, 4, 5, 7, 8, 12, 13, 14), confirmed=i == 16,
                         focus="field" if raw else "pane", value=(AFTER if rev == 3 else BEFORE) if expanded else None,
                         options=names(rev)[5] if expanded else None))
    return rows


class LayerPeer(Peer):
    marker_name = ".mags-layer-fixture"
    expected = staticmethod(expected)
    after = AFTER

    def reviewed_set(self, ref):
        return dict(**ref, op="set", path="m_CullingMask", kind="LayerMask",
                    value=AFTER, previousMask=BEFORE, layerTable=names(2), signature="2" * 64)

    def __init__(self, out):
        super().__init__(out)
        self.marker = self.root / self.marker_name
        with self.marker.open("x") as file:
            file.write(self.nonce)
        self.handshake = False

    def isolated(self):
        super().isolated()
        need(self.marker.resolve(strict=True) == self.marker and self.marker.read_text() == self.nonce,
             "Bit-mask lab challenge changed")

    def state(self, expanded=False, snapshot=False):
        state = super().state(snapshot=snapshot)
        state["layerFixture"] = True
        panel = state["inspector"]
        panel["components"][0].update(name="Camera", type="UnityEngine.Camera")
        if expanded:
            table = names(self.revision)
            value = AFTER if self.revision == 3 else BEFORE
            mask = dict(path="m_CullingMask", label="Culling Mask", kind="summary", depth=0, editable=False,
                        value="LayerMask", reason="Use the Unity Inspector for this field.", displayValues=[value],
                        layerTable=table, layerMaskEdit=1,
                        layerNames=[name for bit, name in enumerate(table) if value & (1 << bit)])
            old = dict(path="legacyMask", label="Legacy mask", kind="summary", value="LayerMask",
                       depth=0, editable=False, displayValues=[-1], reason="Use the Unity Inspector for this field.")
            panel["detail"] = dict(page=0, pages=1, key=KEY, properties=[mask, old])
        return state

    def request(self, req, log):
        self.isolated()
        need(req["id"] not in self.seen and req["role"] == "studio" and same(req["protocol"], 1),
             "Duplicate request, wrong role or protocol")
        self.seen.add(req["id"])
        args = req["args"]
        if req["command"] == "ping":
            need(args == {} and not self.handshake, "Unexpected second attach")
            self.handshake = True
            return dict(**self.identity, epoch=EPOCH, commands=["ping", "editor_objects"])
        need(self.handshake and req["command"] == "editor_objects" and req["timeoutMs"] == 6000,
             "Unexpected Editor command")
        if same(args, dict(action="snapshot", editorEpoch=EPOCH)):
            need(not self.snapshots, "Unexpected second snapshot")
            self.snapshots += 1
            return self.state(snapshot=True)
        need(self.snapshots == 1, "Missing snapshot")
        rows = events(log)
        if same(args, dict(action="status", editorEpoch=EPOCH, componentOverview=True)):
            if self.revision == 1 and rows and rows[-1].get("step") == "race":
                need(self.reads == [1] and same(rows, self.expected()[:10]), "No visible open mask draft")
                self.revision = 2
            return self.state()
        ref = dict(action="inspect", id=SOURCE, key=KEY, page=0, propertyPage=0,
                   revision=self.revision, editorEpoch=EPOCH)
        if same(args, dict(**ref, op="read")):
            need(self.revision in (1, 2) and self.reads == list(range(1, self.revision))
                 and same(rows, self.expected()[:2 if self.revision == 1 else 13]),
                 "Repeated read or wrong foreground selection")
            self.reads.append(self.revision)
            return self.state(expanded=True)
        need(self.revision == 2 and self.reads == [1, 2] and not self.sets and same(rows, self.expected()[:16])
             and same(args, self.reviewed_set(ref)),
             "Unreviewed write, stale bit map, wrong high bit or missing identity")
        self.sets.append(self.after)
        self.revision = 3
        return dict(self.state(expanded=True), componentEdited=True)


def interrupted_prefix(peer, log, rows):
    stop = guard_stop(log)
    if not stop:
        return
    step, reason = stop
    plan = peer.expected()
    n = len(rows)
    # A failed guard may also follow a bad edit. Only classify it as an
    # isolated input interruption when *all* earlier evidence is exact.
    need(n < len(plan) and plan[n]["step"] == step and same(rows, plan[:n]),
         "Wrong mask observation before input interruption")
    reads = [value for count, value in ((2, 1), (13, 2)) if n >= count]
    writes = [peer.after] if n >= 16 else []
    need(peer.handshake and peer.snapshots == 1 and same(peer.reads, reads)
         and same(peer.sets, writes) and same(peer.revision, plan[n]["revision"]),
         "Unexpected mask peer state at input interruption")
    markers = [s for s in log.splitlines() if s.startswith("MAGS_")][:-1]
    order = []
    for i in range(n):
        order.append("row")
        if i + 1 in (2, 13, 16):
            order.append("receipt")
    observed = ["row" if line.startswith("MAGS_ENUM ") else
                "receipt" if re.fullmatch(r'MAGS_RECEIPT "inspect" ok=true ms=[0-9]+', line) else
                "unknown" for line in markers]
    need(observed == order, "Unexpected mask receipts at input interruption")
    raise ReplayInterrupted(f"Inspector replay interrupted before {step} ({reason}). "
                            f"{n}/{len(plan)} observations matched, {len(reads)} reads, "
                            f"{len(writes)} accepted write{'s' if len(writes) != 1 else ''}. No complete proof.")


def verify(peer, log):
    peer.isolated()
    rows = events(log)
    interrupted_prefix(peer, log, rows)
    need(peer.handshake and peer.snapshots == 1 and peer.reads == [1, 2] and peer.sets == [peer.after] and
         peer.revision == 3 and same(rows, peer.expected()), "Missing, repeated or incorrect mask edit proof")
    markers = [line for line in log.splitlines() if line.startswith(("MAGS_ENUM", "MAGS_RECEIPT "))]
    need(len(markers) == 21 and markers[-1] == "MAGS_ENUM_DONE" and
         all(re.fullmatch(r'MAGS_RECEIPT "inspect" ok=true ms=\d+', markers[i]) for i in (2, 14, 18)),
         "Missing or reordered mask receipts")
    return rows


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--hold-ms", type=int, default=0)
    args = parser.parse_args()
    run_peer(args.out, args.binary, args.hold_ms, LayerPeer, verify, attached=False, layers=True)
