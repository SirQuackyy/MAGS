"""Open and hover a gradient in a real isolated GPUI window with a read-only synthetic peer.

    python3 -Bu tools/editor-lab/inspector_gradient.py NEW_OUT --binary DEBUG_STUDIO --hold-ms 2200

The second gradient has incomplete samples. Rendering a tile there fails the replay.
"""
import argparse
import json
from pathlib import Path
import re

from inspector_enum import EPOCH, KEY, Peer, SOURCE, run_peer, same
from review_inputs import need


def observations(log, signal="MAGS_GRADIENT"):
    prefix = signal + " "
    return [json.loads(line.removeprefix(prefix)) for line in log.splitlines() if line.startswith(prefix)]


def expected():
    return [dict(step=step, revision=1, dirty=False, click=i == 1, painted=3 if i >= 2 else 0,
                 hover=i in (2, 3, 4))
            for i, step in enumerate(("ctrl-3", "open", "left", "right", "middle", "finish"))]


def gradient(path, count):
    samples = [[1.5*(1-t/16), 0, t/16, .25+.75*t/16] for t in range(count)]
    data = dict(version=1, mode="Blend", space="Linear",
                colorKeys=[[0, 1.5, 0, 0], [1, 0, 0, 1]], alphaKeys=[[0, .25], [1, 1]], samples=samples)
    return dict(path=path, label="Sky gradient" if path == "sky" else "Incomplete gradient",
                kind="summary", depth=0, editable=False, value="Gradient",
                reason="Use the Unity Inspector for this field.", gradientPreview=data)


class GradientPeer(Peer):
    signal = "MAGS_GRADIENT"
    marker_name = ".mags-gradient-fixture"

    def __init__(self, out):
        super().__init__(out)
        self.marker = self.root / self.marker_name
        with self.marker.open("x") as file:
            file.write(self.nonce)
        self.handshake = False

    def isolated(self):
        super().isolated()
        need(self.marker.resolve(strict=True) == self.marker and self.marker.read_text() == self.nonce,
             "Preview fixture challenge changed")

    def state(self, expanded=False, snapshot=False):
        state = super().state(snapshot=snapshot)
        state["gradientFixture"] = True
        card = state["inspector"]["components"][0]
        card.update(name="Sky Lighting", type="Fixture.SkyLighting")
        if expanded:
            state["inspector"]["detail"] = dict(page=0, pages=1, key=KEY,
                                                 properties=[gradient("sky", 17), gradient("broken", 16)])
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
        if same(args, dict(action="status", editorEpoch=EPOCH, componentOverview=True)):
            return self.state()
        need(not self.reads and same(observations(trace, self.signal), expected()[:2]) and
             same(args, dict(action="inspect", op="read", id=SOURCE, editorEpoch=EPOCH,
                             key=KEY, page=0, propertyPage=0, revision=1)),
             "Wrong component or any request beyond one reviewed read")
        self.reads.append(KEY)
        return self.state(expanded=True)


def verify(peer, log):
    peer.isolated()
    need(peer.handshake and peer.snapshots == 1 and peer.reads == [KEY] and not peer.sets,
         "Incorrect Inspector read count")
    rows = observations(log, peer.signal)
    need(same(rows, expected()) and "MAGS_ENUM_FAILED" not in log, "Incomplete paint, selection or hover proof")
    markers = [s for s in log.splitlines() if s.startswith(("MAGS_GRADIENT", "MAGS_CURVE", "MAGS_RENDERING", "MAGS_RECEIPT "))]
    need(len(markers) == 8 and markers[-1] == peer.signal + "_DONE"
         and re.fullmatch(r'MAGS_RECEIPT "inspect" ok=true ms=\d+', markers[2]),
         "Unexpected or reordered receipt")
    return rows


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--hold-ms", type=int, default=0)
    args = parser.parse_args()
    run_peer(args.out, args.binary, args.hold_ms, GradientPeer, verify, attached=False, gradient=True)
