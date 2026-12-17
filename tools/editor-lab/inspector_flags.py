"""Replay a GPUI script-flags edit against a synthetic, single-component peer.

    python3 -Bu tools/editor-lab/inspector_flags.py NEW_OUT --binary DEBUG_STUDIO --hold-ms 2400

Capture on fresh-toggle after the old bit 5 name has been refused. All changes
are in memory. This helper accepts no existing project or Unity executable.
"""
import argparse
from pathlib import Path

from inspector_enum import KEY, Peer, run_peer
from inspector_layers import LayerPeer, expected as layer_steps, verify


BEFORE = -(1 << 31) + 9
AFTER = BEFORE | (1 << 5)


def grant(revision):
    slots = [""] * 32
    slots[0], slots[5], slots[31] = "Local", "Remote" if revision == 1 else "Guest", "High"
    return dict(version=1, type="Fixture.Access, Assembly-CSharp", slots=slots,
                bits=AFTER if revision == 3 else BEFORE)


def expected():
    rows = layer_steps()
    for row in rows:
        if row["expanded"]:
            mapping = grant(row["revision"])
            row.update(value=mapping["bits"], options=mapping["slots"][5])
    return rows


class FlagPeer(LayerPeer):
    marker_name = ".mags-flags-fixture"
    expected = staticmethod(expected)
    after = AFTER

    def reviewed_set(self, ref):
        return dict(**ref, op="set", path="audience", kind="ScriptFlags", value=AFTER,
                    flagEdit=grant(2), signature="2" * 64)

    def state(self, expanded=False, snapshot=False):
        state = Peer.state(self, snapshot=snapshot)
        state["flagFixture"] = True
        panel = state["inspector"]
        panel["components"][0].update(name="Permissions", type="Fixture.Permissions")
        if expanded:
            mapping = grant(self.revision)
            value = mapping["bits"]
            field = dict(path="audience", label="Audience", kind="summary", depth=0, editable=False,
                         value=f"{value} · 0x{value & 0xffffffff:08X}",
                         reason="Change individual flags in Unity.", flagEdit=mapping)
            old = dict(path="legacyFlags", label="Legacy flags", kind="summary", depth=0, editable=False,
                       value="Local · 0x00000001", reason="Change individual flags in Unity.")
            panel["detail"] = dict(page=0, pages=1, key=KEY, properties=[field, old])
        return state


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--hold-ms", type=int, default=0)
    args = parser.parse_args()
    run_peer(args.out, args.binary, args.hold_ms, FlagPeer, verify, attached=False, flags=True)
