"""Exercise Camera or Light review in native GPUI against an isolated in-memory peer.

    python3 -Bu tools/editor-lab/inspector_urp_pair.py NEW_OUT --kind Camera --binary DEBUG_STUDIO --hold-ms 2400

There is no Unity project. The peer simulates a different saved URP asset with
the same name while the reviewed version is still painted. One explicit stale
attempt is denied. Only a fresh second review can add slots 8 and 9.
"""
import argparse
from functools import partial
from pathlib import Path
import re

from inspector_enum import EPOCH, SCENE, SOURCE, Peer, Refused, events, run_peer, same
from review_inputs import need

KINDS = ("Camera", "Light")
STEPS = ("ctrl-3 open search pair escape restore block-enter swap stale-click denied reopen "
         "search-again fresh review primary next companion previous returned").split()
CAPTURE = ("denied", "review", "primary", "companion")
ERROR = "Object, scene or component changed. Reopen Add Component."
STATUS = dict(action="status", componentOverview=True, editorEpoch=EPOCH)
PRIMARY = EPOCH + ".primary"
EXTRA = EPOCH + ".data"


def offer(kind, pipeline):
    return dict(version=1, owner=SOURCE, ownerName="Signal", scene=SCENE, count=7,
                primary=f"UnityEngine.{kind}, UnityEngine.CoreModule",
                extra=f"UnityEngine.Rendering.Universal.UniversalAdditional{kind}Data, Unity.RenderPipelines.Universal.Runtime",
                pipeline=pipeline * 32, pipelineName="Pier Forward")


def query(kind):
    return dict(action="inspect", op="catalog", page=0, query=kind, revision=1, id=SOURCE, editorEpoch=EPOCH)


def add(kind, pipeline):
    pair = offer(kind, pipeline)
    return dict(query(kind), op="addUrp", label=kind, type=pair["primary"], signature="1" * 64,
                treeRevision=1, sceneSet="c" * 32, urpPair=pair)


def page(number):
    return dict(action="inspect", op="read", page=number, revision=3, id=SOURCE, editorEpoch=EPOCH)


def expected(kind):
    rows = []
    for i, step in enumerate(STEPS):
        catalog = i in (3, 5, 12)
        reviewing = i in (4, 6, 7, 8, 13)
        field = i in (2, 11)
        created = i >= 14
        second = i in (16, 17)
        grant = "a" if i < 9 else "b"
        rows.append(dict(step=step, owner=SOURCE, kind=kind, revision=3 if created else 1, dirty=created,
                         focus="row" if catalog else "review" if reviewing else "field" if field else "pane",
                         click=i in (1, 3, 8, 10, 13, 15, 17), search=kind if field else None,
                         pipeline="a" if i < 8 else "b", review=offer(kind, grant) if reviewing else None,
                         pair=catalog, confirm=reviewing, refused=i in (9, 10), count=9 if created else 7,
                         page=int(second), slot=(9 if second else 8) if created else None,
                         key=(EXTRA if second else PRIMARY) if created else None, expanded=i in (14, 15)))
    return rows


