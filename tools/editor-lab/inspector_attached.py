"""Native read-only GPUI component search, filters, duplicate slot and Back.

The peer owns an empty, marked fixture. The desktop can only read eight
reviewed pages. No Unity Editor, project, account or service is used.
"""
import argparse
import json
from pathlib import Path
import re

from inspector_enum import EPOCH, SOURCE, Peer, need, run_peer, same

STEPS = "ctrl-3 off search type submit next target back clear missing close finish".split()
CLICKS = {"off", "search", "next", "target", "back", "clear", "missing", "close"}
READS = ["off", "submit", "next", "target", "back", "clear", "missing", "close"]
SIGNATURE = "a" * 64


def observations(log):
    return [json.loads(line.removeprefix("MAGS_ATTACHED ")) for line in log.splitlines()
            if line.startswith("MAGS_ATTACHED ")]


def row(slot):
    missing = slot == 2
    lamp = slot == 3 or slot >= 9
    name = "Missing script" if missing else "Lamp" if lamp else "Transform" if slot == 1 else "Settings"
    key = f"missing.{slot - 1}" if missing else f"lamp.{slot}" if lamp else f"other.{slot}"
    return dict(name=name, key=key, type="" if missing else f"Fixture.{name}",
                enabled=(slot == 3) if lamp else None, hidden=False, missing=missing,
                toggleable=False, removable=False)


def search(query, group, page):
    items = []
    for slot in range(1, 19):
        item = row(slot)
        if group == "disabled" and item["enabled"] is not False:
            continue
        if group == "missing" and not item["missing"]:
            continue
        if query.lower() not in item["name"].lower():
            continue
        items.append(dict(slot=slot, name=item["name"], type=item["type"], missing=item["missing"],
                          hidden=False, enabled=item["enabled"], key="" if item["missing"] else item["key"]))
    return dict(query=query, filter=group, page=page, count=len(items), pages=max(1, (len(items) + 7) // 8),
                items=items[page * 8:page * 8 + 8])


def expected_request(step):
    args = dict(action="inspect", op="read", id=SOURCE, revision=1, editorEpoch=EPOCH, page=0)
    if step == "close":
        return args
    if step != "off":
        args["expectedSlots"] = SIGNATURE
    if step == "target":
        return dict(args, key="lamp.18", page=2, focusSlot=18)
    group = {"clear": "all", "missing": "missing"}.get(step, "disabled")
    return dict(args, browse=dict(query="" if step == "off" else "Lamp", filter=group,
                                  page=int(step in ("next", "back"))))


class AttachedPeer(Peer):
    def __init__(self, out):
        super().__init__(out)
        self.marker = self.root / ".mags-attached-fixture"
        with self.marker.open("x") as marker:
            marker.write(self.nonce)

    def isolated(self):
        super().isolated()
        need(self.marker.resolve(strict=True) == self.marker and self.marker.read_text() == self.nonce,
             "Attached fixture challenge changed")

    def state(self, expanded=False, snapshot=False):
        need(not expanded, "Enum actions are unavailable in the read-only fixture")
        state = super().state(snapshot=snapshot)
        state.update(attachedFixture=True, inspector=dict(page=0, pages=3, count=18,
                     signature=SIGNATURE, slotSummary=dict(disabled=10, missing=1),
                     components=[row(i) for i in range(1, 9)]))
        return state

    def request(self, req, trace):
        args = req["args"]
        if req["command"] == "ping" or (req["command"] == "editor_objects"
                                        and args.get("action") in ("snapshot", "status")):
            return super().request(req, trace)
        self.isolated()
        need(req["id"] not in self.seen and req["role"] == "studio" and same(req["protocol"], 1)
             and req["command"] == "editor_objects" and same(req["timeoutMs"], 6000)
             and self.snapshots == 1 and len(self.reads) < len(READS), "Unexpected replay or read owner")
        self.seen.add(req["id"])
        step = READS[len(self.reads)]
        records = observations(trace)
        need([r["step"] for r in records] == STEPS[:STEPS.index(step) + 1]
             and records[-1]["focus"] == ("field" if step == "submit" else "pane")
             and records[-1]["click"] is (step != "submit") and same(args, expected_request(step)),
             f"Unexpected Inspector command, page, owner or input at {step}")
        state = self.state()
        panel = state["inspector"]
        if step == "target":
            panel.update(page=2, components=[row(17), row(18)], focusSlot=18, signature="b" * 64,
                         detail=dict(key="lamp.18", page=0, pages=1, properties=[
                             dict(path="serial", label="Serial", value=18, kind="int", editable=False,
                                  reason="Read only fixture")]))
        elif step != "close":
            browse = args["browse"]
            panel["browse"] = search(browse["query"], browse["filter"], browse["page"])
        self.reads.append(step)
        return state


def verify(peer, log):
    peer.isolated()
    need(peer.snapshots == 1 and peer.reads == READS and not peer.sets and peer.revision == 1,
         "Expected a single snapshot, eight exact reads and no changes")
    rows = observations(log)
    lines = log.splitlines()
    need([r["step"] for r in rows] == STEPS and lines.count("MAGS_ATTACHED_DONE") == 1
         and "MAGS_ENUM" not in log and "MAGS_ATTACHED_FAILED" not in log, "Incomplete or crossed replay")
    # Derive observations independently of the synthetic search implementation.
    first = list(range(9, 17))
    last = [17, 18]
    results = {
        "search": ("disabled", "", 0, 10, first), "type": ("disabled", "", 0, 10, first),
        "submit": ("disabled", "", 0, 10, first), "next": ("disabled", "Lamp", 0, 10, first),
        "target": ("disabled", "Lamp", 1, 10, last), "clear": ("disabled", "Lamp", 1, 10, last),
        "missing": ("all", "Lamp", 0, 11, [3] + list(range(9, 16))),
        "close": ("missing", "Lamp", 0, 0, []),
    }
    for i, (step, seen) in enumerate(zip(STEPS, rows)):
        group, query, page, count, slots = results.get(step, (None,) * 5)
        text = {"type": "", "submit": "Lamp"}.get(step)
        expected = dict(i=i, step=step, revision=1, dirty=False, click=step in CLICKS, text=text,
                        focus="field" if text is not None else "pane", back=step == "back",
                        page=2 if step == "back" else 0, key="lamp.18" if step == "back" else None,
                        slot=18 if step == "back" else None, filter=group, query=query,
                        resultsPage=page, count=count, slots=slots)
        need(same(seen, expected), f"Wrong input, duplicate slot, filter or page at {step}")
    receipts = []
    for line in lines:
        if line.startswith("MAGS_ATTACHED "):
            receipts.append(json.loads(line.removeprefix("MAGS_ATTACHED "))["step"])
        elif line.startswith("MAGS_RECEIPT "):
            need(re.fullmatch(r'MAGS_RECEIPT "inspect" ok=true ms=\d+', line), "Failed or unexpected action")
            receipts.append("read")
        elif line == "MAGS_ATTACHED_DONE":
            receipts.append("done")
    expected_order = [event for step in STEPS for event in ([step, "read"] if step in READS else [step])]
    need(receipts == expected_order + ["done"], "Missing, repeated or late read receipt")
    return rows


def run(out, binary, hold_ms=0):
    run_peer(out, binary, hold_ms, AttachedPeer, verify, attached=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--hold-ms", type=int, default=0, help="Pause for captures of the card and returned results")
    args = parser.parse_args()
    run(args.out, args.binary, args.hold_ms)
