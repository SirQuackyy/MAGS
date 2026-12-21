"""Native GPUI with a fresh in-memory peer. This script accepts no Unity project.

    python3 -Bu tools/editor-lab/inspector_ui_child.py NEW_OUT --binary DEBUG_STUDIO --hold-ms 2000

Exercise pointer and keyboard review, refuse a stale open-scene set, then
create one empty RectTransform child. Canvas must remain a separate choice.
"""
import argparse
from pathlib import Path
import re

from inspector_enum import EPOCH, SCENE, SOURCE, Peer, events, run_peer, same
from review_inputs import need

CHILD = "enum-new-child"
NAME = "UI Element (1)"
CANVAS = "UnityEngine.Canvas, UnityEngine.UIModule"
RECT = "UnityEngine.RectTransform"
STEPS = ("ctrl-3 open search pointer escape enter block-enter race retired dismiss "
         "reopen search-again fresh confirm child").split()
PAGE = dict(action="inspect", op="catalog", query="Canvas", page=0, revision=1, id=SOURCE, editorEpoch=EPOCH)
STATUS = dict(action="status", componentOverview=True, editorEpoch=EPOCH)
FINAL = dict(action="snapshot", editorEpoch=EPOCH, id=CHILD, revision=3)


def offer():
    return dict(version=1, parent=SOURCE, parentName="Signal", scene=SCENE, layer=5,
                count=1, name=NAME, transform="e" * 64, forType=CANVAS)


def create():
    return dict(PAGE, op="createUiChild", label="Canvas", type=CANVAS, signature="1" * 64,
                treeRevision=1, sceneSet="b" * 32, uiChild=offer())


def expected():
    result = []
    for i, step in enumerate(STEPS):
        review = i in (4, 6, 7, 8, 13)
        catalog = i in (3, 5, 9, 12, 14)
        focus = "field" if i in (2, 11) else "review" if review else "row" if catalog and i != 14 else "pane"
        result.append(dict(step=step, revision=3 if i == 14 else 1, click=i in (1, 3, 10, 13), focus=focus,
                           owner=CHILD if i == 14 else SOURCE, dirty=i == 14, search="Canvas" if focus == "field" else None,
                           sceneSet="a" if i < 8 else "b" if i < 14 else "c", target=NAME if review else None,
                           confirm=review and i != 8, childControl=catalog and i not in (9, 14),
                           canvasAdd=i == 14, stale=i in (8, 9), rect=i == 14))
    return result


class ChildPeer(Peer):
    def __init__(self, out):
        super().__init__(out)
        self.marker = self.root / ".mags-ui-child-fixture"
        with self.marker.open("x") as f:
            f.write(self.nonce)
        self.scope = "a"
        self.handshake = False

    def isolated(self):
        super().isolated()
        need(self.marker.resolve(strict=True) == self.marker and self.marker.read_text() == self.nonce,
             "UI child fixture challenge changed")

    def state(self, snapshot=False):
        state = super().state(snapshot=snapshot)
        done = self.scope == "c"
        state.update(uiChildFixture=True, sceneSet=self.scope * 32, treeRevision=2 if done else 1)
        state["inspector"]["components"][0].update(
            key="child-rect" if done else "parent-transform",
            name="Rect Transform" if done else "Transform", type=RECT if done else "UnityEngine.Transform", enabled=None)
        if done:
            state["selection"].update(id=CHILD, name=NAME, parent=SOURCE, depth=1, dirty=True)
        if snapshot:
            state["rows"].append(dict(id="sibling", parent=SOURCE, name="UI Element", depth=1, scene=SCENE, prefab=False))
            if done:
                state["rows"].append(state["selection"])
        return state

    def catalog(self):
        item = dict(name="Canvas", type=CANVAS, menu="UI/Canvas", reason="")
        page = dict(page=0, pages=1, count=1, items=[item], signature=str(self.revision) * 64)
        if self.scope == "c":
            return dict(page, query="UnityEngine.Canvas")
        item.update(reason="Needs a UI object.", uiChild=offer())
        return dict(page, query="Canvas", treeRevision=1, sceneSet=self.scope * 32)

    def request(self, req, log):
        self.isolated()
        need(req["id"] not in self.seen and req["role"] == "studio" and same(req["protocol"], 1),
             "Unexpected role, duplicate or incompatible request")
        self.seen.add(req["id"])
        args = req["args"]
        if req["command"] == "ping":
            need(not self.handshake and not args, "Repeated attachment")
            self.handshake = True
            return dict(**self.identity, epoch=EPOCH, commands=["ping", "editor_objects"])
        need(self.handshake and req["command"] == "editor_objects" and req["timeoutMs"] == 6000,
             "Unexpected operation")
        if same(args, dict(action="snapshot", editorEpoch=EPOCH)):
            need(not self.snapshots, "Repeated opening snapshot")
            self.snapshots += 1
            return self.state(snapshot=True)
        need(self.snapshots > 0, "Missing first snapshot")
        observed = events(log)
        if same(args, STATUS):
            if self.scope == "a" and observed and observed[-1].get("step") == "race":
                need(same(observed, expected()[:8]) and self.reads == ["a"], "Stale review was never visible")
                self.scope = "b"  # A different set of scene documents with unchanged parent and revision.
            return self.state()
        if same(args, FINAL):
            need(self.scope == "c" and self.snapshots == 1 and same(observed, expected()[:14]),
                 "Unexpected hierarchy refresh")
            self.snapshots += 1
            return self.state(snapshot=True)
        if same(args, PAGE):
            need(self.scope in ("a", "b") and self.reads == ([] if self.scope == "a" else ["a"])
                 and same(observed, expected()[:3 if self.scope == "a" else 12]), "Unexpected catalog search")
            self.reads.append(self.scope)
            return dict(self.state(), catalog=self.catalog())
        need(self.scope == "b" and self.reads == ["a", "b"] and not self.sets
             and same(observed, expected()[:14]) and same(args, create()), "Unreviewed creation or implicit add")
        self.scope, self.revision = "c", 3
        self.sets.append(dict(parent=SOURCE, name=NAME, only=RECT))
        return dict(self.state(), catalog=self.catalog(), componentEdited=True,
                    uiChildCreated=dict(parent=SOURCE, child=CHILD, key="child-rect", type=CANVAS))


def verify(peer, log):
    peer.isolated()
    observed = events(log)
    need(peer.handshake and peer.scope == "c" and peer.snapshots == 2 and peer.reads == ["a", "b"]
         and peer.sets == [dict(parent=SOURCE, name=NAME, only=RECT)]
         and same(observed, expected()), "Missing UI child or stale owner evidence")
    markers = [s for s in log.splitlines() if s.startswith(("MAGS_ENUM", "MAGS_RECEIPT "))]
    need(len(markers) == 20 and markers[-1] == "MAGS_ENUM_DONE"
         and all(re.fullmatch(r'MAGS_RECEIPT "inspect" ok=true ms=\d+', markers[i]) for i in (3, 13, 16))
         and re.fullmatch(r'MAGS_RECEIPT "snapshot" ok=true ms=\d+', markers[17]),
         "Unexpected or repeated UI child receipt")
    return observed


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--hold-ms", type=int, default=0)
    a = parser.parse_args()
    run_peer(a.out, a.binary, a.hold_ms, ChildPeer, verify, attached=False, ui_child=True)
