"""Exercise paged script collections using GPUI and a disposable, in-memory peer.

    python3 -Bu tools/editor-lab/inspector_element.py NEW_OUT --binary DEBUG_STUDIO --hold-ms 2400

The peer reorders two off-page values while the original draft is open. Its
only write accepts the fresh draft on item 13 of the second Mixer. No Editor,
project, Codex or other service is involved.
"""
import argparse
from pathlib import Path
import re

from inspector_enum import EPOCH, SOURCE, Peer, events, run_peer, same
from review_inputs import need

STEPS = ("ctrl-3 page open browse next edit invalid invalid-enter correct race stale-apply dismiss "
         "page-again open-again browse-again next-again edit-again replace preview apply finish back returned").split()
CAPTURE = ("edit", "dismiss", "preview", "finish")
KEY = EPOCH + ".mixer-b"
STATUS = dict(action="status", editorEpoch=EPOCH, componentOverview=True)
READS = ("page", "open", "browse", "next", "page-again", "open-again", "browse-again", "next-again", "back")
RECEIPTS = (*READS, "apply")


def route(rev):
    return dict(signature=str(rev)*64, sourcePage=0, index=1, trail=[])


def grant(rev):
    return dict(version=1, parent="gains", slot=10, count=14, kind="float",
                digest="abc"[rev-1]*64, key=KEY)


def read(step):
    rev = 3 if step == "back" else 2 if step.endswith("-again") else 1
    base = step.removesuffix("-again")
    req = dict(action="inspect", op="read", page=1, revision=rev, id=SOURCE, editorEpoch=EPOCH)
    if base != "page":
        req.update(key=KEY, propertyPage=int(base == "next"))
    if base in ("browse", "next"):
        req.update(nested=route(rev))
    return req


def write():
    return dict(read("next-again"), op="setElement", signature="2"*64, path="gains.Array.data[13]",
                value=-4.75, kind="float", elementIndex=13, elementEdit=grant(2))


def expected():
    trace = []
    for i, step in enumerate(STEPS):
        rev = 1 if i <= 9 else 2 if i <= 19 else 3
        opened = 3 <= i <= 9 or i >= 14
        nested = 4 <= i <= 9 or 15 <= i <= 21
        second = 5 <= i <= 9 or 16 <= i <= 21
        text = ("13.25" if i in (6, 17) else "NaN" if i in (7, 8) else "27.25" if 9 <= i <= 11
                else "-4.75" if i in (18, 19) else None)
        trace.append(dict(step=step, revision=rev, dirty=rev == 3, page=int(2 <= i <= 9 or i >= 13),
                          key=KEY if opened else None, index=13 if second else 1 if nested else None,
                          source="gains" if nested else None, items=14 if nested else None,
                          propertyPage=int(second) if opened else None,
                          digest=grant(rev)["digest"] if nested else None,
                          value=(-4.75 if rev == 3 else 13.25) if second else None,
                          stale=i in (10, 11), focus="field" if text is not None else "pane",
                          click=1 <= i <= 5 or 12 <= i <= 16 or i == 21, text=text,
                          error="Enter a finite number." if i == 8 else
                          "Collection changed. Cancel and reopen this item." if i == 11 else None))
    return trace


