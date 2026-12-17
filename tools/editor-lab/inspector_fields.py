"""Opt-in native field search, pagination and stale-row refusal on a synthetic peer.

Each run requires a fresh private output directory. No Unity project, Editor,
credentials or service are involved. The peer only accepts six read requests.
"""
import argparse
import json
from pathlib import Path
import re

from inspector_attached import observations
from inspector_enum import EPOCH, KEY, SOURCE, Peer, need, run_peer, same


STEPS = "ctrl-3 open search type submit next prev clear search-again type-again submit-stale finish".split()
CLICKS = {"open", "search", "next", "prev", "clear", "search-again"}
READS = ["open", "submit", "next", "prev", "clear", "submit-stale"]
TEXT = {"type": "", "submit": "Tint", "type-again": "", "submit-stale": "Tint"}
SIGNATURE = "b" * 64


def expected_request(step):
    need(step in READS, "No request expected at this step")
    request = dict(action="inspect", op="read", key=KEY, id=SOURCE, page=0,
                   revision=1, editorEpoch=EPOCH, propertyPage=int(step == "prev"))
    if step not in ("open", "clear"):
        request["fieldFind"] = dict(query="Tint", signature=SIGNATURE, hit=int(step == "next"))
    return request


def fields(page):
    rows = [dict(path=f"gain{n}", label=f"Gain {n}", kind="float", depth=0,
                 value=0.5, editable=False, reason="Read-only fixture") for n in range(1 if page else 12)]
    if page:
        # The second result only matches by serialized path.
        rows[0].update(path="rim.tint", label="Highlight")
    else:
        # The first one only matches by its display label.
        rows[1].update(path="fog.color", label="Fog Tint")
    return rows


class FieldPeer(Peer):
    def __init__(self, out):
        super().__init__(out)
        self.markers = [self.root / name for name in (".mags-attached-fixture", ".mags-field-find-fixture")]
        for marker in self.markers:
            with marker.open("x") as stream:
                stream.write(self.nonce)
        self.recovered = False

    def isolated(self):
        super().isolated()
        for marker in self.markers:
            need(not marker.is_symlink() and marker.is_file() and marker.read_text() == self.nonce,
                 "Field finder challenge changed")
        crossed = self.root / ".mags-script-filter-fixture"
        need(not crossed.is_symlink() and not crossed.exists(), "Unexpected second replay challenge")

    def state(self, expanded=False, snapshot=False):
        need(not expanded, "No enum operations are permitted")
        state = super().state(snapshot=snapshot)
        state.update(attachedFixture=True, fieldFindFixture=True)
        state["inspector"]["components"][0].update(name="Light", type="UnityEngine.Light")
        return state

    def request(self, req, trace):
        args = req["args"]
        if req["command"] == "ping" or (req["command"] == "editor_objects"
                                        and args.get("action") in ("snapshot", "status")):
            result = super().request(req, trace)
            if args.get("action") == "status" and self.reads == READS and 'MAGS_RECEIPT "inspect" ok=false' in trace:
                self.recovered = True
            return result
        self.isolated()
        need(req["id"] not in self.seen and req["role"] == "studio" and same(req["protocol"], 1)
             and req["command"] == "editor_objects" and same(req["timeoutMs"], 6000)
             and self.snapshots == 1 and len(self.reads) < len(READS), "Wrong owner, duplicate or extra request")
        self.seen.add(req["id"])
        step = READS[len(self.reads)]
        rows = observations(trace)
        need([r["step"] for r in rows] == STEPS[:STEPS.index(step) + 1]
             and rows[-1]["focus"] == ("field" if step in TEXT else "pane")
             and rows[-1]["click"] is (step in CLICKS) and rows[-1]["text"] == TEXT.get(step)
             and same(args, expected_request(step)), f"Unexpected field request or input at {step}")
        state = self.state()
        page = int(step == "next")
        detail = dict(key=KEY, page=page, pages=2, fieldFindVersion=1, properties=fields(page))
        if "fieldFind" in args:
            # All addresses, signatures, ordinals and revisions remain current.
            # Only the returned row changes, to a non-matching sibling.
            index = 2 if step == "submit-stale" else 0 if page else 1
            detail.update(fieldFind=dict(request=args["fieldFind"], index=index, count=2))
        state["inspector"].update(signature=SIGNATURE, detail=detail)
        self.reads.append(step)
        return state


def verify(peer, log):
    peer.isolated()
    need(peer.snapshots == 1 and peer.reads == READS and not peer.sets and peer.revision == 1 and peer.recovered,
         "Expected one snapshot, six reads, recovery and no changes")
    rows = observations(log)
    need([r["step"] for r in rows] == STEPS and "MAGS_ENUM" not in log and "MAGS_ATTACHED_FAILED" not in log,
         "Incomplete or crossed native field search replay")
    expected = []
    for i, (step, row) in enumerate(zip(STEPS, rows)):
        expanded = step not in ("ctrl-3", "open", "finish")
        result = step in ("next", "prev", "clear")
        expected_row = dict(i=i, step=step, click=step in CLICKS, revision=1, dirty=False, text=TEXT.get(step),
                            focus="field" if step in TEXT else "pane", key=KEY if expanded else None,
                            propertyPage=int(step == "prev") if expanded else None,
                            query="Tint" if result else None, count=2 if result else None,
                            hit=int(step == "prev") if result else None, index=int(step != "prev") if result else None,
                            path=("rim.tint" if step == "prev" else "fog.color") if result else None,
                            refused=step == "finish")
        need(same(row, expected_row), f"Wrong field identity, page, match, recovery or focus at {step}")
        expected.append(step)
        if step in READS:
            expected.append("refused" if step == "submit-stale" else "read")
    observed = []
    for line in log.splitlines():
        if line.startswith("MAGS_ATTACHED "):
            observed.append(json.loads(line.removeprefix("MAGS_ATTACHED "))["step"])
        elif line.startswith("MAGS_RECEIPT "):
            receipt = re.fullmatch(r'MAGS_RECEIPT "inspect" ok=(true|false) ms=\d+', line)
            need(receipt, "Unexpected operation in field search")
            observed.append("read" if receipt[1] == "true" else "refused")
        elif line == "MAGS_ATTACHED_DONE":
            observed.append("done")
    need(observed == expected + ["done"], "Out-of-order, missing or duplicate field read")
    return rows


def run(out, binary, hold_ms=0):
    run_peer(out, binary, hold_ms, FieldPeer, verify, attached=True, fields=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--hold-ms", type=int, default=0, help="Hold the first and second match for captures")
    args = parser.parse_args()
    run(args.out, args.binary, args.hold_ms)
