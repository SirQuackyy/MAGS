"""One read-only native Inspector curve replay against a disposable synthetic peer.

    python3 -Bu tools/editor-lab/inspector_curve.py NEW_OUT --binary DEBUG_STUDIO --hold-ms 2200

The second curve deliberately omits the final sample. A chart on it fails the proof.
The native driver requires the first chart and three actual paint and hover hits.
"""
import argparse
from pathlib import Path

from inspector_enum import KEY, Peer, run_peer
from inspector_gradient import GradientPeer, verify


def curve(path, count):
    # Synthetic fixture only. Production curves always come from Unity.Evaluate.
    times = [i / 16 for i in range(count)]
    points = [[t, 1 + 3 * t * (2 - t)] for t in times]
    keys = [{"t": t, "value": value, "in": slope, "out": slope}
            for t, value, slope in ((0, 1, 6), (1, 4, 0), (2, 1, -6))]
    return dict(path=path, label="Jump arc" if path == "trajectory" else "Incomplete curve",
                kind="summary", depth=0, editable=False, value="AnimationCurve",
                reason="Use the Unity Inspector for this field.",
                curvePreview=dict(version=1, pre="Loop", post="PingPong", count=3, keys=keys, samples=points))


class CurvePeer(GradientPeer):
    signal = "MAGS_CURVE"
    marker_name = ".mags-curve-fixture"

    def state(self, expanded=False, snapshot=False):
        state = Peer.state(self, snapshot=snapshot)
        state["curveFixture"] = True
        card = state["inspector"]["components"][0]
        card.update(name="Movement", type="Fixture.Movement")
        if expanded:
            state["inspector"]["detail"] = dict(page=0, pages=1, key=KEY,
                                                 properties=[curve("trajectory", 33), curve("broken", 32)])
        return state


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--hold-ms", type=int, default=0)
    args = parser.parse_args()
    run_peer(args.out, args.binary, args.hold_ms, CurvePeer, verify, attached=False, curve=True)