class ElementPeer(Peer):
    def __init__(self, out):
        super().__init__(out)
        self.marker = self.root / ".mags-element-fixture"
        with self.marker.open("x") as marker:
            marker.write(self.nonce)
        self.handshake = False
        self.values = [i + .25 for i in range(14)]
        self.twin = list(self.values)

    def isolated(self):
        super().isolated()
        need(self.marker.resolve(strict=True) == self.marker and self.marker.stat().st_nlink == 1
             and self.marker.read_text() == self.nonce, "Collection fixture challenge changed")

    def state(self, snapshot=False, req=None):
        state = super().state(snapshot=snapshot)
        rev = self.revision
        state.update(elementFixture=True, inspectorStamp=str(rev)*32)
        state["selection"]["dirty"] = rev == 3

        def row(key, name, ty, **kwargs):
            return dict(key=key, type=ty, name=name, hidden=False, missing=False, enabled=True,
                        toggleable=False, removable=False, **kwargs)

        slots = [row(EPOCH + ".transform", "Transform", "UnityEngine.Transform")]
        slots += [row(f"{EPOCH}.box{i}", "Box Collider", "UnityEngine.BoxCollider") for i in range(7)]
        slots += [row(EPOCH + ".mixer-" + suffix, "Mixer", "Studio.Mixer",
                      scriptAssembly="Assembly-CSharp") for suffix in ("a", "b")]
        panel = state["inspector"]
        panel.update(page=int(req is not None), pages=2, count=len(slots),
                     components=slots[8:] if req is not None else slots[:8])
        if req is None or "key" not in req:
            return state
        if "nested" not in req:
            panel["detail"] = dict(page=0, pages=1, key=KEY, properties=[
                dict(path="m_Script", label="Script", depth=0, kind="reference", editable=False,
                     value="Mixer", reason="Change scripts in Unity."),
                dict(path="gains", label="Gains", depth=0, kind="array", editable=False,
                     value="14 items", browseChildren=True, reason="Browse nested fields.")])
            return state
        page = req["propertyPage"]
        values = [dict(path=f"gains.Array.data[{i}]", label=f"[{i}] Element {i}", depth=1,
                       kind="float", editable=False, elementIndex=i, value=self.values[i])
                  for i in range(12*page, min(12*page + 12, 14))]
        panel["detail"] = dict(key=KEY, nested=route(rev), elementEdit=grant(rev), page=page, pages=2,
                               parentPath="gains", elementCount=14, truncated=False, properties=values)
        if req["op"] == "setElement":
            state["componentEdited"] = True
        return state

    def request(self, req, log):
        self.isolated()
        need(req["id"] not in self.seen and req["role"] == "studio" and same(req["protocol"], 1),
             "Wrong role, repeated request or incompatible protocol")
        self.seen.add(req["id"])
        args = req["args"]
        if req["command"] == "ping":
            need(not self.handshake and args == {}, "Unexpected handshake")
            self.handshake = True
            return dict(**self.identity, epoch=EPOCH, commands=["ping", "editor_objects"])
        need(self.handshake and req["command"] == "editor_objects" and req["timeoutMs"] == 6000,
             "Unexpected operation")
        if same(args, dict(action="snapshot", editorEpoch=EPOCH)):
            need(self.snapshots == 0, "Unexpected reconnect")
            self.snapshots += 1
            return self.state(snapshot=True)
        need(self.snapshots == 1, "Missing first snapshot")
        rows = events(log)

        def through(step):
            return same(rows, expected()[:STEPS.index(step)+1])

        if same(args, STATUS):
            if self.revision == 1 and rows and rows[-1]["step"] == "race":
                need(len(self.reads) == 4 and through("race"), "Draft was not active when the list changed")
                self.values[0], self.values[1] = self.values[1], self.values[0]
                self.revision = 2
            return self.state()
        if args.get("op") == "read":
            need(len(self.reads) < len(READS), "Unexpected additional read")
            step = READS[len(self.reads)]
            need(through(step) and self.revision == args.get("revision") and same(args, read(step)),
                 "Wrong component, route, page or read order")
            self.reads.append(args)
        else:
            need(self.revision == 2 and not self.sets and len(self.reads) == 8 and through("apply")
                 and same(args, write()), "Unexpected, stale or redirected collection edit")
            self.revision = 3
            self.sets.append(args)
            self.values[13] = args["value"]
        return self.state(req=args)


def verify(peer, log, *, capture=False):
    peer.isolated()
    trace = events(log)
    original = [i + .25 for i in range(14)]
    final = [1.25, .25, *original[2:13], -4.75]
    need(peer.handshake and peer.snapshots == 1 and peer.revision == 3
         and same(peer.reads, [read(step) for step in READS]) and same(peer.sets, [write()])
         and same(peer.twin, original) and same(peer.values, final) and same(trace, expected()),
         "Missing review, stale refusal, exact item edit or readback")
    actual = [s for s in log.splitlines() if s.startswith(("MAGS_ENUM", "MAGS_RECEIPT", "MAGS_ELEMENT_CAPTURE"))]
    messages = []
    for row in trace:
        if capture and row["step"] in CAPTURE:
            messages.append("MAGS_ELEMENT_CAPTURE " + row["step"])
        messages.append("MAGS_ENUM")
        if row["step"] in RECEIPTS:
            messages.append('MAGS_RECEIPT "inspect" ok=true')
    messages.append("MAGS_ENUM_DONE")
    normalized = ["MAGS_ENUM" if line.startswith("MAGS_ENUM ") else line.split(" ms=")[0]
                  if re.fullmatch(r'MAGS_RECEIPT "inspect" ok=true ms=\d+', line) else line for line in actual]
    need(messages == normalized, "Missing, repeated or reordered receipt or capture")
    return trace


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--hold-ms", type=int, default=0)
    a = parser.parse_args()
    run_peer(a.out, a.binary, a.hold_ms, ElementPeer, lambda p, log: verify(p, log, capture=a.hold_ms > 0),
             attached=False, element=True)
