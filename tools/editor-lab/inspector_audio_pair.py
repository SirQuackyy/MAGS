"""Review all six audio filter pairs in GPUI with an isolated synthetic peer.

    python3 -Bu tools/editor-lab/inspector_audio_pair.py NEW_OUT --binary DEBUG_STUDIO --hold-ms 2400

No Unity project, audio device or live service is used. GPUI must retire a
changed scene set, then verify the Echo and its source across two slot pages.
"""
import argparse
from pathlib import Path
import re

from inspector_enum import EPOCH, SCENE, SOURCE, Peer, events, run_peer, same
from review_inputs import need

FILTERS = ("Echo", "Chorus", "Distortion", "High Pass", "Low Pass", "Reverb")
STEPS = (["ctrl-3", "open", "search"] + ["review", "cancel", "down"] * len(FILTERS)
         + ("legacy home pick race stale escape dismiss reopen search-again fresh confirm "
            "filter previous source").split())
CAPTURE = ("pick", "stale", "confirm", "filter", "source")
STATUS = dict(action="status", componentOverview=True, editorEpoch=EPOCH)
QUERY = dict(action="inspect", op="catalog", query="Audio", page=0, revision=1, id=SOURCE, editorEpoch=EPOCH)
PREVIOUS = dict(action="inspect", op="read", page=0, revision=3, id=SOURCE, editorEpoch=EPOCH)
FILTER = EPOCH + ".filter"
AUDIO = EPOCH + ".source"


def offer(index=0):
    name = FILTERS[index].replace(" ", "")
    return dict(version=1, owner=SOURCE, ownerName="Signal", scene=SCENE, count=7,
                primary=f"UnityEngine.Audio{name}Filter, UnityEngine.AudioModule",
                extra="UnityEngine.AudioSource, UnityEngine.AudioModule", playOnAwake=False, clipAssigned=False)


def add():
    return dict(QUERY, op="addAudioFilter", label="Audio Echo Filter", type=offer()["primary"],
                signature="1" * 64, treeRevision=1, sceneSet="b" * 32, audioPair=offer())


def through(step):
    return STEPS.index(step) + 1


def expected():
    trace = []
    for i, step in enumerate(STEPS):
        field = step in ("search", "search-again")
        review = step in ("cancel", "race", "stale", "escape", "confirm")
        listed = step in ("review", "down", "legacy", "home", "pick", "dismiss", "fresh")
        index = (i-3)//3 if 3 <= i < 21 else 6 if step in ("legacy", "home") else 0
        expired = step in ("stale", "escape", "dismiss")
        created = step in ("filter", "previous", "source")
        expanded = step in ("filter", "previous")
        trace.append(dict(step=step, owner=SOURCE, revision=3 if created else 1, dirty=created,
                          sceneSet="a" if i < through("race") else "b", review=offer(index) if review else None,
                          confirm=review and not expired, click=step in ("open", "pick", "reopen", "confirm", "previous"),
                          row=index if listed or review else None, stale=expired, page=int(expanded),
                          count=9 if created else 7, key=FILTER if expanded else AUDIO if created else None,
                          slot=9 if expanded else 8 if created else None, expanded=expanded,
                          search="Audio" if field else None, focus="field" if field else "review" if review
                          else "row" if listed else "pane"))
    return trace


class PairPeer(Peer):
    """Both native pair fixtures require the same exact review and one-shot progression."""
    def __init__(self, out):
        super().__init__(out)
        self.marker = self.root / self.marker_name
        with self.marker.open("x") as f:
            f.write(self.nonce)
        self.scope = "a"
        self.handshake = False

    def isolated(self):
        super().isolated()
        need(self.marker.resolve(strict=True) == self.marker and self.marker.stat().st_nlink == 1
             and self.marker.read_text() == self.nonce, "Pair fixture challenge changed")

    def request(self, req, log):
        self.isolated()
        need(req["id"] not in self.seen and req["role"] == "studio" and same(req["protocol"], 1),
             "Wrong role, repeated request or incompatible protocol")
        self.seen.add(req["id"])
        args = req["args"]
        if req["command"] == "ping":
            need(not self.handshake and args == {}, "Unexpected handshake")
            self.handshake = True
            return dict(**self.identity, epoch=EPOCH, commands=["ping", "editor_objects"])
        need(self.handshake and req["command"] == "editor_objects" and req["timeoutMs"] == 6000,
             "Unexpected operation")
        if same(args, dict(action="snapshot", editorEpoch=EPOCH)):
            need(self.snapshots == 0, "Unexpected reconnect")
            self.snapshots += 1
            return self.state(snapshot=True)
        need(self.snapshots == 1, "Missing first snapshot")
        rows = events(log)

        def exactly(step):
            return same(rows, self.trace()[:self.steps.index(step)+1])

        if same(args, STATUS):
            if self.scope == "a" and rows and rows[-1]["step"] == "race":
                need(self.reads == ["a"] and exactly("race"), "Incomplete initial reviews")
                self.scope = "b"  # Same owner, signatures and revision. Only the open scene set changed.
            return self.state()
        if same(args, self.query):
            fresh = self.scope == "b"
            need(self.reads == (["a"] if fresh else []) and not self.sets and
                 exactly("search-again" if fresh else "search"), "Unexpected catalog request")
            self.reads.append(self.scope)
            return dict(self.state(), catalog=self.catalog())
        need(self.scope == "b" and self.reads == ["a", "b"], "Stale or unreviewed operation")
        if not self.sets:
            need(exactly("confirm") and same(args, self.add()), "Stale or substituted component pair")
            self.revision = 3
            self.sets.append(args)
            return self.state(receipt=True)
        need(exactly("previous") and same(args, PREVIOUS), "Repeated add or wrong source read")
        self.reads.append(0)
        return self.state()


