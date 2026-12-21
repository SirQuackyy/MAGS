"""Measure exact Inspector handoff controls without Unity, project files or OS clipboard I/O.

    python3 -Bu tools/editor-lab/inspector_handoff.py NEW_OUT --binary DEBUG_STUDIO --hold-ms 2200

The peer accepts a single component read. GPUI substitutes in-memory state between mouse
down and up for six stale clicks and intercepts all handoffs before external effects.
"""
import argparse
import json
from pathlib import Path
import re

from inspector_enum import KEY, Peer, run_peer, same
from inspector_gradient import GradientPeer, observations
from review_inputs import need

SIGNAL = "MAGS_HANDOFF"
SECRET = "Never copy this serialized payload"
STEPS = ("ctrl-3 open copy-project unity-project copy-replaced unity-replaced "
         "copy-disconnected unity-disconnected copy unity finish").split()
LOCATION = ("Edit Mode  ·  Revision 1\nEnum Fixture.unity  /  Signal\n"
            "#2  ·  Fixture.Movement  /  trajectory  ·  Read-only field")


class HandoffPeer(GradientPeer):
    signal = SIGNAL
    marker_name = ".mags-handoff-fixture"

    def state(self, expanded=False, snapshot=False):
        state = Peer.state(self, snapshot=snapshot)
        state["handoffFixture"] = True
        panel = state["inspector"]
        card = panel["components"][0]
        card.update(name="Movement", type="Fixture.Movement")
        panel.update(count=2, components=[dict(card, key="enum-fixture.other"), card])
        if expanded:
            field = dict(path="trajectory", label="Trajectory", depth=0, kind="summary",
                         editable=False, value=SECRET, reason="Use Unity for this field.")
            panel["detail"] = dict(page=0, pages=1, key=KEY, properties=[field])
        return state


def expected():
    return [dict(step=step, revision=1, dirty=False, click=step not in ("ctrl-3", "finish"),
                 painted=2 if i >= 2 else 0, hover=False) for i, step in enumerate(STEPS)]


def receipt(step):
    return dict(op="copyLocation" if step.startswith("copy") else "unity",
                accepted=step in ("copy", "unity"), slot=2, key=KEY, type="Fixture.Movement",
                path="trajectory", location=LOCATION if step == "copy" else None)


def verify(peer, log):
    peer.isolated()
    need(peer.handshake and peer.snapshots == 1 and peer.reads == [KEY] and not peer.sets,
         "Incorrect component read count")
    rows = observations(log, SIGNAL)
    need(same(rows, expected()) and "MAGS_ENUM_FAILED" not in log and SECRET not in log,
         "Unexpected target, incomplete controls or serialized value in trace")
    lines = iter(line for line in log.splitlines() if line.startswith(
        (SIGNAL, "MAGS_RECEIPT", "MAGS_CURVE", "MAGS_GRADIENT", "MAGS_RENDERING")))
    for row in rows:
        need(next(lines, "").startswith(SIGNAL + " "), "Unexpected receipt order")
        step = row["step"]
        if step == "open":
            need(re.fullmatch(r'MAGS_RECEIPT "inspect" ok=true ms=\d+', next(lines, "")),
                 "Missing component read receipt")
        if step.startswith(("copy", "unity")):
            data = next(lines, "")
            prefix = SIGNAL + "_RESULT "
            need(data.startswith(prefix) and same(json.loads(data[len(prefix):]), receipt(step)),
                 "Handoff accepted a stale target, misidentified the slot or changed the copied text")
            row["receipt"] = json.loads(data[len(prefix):])
    need(next(lines, "") == SIGNAL + "_DONE" and next(lines, None) is None,
         "Unexpected additional operation")
    return rows


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--hold-ms", type=int, default=0)
    args = parser.parse_args()
    run_peer(args.out, args.binary, args.hold_ms, HandoffPeer, verify, attached=False, handoff=True)
