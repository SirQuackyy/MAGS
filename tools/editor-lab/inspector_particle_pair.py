"""Check both Particle System reviews, stale refusal and exact slot readback.

    python3 -Bu tools/editor-lab/inspector_particle_pair.py NEW_OUT --binary DEBUG_STUDIO --hold-ms 2400

The peer is synthetic. The only possible add changes this process's memory.
No Unity Editor, live project, rendering or particle simulation is involved.
"""
import argparse
from pathlib import Path

from inspector_audio_pair import EPOCH, SCENE, SOURCE, PairPeer, run_peer, verify

NAMES = ("Particle System Renderer", "Particle System")
STEPS = ("ctrl-3 open search review cancel down review cancel down home pick race stale escape dismiss "
         "reopen search-again fresh confirm renderer previous emitter").split()
CAPTURE = ("pick", "stale", "confirm", "renderer", "emitter")
QUERY = dict(action="inspect", op="catalog", query="Particle", page=0, revision=1, id=SOURCE, editorEpoch=EPOCH)
EMITTER = EPOCH + ".emitter"
RENDERER = EPOCH + ".renderer"
TYPES = tuple("UnityEngine." + n.replace(" ", "") + ", UnityEngine.ParticleSystemModule" for n in NAMES)


def offer(index=0):
    return dict(version=1, owner=SOURCE, ownerName="Signal", scene=SCENE, count=7,
                primary=TYPES[index], extra=TYPES[1-index], playOnAwake=False, loop=False)


def add():
    return dict(QUERY, op="addParticles", label=NAMES[0], type=TYPES[0], signature="1"*64,
                treeRevision=1, sceneSet="b"*32, particlePair=offer())


def expected():
    rows = []
    for i, step in enumerate(STEPS):
        search = step in ("search", "search-again")
        review = step in ("cancel", "race", "stale", "escape", "confirm")
        listed = step in ("review", "down", "home", "pick", "dismiss", "fresh")
        index = int(6 <= i <= 9)
        expired = step in ("stale", "escape", "dismiss")
        expanded = step in ("renderer", "previous")
        done = expanded or step == "emitter"
        rows.append(dict(step=step, owner=SOURCE, revision=3 if done else 1, dirty=done,
                         sceneSet="a" if i <= STEPS.index("race") else "b", review=offer(index) if review else None,
                         confirm=review and not expired, click=step in ("open", "pick", "reopen", "confirm", "previous"),
                         row=index if listed or review else None, stale=expired, page=int(expanded),
                         count=9 if done else 7, key=RENDERER if expanded else EMITTER if done else None,
                         slot=9 if expanded else 8 if done else None, expanded=expanded,
                         search="Particle" if search else None, focus="field" if search else "review" if review
                         else "row" if listed else "pane"))
    return rows


class ParticlePeer(PairPeer):
    marker_name = ".mags-particle-pair-fixture"
    capture_name = "MAGS_PARTICLE_PAIR_CAPTURE"
    steps, capture_steps, query = STEPS, CAPTURE, QUERY
    trace, add = staticmethod(expected), staticmethod(add)

    def state(self, snapshot=False, receipt=False):
        state = super().state(snapshot=snapshot)
        done = self.revision == 3
        state.update(sceneSet=self.scope*32, particlePairFixture=True)
        state["selection"]["dirty"] = done

        def row(key, name, ty):
            return dict(key=key, type=ty, name=name, hidden=False, missing=False,
                        enabled=None, toggleable=False, removable=False)

        slots = [row(EPOCH+".root", "Transform", "UnityEngine.Transform")]
        slots += [row(f"{EPOCH}.box{i}", "Box Collider", "UnityEngine.BoxCollider") for i in range(6)]
        if done:
            slots += [row(EMITTER, NAMES[1], TYPES[1].split(",")[0]),
                      row(RENDERER, NAMES[0], TYPES[0].split(",")[0])]
        panel = state["inspector"]
        panel.update(page=int(receipt), pages=2 if done else 1, count=len(slots),
                     components=slots[8:] if receipt else slots[:8])
        if receipt:
            state["componentEdited"] = True
            companion = dict(slot=8, key=EMITTER, type=TYPES[1])
            added = dict(slot=9, key=RENDERER, type=TYPES[0], companion=companion,
                         particleDefaults=dict(playOnAwake=False, loop=False))
            detail = dict(key=RENDERER, page=0, pages=1, properties=[
                dict(path="m_Enabled", label="Enabled", kind="bool", value=True,
                     editable=False, reason="Use the component switch.")])
            panel.update(added=added, detail=detail, focusSlot=9)
        return state

    def catalog(self):
        items = [dict(name=name, type=TYPES[i], particlePair=offer(i),
                      menu="Effects/" + name, reason="Add the paired particle system and renderer in Unity.")
                 for i, name in enumerate(NAMES)]
        return dict(page=0, pages=1, items=items, count=2, signature="1"*64, assemblySearch=True,
                    query="Particle", treeRevision=1, sceneSet=self.scope*32)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--hold-ms", type=int, default=0)
    a = parser.parse_args()
    run_peer(a.out, a.binary, a.hold_ms, ParticlePeer, lambda p, log: verify(p, log, capture=a.hold_ms > 0),
             attached=False, particles=True)
