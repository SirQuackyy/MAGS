"""One read-only GPUI rendering mask inspection against the isolated synthetic peer.

    python3 -Bu tools/editor-lab/inspector_rendering.py NEW_OUT --binary DEBUG_STUDIO --hold-ms 2200

The three set bits include a named low bit, a sparse named bit and an unnamed
high bit. The neighboring incomplete table must remain an ordinary summary.
"""
import argparse
from pathlib import Path

from inspector_enum import KEY, Peer, run_peer
from inspector_gradient import GradientPeer, verify


def mask(path, count):
    slots = [""] * count
    slots[0], slots[15] = "World", "Rim"
    return dict(path=path, label="Rendering layers" if path == "effects" else "Incomplete mask",
                kind="summary", depth=0, editable=False, value="RenderingLayerMask",
                reason="Edit with the custom drawer in Unity.", unityDrawer=True,
                renderingMaskPreview=dict(version=1, mask=0x80008001, slots=slots))


class RenderingPeer(GradientPeer):
    signal = "MAGS_RENDERING"
    marker_name = ".mags-rendering-fixture"

    def state(self, expanded=False, snapshot=False):
        state = Peer.state(self, snapshot=snapshot)
        state["renderingFixture"] = True
        card = state["inspector"]["components"][0]
        card.update(name="Rendering", type="Fixture.Rendering")
        if expanded:
            state["inspector"]["detail"] = dict(page=0, pages=1, key=KEY,
                                                 properties=[mask("effects", 32), mask("broken", 31)])
        return state


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--hold-ms", type=int, default=0)
    args = parser.parse_args()
    run_peer(args.out, args.binary, args.hold_ms, RenderingPeer, verify, attached=False, rendering=True)
