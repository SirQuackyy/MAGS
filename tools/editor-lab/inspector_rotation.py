"""Actual GPUI script rotation input against one nonce-bound in-memory fixture.

Use NEW_OUT --binary DEBUG_STUDIO --hold-ms 2200 for capture during raw and preview.
The only accepted edit updates this peer's ephemeral row, never a Unity project.
"""
import argparse
from pathlib import Path
import re

from inspector_enum import EPOCH, KEY, SOURCE, Peer, run_peer, same
from inspector_gradient import GradientPeer, observations
from review_inputs import need

SIGNAL = "MAGS_ROTATION"
STEPS = ("ctrl-3 open edit invalid invalid-enter correct raw race stale-apply reject "
         "reopen-component fresh-edit axis preview apply finish").split()
FIRST = [0, 0, 0, 1]
REFRESHED = [0, 0, 0, -1]
RAW = [0.5, -0.5, 0.5, 0.5]
AFTER = [0.0, 1.0, 0.0, 0.0]


def expected():
    rows = []
    for i, step in enumerate(STEPS):
        text = {3: "0, 0, 0, 1", 4: "1,0,0,1", 5: "1,0,0,1", 6: "0.5,-0.5,0.5,0.5", 7: "0.5,-0.5,0.5,0.5",
                8: "0.5,-0.5,0.5,0.5", 9: "0.5,-0.5,0.5,0.5", 12: "0, 0, 0, -1", 13: "Y 180", 14: "Y 180"}.get(i)
        paint = None
        if text and i not in (4, 5):
            original = [float(v) for v in (FIRST if i < 12 else REFRESHED)]
            draft = original if i in (3, 12) else RAW if i < 12 else AFTER
            paint = dict(original=original, draft=draft)
        error = {5: "Enter a unit rotation. Values are never normalized automatically.",
                 9: "The selection changed. Cancel and reopen this field."}.get(i)
        rows.append(dict(step=step, revision=1 if i < 8 else 2 if i < 15 else 3, dirty=i == 15,
                         click=i in (1, 2, 10, 11), expanded=2 <= i <= 7 or i >= 11, stale=i in (8, 9),
                         focus="field" if text else "pane", text=text, error=error, paint=paint, confirmed=i == 15))
    return rows


class RotationPeer(GradientPeer):
    signal = SIGNAL
    marker_name = ".mags-rotation-fixture"

    def isolated(self):
        super().isolated()
        other = self.root / ".mags-color-fixture"
        need(not other.exists() and not other.is_symlink(), "Unexpected second replay marker")

    def state(self, expanded=False, snapshot=False):
        result = Peer.state(self, snapshot=snapshot)
        result["rotationFixture"] = True
        panel = result["inspector"]
        panel["components"][0].update(name="Heading", type="Fixture.Heading", scriptAssembly="Fixture.Runtime")
        if expanded:
            current = (FIRST, REFRESHED, AFTER)[self.revision - 1]
            panel["detail"] = dict(page=0, pages=1, key=KEY, properties=[
                dict(path="bias", label="Facing", kind="vector4", value=FIRST, editable=True, depth=0),
                dict(path="facing", label="Facing", kind="summary", value="Quaternion", coordinateEdit="Quaternion",
                     displayValues=current, depth=0, editable=False)])
        return result

    def request(self, req, trace):
        self.isolated()
        args = req["args"]
        if req["command"] == "ping":
            need(not self.handshake, "Unexpected second attach")
            reply = Peer.request(self, req, trace)
            self.handshake = True
            return reply
        need(self.handshake and req["command"] == "editor_objects" and same(req["timeoutMs"], 6000),
             "Unexpected command or missing handshake")
        if same(args, dict(action="snapshot", editorEpoch=EPOCH)):
            return Peer.request(self, req, trace)
        need(self.snapshots == 1 and req["id"] not in self.seen and req["role"] == "studio" and same(req["protocol"], 1),
             "Missing snapshot, duplicate action, incorrect role or protocol")
        self.seen.add(req["id"])
        rows = observations(trace, SIGNAL)
        if same(args, dict(action="status", editorEpoch=EPOCH, componentOverview=True)):
            if self.revision == 1 and rows and rows[-1].get("step") == "race":
                need(self.reads == [1] and same(rows, expected()[:8]), "Incomplete rotation preview before replacement")
                self.revision = 2
            return self.state()
        ref = dict(action="inspect", id=SOURCE, key=KEY, page=0, propertyPage=0,
                   revision=self.revision, editorEpoch=EPOCH)
        if same(args, dict(**ref, op="read")):
            end = {1: 2, 2: 11}.get(self.revision)
            need(end and self.reads == list(range(1, self.revision)) and same(rows, expected()[:end]),
                 "Wrong component read or stale action")
            self.reads.append(self.revision)
            return self.state(expanded=True)
        need(self.reads == [1, 2] and self.revision == 2 and not self.sets and same(rows, expected()[:15])
             and same(args, dict(**ref, op="set", signature="2"*64, kind="Quaternion", path="facing",
                                 previousRotation=REFRESHED, value=AFTER)),
             "Wrong field, prior sign, page or repeated rotation change")
        self.sets.append(2)
        self.revision = 3
        return dict(self.state(expanded=True), componentEdited=True)


def verify(peer, log):
    peer.isolated()
    need(peer.handshake and peer.snapshots == 1 and peer.reads == [1, 2] and peer.sets == [2] and peer.revision == 3,
         "Incorrect read or edit count")
    rows = observations(log, SIGNAL)
    need(same(rows, expected()) and "MAGS_ENUM_FAILED" not in log and "MAGS_COLOR" not in log,
         "Incomplete input, paint, refusal or rotation result")
    sequence = iter(line for line in log.splitlines() if line.startswith((SIGNAL, "MAGS_RECEIPT", "MAGS_ENUM ")))
    for row in rows:
        need(next(sequence, "").startswith(SIGNAL + " "), "Unexpected operation")
        if row["step"] in ("open", "reopen-component", "apply"):
            need(re.fullmatch(r'MAGS_RECEIPT "inspect" ok=true ms=\d+', next(sequence, "")),
                 "Missing rotation read or edit receipt")
    need(next(sequence, "") == SIGNAL + "_DONE" and next(sequence, None) is None, "Unexpected additional operation")
    return rows


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--hold-ms", type=int, default=0)
    args = parser.parse_args()
    run_peer(args.out, args.binary, args.hold_ms, RotationPeer, verify, attached=False, rotation=True)
