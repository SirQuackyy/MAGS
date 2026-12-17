"""Exercise the GPUI BoxCollider override picker against an in-memory peer.

    python3 -Bu tools/editor-lab/inspector_physics_edit.py NEW_OUT --binary DEBUG_STUDIO --hold-ms 2200

Capture after fresh-toggle. Include has been marked for change while Exclude
and its priority are visible. No Unity executable or live project is used.
"""
import argparse
from pathlib import Path

from inspector_enum import KEY, Peer, run_peer
from inspector_layers import AFTER, BEFORE, LayerPeer, expected as layer_steps, names, verify


INCLUDE = "m_IncludeLayers"
EXCLUDE = "m_ExcludeLayers"


def pair(revision, path=INCLUDE):
    return dict(version=1, path=path, include=AFTER if revision == 3 else BEFORE,
                exclude=BEFORE if revision == 1 else AFTER, priority=3 if revision == 1 else 7)


def expected():
    rows = layer_steps()
    for row in rows:
        if row["expanded"]:
            row["options"] = pair(row["revision"])
    return rows


class PhysicsPeer(LayerPeer):
    marker_name = ".mags-physics-edit-fixture"
    expected = staticmethod(expected)

    def reviewed_set(self, ref):
        return dict(**ref, op="set", path=INCLUDE, kind="LayerMask", value=AFTER, previousMask=BEFORE,
                    layerTable=names(1), physicsOverride=pair(2), signature="2" * 64)

    def state(self, expanded=False, snapshot=False):
        state = Peer.state(self, snapshot=snapshot)
        state["physicsEditFixture"] = True
        panel = state["inspector"]
        panel["components"][0].update(name="Box Collider", type="UnityEngine.BoxCollider")
        if expanded:
            rows = []
            table = names(1)  # The names stay the same throughout the race.
            for path, side in ((INCLUDE, "include"), (EXCLUDE, "exclude")):
                review = pair(self.revision, path)
                value = review[side]
                rows.append(dict(path=path, label=side.title() + " Layers", kind="summary", depth=0,
                                 editable=False, value="LayerMask", reason="Use the Unity Inspector for this field.",
                                 displayValues=[value], layerTable=table, layerMaskEdit=2, physicsOverride=review,
                                 layerNames=[name for bit, name in enumerate(table) if value & (1 << bit)]))
            rows.append(dict(path="m_LayerOverridePriority", label="Layer Override Priority", kind="int", depth=0,
                             editable=True, value=pair(self.revision)["priority"], reason=""))
            panel["detail"] = dict(page=0, pages=1, key=KEY, properties=rows)
        return state


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--hold-ms", type=int, default=0)
    args = parser.parse_args()
    run_peer(args.out, args.binary, args.hold_ms, PhysicsPeer, verify, attached=False, physics=True)
