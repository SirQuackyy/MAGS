"""Native read-only GPUI component search, filters, duplicate slot and Back.

The peer owns an empty, marked fixture. The desktop can only read eight
reviewed pages. No Unity Editor, project, account or service is used.
Pass --scripts to search duplicate class names by assembly and race the last reply.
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
SCRIPT_STEPS = "ctrl-3 off missing scripts search type submit next target back race finish".split()
SCRIPT_READS = ["off", "missing", "scripts", "submit", "next", "target", "back", "race"]
SCRIPT_CLICKS = set(SCRIPT_READS) - {"submit"} | {"search"}
ASSEMBLY = "Twin.Runtime"
FIRST, SECOND = ASSEMBLY + ".A", ASSEMBLY + ".B"


def observations(log):
    return [json.loads(line.removeprefix("MAGS_ATTACHED ")) for line in log.splitlines()
            if line.startswith("MAGS_ATTACHED ")]


def row(slot, scripts=False):
    missing = slot == 2
    lamp = slot == 3 or slot >= 9
    name = "Missing script" if missing else "Lamp" if lamp else "Transform" if slot == 1 else "Settings"
    key = f"missing.{slot - 1}" if missing else f"lamp.{slot}" if lamp else f"other.{slot}"
    item = dict(name=name, key=key, type="" if missing else f"Fixture.{name}",
                enabled=(slot == 3) if lamp else None, hidden=False, missing=missing,
                toggleable=False, removable=False)
    if scripts and lamp:
        item["scriptAssembly"] = "Starter.Tools" if slot == 3 else SECOND if slot == 18 else FIRST
    return item


def search(query, group, page, scripts=False):
    items = []
    for slot in range(1, 19):
        item = row(slot, scripts)
        if group == "scripts" and "scriptAssembly" not in item:
            continue
        if group == "disabled" and item["enabled"] is not False:
            continue
        if group == "missing" and not item["missing"]:
            continue
        if query.lower() not in (item["name"] + ", " + item.get("scriptAssembly", "")).lower():
            continue
        items.append(dict(slot=slot, name=item["name"], type=item["type"], missing=item["missing"],
                          hidden=False, enabled=item["enabled"], key="" if item["missing"] else item["key"]))
        if "scriptAssembly" in item:
            items[-1]["scriptAssembly"] = item["scriptAssembly"]
    return dict(query=query, filter=group, page=page, count=len(items), pages=max(1, (len(items) + 7) // 8),
                items=items[page * 8:page * 8 + 8])


def expected_request(step, scripts=False):
    args = dict(action="inspect", op="read", id=SOURCE, revision=1, editorEpoch=EPOCH, page=0)
    if step == "close":
        return args
    if step != "off":
        args["expectedSlots"] = SIGNATURE
    if step in ("target", "race"):
        return dict(args, key="lamp.18", page=2, focusSlot=18)
    if scripts:
        group = {"off": "disabled", "missing": "missing"}.get(step, "scripts")
        query = "" if step in ("off", "missing", "scripts") else ASSEMBLY
        return dict(args, browse=dict(query=query, filter=group, page=int(step in ("next", "back"))))
    group = {"clear": "all", "missing": "missing"}.get(step, "disabled")
    return dict(args, browse=dict(query="" if step == "off" else "Lamp", filter=group,
                                  page=int(step in ("next", "back"))))


class AttachedPeer(Peer):
    scripts = False
    steps = STEPS
    expected_reads = READS

    def __init__(self, out):
        super().__init__(out)
        self.marker = self.root / ".mags-attached-fixture"
        with self.marker.open("x") as marker:
            marker.write(self.nonce)
        self.challenge = self.root / ".mags-script-filter-fixture"
        if self.scripts:
            with self.challenge.open("x") as marker:
                marker.write(self.nonce)

    def isolated(self):
        super().isolated()
        need(self.marker.resolve(strict=True) == self.marker and self.marker.read_text() == self.nonce,
             "Attached fixture challenge changed")
        need(not self.challenge.is_symlink() and self.challenge.exists() == self.scripts
             and (not self.scripts or self.challenge.read_text() == self.nonce),
             "Script filter challenge changed")

    def state(self, expanded=False, snapshot=False):
        need(not expanded, "Enum actions are unavailable in the read-only fixture")
        state = super().state(snapshot=snapshot)
        state.update(attachedFixture=True, inspector=dict(page=0, pages=3, count=18,
                     signature=SIGNATURE, slotSummary=dict(disabled=10, missing=1),
                     components=[row(i, self.scripts) for i in range(1, 9)]))
        if self.scripts:
            state["scriptFilterFixture"] = True
            state["inspector"]["slotSummary"]["scripts"] = 11
        return state

    def request(self, req, trace):
        args = req["args"]
        if req["command"] == "ping" or (req["command"] == "editor_objects"
                                        and args.get("action") in ("snapshot", "status")):
            return super().request(req, trace)
        self.isolated()
        need(req["id"] not in self.seen and req["role"] == "studio" and same(req["protocol"], 1)
             and req["command"] == "editor_objects" and same(req["timeoutMs"], 6000)
             and self.snapshots == 1 and len(self.reads) < len(self.expected_reads), "Unexpected replay or read owner")
        self.seen.add(req["id"])
        step = self.expected_reads[len(self.reads)]
        records = observations(trace)
        need([r["step"] for r in records] == self.steps[:self.steps.index(step) + 1]
             and records[-1]["focus"] == ("field" if step == "submit" else "pane")
             and records[-1]["click"] is (step != "submit") and same(args, expected_request(step, self.scripts)),
             f"Unexpected Inspector command, page, owner or input at {step}")
        state = self.state()
        panel = state["inspector"]
        if step in ("target", "race"):
            panel.update(page=2, components=[row(17, self.scripts), row(18, self.scripts)], focusSlot=18,
                         signature="b" * 64,
                         detail=dict(key="lamp.18", page=0, pages=1, properties=[
                             dict(path="serial", label="Serial", value=18, kind="int", editable=False,
                                  reason="Read only fixture")]))
            if step == "race":
                # Same class, key, slot and revision. Only the assembly changes.
                panel["components"][1]["scriptAssembly"] = FIRST
        elif step != "close":
            browse = args["browse"]
            panel["browse"] = search(browse["query"], browse["filter"], browse["page"], self.scripts)
        self.reads.append(step)
        return state


class ScriptPeer(AttachedPeer):
    scripts = True
    steps = SCRIPT_STEPS
    expected_reads = SCRIPT_READS


def verify(peer, log):
    peer.isolated()
    need(peer.snapshots == 1 and peer.reads == peer.expected_reads and not peer.sets and peer.revision == 1,
         "Expected a single snapshot, eight exact reads and no changes")
    rows = observations(log)
    lines = log.splitlines()
    need([r["step"] for r in rows] == peer.steps and lines.count("MAGS_ATTACHED_DONE") == 1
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
    clicks = SCRIPT_CLICKS if peer.scripts else CLICKS
    if peer.scripts:
        initial = ("scripts", "", 0, 11, [3] + list(range(9, 16)))
        twins = ("scripts", ASSEMBLY, 1, 10, last)
        results = {
            "missing": ("disabled", "", 0, 10, first),
            "scripts": ("missing", "", 0, 1, [2]),
            "search": initial, "type": initial, "submit": initial,
            "next": ("scripts", ASSEMBLY, 0, 10, first),
            "target": twins, "race": twins,
        }
    for i, (step, seen) in enumerate(zip(peer.steps, rows)):
        group, query, page, count, slots = results.get(step, (None,) * 5)
        text = {"type": "", "submit": ASSEMBLY if peer.scripts else "Lamp"}.get(step)
        expected = dict(i=i, step=step, revision=1, dirty=False, click=step in clicks, text=text,
                        focus="field" if text is not None else "pane", back=step == "back",
                        page=2 if step == "back" else 0, key="lamp.18" if step == "back" else None,
                        slot=18 if step == "back" else None, filter=group, query=query,
                        resultsPage=page, count=count, slots=slots)
        if peer.scripts:
            assemblies = None
            if slots:
                assemblies = [{2: None, 3: "Starter.Tools", 18: SECOND}.get(n, FIRST) for n in slots]
            expected.update(assemblies=assemblies, assembly=SECOND if step == "back" else None,
                            refused=step == "finish")
        need(same(seen, expected), f"Wrong input, duplicate slot, filter or page at {step}")
    receipts = []
    for line in lines:
        if line.startswith("MAGS_ATTACHED "):
            receipts.append(json.loads(line.removeprefix("MAGS_ATTACHED "))["step"])
        elif line.startswith("MAGS_RECEIPT "):
            receipt = re.fullmatch(r'MAGS_RECEIPT "inspect" ok=(true|false) ms=\d+', line)
            need(receipt, "Unexpected action")
            receipts.append("read" if receipt[1] == "true" else "refused")
        elif line == "MAGS_ATTACHED_DONE":
            receipts.append("done")
    expected_order = []
    for step in peer.steps:
        expected_order.append(step)
        if step in peer.expected_reads:
            expected_order.append("refused" if step == "race" else "read")
    need(receipts == expected_order + ["done"], "Missing, repeated or late read receipt")
    return rows


def run(out, binary, hold_ms=0, *, scripts=False):
    run_peer(out, binary, hold_ms, ScriptPeer if scripts else AttachedPeer, verify, attached=True, scripts=scripts)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--hold-ms", type=int, default=0, help="Pause for captures of the card and returned results")
    parser.add_argument("--scripts", action="store_true", help="Check duplicate assemblies and a stale response")
    args = parser.parse_args()
    run(args.out, args.binary, args.hold_ms, scripts=args.scripts)