class AudioPeer(PairPeer):
    marker_name = ".mags-audio-pair-fixture"
    capture_name = "MAGS_AUDIO_PAIR_CAPTURE"
    steps, capture_steps, query = STEPS, CAPTURE, QUERY
    trace, add = staticmethod(expected), staticmethod(add)

    def state(self, snapshot=False, receipt=False):
        state = super().state(snapshot=snapshot)
        done = self.revision == 3
        state.update(sceneSet=self.scope * 32, audioPairFixture=True)
        state["selection"]["dirty"] = done

        def row(key, name, ty):
            return dict(key=key, type=ty, name=name, hidden=False, missing=False,
                        enabled=None, toggleable=False, removable=False)

        slots = [row(EPOCH + ".root", "Transform", "UnityEngine.Transform")]
        slots += [row(f"{EPOCH}.box{i}", "Box Collider", "UnityEngine.BoxCollider") for i in range(6)]
        if done:
            slots += [row(AUDIO, "Audio Source", "UnityEngine.AudioSource"),
                      row(FILTER, "Audio Echo Filter", "UnityEngine.AudioEchoFilter")]
        panel = state["inspector"]
        panel.update(page=int(receipt), pages=2 if done else 1, count=len(slots),
                     components=slots[8:] if receipt else slots[:8])
        if receipt:
            state["componentEdited"] = True
            source = dict(slot=8, key=AUDIO, type=offer()["extra"], playOnAwake=False, clipAssigned=False)
            added = dict(slot=9, key=FILTER, type=offer()["primary"], companion=source)
            detail = dict(key=FILTER, page=0, pages=1, properties=[
                dict(path="m_Enabled", label="Enabled", kind="bool", value=True,
                     editable=False, reason="Use the component switch.")])
            panel.update(added=added, detail=detail, focusSlot=9)
        return state

    def catalog(self):
        items = [dict(name=f"Audio {name} Filter", type=offer(i)["primary"], audioPair=offer(i),
                      menu=f"Audio/Audio {name} Filter", reason="Add an Audio Source first.")
                 for i, name in enumerate(FILTERS)]
        # Older catalogs could expose a raw AudioBehaviour without a reason.
        items.append(dict(name="Audio Behaviour", type="UnityEngine.AudioBehaviour, UnityEngine.AudioModule",
                          reason="", menu="Audio/Audio Behaviour"))
        return dict(page=0, pages=1, items=items, count=len(items), signature="1" * 64, assemblySearch=True,
                    query="Audio", treeRevision=1, sceneSet=self.scope * 32)


def verify(peer, log, *, capture=False):
    peer.isolated()
    trace = events(log)
    need(peer.handshake and peer.snapshots == 1 and peer.scope == "b" and peer.revision == 3
         and same(peer.reads, ["a", "b", 0]) and same(peer.sets, [peer.add()]) and same(trace, peer.trace()),
         "Missing review, focus, stale refusal or source readback")
    actual = [line for line in log.splitlines()
              if line.startswith(("MAGS_ENUM", "MAGS_RECEIPT", "MAGS_AUDIO_PAIR_CAPTURE", "MAGS_PARTICLE_PAIR_CAPTURE"))]
    messages = []
    for row in trace:
        if capture and row["step"] in peer.capture_steps:
            messages.append(peer.capture_name + " " + row["step"])
        messages.append("MAGS_ENUM")
        if row["step"] in ("search", "search-again", "confirm", "previous"):
            messages.append('MAGS_RECEIPT "inspect" ok=true')
    messages.append("MAGS_ENUM_DONE")
    normalized = ["MAGS_ENUM" if line.startswith("MAGS_ENUM ") else line.split(" ms=")[0]
                  if re.fullmatch(r'MAGS_RECEIPT "inspect" ok=true ms=\d+', line) else line for line in actual]
    need(messages == normalized, "Missing, repeated or reordered receipt or capture")
    return trace


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--hold-ms", type=int, default=0)
    a = parser.parse_args()
    run_peer(a.out, a.binary, a.hold_ms, AudioPeer, lambda p, log: verify(p, log, capture=a.hold_ms > 0),
             attached=False, audio_pair=True)
