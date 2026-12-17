"""Real GPUI color input against a nonce-marked synthetic peer. No installed Editor or services.

    python3 -Bu tools/editor-lab/inspector_color.py NEW_OUT --binary DEBUG_STUDIO --hold-ms 2200

Optional external captures can use the native PID during the transparent and preview
steps. The only accepted edit changes this Python process's in-memory color.
"""
import argparse
from pathlib import Path
import re

from inspector_enum import EPOCH, KEY, Peer, SOURCE, run_peer, same
from inspector_gradient import GradientPeer, observations
from review_inputs import need

SIGNAL = "MAGS_COLOR"
STEPS = ("ctrl-3 open edit invalid invalid-enter rgba transparent race stale-apply reject "
         "reopen-component fresh-edit rgb preview apply finish").split()
FIRST = [0.25, 0.5, 1, 0.75]
REFRESHED = [1.25, 0.25, 0, 0.375]
AFTER = [0.0, 1.0, 1.0, 0.375]


def expected():
    rows = []
    for i, step in enumerate(STEPS):
        text = {3: "0.25, 0.5, 1, 0.75", 4: "#AAA", 5: "#AAA", 6: "#FF804000", 7: "#FF804000",
                8: "#FF804000", 9: "#FF804000", 12: "1.25, 0.25, 0, 0.375", 13: "#00FFFF",
                14: "#00FFFF"}.get(i)
        paint = None
        if text:
            original = "4080FFBF" if i < 12 else "FF400060"
            draft = {3: original, 4: None, 5: None, 12: original, 13: "00FFFF60", 14: "00FFFF60"}.get(i, "FF804000")
            paint = dict(original=original, clipped=i >= 12, draft=draft, draftClipped=None if not draft else i == 12)
        error = {5: "Use #RRGGBB or #RRGGBBAA.", 9: "The selection changed. Cancel and reopen this field."}.get(i)
        rows.append(dict(step=step, revision=1 if i < 8 else 2 if i < 15 else 3, dirty=i == 15,
                         click=i in (1, 2, 10, 11), expanded=2 <= i <= 7 or i >= 11, stale=i in (8, 9),
                         focus="field" if text else "pane", text=text, error=error, paint=paint, confirmed=i == 15))
    return rows


class ColorPeer(GradientPeer):
    signal = SIGNAL
    marker_name = ".mags-color-fixture"

    def state(self, expanded=False, snapshot=False):
        state = Peer.state(self, snapshot=snapshot)
        state["colorFixture"] = True
        panel = state["inspector"]
        panel["components"][0].update(name="Sprite Renderer", type="UnityEngine.SpriteRenderer")
        if expanded:
            value = (FIRST, REFRESHED, AFTER)[self.revision - 1]
            panel["detail"] = dict(page=0, pages=1, key=KEY, properties=[
                dict(path="bias", label="Bias", kind="vector4", value=FIRST, editable=True, depth=0),
                dict(path="m_Color", label="Tint", kind="color", value=value, editable=True, depth=0)])
        return state

    def request(self, req, trace):
        self.isolated()
        need(req["id"] not in self.seen and req["role"] == "studio" and same(req["protocol"], 1),
             "Duplicate operation, incorrect role or protocol")
        self.seen.add(req["id"])
        args = req["args"]
        if req["command"] == "ping":
            need(args == {} and not self.handshake, "Unexpected attach")
            self.handshake = True
            return dict(**self.identity, epoch=EPOCH, commands=["ping", "editor_objects"])
        need(self.handshake and req["command"] == "editor_objects" and req["timeoutMs"] == 6000,
             "Unexpected Editor command")
        if same(args, dict(action="snapshot", editorEpoch=EPOCH)):
            need(self.snapshots == 0, "Unexpected second snapshot")
            self.snapshots += 1
            return self.state(snapshot=True)
        need(self.snapshots == 1, "Missing component list")
        rows = observations(trace, self.signal)
        if same(args, dict(action="status", editorEpoch=EPOCH, componentOverview=True)):
            if self.revision == 1 and rows and rows[-1].get("step") == "race":
                need(self.reads == [1] and same(rows, expected()[:8]), "Incomplete initial color or alpha proof")
                self.revision = 2
            return self.state()
        ref = dict(action="inspect", id=SOURCE, key=KEY, page=0, propertyPage=0,
                   revision=self.revision, editorEpoch=EPOCH)
        if same(args, dict(**ref, op="read")):
            end = {1: 2, 2: 11}.get(self.revision)
            need(end and self.reads == list(range(1, self.revision)) and same(rows, expected()[:end]),
                 "Unexpected color read or stale control accepted")
            self.reads.append(self.revision)
            return self.state(expanded=True)
        need(self.reads == [1, 2] and self.revision == 2 and not self.sets and same(rows, expected()[:15])
             and same(args, dict(**ref, op="set", signature="2"*64, kind="color", path="m_Color",
                                 previousColor=REFRESHED, value=AFTER)),
             "Stale, repeated, wrong-field or unreviewed color write")
        self.sets.append(2)
        self.revision = 3
        return dict(self.state(expanded=True), componentEdited=True)


def verify(peer, log):
    peer.isolated()
    need(peer.handshake and peer.snapshots == 1 and peer.reads == [1, 2]
         and peer.sets == [2] and peer.revision == 3, "Incorrect color operation count")
    rows = observations(log, SIGNAL)
    need(same(rows, expected()) and "MAGS_ENUM_FAILED" not in log, "Missing paint, stale guard or color result")
    sequence = iter(line for line in log.splitlines() if line.startswith((SIGNAL, "MAGS_RECEIPT", "MAGS_ENUM ")))
    for row in rows:
        need(next(sequence, "").startswith(SIGNAL + " "), "Unexpected operation")
        if row["step"] in ("open", "reopen-component", "apply"):
            need(re.fullmatch(r'MAGS_RECEIPT "inspect" ok=true ms=\d+', next(sequence, "")),
                 "Missing color inspection or write receipt")
    need(next(sequence, "") == SIGNAL + "_DONE" and next(sequence, None) is None,
         "Unexpected additional operation")
    return rows


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--hold-ms", type=int, default=0)
    args = parser.parse_args()
    run_peer(args.out, args.binary, args.hold_ms, ColorPeer, verify, attached=False, color=True)