class PairPeer(Peer):
    def __init__(self, out, kind):
        need(kind in KINDS, "Expected the built-in Camera or Light")
        super().__init__(out)
        self.kind = kind
        self.marker = self.root / ".mags-urp-pair-fixture"
        with self.marker.open("x") as file:
            file.write(f"{self.nonce}:{kind}")
        self.handshake = False
        self.pipeline = "a"
        self.denied = False

    def isolated(self):
        super().isolated()
        need(self.marker.resolve(strict=True) == self.marker and self.marker.stat().st_nlink == 1
             and self.marker.read_text() == f"{self.nonce}:{self.kind}", "URP fixture challenge changed")

    def state(self, snapshot=False, index=0, receipt=False):
        result = super().state(snapshot=snapshot)
        done = self.revision == 3
        result.update(urpFixture=self.kind, fixturePipeline=self.pipeline, fixtureDenied=self.denied,
                      sceneSet="c" * 32)
        result["selection"]["dirty"] = done
        pair = offer(self.kind, self.pipeline)

        def row(key, name, ty):
            return dict(key=key, type=ty, name=name, hidden=False, missing=False,
                        enabled=None, toggleable=False, removable=False)

        slots = [row(EPOCH + ".root", "Transform", "UnityEngine.Transform")]
        slots += [row(f"{EPOCH}.box{i}", "Box Collider", "UnityEngine.BoxCollider") for i in range(6)]
        if done:
            slots.append(row(PRIMARY, self.kind, pair["primary"].split(",")[0]))
            slots.append(row(EXTRA, f"Universal Additional {self.kind} Data", pair["extra"].split(",")[0]))
        panel = result["inspector"]
        panel.update(page=index, pages=2 if done else 1, count=len(slots), components=slots[8*index:8*index+8])
        if receipt:
            result["componentEdited"] = True
            primary = dict(slot=8, type=pair["primary"], key=PRIMARY, companion=dict(slot=9, type=pair["extra"], key=EXTRA))
            detail = dict(key=PRIMARY, page=0, pages=1, properties=[
                dict(path="m_Enabled", label="Enabled", kind="bool", value=True, editable=False,
                     reason="Use the component switch.")])
            panel.update(added=primary, detail=detail, focusSlot=8)
        return result

    def catalog(self):
        pair = offer(self.kind, self.pipeline)
        item = dict(name=self.kind, type=pair["primary"], menu="Rendering/" + self.kind,
                    reason="Review this component and its required URP data.", urpPair=pair)
        return dict(page=0, pages=1, query=self.kind, count=1, items=[item], signature="1" * 64,
                    assemblySearch=True, treeRevision=1, sceneSet="c" * 32)

    def request(self, req, log):
        self.isolated()
        need(req["id"] not in self.seen and req["role"] == "studio" and same(req["protocol"], 1),
             "Repeated request, wrong role or protocol")
        self.seen.add(req["id"])
        args = req["args"]
        if req["command"] == "ping":
            need(not self.handshake and args == {}, "Unexpected handshake")
            self.handshake = True
            return dict(**self.identity, epoch=EPOCH, commands=["ping", "editor_objects"])
        need(self.handshake and req["command"] == "editor_objects" and req["timeoutMs"] == 6000,
             "Unexpected editor operation")
        if same(args, dict(action="snapshot", editorEpoch=EPOCH)):
            need(not self.snapshots, "Unexpected reconnect or second snapshot")
            self.snapshots += 1
            return self.state(snapshot=True)
        need(self.snapshots == 1, "Missing initial snapshot")
        rows = events(log)
        target = expected(self.kind)
        if same(args, STATUS):
            if self.pipeline == "a" and rows and rows[-1].get("step") == "swap":
                need(self.reads == ["a"] and same(rows, target[:8]), "No intact review before pipeline change")
                self.pipeline = "b"
            return self.state()
        if same(args, query(self.kind)):
            fresh = self.pipeline == "b"
            need(not self.sets and self.reads == (["a"] if fresh else []) and self.denied == fresh
                 and same(rows, target[:12 if fresh else 3]), "Unexpected catalog request")
            self.reads.append(self.pipeline)
            return dict(self.state(), catalog=self.catalog())
        if self.pipeline == "b" and self.reads == ["a"] and not self.denied:
            # The old offer must not silently inherit the new pipeline hash.
            need(same(rows, target[:9]) and same(args, add(self.kind, "a")), "Wrong stale review")
            self.denied = True
            raise Refused(ERROR)
        need(self.denied and self.pipeline == "b", "Attempt before denial or automatic replay")
        if not self.sets:
            need(self.reads == ["a", "b"] and same(rows, target[:14]) and same(args, add(self.kind, "b")),
                 "Unreviewed, stale or substituted pair")
            self.sets.append(dict(kind=self.kind, pipeline="b", slots=[8, 9]))
            self.revision = 3
            return self.state(receipt=True)
        index = 1 if self.reads == ["a", "b"] else 0
        need((index == 1 or self.reads == ["a", "b", 1]) and same(args, page(index))
             and same(rows, target[:16 if index else 18]), "Expected one identified page read")
        self.reads.append(index)
        return self.state(index=index)


def verify(peer, log):
    peer.isolated()
    rows = events(log)
    need(peer.handshake and peer.snapshots == 1 and peer.pipeline == "b" and peer.denied and peer.revision == 3
         and same(peer.reads, ["a", "b", 1, 0])
         and same(peer.sets, [dict(kind=peer.kind, pipeline="b", slots=[8, 9])])
         and same(rows, expected(peer.kind)), "Wrong review, focus, scope, count or page identity")
    actual = [s for s in log.splitlines() if s.startswith(("MAGS_ENUM", "MAGS_RECEIPT", "MAGS_URP_CAPTURE"))]
    event = []
    capturing = any(s.startswith("MAGS_URP_CAPTURE") for s in actual)
    for i, row in enumerate(rows):
        if capturing and row["step"] in CAPTURE:
            event.append("MAGS_URP_CAPTURE " + row["step"])
        event.append("MAGS_ENUM")
        if i in (2, 8, 11, 13, 15, 17):
            event.append('MAGS_RECEIPT "inspect" ok=' + ("false" if i == 8 else "true"))
    event.append("MAGS_ENUM_DONE")
    normalized = ["MAGS_ENUM" if s.startswith("MAGS_ENUM ") else re.sub(r" ms=\d+$", "", s)
                  if re.fullmatch(r'MAGS_RECEIPT "inspect" ok=(true|false) ms=\d+', s) else s for s in actual]
    need(normalized == event, "Unexpected, missing or repeated receipts")
    return rows


def run(out, binary, kind, hold_ms):
    def check(peer, log):
        rows = verify(peer, log)
        marks = [s for s in log.splitlines() if s.startswith("MAGS_URP_CAPTURE")]
        need(marks == ([f"MAGS_URP_CAPTURE {step}" for step in CAPTURE] if hold_ms else []),
             "Missing or reordered capture marks")
        return rows

    run_peer(out, binary, hold_ms, partial(PairPeer, kind=kind), check, attached=False, urp_pair=kind)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--kind", choices=KINDS, required=True)
    parser.add_argument("--hold-ms", type=int, default=0)
    args = parser.parse_args()
    run(args.out, args.binary, args.kind, args.hold_ms)
