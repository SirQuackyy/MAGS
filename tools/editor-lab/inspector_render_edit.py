"""Exercise the GPUI rendering-layer editor with a private in-memory MeshRenderer.

    python3 -Bu tools/editor-lab/inspector_render_edit.py NEW_OUT --binary DEBUG_STUDIO --hold-ms 2200

Capture just after fresh-toggle. Two named slots then have the same label, but
only slot 5 may change. This helper accepts no existing project or Unity Editor.
"""
import argparse
from pathlib import Path

from inspector_enum import KEY, Peer, run_peer
from inspector_layers import LayerPeer, expected as layer_steps, verify


BEFORE = 0x80000001
AFTER = BEFORE | (1 << 5)


def grant(revision):
    slots = [""] * 32
    slots[0], slots[5], slots[13] = "World", "Glow" if revision == 1 else "Bloom", "Bloom"
    return dict(version=1, slots=slots, mask=AFTER if revision == 3 else BEFORE)


def expected():
    rows = layer_steps()
    for row in rows:
        if row["text"]:
            # Bit 31 is unassigned, preserved by the editor and absent from
            # the text input that lists the selected named slots.
            row["text"] = row["text"].removesuffix(", 31")
        if row["expanded"]:
            mapping = grant(row["revision"])
            row.update(value=mapping["mask"], options=mapping["slots"][5])
    return rows


class RendererPeer(LayerPeer):
    marker_name = ".mags-render-edit-fixture"
    expected = staticmethod(expected)
    after = AFTER

    def reviewed_set(self, ref):
        return dict(**ref, op="set", path="m_RenderingLayerMask", kind="RenderingLayerMask",
                    value=AFTER, renderingReview=grant(2), signature="2" * 64)

    def state(self, expanded=False, snapshot=False):
        state = Peer.state(self, snapshot=snapshot)
        state["renderEditFixture"] = True
        panel = state["inspector"]
        panel["components"][0].update(name="Mesh Renderer", type="UnityEngine.MeshRenderer")
        if expanded:
            table = grant(self.revision)
            field = dict(path="m_RenderingLayerMask", label="Rendering Layer Mask", kind="summary",
                         depth=0, editable=False, value=str(table["mask"]), reason="Edit UInt32 in Unity.",
                         renderingMaskPreview=table, renderingMaskEdit=1)
            # Same visible title, but this script-like row has no edit grant.
            legacy = dict(path="effects", label=field["label"], kind="summary", depth=0, editable=False,
                          value="RenderingLayerMask", reason="Use the Unity Inspector for this field.",
                          renderingMaskPreview={**table, "mask": 0})
            panel["detail"] = dict(page=0, pages=1, key=KEY, properties=[field, legacy])
        return state


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--hold-ms", type=int, default=0)
    args = parser.parse_args()
    run_peer(args.out, args.binary, args.hold_ms, RendererPeer, verify, attached=False, render_edit=True)
