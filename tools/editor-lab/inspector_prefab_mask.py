"""Opt-in native GPUI prefab comparison using a synthetic protocol peer.

    python3 -Bu tools/editor-lab/inspector_prefab_mask.py NEW_OUT --binary DEBUG_STUDIO --hold-ms 2400

The fixture accepts no project, services or Unity executable. The preview
hold is after the fresh comparison and before its one in-memory confirmation.
"""
import argparse
import re
from pathlib import Path

from inspector_enum import EPOCH, KEY, SOURCE, events, run_peer, same
from inspector_layers import BEFORE, LayerPeer, names
from review_inputs import need


SAVED = 33
FIELD = "m_CullingMask"
STEPS = ("ctrl-3 open compare cancel reopen-review race retired reopen-component "
         "fresh-compare preview confirm finish").split()


def pair(revision):
    return dict(version=1, previousMask=BEFORE, sourceMask=SAVED, layerTable=names(revision))


def expected():
    rows = []
    for i, step in enumerate(STEPS):
        revision = 1 if i < 6 else 2 if i < 11 else 3
        expanded = 2 <= i <= 5 or 8 <= i
        label = "UI" if revision == 1 else "Overlay"
        paint = None
        if i in (3, 5, 9, 10):
            paint = dict(before="0x80000001 · 0 Default, 31 Unnamed", after=f"0x00000021 · 0 Default, 5 {label}",
                         enable=f"Enable 1  ·  5 {label}", disable="Disable 1  ·  31 Unnamed",
                         slot=1, field=FIELD, source="Signal.prefab")
        rows.append(dict(step=step, revision=revision, dirty=i == 11, expanded=expanded,
                         mask=(SAVED if i == 11 else BEFORE) if expanded else None,
                         paint=paint, retired=i in (6, 7), click=i in (1, 2, 3, 4, 7, 8, 10),
                         focus="pane", confirmed=i == 11))
    return rows


class PrefabMaskPeer(LayerPeer):
    marker_name = ".mags-prefab-mask-fixture"

    def state(self, expanded=False, snapshot=False):
        state = super().state(expanded, snapshot)
        del state["layerFixture"]
        state["prefabMaskFixture"] = True
        state["selection"]["prefab"] = True
        if snapshot:
            state["rows"][0]["prefab"] = True
        live = self.revision != 3
        panel = state["inspector"]
        # A project-layer rename does not change the component fingerprint.
        panel["signature"] = ("1" if live else "3") * 64
        # The unsupported sibling stays overridden even after this field reverts.
        panel["components"][0].update(prefabOrigin="source", override=True)
        if expanded:
            mask, legacy = panel["detail"]["properties"]
            mask.update(prefabOrigin="override" if live else "inherited", override=live)
            if live:
                mask["revert"] = dict(value=[SAVED], source="Signal.prefab", proof=str(self.revision) * 64,
                                      layerReview=pair(self.revision))
            else:
                mask.update(displayValues=[SAVED], layerNames=["Default", "Overlay"])
            legacy.update(prefabOrigin="override", override=True)
            # An old peer can supply a type label and no reviewed source pair.
            legacy["revert"] = dict(value=[SAVED], source="Signal.prefab", proof="f" * 64)
        return state

    def request(self, req, log):
        self.isolated()
        need(req["id"] not in self.seen and req["role"] == "studio" and same(req["protocol"], 1),
             "Duplicate request, wrong role or protocol")
        self.seen.add(req["id"])
        args = req["args"]
        if req["command"] == "ping":
            need(args == {} and not self.handshake, "Unexpected attach")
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
                need(self.reads == [1] and same(rows, expected()[:6]), "Race requires a visible repeated review")
                self.revision = 2
            return self.state()
        ref = dict(action="inspect", id=SOURCE, key=KEY, page=0, propertyPage=0,
                   revision=self.revision, editorEpoch=EPOCH)
        if same(args, dict(**ref, op="read")):
            need(self.revision in (1, 2) and self.reads == list(range(1, self.revision))
                 and same(rows, expected()[:2 if self.revision == 1 else 8]),
                 "Unexpected mask read, repeat or wrong selection")
            self.reads.append(self.revision)
            return self.state(expanded=True)
        need(self.revision == 2 and self.reads == [1, 2] and not self.sets and same(rows, expected()[:11])
             and same(args, dict(**ref, op="revert", path=FIELD, signature="1" * 64, proof="2" * 64,
                                 layerReview=pair(2))),
             "Wrong mask, stale review, repeated write or unreviewed source")
        self.sets.append(dict(op="revert", path=FIELD, mask=SAVED))
        self.revision = 3
        return dict(self.state(expanded=True), componentEdited=True)


def verify(peer, log):
    peer.isolated()
    rows = events(log)
    need(peer.handshake and peer.snapshots == 1 and peer.reads == [1, 2]
         and peer.sets == [dict(op="revert", path=FIELD, mask=SAVED)]
         and peer.revision == 3 and same(rows, expected()), "Missing or incorrect prefab mask evidence")
    markers = [s for s in log.splitlines() if s.startswith(("MAGS_ENUM", "MAGS_RECEIPT "))]
    need(len(markers) == 16 and markers[-1] == "MAGS_ENUM_DONE"
         and all(re.fullmatch(r'MAGS_RECEIPT "inspect" ok=true ms=\d+', markers[i]) for i in (2, 9, 13)),
         "Missing, repeated or reordered prefab mask receipt")
    return rows


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--hold-ms", type=int, default=0)
    args = parser.parse_args()
    run_peer(args.out, args.binary, args.hold_ms, PrefabMaskPeer, verify, attached=False, prefab_mask=True)
